use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use directories::BaseDirs;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NamedPath {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
}

impl NamedPath {
    pub(crate) fn parse(value: &str) -> Result<Self> {
        let Some((name, path)) = value.split_once('=') else {
            bail!("target must use NAME=PATH format");
        };
        let name = name.trim();
        if name.is_empty() {
            bail!("target name cannot be empty");
        }
        Ok(Self {
            name: name.to_owned(),
            path: PathBuf::from(path),
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct AgencyConfig {
    pub(crate) skill_source: PathBuf,
    pub(crate) upstream_skill_sources: Vec<NamedPath>,
    pub(crate) skill_targets: Vec<NamedPath>,
    pub(crate) instruction_source: PathBuf,
    pub(crate) agents: Vec<NamedPath>,
    pub(crate) use_frontmatter_name: bool,
}

impl AgencyConfig {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_options(
        home: Option<PathBuf>,
        skill_source: Option<PathBuf>,
        upstream_skill_sources: Vec<NamedPath>,
        no_upstream: bool,
        instruction_source: Option<PathBuf>,
        skill_targets: Vec<NamedPath>,
        agents: Vec<NamedPath>,
        include_codex_system: bool,
        use_frontmatter_name: bool,
    ) -> Result<Self> {
        let home = home.map(expand_path).transpose()?;
        let requires_home = skill_source.is_none()
            || instruction_source.is_none()
            || (!no_upstream && upstream_skill_sources.is_empty());
        if home.is_none() && requires_home {
            bail!("--home or $AGENCY_HOME is required when source paths are not provided");
        }

        let skill_source = match skill_source {
            Some(path) => expand_path(path)?,
            None => home.as_ref().expect("home validated").join("Skills"),
        };
        let instruction_source = match instruction_source {
            Some(path) => expand_path(path)?,
            None => home.as_ref().expect("home validated").join("Instructions"),
        };

        let upstream_skill_sources = if no_upstream {
            Vec::new()
        } else if upstream_skill_sources.is_empty() {
            vec![NamedPath {
                name: "matt-pocock".to_owned(),
                path: home
                    .as_ref()
                    .expect("home validated")
                    .join("Upstream/matt-pocock-skills"),
            }]
        } else {
            expand_named_paths(upstream_skill_sources)?
        };

        let mut skill_targets = if skill_targets.is_empty() {
            default_skill_targets()?
        } else {
            expand_named_paths(skill_targets)?
        };
        if include_codex_system {
            skill_targets.push(NamedPath {
                name: "Codex System".to_owned(),
                path: home_relative(".codex/skills/.system")?,
            });
        }

        let agents = if agents.is_empty() {
            default_agents()?
        } else {
            expand_named_paths(agents)?
        };

        Ok(Self {
            skill_source,
            upstream_skill_sources,
            skill_targets,
            instruction_source,
            agents,
            use_frontmatter_name,
        })
    }
}

fn expand_named_paths(paths: Vec<NamedPath>) -> Result<Vec<NamedPath>> {
    paths
        .into_iter()
        .map(|path| {
            Ok(NamedPath {
                name: path.name,
                path: expand_path(path.path)?,
            })
        })
        .collect()
}

pub(crate) fn expand_path(path: impl AsRef<Path>) -> Result<PathBuf> {
    let path = path.as_ref();
    let expanded = if path == Path::new("~") {
        user_home()?
    } else if let Ok(relative) = path.strip_prefix("~") {
        user_home()?.join(relative)
    } else {
        path.to_path_buf()
    };
    if expanded.is_absolute() {
        Ok(expanded)
    } else {
        Ok(std::env::current_dir()
            .context("resolve current directory")?
            .join(expanded))
    }
}

fn user_home() -> Result<PathBuf> {
    BaseDirs::new()
        .map(|dirs| dirs.home_dir().to_path_buf())
        .context("determine user home directory")
}

fn home_relative(path: &str) -> Result<PathBuf> {
    Ok(user_home()?.join(path))
}

fn default_skill_targets() -> Result<Vec<NamedPath>> {
    Ok(vec![
        NamedPath {
            name: "Claude".to_owned(),
            path: home_relative(".claude/skills")?,
        },
        NamedPath {
            name: "Codex".to_owned(),
            path: home_relative(".codex/skills")?,
        },
        NamedPath {
            name: "Gemini".to_owned(),
            path: home_relative(".gemini/skills")?,
        },
        NamedPath {
            name: "Agent".to_owned(),
            path: home_relative(".agents/skills")?,
        },
    ])
}

fn default_agents() -> Result<Vec<NamedPath>> {
    Ok(vec![
        NamedPath {
            name: "Claude".to_owned(),
            path: home_relative(".claude/CLAUDE.md")?,
        },
        NamedPath {
            name: "Codex".to_owned(),
            path: home_relative(".codex/AGENTS.md")?,
        },
        NamedPath {
            name: "Gemini".to_owned(),
            path: home_relative(".gemini/GEMINI.md")?,
        },
        NamedPath {
            name: "OpenCode".to_owned(),
            path: home_relative(".config/opencode/AGENTS.md")?,
        },
        NamedPath {
            name: "Pi.dev".to_owned(),
            path: home_relative(".pi/agent/AGENTS.md")?,
        },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_named_path() {
        let parsed = NamedPath::parse("Codex=/tmp/codex").unwrap();

        assert_eq!(parsed.name, "Codex");
        assert_eq!(parsed.path, PathBuf::from("/tmp/codex"));
    }

    #[test]
    fn rejects_named_path_without_name() {
        assert!(NamedPath::parse("=/tmp/codex").is_err());
    }

    #[test]
    fn defaults_agents_in_display_order() {
        let agents = default_agents().unwrap();

        assert_eq!(
            agents
                .iter()
                .map(|agent| agent.name.as_str())
                .collect::<Vec<_>>(),
            ["Claude", "Codex", "Gemini", "OpenCode", "Pi.dev"]
        );
        assert!(agents[4].path.ends_with(".pi/agent/AGENTS.md"));
    }

    #[test]
    fn defaults_instruction_source_to_instructions_directory() {
        let home = PathBuf::from("/tmp/agency-home");

        let config = AgencyConfig::from_options(
            Some(home.clone()),
            Some(home.join("Skills")),
            Vec::new(),
            true,
            None,
            Vec::new(),
            Vec::new(),
            false,
            false,
        )
        .unwrap();

        assert_eq!(config.instruction_source, home.join("Instructions"));
    }
}
