//! CLI entry point for Dalkie.

use std::io::{self, Read};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use dalkie::codex_poc::{
    QueueRequest, execute_queue, parse_hook_payload, render_hooks_config, shell_escape,
};

#[derive(Debug, Parser)]
#[command(
    name = "dalkie",
    version,
    about = "Bridge local coding agent sessions to Matrix"
)]
struct Cli {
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

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    match cli.command {
        Commands::Hook { agent } => {
            let mut input = String::new();
            if let Err(err) = io::stdin().read_to_string(&mut input) {
                eprintln!("dalkie hook: failed to read stdin: {err}");
                return Ok(());
            }
            if !agent.eq_ignore_ascii_case("codex") {
                eprintln!("dalkie hook: unsupported agent `{agent}`");
                return Ok(());
            }
            if !input.trim().is_empty()
                && let Err(err) = parse_hook_payload(&input)
            {
                eprintln!("dalkie hook: ignoring invalid Codex payload: {err}");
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
