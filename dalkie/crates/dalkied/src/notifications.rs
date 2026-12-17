//! Progress updates, typing indicators, approval notices, and exactly-once terminal
//! Matrix notifications (`DAK-273`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use dalkie_core::domain::{AgentEvent, AgentEventKind, SessionKey, SessionRecord, SessionState};
use dalkie_core::ports::Messenger;
use tokio::sync::Mutex;

use crate::matrix::{MatrixError, RoomProvisioner};
use crate::store::SessionStore;

/// Summary of Matrix actions emitted while processing a single [`AgentEvent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationOutcome {
    /// Provisioned or reused Matrix Room ID for the session.
    pub room_id: String,
    /// Whether a final terminal notification (Completed/Failed/Interrupted) was sent.
    pub sent_terminal_alert: bool,
    /// Whether an approval-required notice was sent.
    pub sent_approval_alert: bool,
    /// Whether an existing progress message was edited in place instead of posting a new one.
    pub edited_progress_message: bool,
}

/// Coordinates per-session Matrix progress updates and exactly-once terminal alerts.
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

    /// Processes an [`AgentEvent`] and emits the corresponding Matrix typing indicator,
    /// single-message progress edit, approval notice, or exactly-once terminal alert.
    pub async fn notify(
        &self,
        key: &SessionKey,
        event: &AgentEvent,
    ) -> Result<NotificationOutcome, MatrixError> {
        let session_mutex = self.acquire_session_lock(&key.storage_key()).await;
        let _guard = session_mutex.lock().await;

        let room_id = self
            .provisioner
            .ensure_room_for_session(key, &event.cwd, event.occurred_at_ms)
            .await?;

        let record = self
            .load_session(key)
            .await?
            .unwrap_or_else(|| SessionRecord {
                key: key.clone(),
                cwd: event.cwd.clone(),
                room_id: Some(room_id.clone()),
                space_linked: true,
                status: SessionState::Idle,
                active_turn_id: None,
                progress_event_id: None,
                last_completed_turn_id: None,
                last_notified_turn_id: None,
                updated_at_ms: event.occurred_at_ms,
            });

        let mut outcome = NotificationOutcome {
            room_id: room_id.clone(),
            sent_terminal_alert: false,
            sent_approval_alert: false,
            edited_progress_message: false,
        };

        match event.kind {
            AgentEventKind::SessionStart => {}
            AgentEventKind::SessionEnd => {
                if record.status == SessionState::Idle && record.active_turn_id.is_none() {
                    self.messenger.set_typing(&room_id, false).await?;
                    self.mutate_session(key, &record, |rec| {
                        rec.progress_event_id = None;
                    })
                    .await?;
                }
            }
            AgentEventKind::TurnStarted
            | AgentEventKind::ToolStarted
            | AgentEventKind::ToolFinished => {
                if record.status != SessionState::Running
                    || event.occurred_at_ms < record.updated_at_ms
                {
                    return Ok(outcome);
                }
                if let (Some(incoming), Some(active)) =
                    (event.turn_id.as_deref(), record.active_turn_id.as_deref())
                    && incoming != active
                {
                    return Ok(outcome);
                }
                self.messenger.set_typing(&room_id, true).await?;
                let body = format_progress_message(
                    &record.cwd,
                    event.kind,
                    event.tool_name.as_deref(),
                    event
                        .turn_id
                        .as_deref()
                        .or(record.active_turn_id.as_deref()),
                );
                if let Some(progress_id) = record.progress_event_id.as_deref() {
                    self.messenger
                        .edit_message(&room_id, progress_id, &body)
                        .await?;
                    outcome.edited_progress_message = true;
                } else {
                    let event_id = self.messenger.send_message(&room_id, &body).await?;
                    self.mutate_session(key, &record, move |rec| {
                        rec.progress_event_id = Some(event_id.clone());
                    })
                    .await?;
                }
            }
            AgentEventKind::ApprovalRequested => {
                if record.status != SessionState::WaitingApproval
                    || event.occurred_at_ms < record.updated_at_ms
                {
                    return Ok(outcome);
                }
                if let (Some(incoming), Some(active)) =
                    (event.turn_id.as_deref(), record.active_turn_id.as_deref())
                    && incoming != active
                {
                    return Ok(outcome);
                }
                self.messenger.set_typing(&room_id, false).await?;
                let progress_body = format_progress_message(
                    &record.cwd,
                    event.kind,
                    event.tool_name.as_deref(),
                    event
                        .turn_id
                        .as_deref()
                        .or(record.active_turn_id.as_deref()),
                );
                if let Some(progress_id) = record.progress_event_id.as_deref() {
                    self.messenger
                        .edit_message(&room_id, progress_id, &progress_body)
                        .await?;
                    outcome.edited_progress_message = true;
                }
                let alert = format_approval_message(&record.cwd, event.tool_name.as_deref());
                self.messenger.send_message(&room_id, &alert).await?;
                outcome.sent_approval_alert = true;
            }
            AgentEventKind::TurnCompleted
            | AgentEventKind::TurnFailed
            | AgentEventKind::TurnInterrupted => {
                if is_stale_terminal_event(event, &record) {
                    return Ok(outcome);
                }

                self.messenger.set_typing(&room_id, false).await?;

                let turn_token = event
                    .turn_id
                    .as_deref()
                    .or(record.active_turn_id.as_deref())
                    .or(record.last_completed_turn_id.as_deref())
                    .map(ToOwned::to_owned);

                if let Some(ref token) = turn_token
                    && record.last_notified_turn_id.as_deref() == Some(token.as_str())
                {
                    return Ok(outcome);
                }

                let terminal_state = match event.kind {
                    AgentEventKind::TurnCompleted => SessionState::Completed,
                    AgentEventKind::TurnFailed => SessionState::Failed,
                    AgentEventKind::TurnInterrupted => SessionState::Interrupted,
                    _ => unreachable!(),
                };

                if let Some(progress_id) = record.progress_event_id.as_deref() {
                    let final_progress = format_progress_message(
                        &record.cwd,
                        event.kind,
                        event.tool_name.as_deref(),
                        turn_token.as_deref(),
                    );
                    self.messenger
                        .edit_message(&room_id, progress_id, &final_progress)
                        .await?;
                    outcome.edited_progress_message = true;
                }

                let final_body =
                    format_terminal_message(terminal_state, &record.cwd, event.summary.as_deref());
                self.messenger.send_message(&room_id, &final_body).await?;

                let token_clone = turn_token.clone();
                self.mutate_session(key, &record, move |rec| {
                    rec.progress_event_id = None;
                    if let Some(token) = &token_clone {
                        rec.last_notified_turn_id = Some(token.clone());
                    }
                })
                .await?;
                outcome.sent_terminal_alert = true;
            }
        }

        Ok(outcome)
    }

    /// Reconciles locally stored sessions on daemon startup or reconnect by ensuring their Rooms
    /// exist and clearing stale typing indicators on non-running sessions.
    pub async fn sync_reconnected_sessions(&self, now_ms: u64) -> Result<usize, MatrixError> {
        let store = Arc::clone(&self.store);
        let sessions = tokio::task::spawn_blocking(move || store.list_sessions())
            .await
            .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))??;
        let mut synced = 0usize;
        for session in sessions {
            let session_mutex = self.acquire_session_lock(&session.key.storage_key()).await;
            let _guard = session_mutex.lock().await;
            let Some(current) = self.load_session(&session.key).await? else {
                continue;
            };
            let room_id = self
                .provisioner
                .ensure_room_for_session(&current.key, &current.cwd, now_ms)
                .await?;
            let typing = current.status == SessionState::Running;
            self.messenger.set_typing(&room_id, typing).await?;
            synced += 1;
        }
        Ok(synced)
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

fn is_stale_terminal_event(event: &AgentEvent, record: &SessionRecord) -> bool {
    if let (Some(incoming), Some(active)) =
        (event.turn_id.as_deref(), record.active_turn_id.as_deref())
    {
        return incoming != active;
    }
    if record.active_turn_id.is_some() && event.occurred_at_ms < record.updated_at_ms {
        return true;
    }
    if let (Some(incoming), Some(last_completed)) = (
        event.turn_id.as_deref(),
        record.last_completed_turn_id.as_deref(),
    ) && record.active_turn_id.is_none()
        && incoming != last_completed
    {
        return true;
    }
    event.turn_id.is_none()
        && event.occurred_at_ms < record.updated_at_ms
        && record.status != SessionState::Idle
}

fn project_label(cwd: &str) -> &str {
    Path::new(cwd)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("session")
}
