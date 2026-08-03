mod agency;
mod agent;
mod config;
mod skills;
mod terminal;
mod tui;

use std::path::PathBuf;

use agency::{Agency, OutputFormat};
use anyhow::Result;
use clap::Parser;
use config::{AgencyConfig, NamedPath};

const AGENCY_HOME_ENV: &str = "AGENCY_HOME";

#[derive(Debug, Parser)]
#[command(
    version,
    about = "Agency manages shared agent instructions and skill runtime directories."
)]
struct Cli {
    #[arg(
        long,
        env = AGENCY_HOME_ENV,
        help = "Agency home containing Skills, Upstream, and agents-template.md. Defaults to $AGENCY_HOME."
    )]
    home: Option<PathBuf>,

    #[arg(long, help = "Source skills directory. Defaults to HOME/Skills.")]
    source: Option<PathBuf>,

    #[arg(
        long,
        value_parser = parse_named_path,
        help = "Upstream skill source in NAME=PATH format. Can be repeated."
    )]
    upstream_source: Vec<NamedPath>,

    #[arg(long, help = "Disable upstream skill sources.")]
    no_upstream: bool,

    #[arg(
        long,
        help = "Instruction source file. Defaults to HOME/agents-template.md."
    )]
    agents_source: Option<PathBuf>,

    #[arg(
        long,
        value_parser = parse_named_path,
        help = "Runtime target in NAME=PATH format. Can be repeated."
    )]
    target: Vec<NamedPath>,

    #[arg(
        long,
        value_parser = parse_named_path,
        help = "Agent Instruction path in NAME=PATH format. Can be repeated."
    )]
    agents_target: Vec<NamedPath>,

    #[arg(long, help = "Include ~/.codex/skills/.system as a separate target.")]
    include_codex_system: bool,

    #[arg(
        long,
        help = "Compare using the frontmatter name instead of the directory name."
    )]
    frontmatter_name: bool,

    #[arg(long, help = "Print JSON instead of text.")]
    json: bool,

    #[arg(long, help = "Print the target-by-target list format.")]
    list: bool,

    #[arg(long, help = "Print a Markdown table instead of an ASCII table.")]
    markdown: bool,

    #[arg(long, help = "Show relative skill paths next to names.")]
    show_paths: bool,

    #[arg(
        long,
        help = "Open an interactive TUI. This is the default without output flags."
    )]
    tui: bool,
}

fn parse_named_path(value: &str) -> Result<NamedPath, String> {
    NamedPath::parse(value).map_err(|error| error.to_string())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let config = AgencyConfig::from_options(
        cli.home,
        cli.source,
        cli.upstream_source,
        cli.no_upstream,
        cli.agents_source,
        cli.target,
        cli.agents_target,
        cli.include_codex_system,
        cli.frontmatter_name,
    )?;
    let agency = Agency::load(config)?;

    let use_tui = cli.tui || !(cli.json || cli.list || cli.markdown);
    if use_tui {
        return tui::run(agency);
    }

    let format = if cli.json {
        OutputFormat::Json
    } else if cli.list {
        OutputFormat::List {
            show_paths: cli.show_paths,
        }
    } else if cli.markdown {
        OutputFormat::Markdown
    } else {
        OutputFormat::Table
    };
    print!("{}", agency.render(format)?);

    if !agency.skills().source().exists {
        std::process::exit(2);
    }
    Ok(())
}
