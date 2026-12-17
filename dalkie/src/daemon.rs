//! Local Dalkie daemon core and Unix socket request dispatcher.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::net::UnixStream;
use tokio::sync::watch;
use tokio::time::timeout;
use tracing::{debug, info, warn};

const IPC_CONNECTION_IO_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_STATUS_SESSIONS: usize = 128;

use crate::codex_poc::{CodexHookEvent, parse_hook_payload};
use crate::config::Config;
use crate::domain::{
    AgentEvent, AgentEventKind, AgentKind, SessionKey, SessionRecord, SessionState,
};
use crate::ipc::{IpcError, IpcRequest, IpcResponse, LocalIpcServer, read_frame, write_frame};
use crate::store::{SessionStore, StoreError};

/// Core request processor coordinating session registration and status queries.
pub struct DaemonCore {
    config: Config,
    store: Arc<dyn SessionStore>,
}

impl DaemonCore {
    /// Creates a new daemon core backed by `config` and `store`.
    pub fn new(config: Config, store: Arc<dyn SessionStore>) -> Self {
        Self { config, store }
    }

    /// Returns a reference to the active daemon configuration.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Returns a shared handle to the underlying session store.
    pub fn store(&self) -> Arc<dyn SessionStore> {
        Arc::clone(&self.store)
    }

    /// Processes a single local IPC request and produces an [`IpcResponse`].
    pub fn handle_request(&self, request: IpcRequest) -> IpcResponse {
        match request {
            IpcRequest::Ping => IpcResponse::Pong {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                machine_id: self.config.machine_id.clone(),
            },
            IpcRequest::Status => match self.store.list_sessions() {
                Ok(mut sessions) => {
                    let session_count = sessions.len();
                    sessions.sort_by(|a, b| {
                        b.updated_at_ms
                            .cmp(&a.updated_at_ms)
                            .then_with(|| a.key.cmp(&b.key))
                    });
                    sessions.truncate(MAX_STATUS_SESSIONS);
                    IpcResponse::Status {
                        version: env!("CARGO_PKG_VERSION").to_owned(),
                        machine_id: self.config.machine_id.clone(),
                        session_count,
                        sessions,
                    }
                }
                Err(err) => IpcResponse::Error {
                    message: format!("failed to list sessions: {err}"),
                },
            },
            IpcRequest::HookEvent { agent, raw_payload } => {
                match self.parse_raw_hook(agent, &raw_payload) {
                    Ok(event) => self.apply_event(event),
                    Err(message) => IpcResponse::Error { message },
                }
            }
            IpcRequest::NormalizedEvent(event) => self.apply_event(event),
        }
    }

    fn parse_raw_hook(&self, agent: AgentKind, raw_payload: &str) -> Result<AgentEvent, String> {
        match agent {
            AgentKind::Codex => {
                let parsed = parse_hook_payload(raw_payload).map_err(|err| err.to_string())?;
                let kind = match parsed.hook_event_name {
                    CodexHookEvent::SessionStart => AgentEventKind::SessionStart,
                    CodexHookEvent::SessionEnd => AgentEventKind::SessionEnd,
                    CodexHookEvent::UserPromptSubmit => AgentEventKind::TurnStarted,
                    CodexHookEvent::PreToolUse => AgentEventKind::ToolStarted,
                    CodexHookEvent::PostToolUse => AgentEventKind::ToolFinished,
                    CodexHookEvent::PermissionRequest => AgentEventKind::ApprovalRequested,
                    CodexHookEvent::Stop => AgentEventKind::TurnCompleted,
                    CodexHookEvent::Interrupt => AgentEventKind::TurnInterrupted,
                };
                Ok(AgentEvent {
                    agent: AgentKind::Codex,
                    session_id: parsed.session_id,
                    cwd: parsed.cwd,
                    kind,
                    turn_id: parsed.turn_id,
                    summary: parsed.last_assistant_message,
                    tool_name: parsed.tool_name,
                    occurred_at_ms: now_unix_ms(),
                })
            }
            other => Err(format!("hook parsing for `{other}` is not implemented yet")),
        }
    }

    fn apply_event(&self, event: AgentEvent) -> IpcResponse {
        match self.record_agent_event(event) {
            Ok(()) => IpcResponse::Accepted,
            Err(err) => IpcResponse::Error {
                message: err.to_string(),
            },
        }
    }

    /// Registers or updates a tracked session record atomically from an [`AgentEvent`].
    pub fn record_agent_event(&self, event: AgentEvent) -> Result<(), StoreError> {
        let key = SessionKey::new(&self.config.machine_id, event.agent, event.session_id);
        let default = SessionRecord {
            key: key.clone(),
            cwd: event.cwd.clone(),
            room_id: None,
            status: SessionState::Idle,
            active_turn_id: None,
            progress_event_id: None,
            last_completed_turn_id: None,
            updated_at_ms: event.occurred_at_ms,
        };

        self.store.update_session(&key, default, &mut |record| {
            if !event.cwd.trim().is_empty() {
                record.cwd = event.cwd.clone();
            }
            record.updated_at_ms = record.updated_at_ms.max(event.occurred_at_ms);

            match event.kind {
                AgentEventKind::SessionStart => {
                    if record.status == SessionState::Completed
                        || record.status == SessionState::Failed
                        || record.status == SessionState::Interrupted
                    {
                        record.status = SessionState::Idle;
                    }
                }
                AgentEventKind::SessionEnd => {
                    record.status = SessionState::Idle;
                    record.active_turn_id = None;
                    record.progress_event_id = None;
                }
                AgentEventKind::TurnStarted
                | AgentEventKind::ToolStarted
                | AgentEventKind::ToolFinished => {
                    record.status = SessionState::Running;
                    if let Some(turn_id) = &event.turn_id {
                        record.active_turn_id = Some(turn_id.clone());
                    }
                }
                AgentEventKind::ApprovalRequested => {
                    record.status = SessionState::WaitingApproval;
                    if let Some(turn_id) = &event.turn_id {
                        record.active_turn_id = Some(turn_id.clone());
                    }
                }
                AgentEventKind::TurnCompleted => {
                    record.status = SessionState::Completed;
                    if let Some(turn_id) = event
                        .turn_id
                        .clone()
                        .or_else(|| record.active_turn_id.take())
                    {
                        record.last_completed_turn_id = Some(turn_id);
                    }
                    record.active_turn_id = None;
                    record.progress_event_id = None;
                }
                AgentEventKind::TurnFailed => {
                    record.status = SessionState::Failed;
                    if let Some(turn_id) = event
                        .turn_id
                        .clone()
                        .or_else(|| record.active_turn_id.take())
                    {
                        record.last_completed_turn_id = Some(turn_id);
                    }
                    record.active_turn_id = None;
                    record.progress_event_id = None;
                }
                AgentEventKind::TurnInterrupted => {
                    record.status = SessionState::Interrupted;
                    if let Some(turn_id) = event
                        .turn_id
                        .clone()
                        .or_else(|| record.active_turn_id.take())
                    {
                        record.last_completed_turn_id = Some(turn_id);
                    }
                    record.active_turn_id = None;
                    record.progress_event_id = None;
                }
            }
        })?;
        Ok(())
    }
}

/// Runs the local IPC daemon loop until `shutdown` signals `true`.
pub async fn run_daemon(
    core: Arc<DaemonCore>,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), IpcError> {
    let server = LocalIpcServer::bind(core.config().socket_path.clone()).await?;
    let socket_path = server.socket_path().to_path_buf();
    info!(
        machine_id = %core.config().machine_id,
        socket = %socket_path.display(),
        "dalkie daemon listening"
    );

    loop {
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    info!("dalkie daemon shutting down");
                    break;
                }
            }
            accepted = server.accept() => {
                match accepted {
                    Ok(stream) => {
                        let core = Arc::clone(&core);
                        let socket_path = socket_path.clone();
                        tokio::spawn(async move {
                            handle_connection(stream, core, &socket_path).await;
                        });
                    }
                    Err(err) => {
                        warn!(error = %err, "failed to accept IPC connection");
                    }
                }
            }
        }
    }

    Ok(())
}

async fn handle_connection(
    mut stream: UnixStream,
    core: Arc<DaemonCore>,
    socket_path: &std::path::Path,
) {
    let read_result = timeout(
        IPC_CONNECTION_IO_TIMEOUT,
        read_frame::<_, IpcRequest>(&mut stream, socket_path),
    )
    .await;

    let response = match read_result {
        Ok(Ok(request)) => {
            debug!(?request, "handling local IPC request");
            let core_for_blocking = Arc::clone(&core);
            match tokio::task::spawn_blocking(move || core_for_blocking.handle_request(request))
                .await
            {
                Ok(resp) => resp,
                Err(err) => {
                    warn!(error = %err, "blocking IPC handler task failed");
                    IpcResponse::Error {
                        message: format!("internal daemon error: {err}"),
                    }
                }
            }
        }
        Ok(Err(err)) => {
            warn!(error = %err, "rejected malformed IPC request");
            IpcResponse::Error {
                message: err.to_string(),
            }
        }
        Err(_) => {
            warn!("timed out reading local IPC request");
            IpcResponse::Error {
                message: format!(
                    "IPC request read timed out after {:?}",
                    IPC_CONNECTION_IO_TIMEOUT
                ),
            }
        }
    };

    match timeout(
        IPC_CONNECTION_IO_TIMEOUT,
        write_frame(&mut stream, &response, socket_path),
    )
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(IpcError::FrameTooLarge)) => {
            warn!("IPC response exceeded frame limit; returning error frame");
            let fallback = IpcResponse::Error {
                message: "daemon response exceeded maximum IPC frame size".to_owned(),
            };
            let _ = timeout(
                IPC_CONNECTION_IO_TIMEOUT,
                write_frame(&mut stream, &fallback, socket_path),
            )
            .await;
        }
        Ok(Err(err)) => warn!(error = %err, "failed to write IPC response"),
        Err(_) => warn!("timed out writing local IPC response"),
    }
}

/// Returns the current wall-clock timestamp in Unix epoch milliseconds.
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}
