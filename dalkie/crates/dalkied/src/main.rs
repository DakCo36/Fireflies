//! Resident local daemon binary (`dalkied`).

use std::io;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::Parser;
use dalkie_core::config::Config;
use dalkied::daemon::{DaemonCore, run_daemon};
use dalkied::matrix::MatrixMessenger;
use dalkied::store::JsonSessionStore;
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "dalkied",
    version,
    about = "Resident Dalkie daemon bridging local coding agent sessions to Matrix"
)]
struct DaemonCli {
    /// Path to a TOML configuration file (overrides `DALKIE_CONFIG` and default path).
    #[arg(long)]
    config: Option<PathBuf>,
    /// Override the Unix domain socket path from config.
    #[arg(long)]
    socket: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> ExitCode {
    init_tracing();
    let cli = DaemonCli::parse();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: DaemonCli) -> Result<(), Box<dyn std::error::Error>> {
    let mut config = Config::load(cli.config.as_deref())?;
    if let Some(socket_override) = cli.socket {
        config.socket_path = socket_override;
        config.validate()?;
    }
    let store = Arc::new(JsonSessionStore::open(
        &config.store_path,
        config.max_processed_events,
    )?);
    let mut core = DaemonCore::new(config.clone(), store);
    if config.matrix.homeserver_url.is_some() {
        let messenger = Arc::new(MatrixMessenger::connect(&config).await?);
        core = core.with_messenger(messenger);
    }
    let core = Arc::new(core);
    let (tx, rx) = watch::channel(false);
    let shutdown_task = tokio::spawn(async move {
        wait_for_shutdown_signal().await;
        let _ = tx.send(true);
    });
    let result = run_daemon(core, rx).await;
    shutdown_task.abort();
    result?;
    Ok(())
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
                eprintln!("dalkied: failed to register SIGTERM handler: {err}");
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
