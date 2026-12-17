//! Shared Codex `$CODEX_HOME` path resolution and non-destructive `hooks.json` installation.

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value, json};

use crate::codex_poc::{CodexPocError, shell_escape};

const DEFAULT_HOOK_TIMEOUT_SECS: u64 = 5;
const HOOK_EVENTS: [&str; 8] = [
    "SessionStart",
    "SessionEnd",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PermissionRequest",
    "Stop",
    "Interrupt",
];
static HOOK_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Resolves the default `$CODEX_HOME` directory (`$CODEX_HOME` or `$HOME/.codex`).
pub fn default_codex_home() -> PathBuf {
    if let Some(codex_home) = env::var_os("CODEX_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return codex_home;
    }
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join(".codex")
}

/// Merges Dalkie hook entries into an existing Codex `hooks.json` JSON value without removing
/// unrelated user hooks or duplicating existing Dalkie commands.
pub fn merge_dalkie_hooks(existing: Value, dalkie_binary: &str) -> Result<Value, CodexPocError> {
    let trimmed = dalkie_binary.trim();
    if trimmed.is_empty() {
        return Err(CodexPocError::InvalidArgument(
            "dalkie_binary must not be empty",
        ));
    }
    let command = format!("{} hook --agent codex", shell_escape(trimmed));

    let mut root = match existing {
        Value::Object(map) => map,
        Value::Null => Map::new(),
        _ => {
            return Err(CodexPocError::InvalidArgument(
                "existing hooks.json root must be a JSON object",
            ));
        }
    };

    let hooks_value = root
        .entry("hooks".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    let hooks_map = hooks_value.as_object_mut().ok_or({
        CodexPocError::InvalidArgument("hooks.json `hooks` field must be a JSON object")
    })?;

    for event in HOOK_EVENTS {
        let groups_value = hooks_map
            .entry(event.to_owned())
            .or_insert_with(|| Value::Array(Vec::new()));
        let groups = groups_value.as_array_mut().ok_or({
            CodexPocError::InvalidArgument("hooks.json event entry must be a JSON array")
        })?;

        groups.retain_mut(|group| {
            if is_unrestricted_matcher(group) {
                return true;
            }
            let Some(handlers) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let before = handlers.len();
            handlers.retain(|handler| {
                handler.get("command").and_then(Value::as_str) != Some(command.as_str())
            });
            handlers.len() == before || !handlers.is_empty()
        });

        let already_installed = groups.iter().any(|group| {
            is_unrestricted_matcher(group)
                && group
                    .get("hooks")
                    .and_then(Value::as_array)
                    .is_some_and(|handlers| {
                        handlers.iter().any(|handler| {
                            handler.get("command").and_then(Value::as_str) == Some(command.as_str())
                        })
                    })
        });

        if !already_installed {
            groups.push(json!({
                "hooks": [
                    {
                        "type": "command",
                        "command": command,
                        "timeout": DEFAULT_HOOK_TIMEOUT_SECS
                    }
                ]
            }));
        }
    }

    Ok(Value::Object(root))
}

fn is_unrestricted_matcher(group: &Value) -> bool {
    match group.get("matcher") {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            trimmed.is_empty() || trimmed == "*"
        }
        Some(_) => false,
    }
}

/// Atomically installs or updates Dalkie hooks inside `<codex_home>/hooks.json`.
pub fn install_hooks_file(codex_home: &Path, dalkie_binary: &str) -> Result<PathBuf, io::Error> {
    let hooks_path = codex_home.join("hooks.json");
    let existing = match fs::read_to_string(&hooks_path) {
        Ok(raw) => serde_json::from_str::<Value>(&raw)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => Value::Null,
        Err(err) => return Err(err),
    };

    let merged = merge_dalkie_hooks(existing, dalkie_binary)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err.to_string()))?;
    let serialized = serde_json::to_vec_pretty(&merged)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

    fs::create_dir_all(codex_home)?;
    let seq = HOOK_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = codex_home.join(format!(".hooks.json.{}.{}.tmp", std::process::id(), seq));

    let write_res = (|| -> io::Result<()> {
        let mut file = create_private_file(&tmp_path)?;
        file.write_all(&serialized)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&tmp_path, &hooks_path)?;
        if let Ok(dir) = File::open(codex_home) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(hooks_path)
}

#[cfg(unix)]
fn create_private_file(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;

    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn create_private_file(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}
