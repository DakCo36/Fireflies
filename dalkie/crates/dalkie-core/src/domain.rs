//! Core domain models shared across daemon, store, adapters, and messaging.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Supported coding agent identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    Codex,
    ClaudeCode,
    OpenCode,
    Pi,
}

impl AgentKind {
    /// Returns the canonical lowercase identifier string for this agent.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::ClaudeCode => "claude_code",
            Self::OpenCode => "opencode",
            Self::Pi => "pi",
        }
    }
}

impl fmt::Display for AgentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing an unknown [`AgentKind`] string.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("unsupported agent `{0}`")]
pub struct ParseAgentKindError(pub String);

impl FromStr for AgentKind {
    type Err = ParseAgentKindError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "codex" => Ok(Self::Codex),
            "claude_code" | "claude-code" | "claude" => Ok(Self::ClaudeCode),
            "opencode" | "open_code" | "open-code" => Ok(Self::OpenCode),
            "pi" => Ok(Self::Pi),
            other => Err(ParseAgentKindError(other.to_owned())),
        }
    }
}

/// Composite key uniquely identifying a coding agent session on a specific machine.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SessionKey {
    /// Stable identifier of the machine hosting the session.
    pub machine_id: String,
    /// Coding agent running the session.
    pub agent: AgentKind,
    /// Agent-assigned unique session identifier.
    pub session_id: String,
}

impl SessionKey {
    /// Creates a new composite session key.
    pub fn new(
        machine_id: impl Into<String>,
        agent: AgentKind,
        session_id: impl Into<String>,
    ) -> Self {
        Self {
            machine_id: machine_id.into(),
            agent,
            session_id: session_id.into(),
        }
    }

    /// Returns a deterministic string key suitable for maps and serialization.
    pub fn storage_key(&self) -> String {
        format!(
            "{}::{}::{}",
            self.machine_id,
            self.agent.as_str(),
            self.session_id
        )
    }
}

/// High-level lifecycle state of a tracked agent session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    #[default]
    Idle,
    Running,
    WaitingApproval,
    Completed,
    Failed,
    Interrupted,
}

/// Persisted terminal alert awaiting confirmed Matrix delivery (`DAK-273`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingTerminalAlert {
    /// Stable per-turn deduplication key (`explicit:<id>` or `generated:<gen>`).
    pub turn_token: String,
    /// Displayable agent turn identifier when the turn carried an explicit `turn_id`.
    #[serde(default)]
    pub explicit_turn_id: Option<String>,
    /// Turn generation that produced this terminal alert.
    #[serde(default)]
    pub turn_generation: u64,
    /// Stable Matrix transaction ID persisted before the first send attempt for idempotent retries.
    pub txn_id: String,
    /// Terminal session state (`Completed`, `Failed`, or `Interrupted`).
    pub state: SessionState,
    /// Working directory snapshot captured when the turn terminated.
    pub cwd: String,
    /// Optional final summary captured from the terminal event (bounded for Matrix event limits).
    #[serde(default)]
    pub summary: Option<String>,
    /// Progress message event ID captured and cleared atomically on turn termination.
    #[serde(default)]
    pub progress_event_id: Option<String>,
    /// Optional tool name carried by the terminal event.
    #[serde(default)]
    pub tool_name: Option<String>,
    /// Number of permanent (non-recoverable payload/protocol) send failures observed for this alert.
    #[serde(default)]
    pub permanent_failures: u32,
    /// Number of permission-blocked (`M_FORBIDDEN`) attempts observed for this alert.
    #[serde(default)]
    pub permission_blocked_attempts: u32,
    /// Earliest Unix epoch millisecond at which periodic retry may re-attempt a backed-off alert
    /// (`0` means immediately eligible).
    #[serde(default)]
    pub next_retry_at_ms: u64,
}

/// Lightweight projection of [`SessionRecord`] returned in [`crate::ipc::IpcResponse::Status`],
/// omitting persisted outbox alert payloads and replay history to keep IPC frames bounded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionStatusSummary {
    /// Composite identifier `(machine_id, agent, session_id)`.
    pub key: SessionKey,
    /// Working directory of the session.
    pub cwd: String,
    /// Associated Matrix private Room ID, once provisioned.
    #[serde(default)]
    pub room_id: Option<String>,
    /// Whether `room_id` has been linked to its machine Matrix Space via `m.space.child`.
    #[serde(default)]
    pub space_linked: bool,
    /// Current lifecycle state of the session.
    #[serde(default)]
    pub status: SessionState,
    /// Currently active turn identifier, if a turn is in progress.
    #[serde(default)]
    pub active_turn_id: Option<String>,
    /// Most recently finalized turn identifier.
    #[serde(default)]
    pub last_completed_turn_id: Option<String>,
    /// Number of queued terminal alerts awaiting Matrix delivery.
    #[serde(default)]
    pub pending_alert_count: usize,
    /// Last update timestamp in Unix epoch milliseconds.
    pub updated_at_ms: u64,
}

impl From<&SessionRecord> for SessionStatusSummary {
    fn from(record: &SessionRecord) -> Self {
        Self {
            key: record.key.clone(),
            cwd: record.cwd.clone(),
            room_id: record.room_id.clone(),
            space_linked: record.space_linked,
            status: record.status,
            active_turn_id: if record.is_active_turn_explicit() {
                record.active_turn_id.clone()
            } else {
                None
            },
            last_completed_turn_id: record.last_completed_turn_id.clone(),
            pending_alert_count: record.pending_terminal_alerts.len(),
            updated_at_ms: record.updated_at_ms,
        }
    }
}

/// Persisted state and Matrix Room association for a single coding agent session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    /// Composite identifier `(machine_id, agent, session_id)`.
    pub key: SessionKey,
    /// Working directory of the session.
    pub cwd: String,
    /// Associated Matrix private Room ID, once provisioned.
    #[serde(default)]
    pub room_id: Option<String>,
    /// Whether `room_id` has been linked to its machine Matrix Space via `m.space.child`.
    #[serde(default)]
    pub space_linked: bool,
    /// Current lifecycle state of the session.
    #[serde(default)]
    pub status: SessionState,
    /// Currently active turn identifier, if a turn is in progress.
    #[serde(default)]
    pub active_turn_id: Option<String>,
    /// Whether `active_turn_id` came explicitly from the agent (`None` on legacy stores implies
    /// explicit whenever `active_turn_id` is non-empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_turn_explicit: Option<bool>,
    /// Timestamp (Unix ms) when the currently active turn began.
    #[serde(default)]
    pub active_turn_started_at_ms: u64,
    /// Monotonically increasing local turn generation distinguishing turns with or without IDs.
    #[serde(default)]
    pub turn_generation: u64,
    /// Monotonically increasing per-session revision incremented on every accepted event.
    #[serde(default)]
    pub event_revision: u64,
    /// Matrix event ID of the single progress message updated during a long turn.
    #[serde(default)]
    pub progress_event_id: Option<String>,
    /// Most recently finalized turn identifier (prevents duplicate terminal state updates).
    #[serde(default)]
    pub last_completed_turn_id: Option<String>,
    /// Most recent turn identifier whose terminal Matrix notification was successfully sent.
    #[serde(default)]
    pub last_notified_turn_id: Option<String>,
    /// Bounded FIFO history of recently notified terminal turn tokens for replay deduplication.
    #[serde(default)]
    pub notified_turn_tokens: Vec<String>,
    /// Persisted terminal alerts awaiting confirmed Matrix delivery.
    #[serde(default)]
    pub pending_terminal_alerts: Vec<PendingTerminalAlert>,
    /// Last update timestamp in Unix epoch milliseconds.
    pub updated_at_ms: u64,
}

impl SessionRecord {
    /// Returns whether [`Self::active_turn_id`] represents an explicit agent-supplied turn ID.
    ///
    /// Legacy records persisted before `active_turn_explicit` existed deserialize as `None` and
    /// preserve explicit semantics whenever `active_turn_id` is non-empty.
    pub fn is_active_turn_explicit(&self) -> bool {
        self.active_turn_explicit.unwrap_or_else(|| {
            self.active_turn_id
                .as_deref()
                .is_some_and(|id| !id.trim().is_empty())
        })
    }
}

/// Normalized lifecycle event kind emitted by an agent adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentEventKind {
    SessionStart,
    SessionEnd,
    TurnStarted,
    ToolStarted,
    ToolFinished,
    ApprovalRequested,
    TurnCompleted,
    TurnFailed,
    TurnInterrupted,
}

/// Agent-agnostic lifecycle event processed by the daemon core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentEvent {
    /// Coding agent that emitted the event.
    pub agent: AgentKind,
    /// Agent-assigned session identifier.
    pub session_id: String,
    /// Session working directory.
    pub cwd: String,
    /// Normalized lifecycle event category.
    pub kind: AgentEventKind,
    /// Optional turn identifier for turn-scoped events.
    #[serde(default)]
    pub turn_id: Option<String>,
    /// Optional human-readable status summary or final assistant message.
    #[serde(default)]
    pub summary: Option<String>,
    /// Optional tool name for tool or approval events.
    #[serde(default)]
    pub tool_name: Option<String>,
    /// Event timestamp in Unix epoch milliseconds.
    pub occurred_at_ms: u64,
}

/// Inbound remote prompt received from a Matrix Room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboundPrompt {
    /// Matrix Room ID where the reply was posted.
    pub room_id: String,
    /// Matrix event ID for idempotency tracking.
    pub event_id: String,
    /// Matrix user ID of the sender.
    pub sender: String,
    /// Matrix device ID of the sender, if present.
    pub device_id: Option<String>,
    /// Plain-text prompt body to deliver to the target session.
    pub body: String,
    /// Homeserver origin timestamp in Unix epoch milliseconds.
    pub origin_server_ts_ms: u64,
    /// Whether the event was decrypted from an E2EE room.
    pub encrypted: bool,
    /// Whether cryptographic decryption confirmed the sender device identity (`VerificationState::Verified`).
    #[serde(default)]
    pub sender_verified: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_agent_kind_aliases() {
        assert_eq!("codex".parse::<AgentKind>(), Ok(AgentKind::Codex));
        assert_eq!("CODEX".parse::<AgentKind>(), Ok(AgentKind::Codex));
        assert_eq!(
            "claude-code".parse::<AgentKind>(),
            Ok(AgentKind::ClaudeCode)
        );
        assert_eq!("opencode".parse::<AgentKind>(), Ok(AgentKind::OpenCode));
        assert_eq!("pi".parse::<AgentKind>(), Ok(AgentKind::Pi));
        assert!("unknown".parse::<AgentKind>().is_err());
    }

    #[test]
    fn builds_distinct_storage_keys_per_machine_and_session() {
        let laptop = SessionKey::new("laptop", AgentKind::Codex, "sess-1");
        let server = SessionKey::new("homeserver", AgentKind::Codex, "sess-1");
        assert_ne!(laptop.storage_key(), server.storage_key());
        assert_eq!(laptop.storage_key(), "laptop::codex::sess-1");
    }
}
