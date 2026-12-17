# Codex Bidirectional Integration PoC (`DAK-268`)

## Context

Dalkie's first release requires two simultaneous Codex CLI (TUI) sessions on the same PC to remain strictly isolated: a remote reply must reach only the chosen session once, and the resulting work must remain visible in the original terminal.

## Environment Verified

- `codex-cli`: `0.175.0`
- Local `codex app-server daemon`: `0.178.0` (running via PID backend at `~/.codex/app-server-control/app-server-control.sock`)
- Feature flags inspected via `codex features list`:
  - `hooks`: `stable` (`true`)
  - `tui_app_server`: `removed` (`true`, built-in)

## Options Evaluated

### Option A: Official Hooks (Outbound) + `codex queue` (Inbound)

- **Outbound (Codex -> Dalkie)**: Codex supports stable lifecycle hooks in `$CODEX_HOME/hooks.json` (`SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PermissionRequest`, `Stop`, `Interrupt`, `SessionEnd`). Each hook writes a structured JSON payload to stdin containing `session_id`, `turn_id` (turn-scoped events), `cwd`, `model`, `permission_mode`, `transcript_path`, and event-specific fields such as `last_assistant_message` (`Stop`) or `source` (`SessionStart`).
  - Important contract: command hooks must write **empty stdout** and exit `0` so Codex does not treat stdout as `additional_context` or invalid hook JSON.
- **Inbound (Dalkie -> Codex)**: `codex queue --thread <SESSION_UUID> --message <TEXT> --resume` routes directly to the target session UUID through the local app-server daemon (`thread/queue/add`).
  - Verified missing-session behavior: invoking `codex queue --thread 00000000-0000-0000-0000-000000000000 --message "dalkie-poc-nonexistent-check"` exits with status `1` and stderr `Error: failed to queue session message: thread/queue/add failed: failed to read thread: invalid thread-store request: no rollout found for thread id 00000000-0000-0000-0000-000000000000 (code -32603)`. This allows deterministic classification of missing sessions vs transient CLI failures.

### Option B: Direct App Server Subscription (No Hooks)

- `codex app-server` protocol v2 exposes `thread/loaded/list`, `thread/read`, `turn/start`, `turn/steer`, `turn/started`, `turn/completed`, `thread/queue/changed`, and approval requests (`item/commandExecution/requestApproval`, `item/fileChange/requestApproval`, `item/permissions/requestApproval`).
- Pros: removes the `dalkie hook -> Unix socket` hop for Codex.
- Cons: `codex app-server` is still marked `[experimental]`, its control protocol is Codex-specific, and future agents (Claude Code, OpenCode, Pi) rely on hook/CLI patterns rather than a shared JSON-RPC daemon.

## Decision

Adopt **Option A (Hooks + `codex queue --resume`)** behind the `AgentAdapter` trait boundary for v1:

1. **Outbound**: Standardize on `Hook -> Local IPC (Unix socket) -> dalkie daemon` so Codex and future agents share one non-blocking ingestion contract (`dalkie hook` fails open when daemon is stopped).
2. **Inbound (Codex-specific)**: Implement prompt delivery in `CodexAdapter` via `codex queue --thread <session_id> --message <prompt> --resume`, mapping `no rollout found` errors to `SessionNotFound`.
3. **Evolution path**: Because all Codex specifics stay inside `CodexAdapter`, Codex can later switch to direct `app-server` subscription without touching `Core`, `SessionStore`, or `MatrixClient`.

## Manual Two-TUI Verification Runbook

1. Open two terminals in different directories (or the same repository) and start `codex` in each.
2. Record each session UUID (from `SessionStart` hook payload or rollout filename under `~/.codex/sessions/YYYY/MM/DD/rollout-*-<UUID>.jsonl*`).
3. Run:
   ```bash
   dalkie poc queue-check --thread <SESSION_A_UUID> --message "Reply with ONLY: session-a-ok"
   ```
4. Confirm only Terminal A processes the message and prints the response while Terminal B remains untouched.
