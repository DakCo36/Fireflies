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

impl InstructionSection {
    pub(crate) fn heading(&self) -> &str {
        &self.heading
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

    pub(crate) fn sections(&self) -> &[InstructionSection] {
        &self.sections
    }

    fn render(&self) -> String {
        let content = self
            .sections
            .iter()
            .map(|section| section.content.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        format!("{content}\n")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Agent {
    name: String,
    installed: bool,
    instruction: Instruction,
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

    pub(crate) fn source(&self) -> &Path {
        &self.source
    }

    pub(crate) fn sync(&mut self, agent_name: &str) -> Result<PathBuf> {
        let agent = self
            .agents
            .iter()
            .find(|agent| agent.name == agent_name)
            .with_context(|| format!("unknown Agent: {agent_name}"))?;
        sync_instruction(&agent.instruction)?;
        let path = agent.instruction.path.clone();
        self.reload()?;
        Ok(path)
    }

    pub(crate) fn reload(&mut self) -> Result<()> {
        self.agents = load_agents(&self.source, &self.configs)?;
        Ok(())
    }
}

fn load_agents(source_path: &Path, configs: &[NamedPath]) -> Result<Vec<Agent>> {
    let source_path = expand_path(source_path)?;
    let sections = if source_path.exists() {
        let source = read_text(&source_path)?;
        parse_sections(&normalize(&source))?
    } else {
        Vec::new()
    };
    configs
        .iter()
        .map(|config| {
            Ok(Agent {
                name: config.name.clone(),
                installed: is_agent_installed(&config.name),
                instruction: Instruction {
                    path: expand_path(&config.path)?,
                    sections: sections.clone(),
                },
            })
        })
        .collect()
}

fn parse_sections(content: &str) -> Result<Vec<InstructionSection>> {
    let mut sections = Vec::new();
    let mut heading = None;
    let mut lines = Vec::new();

    for line in content.lines() {
        if let Some(value) = line.strip_prefix("# ") {
            if value.trim().is_empty() {
                bail!("InstructionSection H1 heading cannot be empty");
            }
            if let Some(previous) = heading.replace(value.trim().to_owned()) {
                sections.push(InstructionSection {
                    heading: previous,
                    content: lines.join("\n").trim().to_owned(),
                });
                lines.clear();
            }
        }
        if heading.is_some() {
            lines.push(line);
        } else if !line.trim().is_empty() {
            bail!("Instruction content must start with an H1 heading");
        }
    }

    if let Some(heading) = heading {
        sections.push(InstructionSection {
            heading,
            content: lines.join("\n").trim().to_owned(),
        });
    }
    if sections.is_empty() {
        bail!("Instruction requires at least one H1 section");
    }
    Ok(sections)
}

fn sync_instruction(instruction: &Instruction) -> Result<()> {
    if instruction.sections.is_empty() {
        bail!("Instruction requires at least one section");
    }
    if let Some(parent) = instruction.path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create instruction directory {}", parent.display()))?;
    }
    fs::write(&instruction.path, instruction.render())
        .with_context(|| format!("write instruction file {}", instruction.path.display()))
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
        let sections = parse_sections(
            "# Language\n\nKorean\n\n## Comments\n\nEnglish\n\n# Git Convention\n\nAsk first\n",
        )
        .unwrap();

        assert_eq!(
            sections
                .iter()
                .map(InstructionSection::heading)
                .collect::<Vec<_>>(),
            ["Language", "Git Convention"]
        );
    }

    #[test]
    fn rejects_instruction_without_h1_section() {
        assert!(parse_sections("## Language\n\nKorean\n").is_err());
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
    fn syncs_instruction_to_nested_path() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("runtime/AGENTS.md");
        let instruction = Instruction {
            path: target.clone(),
            sections: parse_sections("# Greeting\n\nhello\n").unwrap(),
        };

        sync_instruction(&instruction).unwrap();

        assert_eq!(fs::read_to_string(target).unwrap(), "# Greeting\n\nhello\n");
    }

    #[test]
    fn syncs_and_reloads_agent_instruction() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("agents-template.md");
        let target = root.path().join("runtime/AGENTS.md");
        fs::write(&source, "# Greeting\n\nhello").unwrap();
        let mut agents = Agents::load(
            source,
            vec![NamedPath {
                name: "Codex".to_owned(),
                path: target.clone(),
            }],
        )
        .unwrap();

        agents.sync("Codex").unwrap();

        assert_eq!(fs::read_to_string(target).unwrap(), "# Greeting\n\nhello\n");
        assert_eq!(agents.items()[0].instruction.sections.len(), 1);
    }

    #[test]
    fn refuses_to_sync_without_instruction_sections() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("AGENTS.md");
        let mut agents = Agents::load(
            root.path().join("missing-source.md"),
            vec![NamedPath {
                name: "Codex".to_owned(),
                path: target.clone(),
            }],
        )
        .unwrap();

        assert!(agents.sync("Codex").is_err());
        assert!(!target.exists());
    }
}
