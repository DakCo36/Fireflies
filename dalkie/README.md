# Dalkie

Bridge local coding agent sessions (starting with Codex CLI) to per-machine Matrix Spaces and per-session private E2EE Rooms.

## Status

- `DAK-268`: Codex bidirectional integration PoC and Rust CLI bootstrap. See [docs/codex-integration-poc.md](./docs/codex-integration-poc.md).
- `DAK-270`: Local daemon core, TOML configuration, Unix domain socket IPC, and single-writer JSON atomic `SessionStore`.

## Configuration (`~/.config/dalkie/config.toml`)

```toml
machine_id = "macbook-pro"
# socket_path = "/path/to/dalkie.sock"
# store_path = "/path/to/state.json"
max_processed_events = 4096
stale_request_ttl_secs = 300

[matrix]
homeserver_url = "https://matrix.example.com"
user_id = "@dalkie:example.com"
allowed_users = ["@you:example.com"]
```

## Commands

```bash
# Start the local Dalkie daemon
cargo run -- daemon

# Query daemon liveness and tracked sessions
cargo run -- status

# Forward a Codex lifecycle hook event from stdin (fail-open, empty stdout, exit 0)
cargo run -- hook --agent codex < payload.json

# PoC helpers
cargo run -- poc parse-hook < payload.json
cargo run -- poc hook-config
cargo run -- poc queue-check --thread <SESSION_UUID> --message "re-run failed tests" --dry-run
```

## Verification

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```
