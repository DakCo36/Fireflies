//! Codex CLI adapter implementing hook ingestion, `codex queue --resume` delivery,
//! and offline rollout-session discovery.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use dalkie_core::codex_hooks::default_codex_home;
use dalkie_core::codex_poc::{
    CodexHookEvent, CodexPocError, QueueRequest, classify_queue_failure, parse_hook_payload,
};
use dalkie_core::domain::{AgentEvent, AgentEventKind, AgentKind, SessionState};
use dalkie_core::ports::{AdapterError, AgentAdapter, BoxFuture, DiscoveredSession};
use serde_json::Value;
use tokio::process::Command;
use tokio::time::timeout;

const DEFAULT_CODEX_BINARY: &str = "codex";
const DEFAULT_DELIVERY_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_MAX_DISCOVERED_SESSIONS: usize = 64;
const MAX_ROLLOUT_SCAN_DEPTH: usize = 6;
const MAX_ROLLOUT_HEADER_BYTES: u64 = 64 * 1024;

/// Concrete [`AgentAdapter`] for OpenAI Codex CLI (`hooks.json` + `codex queue --resume`).
#[derive(Debug, Clone)]
pub struct CodexAdapter {
    binary: String,
    codex_home: PathBuf,
    resume_on_queue: bool,
    delivery_timeout: Duration,
    max_discovered_sessions: usize,
}

impl Default for CodexAdapter {
    fn default() -> Self {
        Self::new(DEFAULT_CODEX_BINARY, default_codex_home())
    }
}

impl CodexAdapter {
    /// Creates a Codex adapter targeting a specific executable and `$CODEX_HOME` directory.
    pub fn new(binary: impl Into<String>, codex_home: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
            codex_home: codex_home.into(),
            resume_on_queue: true,
            delivery_timeout: DEFAULT_DELIVERY_TIMEOUT,
            max_discovered_sessions: DEFAULT_MAX_DISCOVERED_SESSIONS,
        }
    }

    /// Configures whether `--resume` is passed when queueing follow-up prompts.
    pub fn with_resume(mut self, resume: bool) -> Self {
        self.resume_on_queue = resume;
        self
    }

    /// Overrides the timeout applied when spawning `codex queue`.
    pub fn with_delivery_timeout(mut self, timeout: Duration) -> Self {
        self.delivery_timeout = timeout;
        self
    }

    /// Overrides the maximum number of recent sessions returned by [`Self::discover_sessions`].
    pub fn with_max_discovered_sessions(mut self, max_sessions: usize) -> Self {
        self.max_discovered_sessions = max_sessions;
        self
    }

    /// Returns the configured `$CODEX_HOME` directory.
    pub fn codex_home(&self) -> &Path {
        &self.codex_home
    }
}

impl AgentAdapter for CodexAdapter {
    fn agent(&self) -> AgentKind {
        AgentKind::Codex
    }

    fn parse_hook(&self, raw_payload: &str, now_ms: u64) -> Result<AgentEvent, AdapterError> {
        let parsed =
            parse_hook_payload(raw_payload).map_err(|err| AdapterError::InvalidPayload {
                agent: AgentKind::Codex,
                reason: err.to_string(),
            })?;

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
            occurred_at_ms: now_ms,
        })
    }

    fn deliver_prompt<'a>(
        &'a self,
        session_id: &'a str,
        prompt: &'a str,
    ) -> BoxFuture<'a, Result<(), AdapterError>> {
        Box::pin(async move {
            let mut request =
                QueueRequest::new(session_id, prompt, self.resume_on_queue).map_err(|err| {
                    AdapterError::DeliveryFailed {
                        agent: AgentKind::Codex,
                        session_id: session_id.to_owned(),
                        reason: err.to_string(),
                    }
                })?;
            request.binary = self.binary.clone();

            let mut command = Command::new(&request.binary);
            command.args(request.args());
            command.env("CODEX_HOME", &self.codex_home);
            command.kill_on_drop(true);

            let output = timeout(self.delivery_timeout, command.output())
                .await
                .map_err(|_| AdapterError::DeliveryFailed {
                    agent: AgentKind::Codex,
                    session_id: session_id.to_owned(),
                    reason: format!("codex queue timed out after {:?}", self.delivery_timeout),
                })?
                .map_err(|source| AdapterError::DeliveryFailed {
                    agent: AgentKind::Codex,
                    session_id: session_id.to_owned(),
                    reason: format!("failed to execute `{}`: {source}", request.binary),
                })?;

            if output.status.success() {
                return Ok(());
            }

            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            match classify_queue_failure(session_id, output.status.code(), stderr) {
                CodexPocError::SessionNotFound { thread_id } => {
                    Err(AdapterError::SessionNotFound {
                        agent: AgentKind::Codex,
                        session_id: thread_id,
                    })
                }
                other => Err(AdapterError::DeliveryFailed {
                    agent: AgentKind::Codex,
                    session_id: session_id.to_owned(),
                    reason: other.to_string(),
                }),
            }
        })
    }

    fn discover_sessions(&self) -> Result<Vec<DiscoveredSession>, AdapterError> {
        let sessions_root = self.codex_home.join("sessions");
        if !sessions_root.is_dir() {
            return Ok(Vec::new());
        }

        let mut rollout_files = Vec::new();
        collect_rollout_files(&sessions_root, 0, &mut rollout_files).map_err(|err| {
            AdapterError::DeliveryFailed {
                agent: AgentKind::Codex,
                session_id: String::new(),
                reason: format!(
                    "failed to scan Codex sessions at `{}`: {err}",
                    sessions_root.display()
                ),
            }
        })?;

        let mut candidates = Vec::new();
        for path in rollout_files {
            let Some(session_id) = extract_session_id_from_rollout_path(&path) else {
                continue;
            };
            let updated_at_ms = file_mtime_ms(&path).unwrap_or(0);
            candidates.push((path, session_id, updated_at_ms));
        }

        candidates.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
        candidates.truncate(self.max_discovered_sessions);

        let discovered = candidates
            .into_iter()
            .map(|(path, session_id, updated_at_ms)| DiscoveredSession {
                agent: AgentKind::Codex,
                session_id,
                cwd: extract_cwd_from_plain_rollout(&path).unwrap_or_default(),
                status: SessionState::Idle,
                updated_at_ms,
            })
            .collect();
        Ok(discovered)
    }
}

/// Extracts the trailing UUID from a Codex rollout filename such as
/// `rollout-2026-05-17T15-11-05-019e348f-46a3-7941-8841-1341a95d05c3.jsonl(.zst)`.
pub fn extract_session_id_from_rollout_path(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let stem = name
        .strip_suffix(".jsonl.zst")
        .or_else(|| name.strip_suffix(".jsonl"))?;
    let rest = stem.strip_prefix("rollout-")?;
    if rest.len() < 36 {
        return None;
    }
    let candidate = rest.get(rest.len() - 36..)?;
    if is_uuid_like(candidate) {
        Some(candidate.to_owned())
    } else {
        None
    }
}

fn is_uuid_like(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (idx, &b) in bytes.iter().enumerate() {
        let expect_dash = matches!(idx, 8 | 13 | 18 | 23);
        if expect_dash {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn collect_rollout_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) -> io::Result<()> {
    if depth >= MAX_ROLLOUT_SCAN_DEPTH {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            let _ = collect_rollout_files(&path, depth + 1, out);
        } else if file_type.is_file()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| {
                    name.starts_with("rollout-")
                        && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"))
                })
        {
            out.push(path);
        }
    }
    Ok(())
}

fn file_mtime_ms(path: &Path) -> Option<u64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let duration = modified.duration_since(UNIX_EPOCH).ok()?;
    u64::try_from(duration.as_millis()).ok()
}

fn extract_cwd_from_plain_rollout(path: &Path) -> Option<String> {
    if !path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".jsonl"))
    {
        return None;
    }
    let file = File::open(path).ok()?;
    let reader = BufReader::new(file.take(MAX_ROLLOUT_HEADER_BYTES));
    for line in reader.lines().take(5).flatten() {
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(cwd) = value
            .get("cwd")
            .or_else(|| value.pointer("/payload/cwd"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            return Some(cwd.to_owned());
        }
    }
    None
}
