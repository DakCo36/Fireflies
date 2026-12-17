//! Progress updates, typing indicators, approval notices, and exactly-once terminal
//! Matrix notifications backed by persisted outbox alerts (`DAK-273`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dalkie_core::domain::{
    AgentEvent, AgentEventKind, PendingTerminalAlert, SessionKey, SessionRecord, SessionState,
};
use dalkie_core::ports::{Messenger, MessengerError};
use tokio::sync::{Mutex, Semaphore};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tracing::{error, warn};

use crate::matrix::{MatrixError, RoomProvisioner};
use crate::store::{DetachedPendingAlert, SessionStore};

const MAX_NOTIFIED_TURNS: usize = 64;
/// Maximum summary payload retained in a terminal Matrix message (16 KiB leaves headroom
/// under Matrix's 64 KiB event size limit after JSON framing and Megolm E2EE overhead).
pub const MAX_TERMINAL_SUMMARY_BYTES: usize = 16 * 1024;
const TRUNCATION_SUFFIX: &str = "\n… (truncated)";
const MAX_PERMANENT_ALERT_FAILURES: u32 = 5;
const PERMISSION_BACKOFF_BASE_MS: u64 = 60_000;
const PERMISSION_BACKOFF_MAX_MS: u64 = 3_600_000;
const MAX_CONCURRENT_TYPING_REFRESHES: usize = 16;
const TYPING_REFRESH_ROOM_TIMEOUT: Duration = Duration::from_secs(2);
const TYPING_CACHE_STALE_AFTER: Duration = Duration::from_secs(300);

/// Transition metadata produced atomically when persisting an [`AgentEvent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedEventTransition {
    /// Whether the event was accepted by the session state machine (false for stale/duplicate replays).
    pub accepted: bool,
    /// Session turn generation observed after applying the event.
    pub turn_generation: u64,
    /// Monotonically increasing per-session event revision assigned when this event was accepted.
    pub event_revision: u64,
    /// Explicit agent turn identifier for display, if the turn carried one.
    pub explicit_turn_id: Option<String>,
}

/// Summary of Matrix actions emitted while processing a single [`AgentEvent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationOutcome {
    /// Provisioned or reused Matrix Room ID for the session, if any room operation occurred.
    pub room_id: String,
    /// Whether at least one terminal notification (Completed/Failed/Interrupted) was sent.
    pub sent_terminal_alert: bool,
    /// Whether an approval-required notice was sent.
    pub sent_approval_alert: bool,
    /// Whether an existing progress message was edited in place instead of posting a new one.
    pub edited_progress_message: bool,
}

/// Coordinates per-session Matrix progress updates and exactly-once persisted terminal alerts.
pub struct NotificationCoordinator {
    store: Arc<dyn SessionStore>,
    messenger: Arc<dyn Messenger>,
    provisioner: Arc<RoomProvisioner>,
    session_locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    last_typing_sent: Arc<Mutex<HashMap<String, Instant>>>,
}

impl NotificationCoordinator {
    /// Creates a new coordinator backed by `store`, `messenger`, and `provisioner`.
    pub fn new(
        store: Arc<dyn SessionStore>,
        messenger: Arc<dyn Messenger>,
        provisioner: Arc<RoomProvisioner>,
    ) -> Self {
        Self {
            store,
            messenger,
            provisioner,
            session_locks: Arc::new(Mutex::new(HashMap::new())),
            last_typing_sent: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    async fn acquire_session_lock(&self, storage_key: &str) -> Arc<Mutex<()>> {
        acquire_lock_from_map(&self.session_locks, storage_key).await
    }

    async fn record_typing_state(&self, room_id: &str, typing: bool) {
        record_typing_in_map(&self.last_typing_sent, room_id, typing).await;
    }

    /// Processes a persisted [`AgentEvent`] transition, draining any pending terminal alerts
    /// idempotently via persisted transaction IDs and updating live typing/progress indicators
    /// only when the transition is still the latest revision for the active turn generation.
    pub async fn notify_transition(
        &self,
        key: &SessionKey,
        event: &AgentEvent,
        transition: &RecordedEventTransition,
    ) -> Result<NotificationOutcome, MatrixError> {
        let session_mutex = self.acquire_session_lock(&key.storage_key()).await;
        let _guard = session_mutex.lock().await;

        let initial_record = self.load_session(key).await?;
        let has_pending_alerts = initial_record
            .as_ref()
            .is_some_and(|rec| !rec.pending_terminal_alerts.is_empty());

        if !transition.accepted && !has_pending_alerts {
            return Ok(NotificationOutcome {
                room_id: initial_record
                    .and_then(|rec| rec.room_id)
                    .unwrap_or_default(),
                sent_terminal_alert: false,
                sent_approval_alert: false,
                edited_progress_message: false,
            });
        }

        let effective_cwd = initial_record
            .as_ref()
            .map(|rec| rec.cwd.as_str())
            .filter(|cwd| !cwd.trim().is_empty())
            .unwrap_or(event.cwd.as_str());

        let room_id = self
            .provisioner
            .ensure_room_for_session(key, effective_cwd, event.occurred_at_ms)
            .await?;

        let mut outcome = NotificationOutcome {
            room_id: room_id.clone(),
            sent_terminal_alert: false,
            sent_approval_alert: false,
            edited_progress_message: false,
        };

        let drain_error = match self
            .drain_pending_terminal_alerts(key, &room_id, event.occurred_at_ms, false)
            .await
        {
            Ok((sent_any_terminal, edited_terminal_progress)) => {
                outcome.sent_terminal_alert = sent_any_terminal;
                outcome.edited_progress_message = edited_terminal_progress;
                None
            }
            Err((sent_any_terminal, edited_terminal_progress, err)) => {
                outcome.sent_terminal_alert = sent_any_terminal;
                outcome.edited_progress_message = edited_terminal_progress;
                Some(err)
            }
        };

        let Some(live_record) = self.load_session(key).await? else {
            return match drain_error {
                Some(err) => Err(err),
                None => Ok(outcome),
            };
        };

        if !transition.accepted {
            return match drain_error {
                Some(err) => Err(err),
                None => Ok(outcome),
            };
        }

        let live_result: Result<(), MatrixError> = match event.kind {
            AgentEventKind::SessionStart => Ok(()),
            AgentEventKind::SessionEnd => {
                if live_record.status == SessionState::Idle && live_record.active_turn_id.is_none()
                {
                    self.record_typing_state(&room_id, false).await;
                    if let Err(err) = self.messenger.set_typing(&room_id, false).await {
                        warn!(room_id, error = %err, "failed to clear typing indicator on SessionEnd");
                    }
                }
                Ok(())
            }
            AgentEventKind::TurnStarted
            | AgentEventKind::ToolStarted
            | AgentEventKind::ToolFinished => {
                if live_record.status != SessionState::Running
                    || live_record.turn_generation != transition.turn_generation
                    || transition.event_revision < live_record.event_revision
                {
                    Ok(())
                } else {
                    match self.messenger.set_typing(&room_id, true).await {
                        Ok(()) => self.record_typing_state(&room_id, true).await,
                        Err(err) => {
                            warn!(room_id, error = %err, "failed to set typing indicator on progress update");
                        }
                    }

                    let body = format_progress_message(
                        &live_record.cwd,
                        event.kind,
                        event.tool_name.as_deref(),
                        event
                            .turn_id
                            .as_deref()
                            .or(transition.explicit_turn_id.as_deref()),
                    );

                    if let Some(progress_id) = live_record.progress_event_id.as_deref() {
                        self.messenger
                            .edit_message(&room_id, progress_id, &body)
                            .await?;
                        outcome.edited_progress_message = true;
                        Ok(())
                    } else {
                        let captured_gen = live_record.turn_generation;
                        let event_id = self.messenger.send_message(&room_id, &body).await?;
                        self.mutate_session(key, &live_record, move |rec| {
                            if rec.turn_generation == captured_gen {
                                if matches!(
                                    rec.status,
                                    SessionState::Running | SessionState::WaitingApproval
                                ) && rec.progress_event_id.is_none()
                                {
                                    rec.progress_event_id = Some(event_id.clone());
                                } else if let Some(pending) =
                                    rec.pending_terminal_alerts.iter_mut().find(|a| {
                                        a.turn_generation == captured_gen
                                            && a.progress_event_id.is_none()
                                    })
                                {
                                    pending.progress_event_id = Some(event_id.clone());
                                }
                            }
                        })
                        .await?;
                        Ok(())
                    }
                }
            }
            AgentEventKind::ApprovalRequested => {
                if live_record.status != SessionState::WaitingApproval
                    || live_record.turn_generation != transition.turn_generation
                    || transition.event_revision < live_record.event_revision
                {
                    Ok(())
                } else {
                    self.record_typing_state(&room_id, false).await;
                    if let Err(err) = self.messenger.set_typing(&room_id, false).await {
                        warn!(room_id, error = %err, "failed to clear typing before approval alert");
                    }

                    let progress_body = format_progress_message(
                        &live_record.cwd,
                        event.kind,
                        event.tool_name.as_deref(),
                        event
                            .turn_id
                            .as_deref()
                            .or(transition.explicit_turn_id.as_deref()),
                    );
                    if let Some(progress_id) = live_record.progress_event_id.as_deref() {
                        match self
                            .messenger
                            .edit_message(&room_id, progress_id, &progress_body)
                            .await
                        {
                            Ok(()) => outcome.edited_progress_message = true,
                            Err(err) => {
                                warn!(
                                    room_id,
                                    progress_id,
                                    error = %err,
                                    "failed to edit progress message before approval alert"
                                );
                            }
                        }
                    }

                    let alert =
                        format_approval_message(&live_record.cwd, event.tool_name.as_deref());
                    self.messenger.send_message(&room_id, &alert).await?;
                    outcome.sent_approval_alert = true;
                    Ok(())
                }
            }
            AgentEventKind::TurnCompleted
            | AgentEventKind::TurnFailed
            | AgentEventKind::TurnInterrupted => {
                if live_record.status != SessionState::Running {
                    self.record_typing_state(&room_id, false).await;
                    if let Err(err) = self.messenger.set_typing(&room_id, false).await {
                        warn!(room_id, error = %err, "failed to clear typing after terminal alert");
                    }
                }
                Ok(())
            }
        };

        live_result?;
        if let Some(err) = drain_error {
            return Err(err);
        }
        Ok(outcome)
    }

    /// Retries queued terminal alerts across all sessions that still have pending alerts,
    /// without requiring a new hook event from those sessions.
    pub async fn retry_pending_terminal_alerts(&self, now_ms: u64) -> Result<usize, MatrixError> {
        let store = Arc::clone(&self.store);
        let sessions = tokio::task::spawn_blocking(move || store.list_sessions())
            .await
            .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))??;

        let mut drained_sessions = 0usize;
        let mut errors = Vec::new();

        for session in sessions
            .into_iter()
            .filter(|rec| !rec.pending_terminal_alerts.is_empty())
        {
            let key = session.key;
            let session_mutex = self.acquire_session_lock(&key.storage_key()).await;
            let _guard = session_mutex.lock().await;

            let current = match self.load_session(&key).await {
                Ok(Some(rec)) if !rec.pending_terminal_alerts.is_empty() => rec,
                Ok(_) => continue,
                Err(err) => {
                    errors.push(format!("{}: {err}", key.storage_key()));
                    continue;
                }
            };

            let room_id = match self
                .provisioner
                .ensure_room_for_session(&current.key, &current.cwd, now_ms)
                .await
            {
                Ok(room_id) => room_id,
                Err(err) => {
                    errors.push(format!("{}: {err}", key.storage_key()));
                    continue;
                }
            };

            match self
                .drain_pending_terminal_alerts(&key, &room_id, now_ms, false)
                .await
            {
                Ok((sent, _)) => {
                    if sent {
                        drained_sessions += 1;
                    }
                }
                Err((_, _, err)) => {
                    errors.push(format!("{}: {err}", key.storage_key()));
                }
            }
        }

        let detached_alerts = {
            let store = Arc::clone(&self.store);
            tokio::task::spawn_blocking(move || store.list_detached_alerts())
                .await
                .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))??
        };
        for detached in detached_alerts {
            let key = detached.key.clone();
            let txn_id = detached.alert.txn_id.clone();
            let session_mutex = self.acquire_session_lock(&key.storage_key()).await;
            let _guard = session_mutex.lock().await;
            match self
                .drain_detached_alert(&key, &txn_id, now_ms, false)
                .await
            {
                Ok(true) => drained_sessions += 1,
                Ok(false) => {}
                Err(err) => {
                    errors.push(format!("{}: {err}", key.storage_key()));
                }
            }
        }

        if errors.is_empty() {
            Ok(drained_sessions)
        } else {
            Err(MatrixError::Sdk(format!(
                "retried pending alerts for {drained_sessions} session(s), {} failed: {}",
                errors.len(),
                errors.join("; ")
            )))
        }
    }

    /// Refreshes Matrix typing indicators for sessions currently in [`SessionState::Running`] so
    /// long-running turns remain visibly active beyond Matrix's 4-second typing timeout.
    pub async fn refresh_running_typing(&self) -> Result<usize, MatrixError> {
        self.refresh_running_typing_due(Duration::ZERO).await
    }

    /// Refreshes Matrix typing indicators for running sessions whose last successful typing send
    /// is at least `min_interval` old, executing rooms concurrently with bounded per-room work so
    /// a busy session lock or slow request on one room cannot stall unrelated rooms.
    pub async fn refresh_running_typing_due(
        &self,
        min_interval: Duration,
    ) -> Result<usize, MatrixError> {
        let store = Arc::clone(&self.store);
        let sessions = tokio::task::spawn_blocking(move || store.list_sessions())
            .await
            .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))??;

        let running_sessions: Vec<(SessionKey, String)> = sessions
            .into_iter()
            .filter_map(|rec| {
                if rec.status == SessionState::Running {
                    rec.room_id.map(|room_id| (rec.key, room_id))
                } else {
                    None
                }
            })
            .collect();

        let due_sessions: Vec<(SessionKey, String)> = {
            let mut cache = self.last_typing_sent.lock().await;
            cache.retain(|_, ts| ts.elapsed() < TYPING_CACHE_STALE_AFTER);
            running_sessions
                .into_iter()
                .filter(|(_, room_id)| {
                    min_interval.is_zero()
                        || cache
                            .get(room_id)
                            .is_none_or(|ts| ts.elapsed() >= min_interval)
                })
                .collect()
        };

        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_TYPING_REFRESHES));
        let mut join_set = JoinSet::new();

        for (key, _) in due_sessions {
            let store = Arc::clone(&self.store);
            let messenger = Arc::clone(&self.messenger);
            let session_locks = Arc::clone(&self.session_locks);
            let last_typing_sent = Arc::clone(&self.last_typing_sent);
            let permits = Arc::clone(&permits);

            join_set.spawn(async move {
                let Ok(_permit) = permits.acquire_owned().await else {
                    return false;
                };
                let session_mutex = acquire_lock_from_map(&session_locks, &key.storage_key()).await;
                let Ok(_guard) = session_mutex.try_lock_owned() else {
                    return false;
                };
                let lookup_key = key.clone();
                let current =
                    match tokio::task::spawn_blocking(move || store.get_session(&lookup_key)).await
                    {
                        Ok(Ok(Some(rec))) => rec,
                        Ok(Ok(None)) => return false,
                        Ok(Err(err)) => {
                            warn!(
                                session = %key.storage_key(),
                                error = %err,
                                "failed to load session during typing refresh"
                            );
                            return false;
                        }
                        Err(err) => {
                            warn!(
                                session = %key.storage_key(),
                                error = %err,
                                "store lookup task failed during typing refresh"
                            );
                            return false;
                        }
                    };
                if current.status != SessionState::Running {
                    return false;
                }
                let Some(room_id) = current.room_id else {
                    return false;
                };
                if !min_interval.is_zero() {
                    let cache = last_typing_sent.lock().await;
                    if cache
                        .get(&room_id)
                        .is_some_and(|ts| ts.elapsed() < min_interval)
                    {
                        return false;
                    }
                }
                match timeout(
                    TYPING_REFRESH_ROOM_TIMEOUT,
                    messenger.set_typing(&room_id, true),
                )
                .await
                {
                    Ok(Ok(())) => {
                        record_typing_in_map(&last_typing_sent, &room_id, true).await;
                        true
                    }
                    Ok(Err(err)) => {
                        warn!(
                            room_id,
                            error = %err,
                            "failed to refresh typing indicator for running session"
                        );
                        false
                    }
                    Err(_) => {
                        warn!(
                            room_id,
                            "timed out refreshing typing indicator for running session"
                        );
                        false
                    }
                }
            });
        }

        let mut refreshed = 0usize;
        while let Some(res) = join_set.join_next().await {
            if matches!(res, Ok(true)) {
                refreshed += 1;
            }
        }
        Ok(refreshed)
    }

    /// Reconciles locally stored sessions on daemon startup or reconnect by ensuring their Rooms
    /// exist, retrying any persisted pending terminal alerts, and synchronizing typing indicators.
    ///
    /// Failures on an individual session are recorded without stopping reconciliation of remaining
    /// sessions and returned once the pass finishes.
    pub async fn sync_reconnected_sessions(&self, now_ms: u64) -> Result<usize, MatrixError> {
        let store = Arc::clone(&self.store);
        let sessions = tokio::task::spawn_blocking(move || store.list_sessions())
            .await
            .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))??;

        let mut synced = 0usize;
        let mut errors = Vec::new();

        for session in sessions {
            let key = session.key;
            let session_mutex = self.acquire_session_lock(&key.storage_key()).await;
            let _guard = session_mutex.lock().await;

            match self.sync_single_session(&key, now_ms).await {
                Ok(true) => synced += 1,
                Ok(false) => {}
                Err(err) => {
                    warn!(
                        session = %key.storage_key(),
                        error = %err,
                        "failed to synchronize session on reconnect; continuing with remaining sessions"
                    );
                    errors.push(format!("{}: {err}", key.storage_key()));
                }
            }
        }

        let detached_alerts = {
            let store = Arc::clone(&self.store);
            tokio::task::spawn_blocking(move || store.list_detached_alerts())
                .await
                .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))??
        };
        for detached in detached_alerts {
            let key = detached.key.clone();
            let txn_id = detached.alert.txn_id.clone();
            let session_mutex = self.acquire_session_lock(&key.storage_key()).await;
            let _guard = session_mutex.lock().await;
            if let Err(err) = self.drain_detached_alert(&key, &txn_id, now_ms, true).await {
                warn!(
                    session = %key.storage_key(),
                    error = %err,
                    "failed to drain detached terminal alert on reconnect"
                );
                errors.push(format!("{}: {err}", key.storage_key()));
            }
        }

        if errors.is_empty() {
            Ok(synced)
        } else {
            Err(MatrixError::Sdk(format!(
                "synchronized {synced} session(s), {} failed: {}",
                errors.len(),
                errors.join("; ")
            )))
        }
    }

    async fn drain_detached_alert(
        &self,
        key: &SessionKey,
        txn_id: &str,
        now_ms: u64,
        ignore_backoff: bool,
    ) -> Result<bool, MatrixError> {
        let Some(detached) = self.load_detached_alert(key, txn_id).await? else {
            return Ok(false);
        };
        if !ignore_backoff && detached.alert.next_retry_at_ms > now_ms {
            return Ok(false);
        }

        let room_id = self.ensure_room_for_detached(&detached, now_ms).await?;

        let final_body = format_terminal_message(
            detached.alert.state,
            &detached.alert.cwd,
            detached.alert.summary.as_deref(),
        );
        match self
            .messenger
            .send_message_with_txn_id(&room_id, &final_body, &detached.alert.txn_id)
            .await
        {
            Ok(_) => {
                self.update_detached_alert(key, txn_id, |_| false).await?;
                if let Some(existing) = self.load_session(key).await? {
                    let _ = self
                        .mark_terminal_alert_delivered(key, &existing, &detached.alert)
                        .await;
                }
                Ok(true)
            }
            Err(MessengerError::PermissionDenied(msg)) => {
                let next_attempts = detached.alert.permission_blocked_attempts.saturating_add(1);
                let next_retry_at = now_ms.saturating_add(permission_backoff_ms(next_attempts));
                warn!(
                    session = %key.storage_key(),
                    txn_id,
                    attempts = next_attempts,
                    next_retry_at_ms = next_retry_at,
                    error = %msg,
                    "detached terminal alert blocked by room permissions; retaining with backoff"
                );
                self.update_detached_alert(key, txn_id, move |entry| {
                    entry.alert.permission_blocked_attempts = next_attempts;
                    entry.alert.next_retry_at_ms = next_retry_at;
                    true
                })
                .await?;
                Err(MatrixError::Messenger(MessengerError::PermissionDenied(
                    msg,
                )))
            }
            Err(MessengerError::PermanentFailure(msg)) => {
                let next_failures = detached.alert.permanent_failures.saturating_add(1);
                if next_failures >= MAX_PERMANENT_ALERT_FAILURES {
                    error!(
                        session = %key.storage_key(),
                        txn_id,
                        failures = next_failures,
                        error = %msg,
                        "dropping permanently unsendable detached terminal alert"
                    );
                    self.update_detached_alert(key, txn_id, |_| false).await?;
                } else {
                    self.update_detached_alert(key, txn_id, move |entry| {
                        entry.alert.permanent_failures = next_failures;
                        true
                    })
                    .await?;
                }
                Err(MatrixError::Messenger(MessengerError::PermanentFailure(
                    msg,
                )))
            }
            Err(err) => Err(MatrixError::Messenger(err)),
        }
    }

    async fn ensure_room_for_detached(
        &self,
        detached: &DetachedPendingAlert,
        now_ms: u64,
    ) -> Result<String, MatrixError> {
        if self.load_session(&detached.key).await?.is_some() {
            return self
                .provisioner
                .ensure_room_for_session(&detached.key, &detached.alert.cwd, now_ms)
                .await;
        }

        if let Some(ref room_id) = detached.room_id
            && detached.space_linked
        {
            return Ok(room_id.clone());
        }

        let space_id = self
            .provisioner
            .ensure_space_for_machine(&detached.key.machine_id)
            .await?;

        let room_id = match detached.room_id.clone() {
            Some(existing_room) => existing_room,
            None => {
                let created_room = self
                    .messenger
                    .ensure_session_room(&space_id, &detached.key, &detached.alert.cwd)
                    .await?;
                self.bind_detached_room(&detached.key, &created_room, false)
                    .await?;
                created_room
            }
        };

        self.messenger
            .link_room_to_space(&space_id, &room_id)
            .await?;
        self.bind_detached_room(&detached.key, &room_id, true)
            .await?;
        Ok(room_id)
    }

    async fn load_detached_alert(
        &self,
        key: &SessionKey,
        txn_id: &str,
    ) -> Result<Option<DetachedPendingAlert>, MatrixError> {
        let store = Arc::clone(&self.store);
        let key = key.clone();
        let txn_id = txn_id.to_owned();
        let all = tokio::task::spawn_blocking(move || store.list_detached_alerts())
            .await
            .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))??;
        Ok(all
            .into_iter()
            .find(|entry| entry.key == key && entry.alert.txn_id == txn_id))
    }

    async fn bind_detached_room(
        &self,
        key: &SessionKey,
        room_id: &str,
        space_linked: bool,
    ) -> Result<(), MatrixError> {
        let store = Arc::clone(&self.store);
        let key = key.clone();
        let room_id = room_id.to_owned();
        tokio::task::spawn_blocking(move || store.bind_detached_room(&key, &room_id, space_linked))
            .await
            .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))??;
        Ok(())
    }

    async fn update_detached_alert<F>(
        &self,
        key: &SessionKey,
        txn_id: &str,
        mut update: F,
    ) -> Result<(), MatrixError>
    where
        F: FnMut(&mut DetachedPendingAlert) -> bool + Send + 'static,
    {
        let store = Arc::clone(&self.store);
        let key = key.clone();
        let txn_id = txn_id.to_owned();
        tokio::task::spawn_blocking(move || {
            store.update_detached_alert(&key, &txn_id, &mut update)
        })
        .await
        .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))??;
        Ok(())
    }

    async fn sync_single_session(
        &self,
        key: &SessionKey,
        now_ms: u64,
    ) -> Result<bool, MatrixError> {
        let Some(current) = self.load_session(key).await? else {
            return Ok(false);
        };
        let room_id = self
            .provisioner
            .ensure_room_for_session(&current.key, &current.cwd, now_ms)
            .await?;

        let drain_err = self
            .drain_pending_terminal_alerts(key, &room_id, now_ms, true)
            .await
            .err()
            .map(|(_, _, err)| err);
        let latest = self.load_session(key).await?.unwrap_or(current);
        let typing = latest.status == SessionState::Running;
        let typing_result = self.messenger.set_typing(&room_id, typing).await;
        if typing_result.is_ok() || !typing {
            self.record_typing_state(&room_id, typing).await;
        }

        if let Some(err) = drain_err {
            return Err(err);
        }
        typing_result?;
        Ok(true)
    }

    async fn drain_pending_terminal_alerts(
        &self,
        key: &SessionKey,
        room_id: &str,
        now_ms: u64,
        ignore_backoff: bool,
    ) -> Result<(bool, bool), (bool, bool, MatrixError)> {
        let record = match self.load_session(key).await {
            Ok(Some(rec)) => rec,
            Ok(None) => return Ok((false, false)),
            Err(err) => return Err((false, false, err)),
        };
        if record.pending_terminal_alerts.is_empty() {
            return Ok((false, false));
        }

        let mut sent_any = false;
        let mut edited_any = false;
        let mut first_error: Option<MatrixError> = None;

        for alert in record.pending_terminal_alerts.clone() {
            if !ignore_backoff && alert.next_retry_at_ms > now_ms {
                continue;
            }
            if let Some(progress_id) = alert.progress_event_id.as_deref() {
                let final_kind = terminal_event_kind(alert.state);
                let final_progress = format_progress_message(
                    &alert.cwd,
                    final_kind,
                    alert.tool_name.as_deref(),
                    alert.explicit_turn_id.as_deref(),
                );
                match self
                    .messenger
                    .edit_message(room_id, progress_id, &final_progress)
                    .await
                {
                    Ok(()) => edited_any = true,
                    Err(err) => {
                        warn!(
                            room_id,
                            progress_id,
                            error = %err,
                            "failed to edit progress message before terminal alert; proceeding with alert"
                        );
                    }
                }
            }

            let final_body =
                format_terminal_message(alert.state, &alert.cwd, alert.summary.as_deref());
            match self
                .messenger
                .send_message_with_txn_id(room_id, &final_body, &alert.txn_id)
                .await
            {
                Ok(_) => {
                    if let Err(err) = self
                        .mark_terminal_alert_delivered(key, &record, &alert)
                        .await
                    {
                        if first_error.is_none() {
                            first_error = Some(err);
                        }
                    } else {
                        sent_any = true;
                    }
                }
                Err(MessengerError::Disconnected(msg)) => {
                    let err = MatrixError::Messenger(MessengerError::Disconnected(msg));
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
                Err(MessengerError::OperationFailed(msg)) => {
                    let err = MatrixError::Messenger(MessengerError::OperationFailed(msg));
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
                Err(MessengerError::PermissionDenied(msg)) => {
                    let next_attempts = alert.permission_blocked_attempts.saturating_add(1);
                    let next_retry_at = now_ms.saturating_add(permission_backoff_ms(next_attempts));
                    warn!(
                        session = %key.storage_key(),
                        txn_id = %alert.txn_id,
                        attempts = next_attempts,
                        next_retry_at_ms = next_retry_at,
                        error = %msg,
                        "terminal alert blocked by room permissions; retaining with backoff"
                    );
                    if let Err(store_err) = self
                        .record_permission_blocked_alert(
                            key,
                            &record,
                            &alert.txn_id,
                            next_attempts,
                            next_retry_at,
                        )
                        .await
                        && first_error.is_none()
                    {
                        first_error = Some(store_err);
                    }
                    let err = MatrixError::Messenger(MessengerError::PermissionDenied(msg));
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
                Err(MessengerError::PermanentFailure(msg)) => {
                    let next_failures = alert.permanent_failures.saturating_add(1);
                    if next_failures >= MAX_PERMANENT_ALERT_FAILURES {
                        error!(
                            session = %key.storage_key(),
                            txn_id = %alert.txn_id,
                            failures = next_failures,
                            error = %msg,
                            "dropping permanently unsendable terminal alert after repeated failures"
                        );
                        if let Err(store_err) = self
                            .mark_terminal_alert_delivered(key, &record, &alert)
                            .await
                            && first_error.is_none()
                        {
                            first_error = Some(store_err);
                        }
                    } else if let Err(store_err) = self
                        .record_permanent_alert_failure(key, &record, &alert.txn_id, next_failures)
                        .await
                        && first_error.is_none()
                    {
                        first_error = Some(store_err);
                    }
                    let err = MatrixError::Messenger(MessengerError::PermanentFailure(msg));
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            }
        }

        match first_error {
            Some(err) => Err((sent_any, edited_any, err)),
            None => Ok((sent_any, edited_any)),
        }
    }

    async fn record_permission_blocked_alert(
        &self,
        key: &SessionKey,
        fallback: &SessionRecord,
        txn_id: &str,
        attempts: u32,
        next_retry_at_ms: u64,
    ) -> Result<(), MatrixError> {
        let txn_id = txn_id.to_owned();
        self.mutate_session(key, fallback, move |rec| {
            if let Some(item) = rec
                .pending_terminal_alerts
                .iter_mut()
                .find(|a| a.txn_id == txn_id)
            {
                item.permission_blocked_attempts = attempts;
                item.next_retry_at_ms = next_retry_at_ms;
            }
        })
        .await
    }

    async fn record_permanent_alert_failure(
        &self,
        key: &SessionKey,
        fallback: &SessionRecord,
        txn_id: &str,
        failures: u32,
    ) -> Result<(), MatrixError> {
        let txn_id = txn_id.to_owned();
        self.mutate_session(key, fallback, move |rec| {
            if let Some(item) = rec
                .pending_terminal_alerts
                .iter_mut()
                .find(|a| a.txn_id == txn_id)
            {
                item.permanent_failures = failures;
            }
        })
        .await
    }

    async fn mark_terminal_alert_delivered(
        &self,
        key: &SessionKey,
        fallback: &SessionRecord,
        alert: &PendingTerminalAlert,
    ) -> Result<(), MatrixError> {
        let txn_id = alert.txn_id.clone();
        let turn_token = alert.turn_token.clone();
        self.mutate_session(key, fallback, move |rec| {
            rec.pending_terminal_alerts
                .retain(|item| item.txn_id != txn_id);
            rec.last_notified_turn_id = Some(turn_token.clone());
            if !rec.notified_turn_tokens.iter().any(|t| t == &turn_token) {
                rec.notified_turn_tokens.push(turn_token.clone());
                if rec.notified_turn_tokens.len() > MAX_NOTIFIED_TURNS {
                    let overflow = rec.notified_turn_tokens.len() - MAX_NOTIFIED_TURNS;
                    rec.notified_turn_tokens.drain(0..overflow);
                }
            }
        })
        .await
    }

    async fn load_session(&self, key: &SessionKey) -> Result<Option<SessionRecord>, MatrixError> {
        let store = Arc::clone(&self.store);
        let key = key.clone();
        tokio::task::spawn_blocking(move || store.get_session(&key))
            .await
            .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))?
            .map_err(MatrixError::from)
    }

    async fn mutate_session<F>(
        &self,
        key: &SessionKey,
        fallback: &SessionRecord,
        mut mutate: F,
    ) -> Result<(), MatrixError>
    where
        F: FnMut(&mut SessionRecord) + Send + 'static,
    {
        let store = Arc::clone(&self.store);
        let key = key.clone();
        let default = fallback.clone();
        tokio::task::spawn_blocking(move || store.update_session(&key, default, &mut mutate))
            .await
            .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))??;
        Ok(())
    }
}

/// Truncates a terminal summary to [`MAX_TERMINAL_SUMMARY_BYTES`] on a valid UTF-8 boundary so
/// formatted messages stay safely below Matrix's 64 KiB event size limit including E2EE overhead.
pub fn truncate_terminal_summary(summary: Option<&str>) -> Option<String> {
    let trimmed = summary.map(str::trim).filter(|s| !s.is_empty())?;
    if trimmed.len() <= MAX_TERMINAL_SUMMARY_BYTES {
        return Some(trimmed.to_owned());
    }
    let max_prefix = MAX_TERMINAL_SUMMARY_BYTES.saturating_sub(TRUNCATION_SUFFIX.len());
    let mut end = max_prefix.min(trimmed.len());
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    Some(format!("{}{}", &trimmed[..end], TRUNCATION_SUFFIX))
}

/// Formats the single editable progress message shown during an active turn.
pub fn format_progress_message(
    cwd: &str,
    kind: AgentEventKind,
    tool_name: Option<&str>,
    turn_id: Option<&str>,
) -> String {
    let project = project_label(cwd);
    let stage = match kind {
        AgentEventKind::TurnStarted => "작업 시작".to_owned(),
        AgentEventKind::ToolStarted => match tool_name {
            Some(name) if !name.trim().is_empty() => format!("도구 실행 중: {name}"),
            _ => "도구 실행 중".to_owned(),
        },
        AgentEventKind::ToolFinished => match tool_name {
            Some(name) if !name.trim().is_empty() => format!("도구 완료 ({name}) · 계속 진행 중"),
            _ => "도구 완료 · 계속 진행 중".to_owned(),
        },
        AgentEventKind::ApprovalRequested => "로컬 승인 대기 중".to_owned(),
        AgentEventKind::TurnCompleted => "작업 완료".to_owned(),
        AgentEventKind::TurnFailed => "작업 실패".to_owned(),
        AgentEventKind::TurnInterrupted => "작업 중단".to_owned(),
        AgentEventKind::SessionStart | AgentEventKind::SessionEnd => "대기 중".to_owned(),
    };
    match turn_id {
        Some(id) if !id.trim().is_empty() => format!("[진행] {project} · {stage} (turn: {id})"),
        _ => format!("[진행] {project} · {stage}"),
    }
}

/// Formats an approval-wait notification stating clearly what action is needed locally.
pub fn format_approval_message(cwd: &str, tool_name: Option<&str>) -> String {
    let project = project_label(cwd);
    match tool_name {
        Some(name) if !name.trim().is_empty() => format!(
            "[승인 대기] {project} — `{name}` 실행 승인이 필요합니다. 작업을 시작한 로컬 터미널에서 확인 후 승인해 주세요."
        ),
        _ => format!(
            "[승인 대기] {project} — 권한 승인이 필요합니다. 작업을 시작한 로컬 터미널에서 확인 후 승인해 주세요."
        ),
    }
}

/// Formats a distinct final notification for completed, failed, or interrupted turns, bounding
/// summary length safely below Matrix's event size limit.
pub fn format_terminal_message(state: SessionState, cwd: &str, summary: Option<&str>) -> String {
    let project = project_label(cwd);
    let badge = match state {
        SessionState::Completed => "[완료]",
        SessionState::Failed => "[실패]",
        SessionState::Interrupted => "[중단]",
        _ => "[상태]",
    };
    match truncate_terminal_summary(summary) {
        Some(detail) => format!("{badge} {project}\n{detail}"),
        None => format!("{badge} {project}"),
    }
}

fn terminal_event_kind(state: SessionState) -> AgentEventKind {
    match state {
        SessionState::Completed => AgentEventKind::TurnCompleted,
        SessionState::Failed => AgentEventKind::TurnFailed,
        SessionState::Interrupted => AgentEventKind::TurnInterrupted,
        _ => AgentEventKind::TurnCompleted,
    }
}

async fn acquire_lock_from_map(
    locks: &Mutex<HashMap<String, Arc<Mutex<()>>>>,
    storage_key: &str,
) -> Arc<Mutex<()>> {
    let mut map = locks.lock().await;
    map.retain(|_, lock| Arc::strong_count(lock) > 1);
    Arc::clone(
        map.entry(storage_key.to_owned())
            .or_insert_with(|| Arc::new(Mutex::new(()))),
    )
}

async fn record_typing_in_map(
    cache: &Mutex<HashMap<String, Instant>>,
    room_id: &str,
    typing: bool,
) {
    let mut map = cache.lock().await;
    if typing {
        map.insert(room_id.to_owned(), Instant::now());
    } else {
        map.remove(room_id);
    }
}

fn permission_backoff_ms(attempts: u32) -> u64 {
    let shift = attempts.saturating_sub(1).min(6);
    PERMISSION_BACKOFF_BASE_MS
        .saturating_mul(1u64 << shift)
        .min(PERMISSION_BACKOFF_MAX_MS)
}

fn project_label(cwd: &str) -> &str {
    Path::new(cwd)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("session")
}
