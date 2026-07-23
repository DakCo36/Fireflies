mod instructions;
mod skills;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use directories::BaseDirs;
use serde::Serialize;

pub use instructions::InstructionRow;
pub use skills::{SkillSet, TableRow};

const UPSTREAM_LOCAL_FOLDER: &str = "matt-pocock";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NamedPath {
    pub name: String,
    pub path: PathBuf,
}

impl NamedPath {
    pub fn parse(value: &str) -> Result<Self> {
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
pub struct AgencyConfig {
    pub source: PathBuf,
    pub upstream_sources: Vec<NamedPath>,
    pub targets: Vec<NamedPath>,
    pub instructions_source: PathBuf,
    pub instruction_targets: Vec<NamedPath>,
    pub use_frontmatter_name: bool,
}

impl AgencyConfig {
    #[allow(clippy::too_many_arguments)]
    pub fn from_options(
        home: Option<PathBuf>,
        source: Option<PathBuf>,
        upstream_sources: Vec<NamedPath>,
        no_upstream: bool,
        instructions_source: Option<PathBuf>,
        targets: Vec<NamedPath>,
        instruction_targets: Vec<NamedPath>,
        include_codex_system: bool,
        use_frontmatter_name: bool,
    ) -> Result<Self> {
        let home = home.map(expand_path).transpose()?;
        let requires_home = source.is_none()
            || instructions_source.is_none()
            || (!no_upstream && upstream_sources.is_empty());
        if home.is_none() && requires_home {
            bail!("--home or $AGENCY_HOME is required when source paths are not provided");
        }

        let source = match source {
            Some(path) => expand_path(path)?,
            None => home.as_ref().expect("home validated").join("Skills"),
        };
        let instructions_source = match instructions_source {
            Some(path) => expand_path(path)?,
            None => home
                .as_ref()
                .expect("home validated")
                .join("agents-template.md"),
        };

        let upstream_sources = if no_upstream {
            Vec::new()
        } else if upstream_sources.is_empty() {
            vec![NamedPath {
                name: "matt-pocock".to_owned(),
                path: home
                    .as_ref()
                    .expect("home validated")
                    .join("Upstream/matt-pocock-skills"),
            }]
        } else {
            expand_named_paths(upstream_sources)?
        };

        let mut targets = if targets.is_empty() {
            default_skill_targets()?
        } else {
            expand_named_paths(targets)?
        };
        if include_codex_system {
            targets.push(NamedPath {
                name: "Codex System".to_owned(),
                path: home_relative(".codex/skills/.system")?,
            });
        }

        let instruction_targets = if instruction_targets.is_empty() {
            default_instruction_targets()?
        } else {
            expand_named_paths(instruction_targets)?
        };

        Ok(Self {
            source,
            upstream_sources,
            targets,
            instructions_source,
            instruction_targets,
            use_frontmatter_name,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Agency {
    config: AgencyConfig,
    source: SkillSet,
    upstream_sources: Vec<(String, SkillSet)>,
    targets: Vec<(String, SkillSet)>,
    instructions: Vec<InstructionRow>,
    report: Report,
}

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub source: SourceReport,
    pub targets: BTreeMap<String, TargetReport>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SourceReport {
    pub path: String,
    pub exists: bool,
    pub skill_count: usize,
    pub duplicates: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TargetReport {
    pub path: String,
    pub exists: bool,
    pub installed_count: usize,
    pub matching_count: usize,
    pub stale_count: usize,
    pub missing_count: usize,
    pub extra_count: usize,
    pub stale: Vec<String>,
    pub missing: Vec<String>,
    pub extra: Vec<String>,
    pub duplicates: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Copy, Debug)]
pub enum OutputFormat {
    Json,
    List { show_paths: bool },
    Markdown,
    Table,
}

impl Agency {
    pub fn load(config: AgencyConfig) -> Result<Self> {
        let source = skills::collect(&config.source, config.use_frontmatter_name)?;
        let upstream_sources = config
            .upstream_sources
            .iter()
            .map(|target| {
                skills::collect(&target.path, config.use_frontmatter_name)
                    .map(|skills| (target.name.clone(), skills))
            })
            .collect::<Result<Vec<_>>>()?;
        let targets = config
            .targets
            .iter()
            .map(|target| {
                skills::collect(&target.path, config.use_frontmatter_name)
                    .map(|skills| (target.name.clone(), skills))
            })
            .collect::<Result<Vec<_>>>()?;
        let instructions =
            instructions::rows(&config.instructions_source, &config.instruction_targets)?;
        let report = build_report(&source, &targets)?;

        Ok(Self {
            config,
            source,
            upstream_sources,
            targets,
            instructions,
            report,
        })
    }

    pub fn reload(&mut self) -> Result<()> {
        *self = Self::load(self.config.clone())?;
        Ok(())
    }

    pub fn source(&self) -> &SkillSet {
        &self.source
    }

    pub fn targets(&self) -> &[(String, SkillSet)] {
        &self.targets
    }

    pub fn upstream_sources(&self) -> &[(String, SkillSet)] {
        &self.upstream_sources
    }

    pub fn instructions(&self) -> &[InstructionRow] {
        &self.instructions
    }

    pub fn instructions_source(&self) -> &Path {
        &self.config.instructions_source
    }

    pub fn local_rows(&self) -> Result<(Vec<String>, Vec<TableRow>)> {
        skills::local_rows(&self.source, &self.targets)
    }

    pub fn upstream_rows(&self) -> Result<(Vec<String>, Vec<TableRow>)> {
        skills::upstream_rows(&self.source, &self.upstream_sources, UPSTREAM_LOCAL_FOLDER)
    }

    pub fn sync_instruction(&mut self, target_name: &str) -> Result<PathBuf> {
        let target = self
            .config
            .instruction_targets
            .iter()
            .find(|target| target.name == target_name)
            .with_context(|| format!("unknown instruction target: {target_name}"))?;
        instructions::sync(&self.config.instructions_source, &target.path)?;
        let path = target.path.clone();
        self.reload()?;
        Ok(path)
    }

    pub fn copy_skill(
        &mut self,
        row: &TableRow,
        target_name: &str,
        overwrite: bool,
    ) -> Result<PathBuf> {
        let source = row
            .source_path
            .as_deref()
            .with_context(|| format!("skill has no source: {}", row.skill))?;
        let target = self
            .targets
            .iter()
            .find(|(name, _)| name == target_name)
            .with_context(|| format!("unknown skill target: {target_name}"))?;
        let destination = target.1.root.join(&row.skill);
        replace_directory(source, &destination, overwrite)?;
        self.reload()?;
        Ok(destination)
    }

    pub fn copy_upstream_to_local(&mut self, row: &TableRow, overwrite: bool) -> Result<PathBuf> {
        let source = row
            .source_path
            .as_deref()
            .with_context(|| format!("upstream skill has no source: {}", row.skill))?;
        let destination = self.local_upstream_copy_path(&row.skill);
        replace_directory(source, &destination, overwrite)?;
        self.reload()?;
        Ok(destination)
    }

    pub fn delete_skill(&mut self, row: &TableRow, target_name: &str) -> Result<PathBuf> {
        let target = self
            .targets
            .iter()
            .find(|(name, _)| name == target_name)
            .with_context(|| format!("unknown skill target: {target_name}"))?;
        let destination = row
            .target_paths
            .get(target_name)
            .cloned()
            .unwrap_or_else(|| skills::target_path(&target.1, &row.skill));
        if !destination.exists() && !destination.is_symlink() {
            bail!("skill does not exist: {}", destination.display());
        }
        skills::remove_path(&destination)?;
        self.reload()?;
        Ok(destination)
    }

    pub fn upstream_skill_path(&self, skill: &str) -> Option<PathBuf> {
        self.upstream_sources
            .iter()
            .find_map(|(_, source)| skills::source_path(source, skill))
    }

    pub fn local_upstream_copy_path(&self, skill: &str) -> PathBuf {
        self.source.root.join(UPSTREAM_LOCAL_FOLDER).join(skill)
    }

    pub fn render(&self, format: OutputFormat) -> Result<String> {
        match format {
            OutputFormat::Json => {
                let mut output = serde_json::to_string_pretty(&self.report)?;
                output.push('\n');
                Ok(output)
            }
            OutputFormat::List { show_paths } => Ok(render_list(
                &self.report,
                &self.source,
                &self.targets,
                show_paths,
            )),
            OutputFormat::Markdown => {
                let (headers, rows) = self.local_rows()?;
                Ok(render_markdown(&headers, &rows))
            }
            OutputFormat::Table => {
                let (headers, rows) = self.local_rows()?;
                Ok(render_ascii(&headers, &rows))
            }
        }
    }
}

fn replace_directory(source: &Path, destination: &Path, overwrite: bool) -> Result<()> {
    if destination.exists() || destination.is_symlink() {
        if !overwrite {
            bail!("destination already exists: {}", destination.display());
        }
        skills::remove_path(destination)?;
    } else if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create target directory {}", parent.display()))?;
    }
    skills::copy_directory(source, destination)
}

fn build_report(source: &SkillSet, targets: &[(String, SkillSet)]) -> Result<Report> {
    let source_names = source.skills.keys().cloned().collect::<BTreeSet<_>>();
    let mut report_targets = BTreeMap::new();

    for (name, target) in targets {
        let target_names = target.skills.keys().cloned().collect::<BTreeSet<_>>();
        let missing = source_names
            .difference(&target_names)
            .cloned()
            .collect::<Vec<_>>();
        let extra = target_names
            .difference(&source_names)
            .cloned()
            .collect::<Vec<_>>();
        let mut stale = Vec::new();
        let mut matching_count = 0;
        for skill in source_names.intersection(&target_names) {
            let source_path = skills::source_path(source, skill).expect("common source skill");
            let target_path = skills::target_path(target, skill);
            if skills::directories_equal(&source_path, &target_path)? {
                matching_count += 1;
            } else {
                stale.push(skill.clone());
            }
        }
        report_targets.insert(
            name.clone(),
            TargetReport {
                path: target.root.display().to_string(),
                exists: target.exists,
                installed_count: target.skills.len(),
                matching_count,
                stale_count: stale.len(),
                missing_count: missing.len(),
                extra_count: extra.len(),
                stale,
                missing,
                extra,
                duplicates: target.duplicates.clone(),
            },
        );
    }

    Ok(Report {
        source: SourceReport {
            path: source.root.display().to_string(),
            exists: source.exists,
            skill_count: source.skills.len(),
            duplicates: source.duplicates.clone(),
        },
        targets: report_targets,
    })
}

fn render_list(
    report: &Report,
    source: &SkillSet,
    targets: &[(String, SkillSet)],
    show_paths: bool,
) -> String {
    let mut output = String::new();
    writeln!(output, "Source: {}", report.source.path).expect("write string");
    if !report.source.exists {
        writeln!(output, "Source directory does not exist.").expect("write string");
        return output;
    }
    writeln!(output, "Source skills: {}", report.source.skill_count).expect("write string");
    for (name, target) in targets {
        let target_report = &report.targets[name];
        writeln!(output, "\n{name}: {}", target_report.path).expect("write string");
        if !target_report.exists {
            writeln!(output, "  directory: missing").expect("write string");
            write_items(
                &mut output,
                "missing",
                source.skills.keys(),
                show_paths,
                &source.skills,
            );
            writeln!(output, "  extra: -").expect("write string");
            continue;
        }
        writeln!(
            output,
            "  counts: installed={}, matching={}, stale={}, missing={}, extra={}",
            target_report.installed_count,
            target_report.matching_count,
            target_report.stale_count,
            target_report.missing_count,
            target_report.extra_count
        )
        .expect("write string");
        write_items(
            &mut output,
            "stale",
            target_report.stale.iter(),
            show_paths,
            &source.skills,
        );
        write_items(
            &mut output,
            "missing",
            target_report.missing.iter(),
            show_paths,
            &source.skills,
        );
        write_items(
            &mut output,
            "extra",
            target_report.extra.iter(),
            show_paths,
            &target.skills,
        );
    }
    output
}

fn write_items<'a>(
    output: &mut String,
    title: &str,
    items: impl Iterator<Item = &'a String>,
    show_paths: bool,
    paths: &BTreeMap<String, PathBuf>,
) {
    let items = items.collect::<Vec<_>>();
    if items.is_empty() {
        writeln!(output, "  {title}: -").expect("write string");
        return;
    }
    writeln!(output, "  {title}:").expect("write string");
    for item in items {
        let suffix = if show_paths {
            paths
                .get(item)
                .map(|path| format!(" ({})", path.display()))
                .unwrap_or_default()
        } else {
            String::new()
        };
        writeln!(output, "    - {item}{suffix}").expect("write string");
    }
}

fn render_markdown(headers: &[String], rows: &[TableRow]) -> String {
    let mut output = String::new();
    writeln!(output, "| {} |", headers.join(" | ")).expect("write string");
    writeln!(output, "| {} |", vec!["---"; headers.len()].join(" | ")).expect("write string");
    for row in rows {
        let cells = row
            .cells
            .iter()
            .map(|cell| cell.replace('|', "\\|"))
            .collect::<Vec<_>>();
        writeln!(output, "| {} |", cells.join(" | ")).expect("write string");
    }
    output
}

fn render_ascii(headers: &[String], rows: &[TableRow]) -> String {
    let mut widths = headers.iter().map(String::len).collect::<Vec<_>>();
    for row in rows {
        for (index, cell) in row.cells.iter().enumerate() {
            widths[index] = widths[index].max(cell.len());
        }
    }
    let border = format!(
        "+-{}-+",
        widths
            .iter()
            .map(|width| "-".repeat(*width))
            .collect::<Vec<_>>()
            .join("-+-")
    );
    let mut output = String::new();
    writeln!(output, "{border}").expect("write string");
    write_ascii_row(&mut output, headers, &widths);
    writeln!(output, "{border}").expect("write string");
    for row in rows {
        write_ascii_row(&mut output, &row.cells, &widths);
    }
    writeln!(output, "{border}").expect("write string");
    output
}

fn write_ascii_row(output: &mut String, row: &[String], widths: &[usize]) {
    let cells = row
        .iter()
        .zip(widths)
        .map(|(cell, width)| format!("{cell:<width$}"))
        .collect::<Vec<_>>();
    writeln!(output, "| {} |", cells.join(" | ")).expect("write string");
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

pub fn expand_path(path: impl AsRef<Path>) -> Result<PathBuf> {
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

fn default_instruction_targets() -> Result<Vec<NamedPath>> {
    Ok(vec![
        NamedPath {
            name: "Claude".to_owned(),
            path: home_relative(".claude/CLAUDE.md")?,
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
            name: "Agent".to_owned(),
            path: home_relative(".agents/AGENTS.md")?,
        },
        NamedPath {
            name: "Codex".to_owned(),
            path: home_relative(".codex/AGENTS.md")?,
        },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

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
    fn mutates_skills_and_instructions_through_agency() {
        let root = tempdir().unwrap();
        let source = root.path().join("Skills");
        let skill = source.join("example");
        let runtime = root.path().join("runtime");
        let instructions_source = root.path().join("agents-template.md");
        let instructions_target = root.path().join("config/AGENTS.md");
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), "first").unwrap();
        fs::write(&instructions_source, "shared instructions").unwrap();
        let config = AgencyConfig::from_options(
            Some(root.path().to_path_buf()),
            Some(source),
            Vec::new(),
            true,
            Some(instructions_source),
            vec![NamedPath {
                name: "Runtime".to_owned(),
                path: runtime.clone(),
            }],
            vec![NamedPath {
                name: "Codex".to_owned(),
                path: instructions_target.clone(),
            }],
            false,
            false,
        )
        .unwrap();
        let mut agency = Agency::load(config).unwrap();
        let row = agency.local_rows().unwrap().1.remove(0);

        agency.copy_skill(&row, "Runtime", false).unwrap();
        assert_eq!(
            fs::read_to_string(runtime.join("example/SKILL.md")).unwrap(),
            "first"
        );

        fs::write(skill.join("SKILL.md"), "second").unwrap();
        agency.reload().unwrap();
        let row = agency.local_rows().unwrap().1.remove(0);
        agency.copy_skill(&row, "Runtime", true).unwrap();
        assert_eq!(
            fs::read_to_string(runtime.join("example/SKILL.md")).unwrap(),
            "second"
        );

        let row = agency.local_rows().unwrap().1.remove(0);
        agency.delete_skill(&row, "Runtime").unwrap();
        assert!(!runtime.join("example").exists());

        agency.sync_instruction("Codex").unwrap();
        assert_eq!(
            fs::read_to_string(instructions_target).unwrap(),
            "shared instructions\n"
        );
    }
}
