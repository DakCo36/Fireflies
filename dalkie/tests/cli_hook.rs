use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn hook_command_exits_zero_with_empty_stdout_for_valid_and_invalid_payloads() {
    let bin = env!("CARGO_BIN_EXE_dalkie");
    let valid_payload = r#"{
        "session_id": "019e348f-46a3-7941-8841-1341a95d05c3",
        "cwd": "/tmp/project",
        "hook_event_name": "SessionStart",
        "source": "startup"
    }"#;

    for payload in [valid_payload, "{not valid json", ""] {
        let mut child = Command::new(bin)
            .args(["hook", "--agent", "codex"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn dalkie hook");
        child
            .stdin
            .as_mut()
            .expect("stdin pipe")
            .write_all(payload.as_bytes())
            .expect("write hook stdin");
        let output = child.wait_with_output().expect("wait for dalkie hook");
        assert!(
            output.status.success(),
            "hook must fail-open with exit 0, got {:?}",
            output.status
        );
        assert!(
            output.stdout.is_empty(),
            "hook stdout must stay empty, got {:?}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}
