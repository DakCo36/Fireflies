//! Resident `dalkied` daemon core and Unix domain socket request dispatcher.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dalkie_core::config::Config;
use dalkie_core::domain::{
    AgentEvent, AgentEventKind, AgentKind, PendingTerminalAlert, SessionKey, SessionRecord,
    SessionState, SessionStatusSummary,
};
use dalkie_core::ipc::{
    IpcError, IpcRequest, IpcResponse, LocalIpcServer, MAX_IPC_FRAME_BYTES, read_frame, write_frame,
};
use dalkie_core::ports::Messenger;
use tokio::net::UnixStream;
use tokio::sync::{Semaphore, watch};
use tokio::time::{MissedTickBehavior, interval, timeout};
use tracing::{debug, info, warn};

use crate::adapters::AdapterRegistry;
use crate::matrix::{MatrixError, RoomProvisioner};
use crate::notifications::{
    NotificationCoordinator, NotificationOutcome, RecordedEventTransition,
    truncate_terminal_summary,
};
use crate::store::{SessionStore, StoreError};

const IPC_CONNECTION_IO_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_STATUS_SESSIONS: usize = 128;
const MAX_CONCURRENT_BLOCKING_IPC: usize = 16;
const PENDING_ALERT_RETRY_INTERVAL: Duration = Duration::from_secs(30);
/// Per-room refresh cadence targeting the `(3s, 4s)` window between `matrix-sdk`'s 3-second
/// `TYPING_NOTICE_RESEND_TIMEOUT` and Matrix's 4-second `TYPING_NOTICE_TIMEOUT`.
const RUNNING_TYPING_REFRESH_INTERVAL: Duration = Duration::from_millis(3_300);

/// Core request processor coordinating session registration, adapter dispatch, and status queries.
pub struct DaemonCore {
    config: Config,
    store: Arc<dyn SessionStore>,
    adapters: Arc<AdapterRegistry>,
    notifier: Option<Arc<NotificationCoordinator>>,
}

impl DaemonCore {
    /// Creates a new daemon core with default built-in agent adapters and no attached messenger.
    pub fn new(config: Config, store: Arc<dyn SessionStore>) -> Self {
        Self::with_adapters(config, store, Arc::new(AdapterRegistry::with_defaults()))
    }

    /// Creates a new daemon core with an explicit [`AdapterRegistry`].
    pub fn with_adapters(
        config: Config,
        store: Arc<dyn SessionStore>,
        adapters: Arc<AdapterRegistry>,
    ) -> Self {
        Self {
            config,
            store,
            adapters,
            notifier: None,
        }
    }

    /// Attaches a [`Messenger`] backend so sessions provision Matrix Rooms and emit notifications.
    pub fn with_messenger(mut self, messenger: Arc<dyn Messenger>) -> Self {
        let provisioner = Arc::new(RoomProvisioner::new(
            Arc::clone(&self.store),
            Arc::clone(&messenger),
        ));
        self.notifier = Some(Arc::new(NotificationCoordinator::new(
            Arc::clone(&self.store),
            messenger,
            provisioner,
        )));
        self
    }

    /// Returns the attached [`NotificationCoordinator`], if a messenger is configured.
    pub fn notifier(&self) -> Option<Arc<NotificationCoordinator>> {
        self.notifier.as_ref().map(Arc::clone)
    }

    /// Returns a reference to the active daemon configuration.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Returns a shared handle to the underlying session store.
    pub fn store(&self) -> Arc<dyn SessionStore> {
        Arc::clone(&self.store)
    }

    /// Returns a shared handle to the registered agent adapters.
    pub fn adapters(&self) -> Arc<AdapterRegistry> {
        Arc::clone(&self.adapters)
    }

    /// Queries all registered adapters for sessions created or updated while the daemon was offline
    /// and reconciles them atomically into the local [`SessionStore`] without clobbering existing
    /// Room mappings or newer session state.
    pub fn reconcile_missed_sessions(&self) -> Result<usize, StoreError> {
        let observed_at_ms = now_unix_ms();
        let mut reconciled = 0usize;
        for adapter in self.adapters.iter() {
            let discovered = match adapter.discover_sessions() {
                Ok(items) => items,
                Err(err) => {
                    warn!(agent = %adapter.agent(), error = %err, "missed-session discovery failed");
                    continue;
                }
            };

            for item in discovered {
                let key = SessionKey::new(&self.config.machine_id, item.agent, item.session_id);
                let item_updated_at = item.updated_at_ms.min(observed_at_ms);
                let default = SessionRecord {
                    key: key.clone(),
                    cwd: item.cwd.clone(),
                    room_id: None,
                    space_linked: false,
                    status: item.status,
                    active_turn_id: None,
                    active_turn_explicit: None,
                    active_turn_started_at_ms: 0,
                    turn_generation: 0,
                    event_revision: 0,
                    progress_event_id: None,
                    last_completed_turn_id: None,
                    last_notified_turn_id: None,
                    notified_turn_tokens: Vec::new(),
                    pending_terminal_alerts: Vec::new(),
                    updated_at_ms: item_updated_at,
                };
                let item_cwd = item.cwd;
                match self.store.update_session(&key, default, &mut |record| {
                    if record.cwd.trim().is_empty() && !item_cwd.trim().is_empty() {
                        record.cwd = item_cwd.clone();
                    }
                    if item_updated_at > record.updated_at_ms {
                        record.updated_at_ms = item_updated_at;
                    }
                }) {
                    Ok(_) => {
                        reconciled += 1;
                    }
                    Err(StoreError::CapacityExceeded(_)) => {
                        warn!(session = %key.storage_key(), "skipped offline session reconciliation at store capacity");
                        continue;
                    }
                    Err(err) => return Err(err),
                }
            }
        }
        Ok(reconciled)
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
                    let summaries: Vec<SessionStatusSummary> =
                        sessions.iter().map(SessionStatusSummary::from).collect();
                    fit_status_response(
                        env!("CARGO_PKG_VERSION").to_owned(),
                        self.config.machine_id.clone(),
                        session_count,
                        summaries,
                    )
                }
                Err(err) => IpcResponse::Error {
                    message: format!("failed to list sessions: {err}"),
                },
            },
            IpcRequest::HookEvent {
                agent,
                raw_payload,
                occurred_at_ms,
            } => match self.parse_raw_hook(agent, &raw_payload, occurred_at_ms) {
                Ok(event) => self.apply_event(event),
                Err(message) => IpcResponse::Error { message },
            },
            IpcRequest::NormalizedEvent(event) => self.apply_event(event),
        }
    }

    fn parse_raw_hook(
        &self,
        agent: AgentKind,
        raw_payload: &str,
        occurred_at_ms: Option<u64>,
    ) -> Result<AgentEvent, String> {
        let adapter = self
            .adapters
            .get(agent)
            .ok_or_else(|| format!("no adapter registered for `{agent}`"))?;
        adapter
            .parse_hook(raw_payload, occurred_at_ms.unwrap_or_else(now_unix_ms))
            .map_err(|err| err.to_string())
    }

    fn apply_event(&self, event: AgentEvent) -> IpcResponse {
        let key = SessionKey::new(
            &self.config.machine_id,
            event.agent,
            event.session_id.clone(),
        );
        let transition = match record_agent_event_in_store(
            self.store.as_ref(),
            &self.config.machine_id,
            event.clone(),
            self.notifier.is_some(),
        ) {
            Ok(transition) => transition,
            Err(err) => {
                return IpcResponse::Error {
                    message: err.to_string(),
                };
            }
        };
        if let Some(notifier) = self.notifier.as_ref().map(Arc::clone)
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            handle.spawn(async move {
                if let Err(err) = notifier.notify_transition(&key, &event, &transition).await {
                    warn!(
                        session = %key.storage_key(),
                        error = %err,
                        "background Matrix notification failed; session remains tracked locally"
                    );
                }
            });
        }
        IpcResponse::Accepted
    }

    /// Persists an [`AgentEvent`] and awaits Matrix provisioning and notification dispatch.
    pub async fn process_event_sync(
        &self,
        event: AgentEvent,
    ) -> Result<Option<NotificationOutcome>, MatrixError> {
        let key = SessionKey::new(
            &self.config.machine_id,
            event.agent,
            event.session_id.clone(),
        );
        let store = Arc::clone(&self.store);
        let machine_id = self.config.machine_id.clone();
        let event_for_store = event.clone();
        let enqueue_alerts = self.notifier.is_some();
        let transition = tokio::task::spawn_blocking(move || {
            record_agent_event_in_store(
                store.as_ref(),
                &machine_id,
                event_for_store,
                enqueue_alerts,
            )
        })
        .await
        .map_err(|err| MatrixError::Sdk(format!("store task join failed: {err}")))??;
        if let Some(notifier) = &self.notifier {
            let outcome = notifier
                .notify_transition(&key, &event, &transition)
                .await?;
            return Ok(Some(outcome));
        }
        Ok(None)
    }

    /// Registers or updates a tracked session record atomically from an [`AgentEvent`].
    pub fn record_agent_event(&self, event: AgentEvent) -> Result<(), StoreError> {
        record_agent_event_in_store(
            self.store.as_ref(),
            &self.config.machine_id,
            event,
            self.notifier.is_some(),
        )?;
        Ok(())
    }
}

fn record_agent_event_in_store(
    store: &dyn SessionStore,
    machine_id: &str,
    event: AgentEvent,
    enqueue_terminal_alerts: bool,
) -> Result<RecordedEventTransition, StoreError> {
    let key = SessionKey::new(machine_id, event.agent, event.session_id.clone());
    let default = SessionRecord {
        key: key.clone(),
        cwd: event.cwd.clone(),
        room_id: None,
        space_linked: false,
        status: SessionState::Idle,
        active_turn_id: None,
        active_turn_explicit: None,
        active_turn_started_at_ms: 0,
        turn_generation: 0,
        event_revision: 0,
        progress_event_id: None,
        last_completed_turn_id: None,
        last_notified_turn_id: None,
        notified_turn_tokens: Vec::new(),
        pending_terminal_alerts: Vec::new(),
        updated_at_ms: event.occurred_at_ms,
    };

    let mut accepted = false;
    let mut observed_generation = 0u64;
    let mut observed_revision = 0u64;
    let mut observed_explicit_turn_id = None;

    store.update_session(&key, default, &mut |record| {
        let previous_updated_at = record.updated_at_ms;
        let is_fresh = event.occurred_at_ms >= previous_updated_at;
        let terminal_state = match event.kind {
            AgentEventKind::TurnCompleted => Some(SessionState::Completed),
            AgentEventKind::TurnFailed => Some(SessionState::Failed),
            AgentEventKind::TurnInterrupted => Some(SessionState::Interrupted),
            _ => None,
        };

        if let Some(state) = terminal_state {
            accepted =
                apply_terminal_transition(record, &event, is_fresh, state, enqueue_terminal_alerts);
            if accepted {
                if !event.cwd.trim().is_empty() && (record.cwd.trim().is_empty() || is_fresh) {
                    record.cwd = event.cwd.clone();
                }
                record.updated_at_ms = previous_updated_at.max(event.occurred_at_ms);
                record.event_revision = record.event_revision.saturating_add(1);
            }
            observed_generation = record.turn_generation;
            observed_revision = record.event_revision;
            observed_explicit_turn_id = event.turn_id.clone();
            return;
        }

        if !event.cwd.trim().is_empty() && (record.cwd.trim().is_empty() || is_fresh) {
            record.cwd = event.cwd.clone();
        }
        record.updated_at_ms = previous_updated_at.max(event.occurred_at_ms);

        let mut bump_revision = false;
        match event.kind {
            AgentEventKind::SessionStart => {
                if is_fresh {
                    let was_terminal = matches!(
                        record.status,
                        SessionState::Completed | SessionState::Failed | SessionState::Interrupted
                    );
                    if was_terminal {
                        record.status = SessionState::Idle;
                        bump_revision = true;
                    }
                    if was_terminal || record.room_id.is_none() {
                        accepted = true;
                    }
                }
            }
            AgentEventKind::SessionEnd => {
                if is_fresh {
                    record.status = SessionState::Idle;
                    record.active_turn_id = None;
                    record.active_turn_explicit = None;
                    record.active_turn_started_at_ms = 0;
                    record.progress_event_id = None;
                    accepted = true;
                    bump_revision = true;
                }
            }
            AgentEventKind::TurnStarted => {
                if is_fresh {
                    record.status = SessionState::Running;
                    match &event.turn_id {
                        Some(turn_id) => {
                            let same_explicit = record.is_active_turn_explicit()
                                && record.active_turn_id.as_deref() == Some(turn_id.as_str());
                            if !same_explicit {
                                record.turn_generation = record.turn_generation.saturating_add(1);
                                record.progress_event_id = None;
                                record.active_turn_id = Some(turn_id.clone());
                                record.active_turn_explicit = Some(true);
                                record.active_turn_started_at_ms = event.occurred_at_ms;
                            }
                        }
                        None => {
                            record.turn_generation = record.turn_generation.saturating_add(1);
                            record.progress_event_id = None;
                            record.active_turn_id =
                                Some(format!("generated:{}", record.turn_generation));
                            record.active_turn_explicit = Some(false);
                            record.active_turn_started_at_ms = event.occurred_at_ms;
                        }
                    }
                    accepted = true;
                    bump_revision = true;
                }
            }
            AgentEventKind::ToolStarted | AgentEventKind::ToolFinished => {
                if is_fresh {
                    record.status = SessionState::Running;
                    bind_active_turn(record, event.turn_id.as_deref(), event.occurred_at_ms);
                    accepted = true;
                    bump_revision = true;
                }
            }
            AgentEventKind::ApprovalRequested => {
                if is_fresh {
                    record.status = SessionState::WaitingApproval;
                    bind_active_turn(record, event.turn_id.as_deref(), event.occurred_at_ms);
                    accepted = true;
                    bump_revision = true;
                }
            }
            AgentEventKind::TurnCompleted
            | AgentEventKind::TurnFailed
            | AgentEventKind::TurnInterrupted => unreachable!(),
        }

        if bump_revision {
            record.event_revision = record.event_revision.saturating_add(1);
        }
        observed_generation = record.turn_generation;
        observed_revision = record.event_revision;
        observed_explicit_turn_id = if record.is_active_turn_explicit() {
            record.active_turn_id.clone()
        } else {
            None
        };
    })?;

    Ok(RecordedEventTransition {
        accepted,
        turn_generation: observed_generation,
        event_revision: observed_revision,
        explicit_turn_id: observed_explicit_turn_id,
    })
}

fn bind_active_turn(
    record: &mut SessionRecord,
    incoming_turn_id: Option<&str>,
    occurred_at_ms: u64,
) {
    let active_explicit = record.is_active_turn_explicit();
    match incoming_turn_id {
        Some(turn_id) => {
            if active_explicit && record.active_turn_id.as_deref() == Some(turn_id) {
                return;
            }
            if record.active_turn_id.is_some() && !active_explicit {
                record.active_turn_id = Some(turn_id.to_owned());
                record.active_turn_explicit = Some(true);
                return;
            }
            record.turn_generation = record.turn_generation.saturating_add(1);
            record.progress_event_id = None;
            record.active_turn_id = Some(turn_id.to_owned());
            record.active_turn_explicit = Some(true);
            record.active_turn_started_at_ms = occurred_at_ms;
        }
        None => {
            if record.active_turn_id.is_none() {
                record.turn_generation = record.turn_generation.saturating_add(1);
                record.progress_event_id = None;
                record.active_turn_id = Some(format!("generated:{}", record.turn_generation));
                record.active_turn_explicit = Some(false);
                record.active_turn_started_at_ms = occurred_at_ms;
            }
        }
    }
}

/// Runs the local IPC daemon loop until `shutdown` signals `true`.
pub async fn run_daemon(
    core: Arc<DaemonCore>,
    shutdown: watch::Receiver<bool>,
) -> Result<(), IpcError> {
    run_daemon_with_intervals(
        core,
        shutdown,
        PENDING_ALERT_RETRY_INTERVAL,
        RUNNING_TYPING_REFRESH_INTERVAL,
    )
    .await
}

/// Runs the local IPC daemon loop with explicit background retry and typing-refresh cadences.
pub async fn run_daemon_with_intervals(
    core: Arc<DaemonCore>,
    mut shutdown: watch::Receiver<bool>,
    retry_interval: Duration,
    typing_refresh_interval: Duration,
) -> Result<(), IpcError> {
    let server = LocalIpcServer::bind(core.config().socket_path.clone()).await?;
    let socket_path = server.socket_path().to_path_buf();
    let blocking_permits = Arc::new(Semaphore::new(MAX_CONCURRENT_BLOCKING_IPC));

    let reconcile_core = Arc::clone(&core);
    match tokio::task::spawn_blocking(move || reconcile_core.reconcile_missed_sessions()).await {
        Ok(Ok(count)) if count > 0 => {
            info!(
                reconciled = count,
                "reconciled offline agent sessions on startup"
            );
        }
        Ok(Ok(_)) => {}
        Ok(Err(err)) => {
            warn!(error = %err, "failed to persist reconciled offline sessions on startup");
        }
        Err(err) => {
            warn!(error = %err, "startup session reconciliation task failed");
        }
    }

    let retry_task = core.notifier().map(|notifier| {
        let mut retry_shutdown = shutdown.clone();
        tokio::spawn(async move {
            tokio::select! {
                changed = retry_shutdown.changed() => {
                    if changed.is_err() || *retry_shutdown.borrow() {
                        return;
                    }
                }
                res = notifier.sync_reconnected_sessions(now_unix_ms()) => {
                    match res {
                        Ok(count) if count > 0 => {
                            info!(
                                synced = count,
                                "synchronized Matrix session state on startup"
                            );
                        }
                        Ok(_) => {}
                        Err(err) => {
                            warn!(error = %err, "startup Matrix session sync failed");
                        }
                    }
                }
            }

            let mut retry_ticker = interval(retry_interval);
            retry_ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
            retry_ticker.tick().await;

            loop {
                tokio::select! {
                    changed = retry_shutdown.changed() => {
                        if changed.is_err() || *retry_shutdown.borrow() {
                            break;
                        }
                    }
                    _ = retry_ticker.tick() => {
                        match notifier.retry_pending_terminal_alerts(now_unix_ms()).await {
                            Ok(count) if count > 0 => {
                                info!(drained = count, "delivered queued Matrix terminal alerts on retry");
                            }
                            Ok(_) => {}
                            Err(err) => {
                                warn!(error = %err, "scheduled retry of queued Matrix terminal alerts failed");
                            }
                        }
                    }
                }
            }
        })
    });

    let typing_task = core.notifier().map(|notifier| {
        let mut typing_shutdown = shutdown.clone();
        let poll_interval = (typing_refresh_interval / 4)
            .clamp(Duration::from_millis(10), Duration::from_millis(250));
        tokio::spawn(async move {
            let mut typing_ticker = interval(poll_interval);
            typing_ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
            typing_ticker.tick().await;

            loop {
                tokio::select! {
                    changed = typing_shutdown.changed() => {
                        if changed.is_err() || *typing_shutdown.borrow() {
                            break;
                        }
                    }
                    _ = typing_ticker.tick() => {
                        if let Err(err) = notifier
                            .refresh_running_typing_due(typing_refresh_interval)
                            .await
                        {
                            warn!(error = %err, "periodic Matrix typing refresh failed");
                        }
                    }
                }
            }
        })
    });

    info!(
        machine_id = %core.config().machine_id,
        socket = %socket_path.display(),
        "dalkied listening"
    );

    loop {
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    info!("dalkied shutting down");
                    break;
                }
            }
            accepted = server.accept() => {
                match accepted {
                    Ok(stream) => {
                        let core = Arc::clone(&core);
                        let socket_path = socket_path.clone();
                        let permits = Arc::clone(&blocking_permits);
                        tokio::spawn(async move {
                            handle_connection(stream, core, &socket_path, permits).await;
                        });
                    }
                    Err(err) => {
                        warn!(error = %err, "failed to accept IPC connection");
                    }
                }
            }
        }
    }

    if let Some(task) = retry_task {
        task.abort();
    }
    if let Some(task) = typing_task {
        task.abort();
    }

    Ok(())
}

async fn handle_connection(
    mut stream: UnixStream,
    core: Arc<DaemonCore>,
    socket_path: &std::path::Path,
    blocking_permits: Arc<Semaphore>,
) {
    let read_result = timeout(
        IPC_CONNECTION_IO_TIMEOUT,
        read_frame::<_, IpcRequest>(&mut stream, socket_path),
    )
    .await;

    let response = match read_result {
        Ok(Ok(IpcRequest::Ping)) => core.handle_request(IpcRequest::Ping),
        Ok(Ok(request)) => {
            debug!(?request, "handling local IPC request");
            let permit =
                match timeout(IPC_CONNECTION_IO_TIMEOUT, blocking_permits.acquire_owned()).await {
                    Ok(Ok(permit)) => permit,
                    Ok(Err(_)) => return,
                    Err(_) => {
                        warn!("timed out waiting for blocking IPC worker permit");
                        let resp = IpcResponse::Error {
                            message: "daemon busy handling concurrent IPC requests".to_owned(),
                        };
                        let _ = timeout(
                            IPC_CONNECTION_IO_TIMEOUT,
                            write_frame(&mut stream, &resp, socket_path),
                        )
                        .await;
                        return;
                    }
                };
            let core_for_blocking = Arc::clone(&core);
            let result = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                core_for_blocking.handle_request(request)
            })
            .await;
            match result {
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

fn apply_terminal_transition(
    record: &mut SessionRecord,
    event: &AgentEvent,
    is_fresh: bool,
    terminal_state: SessionState,
    enqueue_terminal_alerts: bool,
) -> bool {
    let active_explicit = record.is_active_turn_explicit();
    match (
        event.turn_id.as_deref(),
        record.active_turn_id.as_deref(),
        active_explicit,
    ) {
        (Some(incoming), Some(active), true) if incoming != active => return false,
        (Some(incoming), Some(active), true) if incoming == active => {}
        (None, Some(_), true) => return false,
        (None, Some(_), false)
            if !is_fresh || event.occurred_at_ms < record.active_turn_started_at_ms =>
        {
            return false;
        }
        (None, Some(_), false) => {}
        _ if !is_fresh => return false,
        (None, None, _)
            if matches!(
                record.status,
                SessionState::Completed | SessionState::Failed | SessionState::Interrupted
            ) =>
        {
            return false;
        }
        _ => {}
    }

    let (turn_token, explicit_turn_id, completed_label) =
        match (&event.turn_id, &record.active_turn_id, active_explicit) {
            (Some(tid), _, _) => (format!("explicit:{tid}"), Some(tid.clone()), tid.clone()),
            (None, Some(active), true) => (
                format!("explicit:{active}"),
                Some(active.clone()),
                active.clone(),
            ),
            (None, Some(_), false) => {
                let token = format!("generated:{}", record.turn_generation);
                (token.clone(), None, token)
            }
            (None, None, _) => {
                record.turn_generation = record.turn_generation.saturating_add(1);
                let token = format!("generated:{}", record.turn_generation);
                (token.clone(), None, token)
            }
        };

    let matches_active_explicit =
        explicit_turn_id.is_some() && active_explicit && record.active_turn_id == explicit_turn_id;

    let already_known = record.notified_turn_tokens.iter().any(|t| t == &turn_token)
        || record
            .pending_terminal_alerts
            .iter()
            .any(|a| a.turn_token == turn_token)
        || record.last_notified_turn_id.as_deref() == Some(turn_token.as_str());

    if already_known && !matches_active_explicit {
        return false;
    }

    let captured_progress = record.progress_event_id.take();
    let effective_cwd =
        if !event.cwd.trim().is_empty() && (record.cwd.trim().is_empty() || is_fresh) {
            event.cwd.clone()
        } else {
            record.cwd.clone()
        };

    record.status = terminal_state;
    record.last_completed_turn_id = Some(completed_label);
    record.active_turn_id = None;
    record.active_turn_explicit = None;
    record.active_turn_started_at_ms = 0;

    if enqueue_terminal_alerts && !already_known {
        let txn_id = terminal_txn_id(
            &record.key.storage_key(),
            record.turn_generation,
            &turn_token,
        );
        record.pending_terminal_alerts.push(PendingTerminalAlert {
            turn_token,
            explicit_turn_id,
            turn_generation: record.turn_generation,
            txn_id,
            state: terminal_state,
            cwd: effective_cwd,
            summary: truncate_terminal_summary(event.summary.as_deref()),
            progress_event_id: captured_progress,
            tool_name: event.tool_name.clone(),
            permanent_failures: 0,
            permission_blocked_attempts: 0,
            next_retry_at_ms: 0,
        });
    }

    true
}

fn terminal_txn_id(storage_key: &str, generation: u64, turn_token: &str) -> String {
    let mut hash: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    for part in [
        storage_key.as_bytes(),
        &generation.to_le_bytes(),
        turn_token.as_bytes(),
    ] {
        for &byte in part {
            hash ^= u128::from(byte);
            hash = hash.wrapping_mul(PRIME);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(PRIME);
    }
    format!("dalkie-term-{generation}-{hash:032x}")
}

fn fit_status_response(
    version: String,
    machine_id: String,
    session_count: usize,
    mut sessions: Vec<SessionStatusSummary>,
) -> IpcResponse {
    loop {
        let candidate = IpcResponse::Status {
            version: version.clone(),
            machine_id: machine_id.clone(),
            session_count,
            sessions: sessions.clone(),
        };
        let fits = serde_json::to_vec(&candidate)
            .map(|bytes| bytes.len() < MAX_IPC_FRAME_BYTES)
            .unwrap_or(false);
        if fits || sessions.is_empty() {
            return candidate;
        }
        let next_len = sessions.len() / 2;
        sessions.truncate(next_len);
    }
}

/// Returns the current wall-clock timestamp in Unix epoch milliseconds.
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::store::JsonSessionStore;

    #[test]
    fn preserves_active_turn_and_newer_cwd_against_delayed_events() {
        let dir = tempdir().expect("tempdir");
        let mut config = Config::default_for_host();
        config.machine_id = "laptop".to_owned();
        let store = Arc::new(
            JsonSessionStore::open(dir.path().join("state.json"), 16).expect("open store"),
        );
        let core = DaemonCore::with_adapters(
            config,
            Arc::clone(&store) as _,
            Arc::new(AdapterRegistry::new()),
        );

        core.record_agent_event(AgentEvent {
            agent: AgentKind::Codex,
            session_id: "sess-1".to_owned(),
            cwd: "/new".to_owned(),
            kind: AgentEventKind::TurnStarted,
            turn_id: Some("turn-B".to_owned()),
            summary: None,
            tool_name: None,
            occurred_at_ms: 200,
        })
        .expect("start turn B");

        core.record_agent_event(AgentEvent {
            agent: AgentKind::Codex,
            session_id: "sess-1".to_owned(),
            cwd: "/old".to_owned(),
            kind: AgentEventKind::TurnCompleted,
            turn_id: Some("turn-A".to_owned()),
            summary: Some("delayed".to_owned()),
            tool_name: None,
            occurred_at_ms: 400,
        })
        .expect("delayed turn A");

        let rec = store
            .get_session(&SessionKey::new("laptop", AgentKind::Codex, "sess-1"))
            .expect("get")
            .expect("exists");
        assert_eq!(rec.status, SessionState::Running);
        assert_eq!(rec.active_turn_id.as_deref(), Some("turn-B"));
        assert_eq!(rec.cwd, "/new");
        assert_eq!(rec.updated_at_ms, 200);

        core.record_agent_event(AgentEvent {
            agent: AgentKind::Codex,
            session_id: "sess-1".to_owned(),
            cwd: "/old".to_owned(),
            kind: AgentEventKind::TurnStarted,
            turn_id: Some("turn-A".to_owned()),
            summary: None,
            tool_name: None,
            occurred_at_ms: 150,
        })
        .expect("stale turn A start must be ignored");

        core.record_agent_event(AgentEvent {
            agent: AgentKind::Codex,
            session_id: "sess-1".to_owned(),
            cwd: "/new".to_owned(),
            kind: AgentEventKind::TurnCompleted,
            turn_id: Some("turn-B".to_owned()),
            summary: Some("done".to_owned()),
            tool_name: None,
            occurred_at_ms: 300,
        })
        .expect("turn B completion must finalize cleanly");

        let final_rec = store
            .get_session(&SessionKey::new("laptop", AgentKind::Codex, "sess-1"))
            .expect("get final")
            .expect("exists");
        assert_eq!(final_rec.status, SessionState::Completed);
        assert_eq!(final_rec.active_turn_id, None);
        assert_eq!(final_rec.last_completed_turn_id.as_deref(), Some("turn-B"));
    }
}
