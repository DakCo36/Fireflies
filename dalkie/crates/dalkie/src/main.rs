//! Lightweight CLI and hook forwarder binary (`dalkie`).

use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand};
use dalkie_core::codex_hooks::{default_codex_home, install_hooks_file, merge_dalkie_hooks};
use dalkie_core::codex_poc::{
    QueueRequest, execute_queue, parse_hook_payload, render_hooks_config, shell_escape,
};
use dalkie_core::config::Config;
use dalkie_core::domain::AgentKind;
use dalkie_core::ipc::{IpcRequest, IpcResponse, LocalIpcClient, MAX_HOOK_PAYLOAD_BYTES};

#[derive(Debug, Parser)]
#[command(
    name = "dalkie",
    version,
    about = "Lightweight CLI and hook forwarder for Dalkie (`dalkied`)"
)]
struct Cli {
    /// Path to a TOML configuration file (overrides `DALKIE_CONFIG` and default path).
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Handle an agent lifecycle hook event from stdin (fail-open, empty stdout).
    Hook {
        /// Coding agent identifier emitting the hook event.
        #[arg(long)]
        agent: String,
        /// Override the `dalkied` Unix domain socket path.
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Query status and tracked sessions from the running `dalkied` daemon.
    Status {
        /// Override the `dalkied` Unix domain socket path.
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Manage Codex CLI integration (hook installation).
    Codex {
        #[command(subcommand)]
        action: CodexAction,
    },
    /// Run Codex bidirectional integration PoC verification helpers.
    Poc {
        #[command(subcommand)]
        action: PocAction,
    },
}

#[derive(Debug, Subcommand)]
enum CodexAction {
    /// Merge Dalkie lifecycle hooks into `$CODEX_HOME/hooks.json` without removing user hooks.
    InstallHooks {
        /// Override `$CODEX_HOME` directory.
        #[arg(long)]
        codex_home: Option<PathBuf>,
        /// Path or command name of the `dalkie` binary invoked by Codex hooks.
        #[arg(long, default_value = "dalkie")]
        binary: String,
        /// Print the merged hooks.json without writing to disk.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
enum PocAction {
    /// Parse and echo a normalized Codex hook JSON payload read from stdin.
    ParseHook,
    /// Print the recommended `$CODEX_HOME/hooks.json` configuration snippet.
    HookConfig {
        /// Path or command name of the `dalkie` binary invoked by Codex hooks.
        #[arg(long, default_value = "dalkie")]
        binary: String,
    },
    /// Verify targeted prompt delivery via `codex queue`.
    QueueCheck {
        /// Target Codex session UUID or exact session name.
        #[arg(long)]
        thread: String,
        /// Follow-up prompt message to enqueue.
        #[arg(long)]
        message: String,
        /// Omit `--resume` when queueing the message.
        #[arg(long)]
        no_resume: bool,
        /// Print the exact command without executing `codex queue`.
        #[arg(long)]
        dry_run: bool,
    },
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    match cli.command {
        Commands::Hook { agent, socket } => {
            handle_hook(cli.config.as_deref(), socket, &agent).await;
        }
        Commands::Status { socket } => {
            let socket_path = resolve_socket_path(cli.config.as_deref(), socket)?;
            let client = LocalIpcClient::new(&socket_path);
            match client.send(&IpcRequest::Status).await {
                Ok(IpcResponse::Status {
                    version,
                    machine_id,
                    session_count,
                    sessions,
                }) => {
                    println!(
                        "dalkied {version} running (machine_id={machine_id}, sessions={session_count})"
                    );
                    for session in sessions {
                        println!(
                            "  - [{}] {} ({:?}) room={} cwd={}",
                            session.key.agent,
                            session.key.session_id,
                            session.status,
                            session.room_id.as_deref().unwrap_or("-"),
                            session.cwd
                        );
                    }
                }
                Ok(IpcResponse::Error { message }) => {
                    return Err(format!("daemon returned error: {message}").into());
                }
                Ok(other) => {
                    return Err(format!("unexpected daemon response: {other:?}").into());
                }
                Err(err) => {
                    return Err(format!(
                        "dalkied not reachable at `{}`: {err}",
                        socket_path.display()
                    )
                    .into());
                }
            }
        }
        Commands::Codex { action } => match action {
            CodexAction::InstallHooks {
                codex_home,
                binary,
                dry_run,
            } => {
                let target_home = codex_home.unwrap_or_else(default_codex_home);
                if dry_run {
                    let hooks_path = target_home.join("hooks.json");
                    let existing = if hooks_path.exists() {
                        serde_json::from_str(&std::fs::read_to_string(&hooks_path)?)?
                    } else {
                        serde_json::Value::Null
                    };
                    let merged = merge_dalkie_hooks(existing, &binary)?;
                    println!("{}", serde_json::to_string_pretty(&merged)?);
                } else {
                    let path = install_hooks_file(&target_home, &binary)?;
                    println!("installed Dalkie Codex hooks at {}", path.display());
                }
            }
        },
        Commands::Poc { action } => match action {
            PocAction::ParseHook => {
                let mut input = String::new();
                io::stdin().read_to_string(&mut input)?;
                let parsed = parse_hook_payload(&input)?;
                println!("{}", serde_json::to_string_pretty(&parsed)?);
            }
            PocAction::HookConfig { binary } => {
                let config = render_hooks_config(&binary)?;
                println!("{}", serde_json::to_string_pretty(&config)?);
            }
            PocAction::QueueCheck {
                thread,
                message,
                no_resume,
                dry_run,
            } => {
                let request = QueueRequest::new(thread, message, !no_resume)?;
                if dry_run {
                    let rendered_args: Vec<String> =
                        request.args().iter().map(|arg| shell_escape(arg)).collect();
                    println!(
                        "{} {}",
                        shell_escape(&request.binary),
                        rendered_args.join(" ")
                    );
                    return Ok(());
                }
                let stdout = execute_queue(&request)?;
                if !stdout.is_empty() {
                    println!("{stdout}");
                }
            }
        },
    }
    Ok(())
}

async fn handle_hook(config_path: Option<&std::path::Path>, socket: Option<PathBuf>, agent: &str) {
    let occurred_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    let mut input = String::new();
    let max_bytes = (MAX_HOOK_PAYLOAD_BYTES as u64).saturating_add(1);
    if let Err(err) = io::stdin().take(max_bytes).read_to_string(&mut input) {
        eprintln!("dalkie hook: failed to read stdin: {err}");
        return;
    }
    if input.len() > MAX_HOOK_PAYLOAD_BYTES {
        eprintln!(
            "dalkie hook: payload exceeded maximum hook payload size ({MAX_HOOK_PAYLOAD_BYTES} bytes)"
        );
        return;
    }
    let Ok(parsed_agent) = agent.parse::<AgentKind>() else {
        eprintln!("dalkie hook: unsupported agent `{agent}`");
        return;
    };
    if input.trim().is_empty() {
        return;
    }
    let socket_path = match resolve_socket_path(config_path, socket) {
        Ok(path) => path,
        Err(err) => {
            eprintln!("dalkie hook: failed to resolve daemon socket: {err}");
            return;
        }
    };

    let client = LocalIpcClient::new(socket_path);
    let request = IpcRequest::HookEvent {
        agent: parsed_agent,
        raw_payload: input,
        occurred_at_ms: Some(occurred_at_ms),
    };
    match client.send(&request).await {
        Ok(IpcResponse::Accepted) => {}
        Ok(IpcResponse::Error { message }) => {
            eprintln!("dalkie hook: daemon rejected event: {message}");
        }
        Ok(other) => {
            eprintln!("dalkie hook: unexpected daemon response: {other:?}");
        }
        Err(err) => {
            eprintln!("dalkie hook: daemon unavailable (fail-open): {err}");
        }
    }
}

fn resolve_socket_path(
    config_path: Option<&std::path::Path>,
    socket_override: Option<PathBuf>,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if let Some(path) = socket_override {
        return Ok(path);
    }
    let config = Config::load(config_path)?;
    Ok(config.socket_path)
}
