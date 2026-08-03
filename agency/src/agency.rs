use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::PathBuf;

use anyhow::Result;
use serde::Serialize;

use crate::agent::Agents;
use crate::config::AgencyConfig;
use crate::skills::{self, SkillSet, Skills, TableRow};

#[derive(Clone, Debug)]
pub struct Agency {
    agents: Agents,
    skills: Skills,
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
        let agents = Agents::load(config.instruction_source, config.agents)?;
        let skills = Skills::load(
            config.skill_source,
            config.upstream_skill_sources,
            config.skill_targets,
            config.use_frontmatter_name,
        )?;
        let report = build_report(skills.source(), skills.targets())?;
        Ok(Self {
            agents,
            skills,
            report,
        })
    }

    pub fn reload(&mut self) -> Result<()> {
        self.agents.reload()?;
        self.skills.reload()?;
        self.report = build_report(self.skills.source(), self.skills.targets())?;
        Ok(())
    }

    pub(crate) fn agents(&self) -> &Agents {
        &self.agents
    }

    pub(crate) fn agents_mut(&mut self) -> &mut Agents {
        &mut self.agents
    }

    pub(crate) fn skills(&self) -> &Skills {
        &self.skills
    }

    pub(crate) fn skills_mut(&mut self) -> &mut Skills {
        &mut self.skills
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
                self.skills.source(),
                self.skills.targets(),
                show_paths,
            )),
            OutputFormat::Markdown => {
                let (headers, rows) = self.skills.local_rows()?;
                Ok(render_markdown(&headers, &rows))
            }
            OutputFormat::Table => {
                let (headers, rows) = self.skills.local_rows()?;
                Ok(render_ascii(&headers, &rows))
            }
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::NamedPath;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn loads_agents_and_skills() {
        let root = tempdir().unwrap();
        let skill_source = root.path().join("Skills");
        let skill = skill_source.join("example");
        let instruction_source = root.path().join("agents-template.md");
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), "example").unwrap();
        fs::write(&instruction_source, "# Shared\n\nInstruction").unwrap();
        let config = AgencyConfig {
            skill_source,
            upstream_skill_sources: Vec::new(),
            skill_targets: Vec::new(),
            instruction_source,
            agents: vec![NamedPath {
                name: "Codex".to_owned(),
                path: root.path().join("AGENTS.md"),
            }],
            use_frontmatter_name: false,
        };

        let agency = Agency::load(config).unwrap();

        assert_eq!(agency.agents().items().len(), 1);
        assert_eq!(agency.skills().source().skills.len(), 1);
    }
}
