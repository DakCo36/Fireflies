use std::sync::Arc;

use dalkie_core::config::Config;
use dalkie_core::domain::{AgentEvent, AgentEventKind, AgentKind};
use dalkied::adapters::AdapterRegistry;
use dalkied::daemon::DaemonCore;
use dalkied::matrix::fake::FakeMessenger;
use dalkied::store::JsonSessionStore;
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
}

#[tokio::test]
async fn ignores_delayed_turn_events_and_reconciles_reconnected_sessions() {
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(JsonSessionStore::open(dir.path().join("state.json"), 64).expect("store"));
    let messenger = Arc::new(FakeMessenger::new(vec!["@wonjae:example.com".to_owned()]));
    let mut config = Config::default_for_host();
    config.machine_id = "laptop".to_owned();

    let core = DaemonCore::with_adapters(config, store, Arc::new(AdapterRegistry::new()))
        .with_messenger(Arc::clone(&messenger) as _);

    core.process_event_sync(event(
        "sess-3",
        AgentEventKind::TurnStarted,
        Some("turn-new"),
        None,
        None,
        200,
    ))
    .await
    .expect("start new turn");

    let delayed_complete = core
        .process_event_sync(event(
            "sess-3",
            AgentEventKind::TurnCompleted,
            Some("turn-old"),
            None,
            Some("stale completion"),
            100,
        ))
        .await
        .expect("delayed complete")
        .expect("outcome");
    assert!(!delayed_complete.sent_terminal_alert);
    assert_eq!(
        messenger.typing_history().last().map(|(_, t)| *t),
        Some(true)
    );

    let synced = core
        .notifier()
        .expect("notifier")
        .sync_reconnected_sessions(250)
        .await
        .expect("sync reconnected");
    assert_eq!(synced, 1);
    assert_eq!(
        messenger.typing_history().last().map(|(_, t)| *t),
        Some(true)
    );

    core.process_event_sync(event(
        "sess-3",
        AgentEventKind::TurnCompleted,
        Some("turn-new"),
        None,
        Some("done"),
        300,
    ))
    .await
    .expect("complete new turn");

    let stale_start = core
        .process_event_sync(event(
            "sess-3",
            AgentEventKind::TurnStarted,
            Some("turn-ancient"),
            None,
            None,
            50,
        ))
        .await
        .expect("stale start")
        .expect("outcome");
    assert!(!stale_start.edited_progress_message);
    assert_eq!(
        messenger.typing_history().last().map(|(_, t)| *t),
        Some(false)
    );
}
