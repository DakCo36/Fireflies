use std::sync::Arc;
use std::time::Duration;

use dalkie_core::config::Config;
use dalkie_core::domain::{AgentKind, SessionState};
use dalkie_core::ipc::{IpcRequest, IpcResponse, LocalIpcClient};
use dalkied::adapters::AdapterRegistry;
use dalkied::adapters::codex::CodexAdapter;
use dalkied::daemon::{DaemonCore, run_daemon};
use dalkied::store::JsonSessionStore;
use tempfile::tempdir;
use tokio::sync::watch;

fn isolated_adapters(codex_home: &std::path::Path) -> Arc<AdapterRegistry> {
    let mut registry = AdapterRegistry::new();
    registry.register(Arc::new(CodexAdapter::new("codex", codex_home)));
    Arc::new(registry)
}

async fn wait_for_daemon(client: &LocalIpcClient) {
    for _ in 0..40 {
        if matches!(
            client.send(&IpcRequest::Ping).await,
            Ok(IpcResponse::Pong { .. })
        ) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("daemon did not become ready in time");
}

#[tokio::test]
async fn daemon_registers_sessions_idempotently_and_survives_restart() {
    let dir = tempdir().expect("tempdir");
    let socket_path = dir.path().join("dalkie.sock");
    let store_path = dir.path().join("state.json");

    let mut config = Config::default_for_host();
    config.machine_id = "test-laptop".to_owned();
    config.socket_path = socket_path.clone();
    config.store_path = store_path.clone();

    let start_payload = r#"{
        "session_id": "019e348f-46a3-7941-8841-1341a95d05c3",
        "cwd": "/tmp/payment-service",
        "hook_event_name": "SessionStart",
        "source": "startup"
    }"#;
    let stop_payload = r#"{
        "session_id": "019e348f-46a3-7941-8841-1341a95d05c3",
        "turn_id": "turn-1",
        "cwd": "/tmp/payment-service",
        "hook_event_name": "Stop",
        "stop_hook_active": false,
        "last_assistant_message": "All tests passed."
    }"#;

    {
        let store = Arc::new(
            JsonSessionStore::open(&store_path, config.max_processed_events).expect("open store"),
        );
        let core = Arc::new(DaemonCore::with_adapters(
            config.clone(),
            store,
            isolated_adapters(dir.path()),
        ));
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(run_daemon(core, rx));

        let client = LocalIpcClient::new(&socket_path);
        wait_for_daemon(&client).await;

        for payload in [start_payload, start_payload, stop_payload] {
            let response = client
                .send(&IpcRequest::HookEvent {
                    agent: AgentKind::Codex,
                    raw_payload: payload.to_owned(),
                    occurred_at_ms: None,
                })
                .await
                .expect("send hook event");
            assert_eq!(response, IpcResponse::Accepted);
        }

        let status = client
            .send(&IpcRequest::Status)
            .await
            .expect("query status");
        match status {
            IpcResponse::Status {
                machine_id,
                session_count,
                sessions,
                ..
            } => {
                assert_eq!(machine_id, "test-laptop");
                assert_eq!(session_count, 1);
                assert_eq!(sessions[0].status, SessionState::Completed);
                assert_eq!(
                    sessions[0].last_completed_turn_id.as_deref(),
                    Some("turn-1")
                );
            }
            other => panic!("unexpected status response: {other:?}"),
        }

        let _ = tx.send(true);
        handle
            .await
            .expect("join daemon")
            .expect("daemon clean shutdown");
    }

    let reopened = Arc::new(
        JsonSessionStore::open(&store_path, config.max_processed_events).expect("reopen store"),
    );
    let core = Arc::new(DaemonCore::with_adapters(
        config,
        reopened,
        isolated_adapters(dir.path()),
    ));
    let (tx, rx) = watch::channel(false);
    let handle = tokio::spawn(run_daemon(core, rx));

    let client = LocalIpcClient::new(&socket_path);
    wait_for_daemon(&client).await;

    let status = client
        .send(&IpcRequest::Status)
        .await
        .expect("query status after restart");
    match status {
        IpcResponse::Status {
            session_count,
            sessions,
            ..
        } => {
            assert_eq!(session_count, 1);
            assert_eq!(sessions[0].cwd, "/tmp/payment-service");
            assert_eq!(sessions[0].status, SessionState::Completed);
        }
        other => panic!("unexpected status after restart: {other:?}"),
    }

    let _ = tx.send(true);
    handle
        .await
        .expect("join restarted daemon")
        .expect("restarted daemon clean shutdown");
}
