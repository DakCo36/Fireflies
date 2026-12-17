# Dalkie

Bridge local coding agent sessions (starting with Codex CLI) to per-machine Matrix Spaces and per-session private E2EE Rooms.

## Status

- `DAK-268`: Codex bidirectional integration PoC and Rust CLI bootstrap. See [docs/codex-integration-poc.md](./docs/codex-integration-poc.md).

## Commands

```bash
# Parse a Codex hook JSON payload from stdin
cargo run -- poc parse-hook < payload.json

# Print the recommended Codex hooks.json snippet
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
