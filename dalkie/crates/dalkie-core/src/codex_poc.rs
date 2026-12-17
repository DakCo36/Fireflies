//! Executable PoC helpers for verifying Codex CLI hook payloads and
//! targeted `codex queue` prompt delivery (`DAK-268`).

use std::io;
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

const DEFAULT_CODEX_BINARY: &str = "codex";
const DEFAULT_HOOK_TIMEOUT_SECS: u64 = 5;
const MISSING_ROLLOUT_MARKER: &str = "no rollout found for thread id";

/// Supported Codex lifecycle hook event names relevant to Dalkie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodexHookEvent {
    SessionStart,
    SessionEnd,
    UserPromptSubmit,
    PreToolUse,
    PostToolUse,
    PermissionRequest,
    Stop,
    Interrupt,
}

/// Normalized view of a Codex command-hook stdin JSON payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexHookPayload {
    /// Unique Codex session / thread identifier.
    pub session_id: String,
    /// Lifecycle hook event name emitted by Codex.
    pub hook_event_name: CodexHookEvent,
    /// Working directory of the Codex session.
    pub cwd: String,
    /// Active turn identifier on turn-scoped events.
    #[serde(default)]
    pub turn_id: Option<String>,
    /// Active model name reported by Codex.
    #[serde(default)]
    pub model: Option<String>,
    /// Active permission mode reported by Codex.
    #[serde(default)]
    pub permission_mode: Option<String>,
    /// Optional path to the session rollout transcript file.
    #[serde(default)]
    pub transcript_path: Option<String>,
    /// Session start source (for example `"startup"` or `"resume"`).
    #[serde(default)]
    pub source: Option<String>,
    /// Tool name on `PreToolUse` / `PostToolUse` events.
    #[serde(default)]
    pub tool_name: Option<String>,
    /// Tool invocation identifier on `PreToolUse` / `PostToolUse` events.
    #[serde(default)]
    pub tool_use_id: Option<String>,
    /// Indicates whether a `Stop` hook is already active.
    #[serde(default)]
    pub stop_hook_active: Option<bool>,
    /// Assistant's final message on `Stop` events.
    #[serde(default)]
    pub last_assistant_message: Option<String>,
}

/// Errors produced when parsing hook payloads or running `codex queue`.
#[derive(Debug, Error)]
pub enum CodexPocError {
    /// Hook stdin JSON could not be parsed.
    #[error("failed to parse Codex hook payload: {0}")]
    InvalidPayload(#[from] serde_json::Error),

    /// Required identifier or message argument was blank.
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),

    /// Target Codex session UUID does not exist on the local machine.
    #[error("target Codex session not found: {thread_id}")]
    SessionNotFound { thread_id: String },

    /// The `codex` binary could not be spawned.
    #[error("failed to execute `{binary}`: {source}")]
    CommandUnavailable {
        binary: String,
        #[source]
        source: io::Error,
    },

    /// `codex queue` exited with a non-zero status other than missing session.
    #[error("codex queue failed with status {exit_code:?}: {stderr}")]
    QueueExecutionFailed {
        exit_code: Option<i32>,
        stderr: String,
    },
}

/// Parameters for queuing a follow-up prompt into an existing Codex session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueRequest {
    /// Executable path or name of the Codex binary.
    pub binary: String,
    /// Target Codex session UUID or exact session name.
    pub thread_id: String,
    /// Prompt text to enqueue into the target session.
    pub message: String,
    /// Whether to pass `--resume` so an idle thread picks up the message.
    pub resume: bool,
}

impl QueueRequest {
    /// Builds a validated `codex queue` request using the default `codex` binary.
    pub fn new(
        thread_id: impl Into<String>,
        message: impl Into<String>,
        resume: bool,
    ) -> Result<Self, CodexPocError> {
        let thread_id = thread_id.into();
        let message = message.into();
        if thread_id.trim().is_empty() {
            return Err(CodexPocError::InvalidArgument(
                "thread_id must not be empty",
            ));
        }
        if message.trim().is_empty() {
            return Err(CodexPocError::InvalidArgument("message must not be empty"));
        }
        Ok(Self {
            binary: DEFAULT_CODEX_BINARY.to_owned(),
            thread_id,
            message,
            resume,
        })
    }

    /// Returns the CLI argument vector passed to the Codex binary.
    pub fn args(&self) -> Vec<String> {
        let mut args = vec![
            "queue".to_owned(),
            "--thread".to_owned(),
            self.thread_id.clone(),
            "--message".to_owned(),
            self.message.clone(),
        ];
        if self.resume {
            args.push("--resume".to_owned());
        }
        args
    }
}

/// Parses a raw Codex hook JSON payload and validates required identifiers.
pub fn parse_hook_payload(raw_json: &str) -> Result<CodexHookPayload, CodexPocError> {
    let payload: CodexHookPayload = serde_json::from_str(raw_json)?;
    if payload.session_id.trim().is_empty() {
        return Err(CodexPocError::InvalidArgument(
            "session_id must not be empty",
        ));
    }
    if payload.cwd.trim().is_empty() {
        return Err(CodexPocError::InvalidArgument("cwd must not be empty"));
    }
    Ok(payload)
}

/// Executes `codex queue` and maps missing-rollout diagnostics to `SessionNotFound`.
pub fn execute_queue(request: &QueueRequest) -> Result<String, CodexPocError> {
    let output = Command::new(&request.binary)
        .args(request.args())
        .output()
        .map_err(|source| CodexPocError::CommandUnavailable {
            binary: request.binary.clone(),
            source,
        })?;

    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Err(classify_queue_failure(
        &request.thread_id,
        output.status.code(),
        stderr,
    ))
}

/// Classifies a non-zero `codex queue` exit into a structured PoC error.
pub fn classify_queue_failure(
    thread_id: &str,
    exit_code: Option<i32>,
    stderr: String,
) -> CodexPocError {
    if stderr.to_ascii_lowercase().contains(MISSING_ROLLOUT_MARKER) {
        return CodexPocError::SessionNotFound {
            thread_id: thread_id.to_owned(),
        };
    }
    CodexPocError::QueueExecutionFailed { exit_code, stderr }
}

/// Builds the recommended `$CODEX_HOME/hooks.json` configuration for Dalkie hooks.
pub fn render_hooks_config(dalkie_binary: &str) -> Result<Value, CodexPocError> {
    let trimmed = dalkie_binary.trim();
    if trimmed.is_empty() {
        return Err(CodexPocError::InvalidArgument(
            "dalkie_binary must not be empty",
        ));
    }
    let quoted_binary = shell_escape(trimmed);
    let command = format!("{quoted_binary} hook --agent codex");
    let entry = || {
        json!([
            {
                "hooks": [
                    {
                        "type": "command",
                        "command": command,
                        "timeout": DEFAULT_HOOK_TIMEOUT_SECS
                    }
                ]
            }
        ])
    };

    Ok(json!({
        "hooks": {
            "SessionStart": entry(),
            "SessionEnd": entry(),
            "UserPromptSubmit": entry(),
            "PreToolUse": entry(),
            "PostToolUse": entry(),
            "PermissionRequest": entry(),
            "Stop": entry(),
            "Interrupt": entry()
        }
    }))
}

/// Formats a shell-safe single argument token for diagnostic commands and hook configs.
pub fn shell_escape(arg: &str) -> String {
    if !arg.is_empty()
        && arg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b':'))
    {
        return arg.to_owned();
    }
    format!("'{}'", arg.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_session_start_and_stop_payloads() {
        let start_json = r#"{
            "session_id": "019e348f-46a3-7941-8841-1341a95d05c3",
            "transcript_path": "/tmp/rollout.jsonl",
            "cwd": "/Users/dev/project-a",
            "hook_event_name": "SessionStart",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "source": "startup"
        }"#;
        let start = parse_hook_payload(start_json).expect("valid SessionStart payload");
        assert_eq!(start.hook_event_name, CodexHookEvent::SessionStart);
        assert_eq!(start.source.as_deref(), Some("startup"));
        assert_eq!(start.cwd, "/Users/dev/project-a");

        let stop_json = r#"{
            "session_id": "019e348f-46a3-7941-8841-1341a95d05c3",
            "turn_id": "turn-42",
            "transcript_path": null,
            "cwd": "/Users/dev/project-a",
            "hook_event_name": "Stop",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "stop_hook_active": false,
            "last_assistant_message": "2 of 42 tests failed."
        }"#;
        let stop = parse_hook_payload(stop_json).expect("valid Stop payload");
        assert_eq!(stop.hook_event_name, CodexHookEvent::Stop);
        assert_eq!(stop.turn_id.as_deref(), Some("turn-42"));
        assert_eq!(
            stop.last_assistant_message.as_deref(),
            Some("2 of 42 tests failed.")
        );
    }

    #[test]
    fn rejects_blank_session_id() {
        let invalid = r#"{
            "session_id": "   ",
            "cwd": "/tmp",
            "hook_event_name": "SessionStart"
        }"#;
        let err = parse_hook_payload(invalid).expect_err("blank session_id must fail");
        assert!(matches!(err, CodexPocError::InvalidArgument(_)));
    }

    #[test]
    fn builds_queue_args_with_optional_resume() {
        let req = QueueRequest::new("thread-a", "re-run failed tests", true)
            .expect("valid queue request");
        assert_eq!(
            req.args(),
            vec![
                "queue",
                "--thread",
                "thread-a",
                "--message",
                "re-run failed tests",
                "--resume",
            ]
        );

        let no_resume = QueueRequest::new("thread-b", "status", false)
            .expect("valid queue request without resume");
        assert_eq!(
            no_resume.args(),
            vec!["queue", "--thread", "thread-b", "--message", "status"]
        );
    }

    #[test]
    fn rejects_empty_queue_arguments() {
        assert!(matches!(
            QueueRequest::new("", "hello", true),
            Err(CodexPocError::InvalidArgument(_))
        ));
        assert!(matches!(
            QueueRequest::new("thread-a", "   ", true),
            Err(CodexPocError::InvalidArgument(_))
        ));
    }

    #[test]
    fn classifies_missing_rollout_error_as_session_not_found() {
        let stderr = "Error: failed to queue session message: thread/queue/add failed: \
                      failed to read thread: invalid thread-store request: \
                      no rollout found for thread id 00000000-0000-0000-0000-000000000000 (code -32603)"
            .to_owned();
        let err = classify_queue_failure("00000000-0000-0000-0000-000000000000", Some(1), stderr);
        assert!(matches!(
            err,
            CodexPocError::SessionNotFound { ref thread_id }
                if thread_id == "00000000-0000-0000-0000-000000000000"
        ));
    }

    #[test]
    fn classifies_other_queue_failures() {
        let err = classify_queue_failure("thread-a", Some(1), "socket unreachable".to_owned());
        assert!(matches!(
            err,
            CodexPocError::QueueExecutionFailed {
                exit_code: Some(1),
                ..
            }
        ));
    }

    #[test]
    fn renders_all_expected_codex_hook_events() {
        let config = render_hooks_config("dalkie").expect("valid hook config");
        let hooks = config["hooks"].as_object().expect("hooks object");
        for event in [
            "SessionStart",
            "SessionEnd",
            "UserPromptSubmit",
            "PreToolUse",
            "PostToolUse",
            "PermissionRequest",
            "Stop",
            "Interrupt",
        ] {
            assert!(hooks.contains_key(event), "missing hook event {event}");
        }
    }

    #[test]
    fn quotes_binary_paths_containing_spaces_in_hook_config() {
        let config =
            render_hooks_config("/Applications/My Tools/dalkie").expect("quoted hook config");
        let cmd = config["hooks"]["SessionStart"][0]["hooks"][0]["command"]
            .as_str()
            .expect("command string");
        assert_eq!(cmd, "'/Applications/My Tools/dalkie' hook --agent codex");
        assert!(matches!(
            render_hooks_config("   "),
            Err(CodexPocError::InvalidArgument(_))
        ));
    }
}
