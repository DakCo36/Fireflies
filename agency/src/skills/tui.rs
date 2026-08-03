use std::path::{Path, PathBuf};

use anyhow::Result;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table, TableState, Tabs};
use ratatui::{DefaultTerminal, Frame};

use crate::skills::{Skills, TableRow};

use crate::terminal::{
    clamp_index, confirm, cyan_bold, header_row, next_index, prompt_choice, show_file,
    show_file_diff, status_style,
};

const SKILL_FILE: &str = "SKILL.md";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum SkillSource {
    #[default]
    Local,
    Upstream,
}

impl SkillSource {
    fn index(self) -> usize {
        match self {
            Self::Local => 0,
            Self::Upstream => 1,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct SkillsTab {
    source: SkillSource,
    local_selected_row: usize,
    local_selected_col: usize,
    upstream_selected_row: usize,
}

impl SkillsTab {
    pub(crate) fn source(&self) -> SkillSource {
        self.source
    }

    pub(crate) fn switch_source(&mut self) {
        self.source = match self.source {
            SkillSource::Local => SkillSource::Upstream,
            SkillSource::Upstream => SkillSource::Local,
        };
    }

    pub(crate) fn selected_skill(&self, skills: &Skills) -> Result<Option<TableRow>> {
        let rows = match self.source {
            SkillSource::Local => skills.local_rows()?.1,
            SkillSource::Upstream => skills.upstream_rows()?.1,
        };
        Ok(rows.get(self.selected_row()).cloned())
    }

    pub(crate) fn selected_target_name(&self, skills: &Skills) -> Result<Option<String>> {
        if self.source == SkillSource::Upstream || self.local_selected_col < 2 {
            return Ok(None);
        }
        Ok(skills.local_rows()?.0.get(self.local_selected_col).cloned())
    }

    pub(crate) fn selected_column(&self) -> usize {
        self.local_selected_col
    }

    pub(crate) fn move_down(&mut self, skills: &Skills) {
        match self.source {
            SkillSource::Local => {
                let count = skills
                    .local_rows()
                    .map(|(_, rows)| rows.len())
                    .unwrap_or_default();
                self.local_selected_row = next_index(self.local_selected_row, count);
            }
            SkillSource::Upstream => {
                let count = skills
                    .upstream_rows()
                    .map(|(_, rows)| rows.len())
                    .unwrap_or_default();
                self.upstream_selected_row = next_index(self.upstream_selected_row, count);
            }
        }
    }

    pub(crate) fn move_up(&mut self) {
        match self.source {
            SkillSource::Local => {
                self.local_selected_row = self.local_selected_row.saturating_sub(1);
            }
            SkillSource::Upstream => {
                self.upstream_selected_row = self.upstream_selected_row.saturating_sub(1);
            }
        }
    }

    pub(crate) fn move_right(&mut self, skills: &Skills) {
        if self.source == SkillSource::Upstream {
            return;
        }
        let columns = skills
            .local_rows()
            .map(|(headers, _)| headers.len())
            .unwrap_or_default();
        self.local_selected_col = next_index(self.local_selected_col, columns);
    }

    pub(crate) fn move_left(&mut self) {
        if self.source == SkillSource::Local {
            self.local_selected_col = self.local_selected_col.saturating_sub(1);
        }
    }

    pub(crate) fn clamp(&mut self, skills: &Skills) {
        let local_count = skills
            .local_rows()
            .map(|(_, rows)| rows.len())
            .unwrap_or_default();
        self.local_selected_row = clamp_index(self.local_selected_row, local_count);

        let upstream_count = skills
            .upstream_rows()
            .map(|(_, rows)| rows.len())
            .unwrap_or_default();
        self.upstream_selected_row = clamp_index(self.upstream_selected_row, upstream_count);

        let column_count = skills
            .local_rows()
            .map(|(headers, _)| headers.len())
            .unwrap_or_default();
        self.local_selected_col = clamp_index(self.local_selected_col, column_count);
    }

    pub(crate) fn handle_enter(
        &mut self,
        terminal: &mut DefaultTerminal,
        skills: &mut Skills,
        logs: &mut Vec<String>,
    ) -> Result<()> {
        match self.source {
            SkillSource::Local => self.handle_local_enter(terminal, skills, logs),
            SkillSource::Upstream => self.handle_upstream_enter(terminal, skills, logs),
        }
    }

    pub(crate) fn show_selected_content(
        &self,
        terminal: &mut DefaultTerminal,
        skills: &Skills,
        logs: &mut Vec<String>,
    ) -> Result<()> {
        let Some(row) = self.selected_skill(skills)? else {
            return Ok(());
        };
        let path = if let Some(target_name) = self.selected_target_name(skills)? {
            row.target_paths
                .get(&target_name)
                .or(row.source_path.as_ref())
        } else {
            row.source_path
                .as_ref()
                .or_else(|| row.target_paths.values().next())
        };
        let path = path.cloned();
        self.show_skill(terminal, &row, path.as_deref(), &row.skill, logs)
    }

    pub(crate) fn show_upstream_local_diff(
        &self,
        terminal: &mut DefaultTerminal,
        skills: &Skills,
        logs: &mut Vec<String>,
    ) -> Result<()> {
        let Some(row) = self.selected_skill(skills)? else {
            return Ok(());
        };
        let upstream = if row.origin == "upstream" {
            row.source_path.clone()
        } else {
            skills.upstream_skill_path(&row.skill)
        };
        let Some(upstream) = upstream else {
            logs.push(format!("no upstream source for {}", row.skill));
            return Ok(());
        };
        let local = skills.local_upstream_copy_path(&row.skill);
        if !local.exists() {
            logs.push(format!(
                "no local copy for {}: {}",
                row.skill,
                local.display()
            ));
            return Ok(());
        }
        if let Err(error) = show_file_diff(
            terminal,
            &upstream.join(SKILL_FILE),
            &local.join(SKILL_FILE),
            &format!("{} upstream/local diff", row.skill),
        ) {
            logs.push(format!("diff failed: {error:#}"));
        }
        Ok(())
    }

    pub(crate) fn render(&self, frame: &mut Frame, area: Rect, skills: &Skills) {
        let [source_tabs, content] =
            Layout::vertical([Constraint::Length(3), Constraint::Min(3)]).areas(area);
        let tabs = Tabs::new(["Local", "Upstream"])
            .select(self.source.index())
            .block(Block::default().title("Skills").borders(Borders::ALL))
            .highlight_style(cyan_bold());
        frame.render_widget(tabs, source_tabs);

        match self.source {
            SkillSource::Local => self.render_local(frame, content, skills),
            SkillSource::Upstream => self.render_upstream(frame, content, skills),
        }
    }

    fn selected_row(&self) -> usize {
        match self.source {
            SkillSource::Local => self.local_selected_row,
            SkillSource::Upstream => self.upstream_selected_row,
        }
    }

    fn handle_local_enter(
        &mut self,
        terminal: &mut DefaultTerminal,
        skills: &mut Skills,
        logs: &mut Vec<String>,
    ) -> Result<()> {
        let Some(row) = self.selected_skill(skills)? else {
            return Ok(());
        };
        let Some(target_name) = self.selected_target_name(skills)? else {
            return self.show_skill(terminal, &row, row.source_path.as_deref(), &row.skill, logs);
        };
        let status = row
            .cells
            .get(self.selected_column())
            .map(String::as_str)
            .unwrap_or("-");

        if status == "missing" {
            let choices = ["copy", "view source", "cancel"];
            match prompt_choice(terminal, "missing skill", &choices)? {
                Some(0) => self.copy_skill(skills, &row, &target_name, false, logs),
                Some(1) => {
                    self.show_skill(terminal, &row, row.source_path.as_deref(), "source", logs)?
                }
                _ => {}
            }
            return Ok(());
        }

        let has_source = row.source_path.is_some();
        let choices = if has_source {
            vec![
                "overwrite",
                "view runtime",
                "diff",
                "view source",
                "delete",
                "cancel",
            ]
        } else {
            vec!["view runtime", "delete", "cancel"]
        };
        let Some(choice) = prompt_choice(terminal, &format!("{status} skill"), &choices)? else {
            return Ok(());
        };
        match choices[choice] {
            "overwrite" => {
                let destination = row.target_paths.get(&target_name);
                if confirm(
                    terminal,
                    &format!(
                        "overwrite {}?",
                        destination
                            .map(|path| path.display().to_string())
                            .unwrap_or_else(|| row.skill.clone())
                    ),
                )? {
                    self.copy_skill(skills, &row, &target_name, true, logs);
                }
            }
            "view runtime" => self.show_skill(
                terminal,
                &row,
                row.target_paths.get(&target_name).map(PathBuf::as_path),
                "runtime",
                logs,
            )?,
            "diff" => self.show_skill_diff(terminal, &row, &target_name, logs)?,
            "view source" => {
                self.show_skill(terminal, &row, row.source_path.as_deref(), "source", logs)?
            }
            "delete" => {
                let destination = row.target_paths.get(&target_name);
                if confirm(
                    terminal,
                    &format!(
                        "delete {}?",
                        destination
                            .map(|path| path.display().to_string())
                            .unwrap_or_else(|| row.skill.clone())
                    ),
                )? {
                    self.delete_skill(skills, &row, &target_name, logs);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_upstream_enter(
        &mut self,
        terminal: &mut DefaultTerminal,
        skills: &mut Skills,
        logs: &mut Vec<String>,
    ) -> Result<()> {
        let Some(row) = self.selected_skill(skills)? else {
            return Ok(());
        };
        let choices = ["copy to local", "diff local", "view source", "cancel"];
        match prompt_choice(terminal, &format!("{} upstream", row.skill), &choices)? {
            Some(0) => {
                let destination = skills.local_upstream_copy_path(&row.skill);
                let overwrite = destination.exists() || destination.is_symlink();
                if !overwrite
                    || confirm(
                        terminal,
                        &format!("overwrite local skill at {}?", destination.display()),
                    )?
                {
                    match skills.copy_upstream(&row, overwrite) {
                        Ok(_) => logs.push(format!("copied upstream {} -> local", row.skill)),
                        Err(error) => {
                            logs.push(format!("local copy failed {}: {error:#}", row.skill))
                        }
                    }
                }
            }
            Some(1) => self.show_upstream_local_diff(terminal, skills, logs)?,
            Some(2) => self.show_skill(
                terminal,
                &row,
                row.source_path.as_deref(),
                "upstream source",
                logs,
            )?,
            _ => {}
        }
        Ok(())
    }

    fn show_skill(
        &self,
        terminal: &mut DefaultTerminal,
        row: &TableRow,
        path: Option<&Path>,
        title: &str,
        logs: &mut Vec<String>,
    ) -> Result<()> {
        let Some(path) = path else {
            logs.push(format!("no content path for {}", row.skill));
            return Ok(());
        };
        show_file(terminal, &path.join(SKILL_FILE), title, logs)
    }

    fn show_skill_diff(
        &self,
        terminal: &mut DefaultTerminal,
        row: &TableRow,
        target_name: &str,
        logs: &mut Vec<String>,
    ) -> Result<()> {
        let Some(source) = row.source_path.as_ref() else {
            logs.push(format!("no source path for {}", row.skill));
            return Ok(());
        };
        let Some(target) = row.target_paths.get(target_name) else {
            logs.push(format!("no runtime path for {} {target_name}", row.skill));
            return Ok(());
        };
        if let Err(error) = show_file_diff(
            terminal,
            &source.join(SKILL_FILE),
            &target.join(SKILL_FILE),
            &format!("{} diff", row.skill),
        ) {
            logs.push(format!("diff failed: {error:#}"));
        }
        Ok(())
    }

    fn copy_skill(
        &mut self,
        skills: &mut Skills,
        row: &TableRow,
        target_name: &str,
        overwrite: bool,
        logs: &mut Vec<String>,
    ) {
        match skills.copy(row, target_name, overwrite) {
            Ok(_) => logs.push(format!("copied {} -> {target_name}", row.skill)),
            Err(error) => logs.push(format!("copy failed {}: {error:#}", row.skill)),
        }
        self.clamp(skills);
    }

    fn delete_skill(
        &mut self,
        skills: &mut Skills,
        row: &TableRow,
        target_name: &str,
        logs: &mut Vec<String>,
    ) {
        match skills.delete(row, target_name) {
            Ok(_) => logs.push(format!("deleted {} from {target_name}", row.skill)),
            Err(error) => logs.push(format!("delete failed {}: {error:#}", row.skill)),
        }
        self.clamp(skills);
    }

    fn render_local(&self, frame: &mut Frame, area: Rect, skills: &Skills) {
        let Ok((headers, rows)) = skills.local_rows() else {
            frame.render_widget(Paragraph::new("failed to build local rows"), area);
            return;
        };
        let mut widths = vec![Constraint::Min(16), Constraint::Min(24)];
        widths.extend(skills.targets().iter().map(|_| Constraint::Length(10)));
        let table = Table::new(table_rows(rows), widths)
            .header(header_row(headers))
            .block(
                Block::default()
                    .title(format!(
                        "Local — {} source skills",
                        skills.source().skills.len()
                    ))
                    .borders(Borders::ALL),
            )
            .row_highlight_style(Style::default().add_modifier(Modifier::BOLD))
            .cell_highlight_style(Style::default().add_modifier(Modifier::REVERSED))
            .highlight_symbol("> ");
        let mut state = TableState::new()
            .with_selected_cell(Some((self.local_selected_row, self.local_selected_col)));
        frame.render_stateful_widget(table, area, &mut state);
    }

    fn render_upstream(&self, frame: &mut Frame, area: Rect, skills: &Skills) {
        let Ok((headers, rows)) = skills.upstream_rows() else {
            frame.render_widget(Paragraph::new("failed to build upstream rows"), area);
            return;
        };
        let table = Table::new(
            table_rows(rows),
            [
                Constraint::Min(16),
                Constraint::Min(32),
                Constraint::Length(10),
            ],
        )
        .header(header_row(headers))
        .block(
            Block::default()
                .title(format!(
                    "Upstream — {} sources",
                    skills.upstream_sources().len()
                ))
                .borders(Borders::ALL),
        )
        .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("> ");
        let mut state = TableState::new().with_selected(Some(self.upstream_selected_row));
        frame.render_stateful_widget(table, area, &mut state);
    }
}

fn table_rows(rows: Vec<TableRow>) -> impl Iterator<Item = Row<'static>> {
    rows.into_iter().map(|row| {
        Row::new(row.cells.into_iter().enumerate().map(|(index, cell)| {
            let style = if index >= 2 {
                status_style(&cell)
            } else {
                Style::default()
            };
            Cell::from(cell).style(style)
        }))
    })
}
