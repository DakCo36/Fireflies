use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use dalkie::config::Config;
use dalkie::daemon::{DaemonCore, run_daemon};
use dalkie::domain::{AgentKind, SessionState};
use dalkie::ipc::{IpcRequest, IpcResponse, LocalIpcClient};
use dalkie::store::JsonSessionStore;
use tempfile::tempdir;
use tokio::sync::watch;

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
        let core = Arc::new(DaemonCore::new(config.clone(), store));
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(run_daemon(core, rx));

        let client = LocalIpcClient::new(&socket_path);
        wait_for_daemon(&client).await;

        for payload in [start_payload, start_payload, stop_payload] {
            let response = client
                .send(&IpcRequest::HookEvent {
                    agent: AgentKind::Codex,
                    raw_payload: payload.to_owned(),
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
    let core = Arc::new(DaemonCore::new(config, reopened));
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

#[tokio::test]
async fn cli_hook_forwards_to_running_daemon_with_empty_stdout() {
    let dir = tempdir().expect("tempdir");
    let socket_path = dir.path().join("dalkie.sock");
    let store_path = dir.path().join("state.json");

    let mut config = Config::default_for_host();
    config.machine_id = "cli-test".to_owned();
    config.socket_path = socket_path.clone();
    config.store_path = store_path.clone();

    let store = Arc::new(
        JsonSessionStore::open(&store_path, config.max_processed_events).expect("open store"),
    );
    let core = Arc::new(DaemonCore::new(config, store));
    let (tx, rx) = watch::channel(false);
    let handle = tokio::spawn(run_daemon(core, rx));

    let client = LocalIpcClient::new(&socket_path);
    wait_for_daemon(&client).await;

    let bin = env!("CARGO_BIN_EXE_dalkie");
    let payload = r#"{
        "session_id": "sess-cli-1",
        "cwd": "/tmp/repo",
        "hook_event_name": "SessionStart",
        "source": "startup"
    }"#;

    let socket_str = socket_path.to_str().expect("utf8 socket path").to_owned();
    let hook_output = tokio::task::spawn_blocking(move || {
        let mut child = Command::new(bin)
            .args(["hook", "--agent", "codex", "--socket", &socket_str])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn dalkie hook");
        child
            .stdin
            .as_mut()
            .expect("stdin")
            .write_all(payload.as_bytes())
            .expect("write payload");
        child.wait_with_output().expect("wait hook")
    })
    .await
    .expect("join blocking hook");

    assert!(hook_output.status.success());
    assert!(hook_output.stdout.is_empty());

    let status = client.send(&IpcRequest::Status).await.expect("status");
    assert!(matches!(
        status,
        IpcResponse::Status {
            session_count: 1,
            ..
        }
    ));

    let _ = tx.send(true);
    handle
        .await
        .expect("join daemon")
        .expect("daemon clean shutdown");
}
