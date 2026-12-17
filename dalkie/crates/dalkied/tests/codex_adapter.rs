use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::Duration;

use dalkie_core::codex_hooks::install_hooks_file;
use dalkie_core::config::Config;
use dalkie_core::domain::{AgentKind, SessionKey, SessionRecord, SessionState};
use dalkie_core::ports::{AdapterError, AgentAdapter};
use dalkied::adapters::AdapterRegistry;
use dalkied::adapters::codex::{CodexAdapter, extract_session_id_from_rollout_path};
use dalkied::daemon::DaemonCore;
use dalkied::store::{JsonSessionStore, SessionStore};
use serde_json::{Value, json};
use tempfile::tempdir;

#[test]
fn extracts_uuid_from_plain_and_compressed_rollout_paths() {
    let plain = std::path::Path::new(
        "/tmp/sessions/2026/12/17/rollout-2026-12-17T10-00-00-019e348f-46a3-7941-8841-1341a95d05c3.jsonl",
    );
    let zst = std::path::Path::new(
        "/tmp/sessions/2026/12/17/rollout-2026-12-17T10-00-00-019e3539-2575-76b3-9dc3-ca8c3be063a6.jsonl.zst",
    );
    let invalid = std::path::Path::new("/tmp/sessions/notes.txt");
    let utf8_split_name = format!("rollout-é{}.jsonl", "a".repeat(35));
    let utf8_split = std::path::Path::new(&utf8_split_name);

    assert_eq!(
        extract_session_id_from_rollout_path(plain).as_deref(),
        Some("019e348f-46a3-7941-8841-1341a95d05c3")
    );
    assert_eq!(
        extract_session_id_from_rollout_path(zst).as_deref(),
        Some("019e3539-2575-76b3-9dc3-ca8c3be063a6")
    );
    assert_eq!(extract_session_id_from_rollout_path(invalid), None);
    assert_eq!(extract_session_id_from_rollout_path(utf8_split), None);
}

#[test]
fn discovers_offline_codex_sessions_and_reconciles_without_clobbering_room_id() {
    let dir = tempdir().expect("tempdir");
    let codex_home = dir.path().join("codex-home");
    let day_dir = codex_home.join("sessions/2026/12/17");
    fs::create_dir_all(&day_dir).expect("create day dir");

    let existing_id = "019e348f-46a3-7941-8841-1341a95d05c3";
    let new_id = "019e3539-2575-76b3-9dc3-ca8c3be063a6";

    fs::write(
        day_dir.join(format!("rollout-2026-12-17T10-00-00-{existing_id}.jsonl")),
        "{\"cwd\":\"/tmp/existing-project\"}\n",
    )
    .expect("write existing rollout");
    fs::write(
        day_dir.join(format!("rollout-2026-12-17T10-05-00-{new_id}.jsonl")),
        "{\"payload\":{\"cwd\":\"/tmp/new-project\"}}\n",
    )
    .expect("write new rollout");

    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    store
        .upsert_session(SessionRecord {
            key: SessionKey::new("laptop", AgentKind::Codex, existing_id),
            cwd: String::new(),
            room_id: Some("!room-existing:example.com".to_owned()),
            space_linked: true,
            status: SessionState::Running,
            active_turn_id: Some("turn-7".to_owned()),
            active_turn_explicit: Some(true),
            active_turn_started_at_ms: 1,
            turn_generation: 1,
            event_revision: 1,
            progress_event_id: None,
            last_completed_turn_id: None,
            last_notified_turn_id: None,
            notified_turn_tokens: Vec::new(),
            pending_terminal_alerts: Vec::new(),
            updated_at_ms: 1,
        })
        .expect("seed existing session");

    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();
    let mut registry = AdapterRegistry::new();
    registry.register(Arc::new(CodexAdapter::new("codex", &codex_home)));
    let core = DaemonCore::with_adapters(
        config,
        Arc::clone(&store) as Arc<dyn SessionStore>,
        Arc::new(registry),
    );

    let reconciled = core.reconcile_missed_sessions().expect("reconcile");
    assert_eq!(reconciled, 2);

    let existing = store
        .get_session(&SessionKey::new("laptop", AgentKind::Codex, existing_id))
        .expect("get existing")
        .expect("exists");
    assert_eq!(
        existing.room_id.as_deref(),
        Some("!room-existing:example.com")
    );
    assert_eq!(existing.cwd, "/tmp/existing-project");
    assert_eq!(existing.status, SessionState::Running);

    let discovered = store
        .get_session(&SessionKey::new("laptop", AgentKind::Codex, new_id))
        .expect("get new")
        .expect("new exists");
    assert_eq!(discovered.cwd, "/tmp/new-project");
    assert_eq!(discovered.room_id, None);
    assert_eq!(discovered.status, SessionState::Idle);
}

#[test]
fn installs_hooks_preserving_existing_user_entries_idempotently() {
    let dir = tempdir().expect("tempdir");
    let codex_home = dir.path().join("codex-home");
    fs::create_dir_all(&codex_home).expect("mkdir");
    fs::write(
        codex_home.join("hooks.json"),
        serde_json::to_string_pretty(&json!({
            "hooks": {
                "PreToolUse": [
                    {
                        "matcher": "exec_command",
                        "hooks": [
                            { "type": "command", "command": "echo user-exec-hook" },
                            { "type": "command", "command": "dalkie hook --agent codex" }
                        ]
                    }
                ],
                "Stop": [
                    {
                        "hooks": [
                            { "type": "command", "command": "echo user-custom-hook" }
                        ]
                    }
                ]
            }
        }))
        .expect("json"),
    )
    .expect("seed hooks.json");

    let path = install_hooks_file(&codex_home, "dalkie").expect("first install");
    install_hooks_file(&codex_home, "dalkie").expect("second idempotent install");

    let parsed: Value =
        serde_json::from_str(&fs::read_to_string(path).expect("read hooks")).expect("parse");
    let pre_tool = parsed["hooks"]["PreToolUse"]
        .as_array()
        .expect("PreToolUse array");
    assert_eq!(pre_tool.len(), 2);
    assert_eq!(pre_tool[0]["matcher"].as_str(), Some("exec_command"));
    assert_eq!(pre_tool[0]["hooks"].as_array().expect("hooks").len(), 1);
    assert_eq!(
        pre_tool[0]["hooks"][0]["command"].as_str(),
        Some("echo user-exec-hook")
    );
    assert!(pre_tool[1].get("matcher").is_none());
    assert_eq!(
        pre_tool[1]["hooks"][0]["command"].as_str(),
        Some("dalkie hook --agent codex")
    );

    let stop_entries = parsed["hooks"]["Stop"].as_array().expect("Stop array");
    assert_eq!(stop_entries.len(), 2);
    assert_eq!(
        stop_entries[0]["hooks"][0]["command"].as_str(),
        Some("echo user-custom-hook")
    );
    assert_eq!(
        stop_entries[1]["hooks"][0]["command"].as_str(),
        Some("dalkie hook --agent codex")
    );
}

#[tokio::test]
async fn delivers_prompt_and_classifies_missing_rollout_via_mock_codex_binary() {
    let dir = tempdir().expect("tempdir");
    let log_file = dir.path().join("args.log");
    let fake_codex = dir.path().join("fake-codex.sh");
    fs::write(
        &fake_codex,
        format!(
            "#!/bin/sh\n\
             if [ \"$3\" = \"missing-thread\" ]; then\n\
               echo \"Error: failed to queue session message: no rollout found for thread id missing-thread (code -32603)\" >&2\n\
               exit 1\n\
             fi\n\
             printf '%s\\n' \"$CODEX_HOME\" \"$@\" > \"{}\"\n\
             exit 0\n",
            log_file.display()
        ),
    )
    .expect("write fake codex");
    fs::set_permissions(&fake_codex, fs::Permissions::from_mode(0o755)).expect("chmod");

    let custom_home = dir.path().join("custom-codex-home");
    let adapter = CodexAdapter::new(fake_codex.to_str().expect("utf8"), &custom_home)
        .with_delivery_timeout(Duration::from_secs(5));

    adapter
        .deliver_prompt("thread-a", "rerun failed tests")
        .await
        .expect("deliver prompt ok");
    let recorded = fs::read_to_string(&log_file).expect("read args log");
    assert_eq!(
        recorded.lines().collect::<Vec<_>>(),
        vec![
            custom_home.to_str().expect("utf8"),
            "queue",
            "--thread",
            "thread-a",
            "--message",
            "rerun failed tests",
            "--resume"
        ]
    );

    let err = adapter
        .deliver_prompt("missing-thread", "hello")
        .await
        .expect_err("missing thread must map to SessionNotFound");
    assert!(matches!(
        err,
        AdapterError::SessionNotFound {
            agent: AgentKind::Codex,
            ref session_id
        } if session_id == "missing-thread"
    ));
}
