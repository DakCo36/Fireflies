pub(crate) mod tui;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::config::{NamedPath, expand_path};

const LEGACY_METADATA: &str = "Metadata: Copied from NightWatch/Settings/AI/AGENTS.md";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct InstructionSection {
    heading: String,
    content: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InstructionStatus {
    Synced,
    Stale,
    None,
}

impl InstructionStatus {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Synced => "Synced",
            Self::Stale => "Stale",
            Self::None => "-",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InstructionRegistration {
    Registered,
    Available,
    Custom,
}

impl InstructionRegistration {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Registered => "Registered",
            Self::Available => "Available",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct InstructionSummary {
    heading: String,
    registration: InstructionRegistration,
    status: InstructionStatus,
}

impl InstructionSummary {
    pub(crate) fn heading(&self) -> &str {
        &self.heading
    }

    pub(crate) fn status(&self) -> InstructionStatus {
        self.status
    }

    pub(crate) fn registration(&self) -> InstructionRegistration {
        self.registration
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Instruction {
    path: PathBuf,
    sections: Vec<InstructionSection>,
}

impl Instruction {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Agent {
    name: String,
    installed: bool,
    instruction: Instruction,
    instruction_summaries: Vec<InstructionSummary>,
    section_count: usize,
    stale_section_count: usize,
}

impl Agent {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn installed(&self) -> bool {
        self.installed
    }

    pub(crate) fn instruction(&self) -> &Instruction {
        &self.instruction
    }

    pub(crate) fn section_count(&self) -> usize {
        self.section_count
    }

    pub(crate) fn instruction_summaries(&self) -> &[InstructionSummary] {
        &self.instruction_summaries
    }

    pub(crate) fn stale_section_count(&self) -> usize {
        self.stale_section_count
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Agents {
    source: PathBuf,
    configs: Vec<NamedPath>,
    agents: Vec<Agent>,
}

impl Agents {
    pub(crate) fn load(source: PathBuf, configs: Vec<NamedPath>) -> Result<Self> {
        let agents = load_agents(&source, &configs)?;
        Ok(Self {
            source,
            configs,
            agents,
        })
    }

    pub(crate) fn items(&self) -> &[Agent] {
        &self.agents
    }

    pub(crate) fn available_section_count(&self) -> usize {
        self.agents
            .first()
            .map_or(0, |agent| agent.instruction.sections.len())
    }

    pub(crate) fn reload(&mut self) -> Result<()> {
        self.agents = load_agents(&self.source, &self.configs)?;
        Ok(())
    }
}

fn load_agents(source_path: &Path, configs: &[NamedPath]) -> Result<Vec<Agent>> {
    let source_path = expand_path(source_path)?;
    let sections = load_source_sections(&source_path)?;
    configs
        .iter()
        .map(|config| {
            let path = expand_path(&config.path)?;
            let runtime_content = if path.exists() {
                normalize(&read_text(&path)?)
            } else {
                String::new()
            };
            let runtime_sections = parse_registered_sections(&runtime_content)?;
            let mut instruction_summaries = sections
                .iter()
                .map(|source| {
                    let runtime = runtime_sections
                        .iter()
                        .find(|runtime| runtime.heading == source.heading);
                    let registration = if runtime.is_some() {
                        InstructionRegistration::Registered
                    } else {
                        InstructionRegistration::Available
                    };
                    let status = runtime.map_or(InstructionStatus::None, |runtime| {
                        if source.content == runtime.content {
                            InstructionStatus::Synced
                        } else {
                            InstructionStatus::Stale
                        }
                    });
                    InstructionSummary {
                        heading: source.heading.clone(),
                        registration,
                        status,
                    }
                })
                .collect::<Vec<_>>();
            instruction_summaries.extend(
                runtime_sections
                    .iter()
                    .filter(|runtime| {
                        !sections
                            .iter()
                            .any(|source| source.heading == runtime.heading)
                    })
                    .map(|runtime| InstructionSummary {
                        heading: runtime.heading.clone(),
                        registration: InstructionRegistration::Custom,
                        status: InstructionStatus::None,
                    }),
            );
            let stale_section_count = instruction_summaries
                .iter()
                .filter(|instruction| instruction.status == InstructionStatus::Stale)
                .count();
            Ok(Agent {
                name: config.name.clone(),
                installed: is_agent_installed(&config.name),
                instruction: Instruction {
                    path,
                    sections: sections.clone(),
                },
                instruction_summaries,
                section_count: runtime_sections.len(),
                stale_section_count,
            })
        })
        .collect()
}

fn load_source_sections(source_path: &Path) -> Result<Vec<InstructionSection>> {
    if !source_path.exists() {
        return Ok(Vec::new());
    }
    if source_path.is_file() {
        let sections = parse_registered_sections(&normalize(&read_text(source_path)?))?;
        if sections.is_empty() {
            bail!("Instruction source requires at least one H1");
        }
        return Ok(sections);
    }

    let mut paths = fs::read_dir(source_path)
        .with_context(|| {
            format!(
                "read Instruction source directory {}",
                source_path.display()
            )
        })?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    paths.retain(|path| path.is_file() && path.extension().is_some_and(|value| value == "md"));
    paths.sort();

    let mut sections = Vec::new();
    for path in paths {
        if let Some(section) = parse_instruction_file(&path)? {
            sections.push(section);
        }
    }
    Ok(sections)
}

fn parse_instruction_file(path: &Path) -> Result<Option<InstructionSection>> {
    let Some(expected_heading) = path.file_stem().and_then(|value| value.to_str()) else {
        return Ok(None);
    };
    let content = normalize(&read_text(path)?);
    let expected_line = format!("# {expected_heading}");
    let mut h1_lines = content.lines().filter(|line| line.starts_with("# "));
    if h1_lines.next() != Some(expected_line.as_str()) || h1_lines.next().is_some() {
        return Ok(None);
    }
    let Ok(mut sections) = parse_registered_sections(&content) else {
        return Ok(None);
    };
    if sections.len() != 1 {
        return Ok(None);
    }
    let section = sections.pop().expect("one section validated");
    Ok(Some(section))
}

fn parse_registered_sections(content: &str) -> Result<Vec<InstructionSection>> {
    parse_sections(content, "# ")
}

fn parse_sections(content: &str, heading_prefix: &str) -> Result<Vec<InstructionSection>> {
    let mut sections = Vec::new();
    let mut heading = None;
    let mut lines = Vec::new();

    for line in content.lines() {
        if let Some(value) = line.strip_prefix(heading_prefix) {
            if value.trim().is_empty() {
                bail!("InstructionSection heading cannot be empty");
            }
            if let Some(previous) = heading.replace(value.trim().to_owned()) {
                sections.push(InstructionSection {
                    heading: previous,
                    content: lines.join("\n").trim().to_owned(),
                });
                lines.clear();
            }
            continue;
        } else if heading.is_some() {
            lines.push(line);
        }
    }

    if let Some(heading) = heading {
        sections.push(InstructionSection {
            heading,
            content: lines.join("\n").trim().to_owned(),
        });
    }
    Ok(sections)
}

fn normalize(content: &str) -> String {
    let mut lines = content.trim().lines().collect::<Vec<_>>();
    if lines
        .last()
        .is_some_and(|line| line.trim() == LEGACY_METADATA)
    {
        lines.pop();
    }
    lines.join("\n").trim().to_owned()
}

fn read_text(path: &Path) -> Result<String> {
    fs::read_to_string(path).with_context(|| format!("read text file {}", path.display()))
}

fn is_agent_installed(name: &str) -> bool {
    let commands: &[&str] = match name {
        "Claude" => &["claude"],
        "Codex" => &["codex"],
        "Gemini" => &["gemini"],
        "OpenCode" => &["opencode"],
        "Pi.dev" => &["pi"],
        _ => return false,
    };
    let Some(paths) = env::var_os("PATH") else {
        return false;
    };
    let paths = env::split_paths(&paths).collect::<Vec<_>>();
    commands
        .iter()
        .any(|command| executable_exists_in(command, &paths))
}

fn executable_exists_in(command: &str, paths: &[PathBuf]) -> bool {
    paths
        .iter()
        .map(|path| path.join(command))
        .any(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_h1_instruction_sections() {
        let sections = parse_registered_sections(
            "# Language\n\nKorean\n\n## Comments\n\nEnglish\n\n# Git Convention\n\nAsk first\n",
        )
        .unwrap();

        assert_eq!(
            sections
                .iter()
                .map(|section| section.heading.as_str())
                .collect::<Vec<_>>(),
            ["Language", "Git Convention"]
        );
    }

    #[test]
    fn rejects_empty_instruction_section_heading() {
        assert!(parse_registered_sections("#  \n\nKorean\n").is_err());
    }

    #[test]
    fn hides_instruction_files_that_break_h1_contract() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("Instructions");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("No H1.md"), "## No H1\n\nIgnored\n").unwrap();
        fs::write(
            source.join("Multiple.md"),
            "# Multiple\n\nIgnored\n\n# Extra\n\nIgnored\n",
        )
        .unwrap();
        fs::write(source.join("Language.md"), "# Communication\n\nKorean\n").unwrap();
        fs::write(source.join("Spacing.md"), "# Spacing \n\nIgnored\n").unwrap();
        fs::write(source.join("Interaction.md"), "# Interaction\n\nDirect\n").unwrap();

        let agents = Agents::load(
            source,
            vec![NamedPath {
                name: "Codex".to_owned(),
                path: root.path().join("AGENTS.md"),
            }],
        )
        .unwrap();

        assert_eq!(
            agents.items()[0]
                .instruction_summaries()
                .iter()
                .map(InstructionSummary::heading)
                .collect::<Vec<_>>(),
            ["Interaction"]
        );
    }

    #[test]
    fn sorts_instruction_files_alphabetically() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("Instructions");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("Zebra.md"), "# Zebra\n").unwrap();
        fs::write(source.join("Alpha.md"), "# Alpha\n").unwrap();

        let agents = Agents::load(
            source,
            vec![NamedPath {
                name: "Codex".to_owned(),
                path: root.path().join("AGENTS.md"),
            }],
        )
        .unwrap();

        assert_eq!(
            agents.items()[0]
                .instruction_summaries()
                .iter()
                .map(InstructionSummary::heading)
                .collect::<Vec<_>>(),
            ["Alpha", "Zebra"]
        );
    }

    #[test]
    fn detects_executable_in_search_paths() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("example-agent"), "").unwrap();

        assert!(executable_exists_in(
            "example-agent",
            &[root.path().to_path_buf()]
        ));
        assert!(!executable_exists_in(
            "missing-agent",
            &[root.path().to_path_buf()]
        ));
    }

    #[test]
    fn strips_legacy_metadata() {
        let content = format!("# Greeting\n\nhello\n{LEGACY_METADATA}\n");
        assert_eq!(normalize(&content), "# Greeting\n\nhello");
    }

    #[test]
    fn reports_top_level_registered_and_stale_sections() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("agents-template.md");
        let target = root.path().join("AGENTS.md");
        fs::write(
            &source,
            "# Global Agent Instructions\n\n## Language\n\nKorean\n\n## Git Convention\n\nAsk first\n\n## Code Style\n\nKeep it simple\n",
        )
        .unwrap();
        fs::write(
            &target,
            "# Global Agent Instructions\n\n## Language\n\nKorean\n\n## Git Convention\n\nCommit freely\n\n## Custom\n\nLocal only\n",
        )
        .unwrap();

        let agents = Agents::load(
            source,
            vec![NamedPath {
                name: "Codex".to_owned(),
                path: target,
            }],
        )
        .unwrap();
        let agent = &agents.items()[0];

        assert_eq!(agent.section_count(), 1);
        assert_eq!(agent.stale_section_count(), 1);
    }

    #[test]
    fn ignores_spacing_after_instruction_heading() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("Instructions");
        let target = root.path().join("AGENTS.md");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("Language.md"), "# Language\n\nKorean\n").unwrap();
        fs::write(&target, "# Language\nKorean\n").unwrap();

        let agents = Agents::load(
            source,
            vec![NamedPath {
                name: "Codex".to_owned(),
                path: target,
            }],
        )
        .unwrap();
        let agent = &agents.items()[0];

        assert_eq!(agent.stale_section_count(), 0);
        assert_eq!(
            agent.instruction_summaries()[0].status(),
            InstructionStatus::Synced
        );
    }
}
