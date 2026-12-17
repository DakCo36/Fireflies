use std::sync::Arc;
use std::time::Duration;

use dalkie_core::config::Config;
use dalkie_core::domain::{AgentEvent, AgentEventKind, AgentKind, SessionKey, SessionState};
use dalkied::adapters::AdapterRegistry;
use dalkied::daemon::DaemonCore;
use dalkied::matrix::fake::FakeMessenger;
use dalkied::store::{JsonSessionStore, SessionStore};
use tempfile::tempdir;

fn event(
    session_id: &str,
    kind: AgentEventKind,
    turn_id: Option<&str>,
    tool_name: Option<&str>,
    summary: Option<&str>,
    ts: u64,
) -> AgentEvent {
    AgentEvent {
        agent: AgentKind::Codex,
        session_id: session_id.to_owned(),
        cwd: "/Users/dev/payments".to_owned(),
        kind,
        turn_id: turn_id.map(ToOwned::to_owned),
        summary: summary.map(ToOwned::to_owned),
        tool_name: tool_name.map(ToOwned::to_owned),
        occurred_at_ms: ts,
    }
}

#[tokio::test]
async fn updates_single_progress_message_and_emits_terminal_alert_once_per_turn() {
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();

    let core = DaemonCore::with_adapters(config, store, Arc::new(AdapterRegistry::new()))
        .with_messenger(Arc::clone(&messenger) as _);

    core.process_event_sync(event(
        "sess-1",
        AgentEventKind::SessionStart,
        None,
        None,
        None,
        10,
    ))
    .await
    .expect("session start");

    let start_out = core
        .process_event_sync(event(
            "sess-1",
            AgentEventKind::TurnStarted,
            Some("turn-1"),
            None,
            None,
            20,
        ))
        .await
        .expect("turn started")
        .expect("outcome");
    assert!(!start_out.edited_progress_message);
    assert!(!start_out.sent_terminal_alert);

    let tool_start = core
        .process_event_sync(event(
            "sess-1",
            AgentEventKind::ToolStarted,
            Some("turn-1"),
            Some("cargo test"),
            None,
            30,
        ))
        .await
        .expect("tool started")
        .expect("outcome");
    assert!(tool_start.edited_progress_message);
    assert!(!tool_start.sent_terminal_alert);

    let tool_done = core
        .process_event_sync(event(
            "sess-1",
            AgentEventKind::ToolFinished,
            Some("turn-1"),
            Some("cargo test"),
            None,
            40,
        ))
        .await
        .expect("tool finished")
        .expect("outcome");
    assert!(tool_done.edited_progress_message);
    assert!(!tool_done.sent_terminal_alert);

    let completed = core
        .process_event_sync(event(
            "sess-1",
            AgentEventKind::TurnCompleted,
            Some("turn-1"),
            None,
            Some("40/42 tests passed, 2 retry tests failed."),
            50,
        ))
        .await
        .expect("turn completed")
        .expect("outcome");
    assert!(completed.edited_progress_message);
    assert!(completed.sent_terminal_alert);

    let typing_before_dup = messenger.typing_history().len();
    let duplicate = core
        .process_event_sync(event(
            "sess-1",
            AgentEventKind::TurnCompleted,
            Some("turn-1"),
            None,
            Some("duplicate stop hook"),
            51,
        ))
        .await
        .expect("duplicate turn completed")
        .expect("outcome");
    assert!(!duplicate.sent_terminal_alert);
    assert_eq!(
        messenger.typing_history().len(),
        typing_before_dup,
        "duplicate terminal replay must not emit extra typing changes"
    );

    let messages = messenger.messages();
    let new_messages: Vec<_> = messages
        .iter()
        .filter(|m| m.replaces_event_id.is_none())
        .collect();
    let edits: Vec<_> = messages
        .iter()
        .filter(|m| m.replaces_event_id.is_some())
        .collect();

    assert_eq!(new_messages.len(), 2);
    assert_eq!(edits.len(), 3);
    let progress_id = &new_messages[0].event_id;
    assert!(
        edits
            .iter()
            .all(|e| e.replaces_event_id.as_deref() == Some(progress_id.as_str()))
    );
    assert!(new_messages[1].body.contains("[완료]"));
    assert!(
        new_messages[1]
            .body
            .contains("40/42 tests passed, 2 retry tests failed.")
    );

    let typing = messenger.typing_history();
    assert_eq!(typing.first().map(|(_, t)| *t), Some(true));
    assert_eq!(typing.last().map(|(_, t)| *t), Some(false));
}

#[tokio::test]
async fn distinguishes_approval_wait_failure_and_interruption_alerts() {
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();

    let core = DaemonCore::with_adapters(config, store, Arc::new(AdapterRegistry::new()))
        .with_messenger(Arc::clone(&messenger) as _);

    let approval = core
        .process_event_sync(event(
            "sess-2",
            AgentEventKind::ApprovalRequested,
            Some("turn-a"),
            Some("shell"),
            None,
            10,
        ))
        .await
        .expect("approval")
        .expect("outcome");
    assert!(approval.sent_approval_alert);
    assert!(!approval.sent_terminal_alert);

    let failed = core
        .process_event_sync(event(
            "sess-2",
            AgentEventKind::TurnFailed,
            Some("turn-a"),
            None,
            Some("cargo test exited with code 101"),
            20,
        ))
        .await
        .expect("failed")
        .expect("outcome");
    assert!(failed.sent_terminal_alert);

    core.process_event_sync(event(
        "sess-2",
        AgentEventKind::TurnStarted,
        Some("turn-b"),
        None,
        None,
        25,
    ))
    .await
    .expect("turn b start");

    let interrupted = core
        .process_event_sync(event(
            "sess-2",
            AgentEventKind::TurnInterrupted,
            Some("turn-b"),
            None,
            Some("User cancelled turn"),
            30,
        ))
        .await
        .expect("interrupted")
        .expect("outcome");
    assert!(interrupted.sent_terminal_alert);

    let replay_turn_a = core
        .process_event_sync(event(
            "sess-2",
            AgentEventKind::TurnFailed,
            Some("turn-a"),
            None,
            Some("late replay of turn-a after turn-b finished"),
            40,
        ))
        .await
        .expect("replay turn a")
        .expect("outcome");
    assert!(
        !replay_turn_a.sent_terminal_alert,
        "replay of turn A after turn B completed must be suppressed"
    );

    let bodies: Vec<String> = messenger
        .messages()
        .into_iter()
        .filter(|m| m.replaces_event_id.is_none())
        .map(|m| m.body)
        .collect();
    assert!(bodies[0].contains("[승인 대기]") && bodies[0].contains("로컬 터미널"));
    assert!(bodies[1].contains("[실패]"));
    assert!(bodies[2].contains("[진행]"));
    assert!(bodies[3].contains("[중단]"));
    assert_eq!(bodies.len(), 4);
}

#[tokio::test]
async fn retains_pending_terminal_alert_across_disconnect_and_next_turn_and_handles_idless_turns() {
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();

    let core = DaemonCore::with_adapters(
        config,
        Arc::clone(&store) as _,
        Arc::new(AdapterRegistry::new()),
    )
    .with_messenger(Arc::clone(&messenger) as _);

    core.process_event_sync(event(
        "sess-outbox",
        AgentEventKind::TurnStarted,
        None,
        None,
        None,
        10,
    ))
    .await
    .expect("start idless turn 1");

    messenger.set_disconnected(true);
    assert!(
        core.process_event_sync(event(
            "sess-outbox",
            AgentEventKind::TurnCompleted,
            None,
            None,
            Some("turn 1 finished while offline"),
            20,
        ))
        .await
        .is_err(),
        "offline completion must report send error while retaining pending alert"
    );

    let key = SessionKey::new("laptop", AgentKind::Codex, "sess-outbox");
    let after_offline = store.get_session(&key).expect("get").expect("exists");
    assert_eq!(after_offline.progress_event_id, None);
    assert_eq!(after_offline.pending_terminal_alerts.len(), 1);

    core.record_agent_event(event(
        "sess-outbox",
        AgentEventKind::TurnStarted,
        None,
        None,
        None,
        30,
    ))
    .expect("start idless turn 2 before turn 1 alert delivered");

    messenger.set_disconnected(false);
    let before_sync_typing = messenger.typing_history().len();
    let synced = core
        .notifier()
        .expect("notifier")
        .sync_reconnected_sessions(40)
        .await
        .expect("reconnect sync drains pending turn 1 alert");
    assert_eq!(synced, 1);

    let sync_typing = &messenger.typing_history()[before_sync_typing..];
    assert_eq!(
        sync_typing.last().map(|(_, t)| *t),
        Some(true),
        "delivering turn 1's pending alert must preserve turn 2's running typing state"
    );

    let after_reconnect_terminals: Vec<_> = messenger
        .messages()
        .into_iter()
        .filter(|m| m.replaces_event_id.is_none() && m.body.contains("[완료]"))
        .collect();
    assert_eq!(
        after_reconnect_terminals.len(),
        1,
        "reconnect must deliver turn 1's pending alert immediately before turn 2 finishes"
    );
    assert!(
        after_reconnect_terminals[0]
            .body
            .contains("turn 1 finished while offline")
    );

    let turn2_done = core
        .process_event_sync(event(
            "sess-outbox",
            AgentEventKind::TurnCompleted,
            None,
            None,
            Some("turn 2 done"),
            50,
        ))
        .await
        .expect("complete idless turn 2")
        .expect("outcome");
    assert!(turn2_done.sent_terminal_alert);

    let idless_replay = core
        .process_event_sync(event(
            "sess-outbox",
            AgentEventKind::TurnCompleted,
            None,
            None,
            Some("duplicate idless stop"),
            51,
        ))
        .await
        .expect("idless replay")
        .expect("outcome");
    assert!(!idless_replay.sent_terminal_alert);

    let terminal_msgs: Vec<_> = messenger
        .messages()
        .into_iter()
        .filter(|m| m.replaces_event_id.is_none() && m.body.contains("[완료]"))
        .collect();
    assert_eq!(terminal_msgs.len(), 2);
    assert!(
        terminal_msgs[0]
            .body
            .contains("turn 1 finished while offline")
    );
    assert!(terminal_msgs[1].body.contains("turn 2 done"));
}

#[tokio::test]
async fn delivers_alerts_despite_typing_or_edit_errors_and_continues_reconnect_on_partial_failure()
{
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();

    let core = DaemonCore::with_adapters(config, store, Arc::new(AdapterRegistry::new()))
        .with_messenger(Arc::clone(&messenger) as _);

    let run_out = core
        .process_event_sync(event(
            "sess-running",
            AgentEventKind::TurnStarted,
            Some("turn-r"),
            None,
            None,
            100,
        ))
        .await
        .expect("start running session")
        .expect("outcome");

    let done_out = core
        .process_event_sync(event(
            "sess-done",
            AgentEventKind::TurnStarted,
            Some("turn-d"),
            None,
            None,
            100,
        ))
        .await
        .expect("start done session")
        .expect("outcome");

    messenger.set_fail_typing(true);
    messenger.set_fail_edit(true);

    let approval = core
        .process_event_sync(event(
            "sess-done",
            AgentEventKind::ApprovalRequested,
            Some("turn-d"),
            Some("shell"),
            None,
            110,
        ))
        .await
        .expect("approval alert succeeds despite typing/edit errors")
        .expect("outcome");
    assert!(approval.sent_approval_alert);

    let terminal = core
        .process_event_sync(event(
            "sess-done",
            AgentEventKind::TurnCompleted,
            Some("turn-d"),
            None,
            Some("finished cleanly"),
            120,
        ))
        .await
        .expect("terminal alert succeeds despite typing/edit errors")
        .expect("outcome");
    assert!(terminal.sent_terminal_alert);

    messenger.set_fail_typing(false);
    messenger.set_fail_edit(false);

    let before_sync = messenger.typing_history().len();
    let synced = core
        .notifier()
        .expect("notifier")
        .sync_reconnected_sessions(200)
        .await
        .expect("sync both sessions");
    assert_eq!(synced, 2);

    let new_typing = &messenger.typing_history()[before_sync..];
    assert!(new_typing.contains(&(run_out.room_id.clone(), true)));
    assert!(new_typing.contains(&(done_out.room_id.clone(), false)));

    let before_partial = messenger.typing_history().len();
    messenger.set_room_failing(&done_out.room_id, true);
    let partial = core
        .notifier()
        .expect("notifier")
        .sync_reconnected_sessions(210)
        .await;
    assert!(
        partial.is_err(),
        "partial sync must report failing room after processing remaining rooms"
    );
    let partial_typing = &messenger.typing_history()[before_partial..];
    assert!(
        partial_typing.contains(&(run_out.room_id.clone(), true)),
        "healthy session must still synchronize when another session fails"
    );

    messenger.set_room_failing(&done_out.room_id, false);
    core.process_event_sync(event(
        "sess-stale",
        AgentEventKind::SessionStart,
        None,
        None,
        None,
        200,
    ))
    .await
    .expect("seed idle session at ts=200");
    let msgs_before_stale = messenger.messages().len();
    let typing_before_stale = messenger.typing_history().len();
    let stale_terminal = core
        .process_event_sync(event(
            "sess-stale",
            AgentEventKind::TurnCompleted,
            Some("turn-old"),
            None,
            Some("rejected stale completion"),
            100,
        ))
        .await
        .expect("stale terminal rejected cleanly")
        .expect("outcome");
    assert!(!stale_terminal.sent_terminal_alert);
    assert_eq!(messenger.messages().len(), msgs_before_stale);
    assert_eq!(messenger.typing_history().len(), typing_before_stale);
}

#[tokio::test]
async fn bounds_oversized_summaries_distinguishes_explicit_gen_id_and_retries_without_new_hooks() {
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();

    let core = DaemonCore::with_adapters(config, store, Arc::new(AdapterRegistry::new()))
        .with_messenger(Arc::clone(&messenger) as _);

    core.process_event_sync(event(
        "sess-gen",
        AgentEventKind::TurnStarted,
        Some("gen:1"),
        None,
        None,
        10,
    ))
    .await
    .expect("start explicit gen:1");

    let mismatched = core
        .process_event_sync(event(
            "sess-gen",
            AgentEventKind::TurnCompleted,
            Some("other-turn"),
            None,
            Some("wrong turn"),
            20,
        ))
        .await
        .expect("mismatched turn must be ignored")
        .expect("outcome");
    assert!(
        !mismatched.sent_terminal_alert,
        "explicit turn_id literally named `gen:1` must reject mismatched completion"
    );

    let idless_stop = core
        .process_event_sync(event(
            "sess-gen",
            AgentEventKind::TurnCompleted,
            None,
            None,
            Some("unmatched idless stop"),
            25,
        ))
        .await
        .expect("idless stop rejected against explicit turn")
        .expect("outcome");
    assert!(!idless_stop.sent_terminal_alert);

    let huge_summary = "x".repeat(96 * 1024);
    messenger.set_disconnected(true);
    assert!(
        core.process_event_sync(event(
            "sess-gen",
            AgentEventKind::TurnCompleted,
            Some("gen:1"),
            None,
            Some(&huge_summary),
            30,
        ))
        .await
        .is_err()
    );

    let status = core.handle_request(dalkie_core::ipc::IpcRequest::Status);
    let status_bytes = serde_json::to_vec(&status).expect("serialize status");
    assert!(
        status_bytes.len() < 4096,
        "status projection must omit pending alert summary payloads"
    );

    messenger.set_disconnected(false);
    let drained = core
        .notifier()
        .expect("notifier")
        .retry_pending_terminal_alerts(40)
        .await
        .expect("scheduled retry drains alert without new hook");
    assert_eq!(drained, 1);

    let final_msg = messenger
        .messages()
        .into_iter()
        .find(|m| m.replaces_event_id.is_none() && m.body.contains("[완료]"))
        .expect("terminal alert delivered");
    assert!(final_msg.body.len() < 20 * 1024);
    assert!(final_msg.body.contains("(truncated)"));
}

#[tokio::test]
async fn legacy_store_preserves_explicit_turn_id_and_daemon_schedules_retry_and_typing_refresh() {
    use dalkied::daemon::run_daemon_with_intervals;
    use std::fs;
    use std::time::Duration;
    use tokio::sync::watch;

    let dir = tempdir().expect("tempdir");
    let store_path = dir.path().join("legacy-state.json");
    let legacy_json = r#"{
        "schema_version": 1,
        "machine_spaces": {},
        "sessions": {
            "laptop::codex::legacy-sess": {
                "key": { "machine_id": "laptop", "agent": "codex", "session_id": "legacy-sess" },
                "cwd": "/Users/dev/legacy",
                "room_id": "!room-legacy:fake.local",
                "space_linked": true,
                "status": "running",
                "active_turn_id": "turn-legacy-1",
                "progress_event_id": null,
                "last_completed_turn_id": null,
                "updated_at_ms": 100
            }
        },
        "processed_events": []
    }"#;
    fs::write(&store_path, legacy_json).expect("write legacy store");

    let store = Arc::new(JsonSessionStore::open(&store_path, 64).expect("reopen legacy store"));
    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();
    config.socket_path = dir.path().join("daemon.sock");
    config.store_path = store_path;

    let core = Arc::new(
        DaemonCore::with_adapters(
            config,
            Arc::clone(&store) as _,
            Arc::new(AdapterRegistry::new()),
        )
        .with_messenger(Arc::clone(&messenger) as _),
    );

    let wrong = core
        .process_event_sync(event(
            "legacy-sess",
            AgentEventKind::TurnCompleted,
            Some("wrong-turn"),
            None,
            Some("must be rejected"),
            200,
        ))
        .await
        .expect("wrong completion ignored")
        .expect("outcome");
    assert!(!wrong.sent_terminal_alert);

    let key = SessionKey::new("laptop", AgentKind::Codex, "legacy-sess");
    let still_running = store.get_session(&key).expect("get").expect("exists");
    assert_eq!(
        still_running.active_turn_id.as_deref(),
        Some("turn-legacy-1")
    );
    assert!(still_running.pending_terminal_alerts.is_empty());

    let (tx, rx) = watch::channel(false);
    let daemon_handle = tokio::spawn(run_daemon_with_intervals(
        Arc::clone(&core),
        rx,
        Duration::from_millis(40),
        Duration::from_millis(40),
    ));

    wait_until(
        Duration::from_secs(3),
        "daemon must periodically refresh typing while turn is still running",
        || {
            messenger
                .typing_history()
                .iter()
                .filter(|(room, typing)| room == "!room-legacy:fake.local" && *typing)
                .count()
                >= 2
        },
    )
    .await;

    messenger.set_disconnected(true);
    assert!(
        core.process_event_sync(event(
            "legacy-sess",
            AgentEventKind::TurnCompleted,
            Some("turn-legacy-1"),
            None,
            Some("legacy turn completed"),
            300,
        ))
        .await
        .is_err()
    );

    messenger.set_disconnected(false);
    wait_until(
        Duration::from_secs(3),
        "run_daemon scheduled retry loop must drain pending alert without any new hook",
        || {
            messenger
                .messages()
                .into_iter()
                .any(|m| m.replaces_event_id.is_none() && m.body.contains("legacy turn completed"))
        },
    )
    .await;

    let delivered: Vec<_> = messenger
        .messages()
        .into_iter()
        .filter(|m| m.replaces_event_id.is_none() && m.body.contains("legacy turn completed"))
        .collect();
    assert_eq!(delivered.len(), 1);

    let _ = tx.send(true);
    daemon_handle
        .await
        .expect("join daemon")
        .expect("clean shutdown");
}

async fn wait_until(timeout: Duration, message: &str, mut condition: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if condition() {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "{message}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn detached_alert_delivers_at_full_capacity_and_returning_session_gets_new_generation() {
    use dalkie_core::domain::SessionRecord;

    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();

    let core = DaemonCore::with_adapters(
        config,
        Arc::clone(&store) as _,
        Arc::new(AdapterRegistry::new()),
    )
    .with_messenger(Arc::clone(&messenger) as _);

    // Offline ID-less turn completion creates an unbound completed session with a pending alert.
    messenger.set_disconnected(true);
    assert!(
        core.process_event_sync(event(
            "evicted-sess",
            AgentEventKind::TurnCompleted,
            None,
            None,
            Some("first offline completion"),
            100,
        ))
        .await
        .is_err()
    );
    let evicted_key = SessionKey::new("laptop", AgentKind::Codex, "evicted-sess");
    let first_txn = store
        .get_session(&evicted_key)
        .expect("get")
        .expect("exists")
        .pending_terminal_alerts[0]
        .txn_id
        .clone();

    // Fill all 256 session slots with active Running sessions so `evicted-sess` is evicted into
    // `detached_alerts` and ZERO session slots remain free.
    for i in 0..256 {
        let rec = SessionRecord {
            key: SessionKey::new("laptop", AgentKind::Codex, format!("running-{i}")),
            cwd: "/Users/dev/busy".to_owned(),
            room_id: None,
            space_linked: false,
            status: SessionState::Running,
            active_turn_id: Some("turn-active".to_owned()),
            active_turn_explicit: Some(true),
            active_turn_started_at_ms: 200,
            turn_generation: 1,
            event_revision: 1,
            progress_event_id: None,
            last_completed_turn_id: None,
            last_notified_turn_id: None,
            notified_turn_tokens: Vec::new(),
            pending_terminal_alerts: Vec::new(),
            updated_at_ms: 200 + i as u64,
        };
        store.upsert_session(rec).expect("fill active slot");
    }
    assert!(store.get_session(&evicted_key).expect("get").is_none());
    assert_eq!(store.list_detached_alerts().expect("detached").len(), 1);

    // Reconnect while all 256 session slots are still Running: detached alert must deliver using
    // detached room binding without requiring a free session slot or creating orphan rooms on retry.
    messenger.set_disconnected(false);
    messenger.set_fail_space_link(true);
    let notifier = core.notifier().expect("notifier");
    assert!(notifier.retry_pending_terminal_alerts(500).await.is_err());
    assert_eq!(
        messenger.rooms().len(),
        1,
        "room created once and persisted on detached alert"
    );

    // Retry after space-link recovers must reuse the persisted room binding and deliver once.
    let reused_room_id = messenger.rooms()[0].room_id.clone();
    messenger.set_fail_space_link(false);
    let drained = notifier
        .retry_pending_terminal_alerts(600)
        .await
        .expect("detached alert delivers at full capacity");
    assert_eq!(drained, 1);
    assert_eq!(
        messenger.rooms().len(),
        1,
        "retry must reuse persisted room binding instead of creating an orphan room"
    );
    let delivered_detached: Vec<_> = messenger
        .messages()
        .into_iter()
        .filter(|m| {
            m.room_id == reused_room_id
                && m.replaces_event_id.is_none()
                && m.body.contains("first offline completion")
        })
        .collect();
    assert_eq!(
        delivered_detached.len(),
        1,
        "detached retry must deliver exactly one terminal message to the reused room"
    );
    assert!(store.list_detached_alerts().expect("detached").is_empty());

    // Free one slot and re-admit `evicted-sess` for another ID-less turn offline: it must retain
    // its canonical room binding even after the detached alert was deleted, and receive a strictly
    // higher turn_generation and distinct txn_id.
    let mut idle_slot = store
        .get_session(&SessionKey::new("laptop", AgentKind::Codex, "running-0"))
        .expect("get")
        .expect("exists");
    idle_slot.status = SessionState::Idle;
    store.upsert_session(idle_slot).expect("free one slot");

    messenger.set_disconnected(true);
    assert!(
        core.process_event_sync(event(
            "evicted-sess",
            AgentEventKind::TurnCompleted,
            None,
            None,
            Some("second offline completion"),
            700,
        ))
        .await
        .is_err()
    );
    let returned = store
        .get_session(&evicted_key)
        .expect("get returned")
        .expect("re-admitted");
    assert_eq!(
        returned.room_id.as_deref(),
        Some(reused_room_id.as_str()),
        "readmitted session must reuse the canonical room binding persisted during detached delivery"
    );
    assert!(returned.space_linked);
    assert!(returned.turn_generation > 1);
    assert_ne!(returned.pending_terminal_alerts[0].txn_id, first_txn);
}

#[tokio::test]
async fn permission_denied_alerts_back_off_without_dropping_and_recover() {
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();

    let core = DaemonCore::with_adapters(
        config,
        Arc::clone(&store) as _,
        Arc::new(AdapterRegistry::new()),
    )
    .with_messenger(Arc::clone(&messenger) as _);

    let start = core
        .process_event_sync(event(
            "perm-sess",
            AgentEventKind::TurnStarted,
            Some("turn-perm-1"),
            None,
            None,
            1_000,
        ))
        .await
        .expect("start")
        .expect("outcome");
    let room_id = start.room_id;
    messenger.set_room_permission_denied(&room_id, true);

    assert!(
        core.process_event_sync(event(
            "perm-sess",
            AgentEventKind::TurnCompleted,
            Some("turn-perm-1"),
            None,
            Some("recoverable after permission fix"),
            2_000,
        ))
        .await
        .is_err()
    );

    let notifier = core.notifier().expect("notifier");
    let key = SessionKey::new("laptop", AgentKind::Codex, "perm-sess");

    // During backoff window, periodic retry does not re-hit Matrix or drop the alert.
    assert_eq!(
        notifier
            .retry_pending_terminal_alerts(3_000)
            .await
            .expect("skipped during backoff"),
        0
    );

    // Even after 6 consecutive permission failures (past MAX_PERMANENT_ALERT_FAILURES=5),
    // the alert must remain retained for recovery.
    let mut now_ms = 2_000u64;
    for _ in 0..6 {
        now_ms += 4_000_000;
        assert!(
            notifier
                .retry_pending_terminal_alerts(now_ms)
                .await
                .is_err()
        );
    }
    let still_retained = store.get_session(&key).expect("get").expect("exists");
    assert_eq!(still_retained.pending_terminal_alerts.len(), 1);
    assert_eq!(
        still_retained.pending_terminal_alerts[0].permanent_failures,
        0
    );
    assert!(still_retained.pending_terminal_alerts[0].permission_blocked_attempts >= 6);

    // Once permissions are restored, sync_reconnected_sessions delivers the alert immediately.
    messenger.set_room_permission_denied(&room_id, false);
    notifier
        .sync_reconnected_sessions(now_ms + 1)
        .await
        .expect("recovered after permission restore");
    let after_recover = store.get_session(&key).expect("get").expect("exists");
    assert!(after_recover.pending_terminal_alerts.is_empty());
    assert!(
        messenger
            .messages()
            .iter()
            .any(|m| m.body.contains("recoverable after permission fix"))
    );
}
