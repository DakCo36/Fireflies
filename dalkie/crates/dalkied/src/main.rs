//! Resident local daemon binary (`dalkied`).

use std::io;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use dalkie_core::config::Config;
use dalkied::adapters::AdapterRegistry;
use dalkied::daemon::{DaemonCore, now_unix_ms, run_daemon};
use dalkied::inbound::InboundDispatcher;
use dalkied::matrix::MatrixMessenger;
use dalkied::store::JsonSessionStore;
use tokio::sync::watch;
use tracing::warn;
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
    let adapters = Arc::new(AdapterRegistry::with_defaults());
    let mut core = DaemonCore::with_adapters(
        config.clone(),
        Arc::clone(&store) as _,
        Arc::clone(&adapters),
    );
    let matrix_messenger = if config.matrix.homeserver_url.is_some() {
        let messenger = Arc::new(MatrixMessenger::connect(&config).await?);
        core = core.with_messenger(Arc::clone(&messenger) as _);
        Some(messenger)
    } else {
        None
    };
    let core = Arc::new(core);
    let (tx, rx) = watch::channel(false);
    let tx = Arc::new(tx);
    let signal_tx = Arc::clone(&tx);
    let shutdown_task = tokio::spawn(async move {
        wait_for_shutdown_signal().await;
        let _ = signal_tx.send(true);
    });
    let sync_task = matrix_messenger.map(|messenger| {
        let dispatcher = Arc::new(
            InboundDispatcher::new(
                &config,
                now_unix_ms(),
                Arc::clone(&store) as _,
                Arc::clone(&messenger) as _,
                Arc::clone(&adapters),
            )
            .with_own_user_id(messenger.own_user_id()),
        );
        let notifier = core.notifier();
        let sync_rx = rx.clone();
        tokio::spawn(async move {
            if let Err(err) = messenger
                .run_inbound_sync(dispatcher, notifier, sync_rx)
                .await
            {
                warn!(error = %err, "Matrix inbound sync stopped");
            }
        })
    });
    let result = run_daemon(core, rx).await;
    let _ = tx.send(true);
    shutdown_task.abort();
    if let Some(mut task) = sync_task
        && tokio::time::timeout(Duration::from_secs(5), &mut task)
            .await
            .is_err()
    {
        warn!("timed out waiting for Matrix inbound sync task to exit; aborting");
        task.abort();
        let _ = task.await;
    }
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
