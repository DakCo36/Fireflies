# Dalkie

Bridge local coding agent sessions (starting with Codex CLI) to per-machine Matrix Spaces and per-session private E2EE Rooms.

## Workspace Architecture

- `crates/dalkie-core`: Shared domain models, TOML config loader, Unix domain socket IPC protocol, boundary traits (`AgentAdapter`, `Messenger`), and Codex hook/config helpers.
- `crates/dalkie`: Lightweight CLI and hook forwarder binary (`dalkie`) — no Matrix SDK or SQLite dependencies so Codex hooks start fast and fail open.
- `crates/dalkied`: Resident local daemon binary (`dalkied`) — owns the single-writer session store, agent adapters (`CodexAdapter`), and Matrix E2EE integration.

## Status

- `DAK-268`: Codex bidirectional integration PoC. See [docs/codex-integration-poc.md](./docs/codex-integration-poc.md).
- `DAK-270`: Daemon core, TOML configuration, Unix domain socket IPC, and single-writer atomic JSON `SessionStore`.
- `DAK-271`: 3-crate `dalkie` / `dalkied` workspace split, `AdapterRegistry`, `CodexAdapter` (hook parsing, `codex queue --resume` delivery, startup offline-session reconciliation), and `dalkie codex install-hooks`.
- `DAK-272`: `MatrixMessenger` (`matrix-sdk 0.20` E2EE + persistent SQLite crypto store, `0600` session restoration, per-machine Space, per-session E2EE Room — linked only into `dalkied`), `RoomProvisioner`, and `FakeMessenger`.
- `DAK-273`: `NotificationCoordinator` in `dalkied` (typing indicator lifecycle, single-message progress edits, approval-required notices, exactly-once terminal alerts, and reconnect sync).
- `DAK-274`: `InboundDispatcher` and `MatrixMessenger::run_inbound_sync` in `dalkied` (E2EE decryption, verified crypto/device trust, allowlist, TTL/clock-skew, `machine_id`, and `event_id` deduplication gates with exact session delivery and failure notices).

## Configuration (`~/.config/dalkie/config.toml`)

```toml
machine_id = "macbook-pro"
# socket_path = "/abs/path/to/dalkie.sock"
# store_path = "/abs/path/to/state.json"
max_processed_events = 4096
stale_request_ttl_secs = 300

[matrix]
homeserver_url = "https://matrix.example.com"
user_id = "@dalkie:example.com"
allowed_users = ["@you:example.com"]
```

## Commands

```bash
# Start the resident local daemon
cargo run -p dalkied

# Query daemon liveness and tracked sessions
cargo run -p dalkie -- status

# Install Dalkie hooks into $CODEX_HOME/hooks.json (non-destructive merge)
cargo run -p dalkie -- codex install-hooks --dry-run

# Forward a Codex lifecycle hook event from stdin (fail-open, empty stdout, exit 0)
cargo run -p dalkie -- hook --agent codex < payload.json
```

## Verification

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
