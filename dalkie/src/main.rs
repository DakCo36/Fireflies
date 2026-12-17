//! CLI entry point for Dalkie.

use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use dalkie::codex_poc::{
    QueueRequest, execute_queue, parse_hook_payload, render_hooks_config, shell_escape,
};
use dalkie::config::Config;
use dalkie::daemon::{DaemonCore, run_daemon};
use dalkie::domain::AgentKind;
use dalkie::ipc::{IpcRequest, IpcResponse, LocalIpcClient};
use dalkie::store::JsonSessionStore;
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "dalkie",
    version,
    about = "Bridge local coding agent sessions to Matrix"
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
    /// Run the long-lived local Dalkie daemon.
    Daemon {
        /// Override the Unix domain socket path from config.
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Handle an agent lifecycle hook event from stdin (fail-open, empty stdout).
    Hook {
        /// Coding agent identifier emitting the hook event.
        #[arg(long)]
        agent: String,
        /// Override the daemon Unix domain socket path.
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Query status and tracked sessions from the running local daemon.
    Status {
        /// Override the daemon Unix domain socket path.
        #[arg(long)]
        socket: Option<PathBuf>,
    },
    /// Run Codex bidirectional integration PoC verification helpers.
    Poc {
        #[command(subcommand)]
        action: PocAction,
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

#[tokio::main]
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
        Commands::Daemon { socket } => {
            init_tracing();
            let mut config = Config::load(cli.config.as_deref())?;
            if let Some(socket_override) = socket {
                config.socket_path = socket_override;
                config.validate()?;
            }
            let store = Arc::new(JsonSessionStore::open(
                &config.store_path,
                config.max_processed_events,
            )?);
            let core = Arc::new(DaemonCore::new(config, store));
            let (tx, rx) = watch::channel(false);
            let shutdown_task = tokio::spawn(async move {
                wait_for_shutdown_signal().await;
                let _ = tx.send(true);
            });
            let result = run_daemon(core, rx).await;
            shutdown_task.abort();
            result?;
        }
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
                        "dalkie {version} running (machine_id={machine_id}, sessions={session_count})"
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
                        "daemon not reachable at `{}`: {err}",
                        socket_path.display()
                    )
                    .into());
                }
            }
        }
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
    let mut input = String::new();
    if let Err(err) = io::stdin().read_to_string(&mut input) {
        eprintln!("dalkie hook: failed to read stdin: {err}");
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

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .try_init();
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = match signal(SignalKind::terminate()) {
            Ok(stream) => Some(stream),
            Err(err) => {
                eprintln!("dalkie daemon: failed to register SIGTERM handler: {err}");
                None
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(stream) = sigterm.as_mut() {
                    stream.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
