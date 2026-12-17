//! Architectural trait boundaries separating core logic from coding agents and messaging transports.

use std::future::Future;
use std::pin::Pin;

use thiserror::Error;

use crate::domain::{AgentEvent, AgentKind, SessionKey, SessionState};

/// Snapshot of a local coding-agent session discovered during startup/reconnect reconciliation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredSession {
    /// Coding agent that owns the session.
    pub agent: AgentKind,
    /// Agent-assigned session identifier.
    pub session_id: String,
    /// Working directory if recovered from session metadata.
    pub cwd: String,
    /// Best-effort status inferred from local session metadata.
    pub status: SessionState,
    /// Last modification timestamp in Unix epoch milliseconds.
    pub updated_at_ms: u64,
}

/// Convenience boxed future alias for object-safe async traits.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Errors returned by [`AgentAdapter`] implementations.
#[derive(Debug, Error)]
pub enum AdapterError {
    /// Hook payload could not be parsed by the adapter.
    #[error("invalid hook payload for `{agent}`: {reason}")]
    InvalidPayload { agent: AgentKind, reason: String },

    /// Target local agent session could not be found.
    #[error("session `{session_id}` not found for `{agent}`")]
    SessionNotFound {
        agent: AgentKind,
        session_id: String,
    },

    /// Delivering a follow-up prompt to the agent failed.
    #[error("failed to deliver prompt to `{agent}` session `{session_id}`: {reason}")]
    DeliveryFailed {
        agent: AgentKind,
        session_id: String,
        reason: String,
    },
}

/// Integration contract implemented per coding agent (Codex, Claude Code, OpenCode, Pi).
pub trait AgentAdapter: Send + Sync {
    /// Returns the coding agent handled by this adapter.
    fn agent(&self) -> AgentKind;

    /// Parses a raw hook JSON string into an agent-agnostic [`AgentEvent`].
    fn parse_hook(&self, raw_payload: &str, now_ms: u64) -> Result<AgentEvent, AdapterError>;

    /// Delivers a remote follow-up prompt to a running or resumable local session.
    fn deliver_prompt<'a>(
        &'a self,
        session_id: &'a str,
        prompt: &'a str,
    ) -> BoxFuture<'a, Result<(), AdapterError>>;

    /// Queries local agent metadata for sessions started or updated while the daemon was offline.
    fn discover_sessions(&self) -> Result<Vec<DiscoveredSession>, AdapterError> {
        Ok(Vec::new())
    }
}

/// Errors returned by [`Messenger`] implementations.
#[derive(Debug, Error)]
pub enum MessengerError {
    /// Messaging backend is not configured or not connected.
    #[error("messenger not connected: {0}")]
    Disconnected(String),

    /// Homeserver rejected the request due to room or account permissions (`M_FORBIDDEN`).
    /// Recoverable once an operator restores permissions; must not be auto-deleted.
    #[error("messenger permission denied: {0}")]
    PermissionDenied(String),

    /// Homeserver permanently rejected the payload or protocol request (`M_TOO_LARGE`, malformed
    /// JSON/parameters, unsupported room version). Retrying the identical payload will not succeed.
    #[error("permanent messenger failure: {0}")]
    PermanentFailure(String),

    /// Transport, server, or ambiguous operational error eligible for retry.
    #[error("messenger operation failed: {0}")]
    OperationFailed(String),
}

/// Messaging transport contract implemented by the Matrix E2EE client and test doubles.
pub trait Messenger: Send + Sync {
    /// Ensures a Matrix Space exists for `machine_id` and returns its Room/Space ID.
    fn ensure_machine_space<'a>(
        &'a self,
        machine_id: &'a str,
    ) -> BoxFuture<'a, Result<String, MessengerError>>;

    /// Creates a private E2EE Room for `key` (intended for `space_id`) and returns its Room ID.
    fn ensure_session_room<'a>(
        &'a self,
        space_id: &'a str,
        key: &'a SessionKey,
        cwd: &'a str,
    ) -> BoxFuture<'a, Result<String, MessengerError>>;

    /// Links an existing session Room (`room_id`) under the machine Space (`space_id`) via
    /// `m.space.child`. Must fail explicitly if the link state event cannot be sent.
    fn link_room_to_space<'a>(
        &'a self,
        space_id: &'a str,
        room_id: &'a str,
    ) -> BoxFuture<'a, Result<(), MessengerError>>;

    /// Toggles the Matrix typing indicator in `room_id`.
    fn set_typing<'a>(
        &'a self,
        room_id: &'a str,
        typing: bool,
    ) -> BoxFuture<'a, Result<(), MessengerError>>;

    /// Sends a new plain-text message to `room_id` and returns its event ID.
    fn send_message<'a>(
        &'a self,
        room_id: &'a str,
        body: &'a str,
    ) -> BoxFuture<'a, Result<String, MessengerError>>;

    /// Sends a plain-text message using an explicit idempotent transaction ID so retries after
    /// transient failures or marker-persistence errors never duplicate messages.
    fn send_message_with_txn_id<'a>(
        &'a self,
        room_id: &'a str,
        body: &'a str,
        txn_id: &'a str,
    ) -> BoxFuture<'a, Result<String, MessengerError>> {
        let _ = txn_id;
        self.send_message(room_id, body)
    }

    /// Replaces an existing message identified by `target_event_id` in `room_id`.
    fn edit_message<'a>(
        &'a self,
        room_id: &'a str,
        target_event_id: &'a str,
        new_body: &'a str,
    ) -> BoxFuture<'a, Result<(), MessengerError>>;

    /// Checks whether `(user_id, device_id)` is verified in the local E2EE trust store.
    fn is_device_verified<'a>(
        &'a self,
        user_id: &'a str,
        device_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, MessengerError>>;
}
