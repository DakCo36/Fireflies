# Dalkie

Bridge local coding agent sessions (starting with Codex CLI) to per-machine Matrix Spaces and per-session private E2EE Rooms.

## Status

- `DAK-268`: Codex bidirectional integration PoC and Rust CLI bootstrap. See [docs/codex-integration-poc.md](./docs/codex-integration-poc.md).

## Commands

```bash
# Receive a Codex lifecycle hook event on stdin (fail-open, empty stdout, exit 0)
cargo run -- hook --agent codex < payload.json

# Parse a Codex hook JSON payload from stdin
cargo run -- poc parse-hook < payload.json

# Print the Codex hooks.json configuration (daemon IPC forwarding lands in DAK-270)
cargo run -- poc hook-config

# Inspect or run a targeted codex queue command
cargo run -- poc queue-check --thread <SESSION_UUID> --message "re-run failed tests" --dry-run
```

## Verification

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```
