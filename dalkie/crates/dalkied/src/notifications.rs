//! Progress updates, typing indicators, approval notices, and exactly-once terminal
//! Matrix notifications backed by persisted outbox alerts (`DAK-273`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use dalkie_core::domain::{
    AgentEvent, AgentEventKind, PendingTerminalAlert, SessionKey, SessionRecord, SessionState,
};
use dalkie_core::ports::Messenger;
use tokio::sync::Mutex;
use tracing::warn;

use crate::matrix::{MatrixError, RoomProvisioner};
use crate::store::SessionStore;

const MAX_NOTIFIED_TURNS: usize = 64;

/// Transition metadata produced atomically when persisting an [`AgentEvent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedEventTransition {
    /// Whether the event was accepted by the session state machine (false for stale/duplicate replays).
    pub accepted: bool,
    /// Session turn generation observed after applying the event.
    pub turn_generation: u64,
    /// Active turn token (explicit `turn_id` or synthetic `gen:<N>`) after applying the event.
    pub active_turn_token: Option<String>,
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
    session_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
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
            session_locks: Mutex::new(HashMap::new()),
        }
    }

    async fn acquire_session_lock(&self, storage_key: &str) -> Arc<Mutex<()>> {
        let mut map = self.session_locks.lock().await;
        map.retain(|_, lock| Arc::strong_count(lock) > 1);
        Arc::clone(
            map.entry(storage_key.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    /// Processes a persisted [`AgentEvent`] transition, draining any pending terminal alerts
    /// idempotently via persisted transaction IDs and updating live typing/progress indicators
    /// only for the current active turn generation.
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

        let (sent_any_terminal, edited_terminal_progress) =
            self.drain_pending_terminal_alerts(key, &room_id).await?;
        outcome.sent_terminal_alert = sent_any_terminal;
        outcome.edited_progress_message = edited_terminal_progress;

        let Some(live_record) = self.load_session(key).await? else {
            return Ok(outcome);
        };

        if !transition.accepted {
            return Ok(outcome);
        }

        match event.kind {
            AgentEventKind::SessionStart => {}
            AgentEventKind::SessionEnd => {
                if live_record.status == SessionState::Idle
                    && live_record.active_turn_id.is_none()
                    && let Err(err) = self.messenger.set_typing(&room_id, false).await
                {
                    warn!(room_id, error = %err, "failed to clear typing indicator on SessionEnd");
                }
            }
            AgentEventKind::TurnStarted
            | AgentEventKind::ToolStarted
            | AgentEventKind::ToolFinished => {
                if live_record.status != SessionState::Running
                    || live_record.turn_generation != transition.turn_generation
                {
                    return Ok(outcome);
                }

                if let Err(err) = self.messenger.set_typing(&room_id, true).await {
                    warn!(room_id, error = %err, "failed to set typing indicator on progress update");
                }

                let body = format_progress_message(
                    &live_record.cwd,
                    event.kind,
                    event.tool_name.as_deref(),
                    display_turn_id(
                        event
                            .turn_id
                            .as_deref()
                            .or(transition.active_turn_token.as_deref()),
                    ),
                );

                if let Some(progress_id) = live_record.progress_event_id.as_deref() {
                    self.messenger
                        .edit_message(&room_id, progress_id, &body)
                        .await?;
                    outcome.edited_progress_message = true;
                } else {
                    let captured_gen = live_record.turn_generation;
                    let event_id = self.messenger.send_message(&room_id, &body).await?;
                    self.mutate_session(key, &live_record, move |rec| {
                        if rec.turn_generation == captured_gen
                            && rec.status == SessionState::Running
                            && rec.progress_event_id.is_none()
                        {
                            rec.progress_event_id = Some(event_id.clone());
                        }
                    })
                    .await?;
                }
            }
            AgentEventKind::ApprovalRequested => {
                if live_record.status != SessionState::WaitingApproval
                    || live_record.turn_generation != transition.turn_generation
                {
                    return Ok(outcome);
                }

                if let Err(err) = self.messenger.set_typing(&room_id, false).await {
                    warn!(room_id, error = %err, "failed to clear typing before approval alert");
                }

                let progress_body = format_progress_message(
                    &live_record.cwd,
                    event.kind,
                    event.tool_name.as_deref(),
                    display_turn_id(
                        event
                            .turn_id
                            .as_deref()
                            .or(transition.active_turn_token.as_deref()),
                    ),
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

                let alert = format_approval_message(&live_record.cwd, event.tool_name.as_deref());
                self.messenger.send_message(&room_id, &alert).await?;
                outcome.sent_approval_alert = true;
            }
            AgentEventKind::TurnCompleted
            | AgentEventKind::TurnFailed
            | AgentEventKind::TurnInterrupted => {
                if live_record.status != SessionState::Running
                    && let Err(err) = self.messenger.set_typing(&room_id, false).await
                {
                    warn!(room_id, error = %err, "failed to clear typing after terminal alert");
                }
            }
        }

        Ok(outcome)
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

        let drain_result = self.drain_pending_terminal_alerts(key, &room_id).await;
        let latest = self.load_session(key).await?.unwrap_or(current);
        let typing = latest.status == SessionState::Running;
        let typing_result = self.messenger.set_typing(&room_id, typing).await;

        drain_result?;
        typing_result?;
        Ok(true)
    }

    async fn drain_pending_terminal_alerts(
        &self,
        key: &SessionKey,
        room_id: &str,
    ) -> Result<(bool, bool), MatrixError> {
        let Some(record) = self.load_session(key).await? else {
            return Ok((false, false));
        };
        if record.pending_terminal_alerts.is_empty() {
            return Ok((false, false));
        }

        let mut sent_any = false;
        let mut edited_any = false;

        for alert in record.pending_terminal_alerts.clone() {
            if let Some(progress_id) = alert.progress_event_id.as_deref() {
                let final_kind = terminal_event_kind(alert.state);
                let final_progress = format_progress_message(
                    &alert.cwd,
                    final_kind,
                    alert.tool_name.as_deref(),
                    display_turn_id(Some(alert.turn_token.as_str())),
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
            self.messenger
                .send_message_with_txn_id(room_id, &final_body, &alert.txn_id)
                .await?;

            self.mark_terminal_alert_delivered(key, &record, &alert)
                .await?;
            sent_any = true;
        }

        Ok((sent_any, edited_any))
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

/// Formats a distinct final notification for completed, failed, or interrupted turns.
pub fn format_terminal_message(state: SessionState, cwd: &str, summary: Option<&str>) -> String {
    let project = project_label(cwd);
    let badge = match state {
        SessionState::Completed => "[완료]",
        SessionState::Failed => "[실패]",
        SessionState::Interrupted => "[중단]",
        _ => "[상태]",
    };
    match summary.map(str::trim).filter(|s| !s.is_empty()) {
        Some(detail) => format!("{badge} {project}\n{detail}"),
        None => format!("{badge} {project}"),
    }
}

fn display_turn_id(token: Option<&str>) -> Option<&str> {
    token.filter(|t| !t.trim().is_empty() && !t.starts_with("gen:"))
}

fn terminal_event_kind(state: SessionState) -> AgentEventKind {
    match state {
        SessionState::Completed => AgentEventKind::TurnCompleted,
        SessionState::Failed => AgentEventKind::TurnFailed,
        SessionState::Interrupted => AgentEventKind::TurnInterrupted,
        _ => AgentEventKind::TurnCompleted,
    }
}

fn project_label(cwd: &str) -> &str {
    Path::new(cwd)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("session")
}
