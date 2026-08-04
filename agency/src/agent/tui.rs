use std::path::Path;

use anyhow::Result;
use directories::BaseDirs;
use ratatui::DefaultTerminal;
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::Modifier;
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table, TableState};

use crate::agent::{Agent, Agents};

use crate::terminal::{clamp_index, header_row, next_index, show_file};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum AgentDetailTab {
    #[default]
    Instructions,
    Usage,
}

impl AgentDetailTab {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Instructions => Self::Usage,
            Self::Usage => Self::Instructions,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct AgentTab {
    selected_row: usize,
    selected_instruction: usize,
    detail_tab: Option<AgentDetailTab>,
}

impl AgentTab {
    pub(crate) fn selected(&self, agents: &Agents) -> Option<Agent> {
        agents.items().get(self.selected_row).cloned()
    }

    pub(crate) fn move_down(&mut self, agents: &Agents) {
        match self.detail_tab {
            Some(AgentDetailTab::Instructions) => {
                let count = self
                    .selected(agents)
                    .map_or(0, |agent| agent.instruction_summaries().len());
                self.selected_instruction = next_index(self.selected_instruction, count);
            }
            Some(AgentDetailTab::Usage) => {}
            None => self.selected_row = next_index(self.selected_row, agents.items().len()),
        }
    }

    pub(crate) fn move_up(&mut self) {
        match self.detail_tab {
            Some(AgentDetailTab::Instructions) => {
                self.selected_instruction = self.selected_instruction.saturating_sub(1);
            }
            Some(AgentDetailTab::Usage) => {}
            None => self.selected_row = self.selected_row.saturating_sub(1),
        }
    }

    pub(crate) fn clamp(&mut self, agents: &Agents) {
        self.selected_row = clamp_index(self.selected_row, agents.items().len());
        let instruction_count = self
            .selected(agents)
            .map_or(0, |agent| agent.instruction_summaries().len());
        self.selected_instruction = clamp_index(self.selected_instruction, instruction_count);
    }

    pub(crate) fn open_selected(&mut self, agents: &Agents) {
        if self.detail_tab.is_none() && self.selected(agents).is_some() {
            self.selected_instruction = 0;
            self.detail_tab = Some(AgentDetailTab::Instructions);
        }
    }

    pub(crate) fn close_detail(&mut self) {
        self.detail_tab = None;
    }

    pub(crate) fn detail_tab(&self) -> Option<AgentDetailTab> {
        self.detail_tab
    }

    pub(crate) fn switch_detail_tab(&mut self) {
        if let Some(tab) = self.detail_tab {
            self.detail_tab = Some(tab.next());
        }
    }

    pub(crate) fn show_selected_content(
        &self,
        terminal: &mut DefaultTerminal,
        agents: &Agents,
        logs: &mut Vec<String>,
    ) -> Result<()> {
        let Some(agent) = self.selected(agents) else {
            return Ok(());
        };
        if !agent.instruction().path().exists() {
            logs.push(format!(
                "Instruction is not registered for {}",
                agent.name()
            ));
            return Ok(());
        }
        show_file(terminal, agent.instruction().path(), agent.name(), logs)
    }

    pub(crate) fn render(&self, frame: &mut Frame, area: Rect, agents: &Agents) {
        if let Some(detail_tab) = self.detail_tab {
            self.render_detail(frame, area, agents, detail_tab);
            return;
        }

        let rows = agents.items().iter().map(|agent| {
            let status = match agent.stale_section_count() {
                0 => "-".to_owned(),
                stale => format!("{stale} Stale"),
            };
            Row::new([
                Cell::from(agent.name().to_owned()),
                Cell::from(if agent.installed() { "Yes" } else { "No" }),
                Cell::from(display_instruction_path(agent.instruction().path())),
                Cell::from(agent.section_count().to_string()),
                Cell::from(status),
            ])
        });
        let table = Table::new(
            rows,
            [
                Constraint::Length(12),
                Constraint::Length(11),
                Constraint::Length(32),
                Constraint::Length(10),
                Constraint::Min(12),
            ],
        )
        .header(header_row(
            [
                "Agent",
                "Installed",
                "Instruction Path",
                "Sections",
                "Status",
            ]
            .map(str::to_owned),
        ))
        .block(
            Block::default()
                .title(format!(
                    "Instruction · {} available sections",
                    agents.available_section_count()
                ))
                .borders(Borders::ALL),
        )
        .row_highlight_style(ratatui::style::Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("> ");
        let mut state = TableState::new().with_selected(Some(self.selected_row));
        frame.render_stateful_widget(table, area, &mut state);
    }

    fn render_detail(
        &self,
        frame: &mut Frame,
        area: Rect,
        agents: &Agents,
        detail_tab: AgentDetailTab,
    ) {
        let Some(agent) = self.selected(agents) else {
            return;
        };
        match detail_tab {
            AgentDetailTab::Instructions => {
                let rows = agent.instruction_summaries().iter().map(|instruction| {
                    Row::new([
                        Cell::from(instruction.heading().to_owned()),
                        Cell::from(instruction.registration().label()),
                        Cell::from(instruction.status().label()),
                    ])
                });
                let table = Table::new(
                    rows,
                    [
                        Constraint::Min(32),
                        Constraint::Length(16),
                        Constraint::Length(12),
                    ],
                )
                .header(header_row([
                    "Instruction".to_owned(),
                    "Registration".to_owned(),
                    "Status".to_owned(),
                ]))
                .block(
                    Block::default()
                        .title(display_instruction_path(agent.instruction().path()))
                        .borders(Borders::ALL),
                )
                .row_highlight_style(
                    ratatui::style::Style::default().add_modifier(Modifier::REVERSED),
                )
                .highlight_symbol("> ");
                let mut state = TableState::new().with_selected(Some(self.selected_instruction));
                frame.render_stateful_widget(table, area, &mut state);
            }
            AgentDetailTab::Usage => frame.render_widget(
                Paragraph::new("Usage data is not available yet.")
                    .block(Block::default().borders(Borders::ALL)),
                area,
            ),
        }
    }
}

fn display_instruction_path(path: &Path) -> String {
    BaseDirs::new().map_or_else(
        || path.display().to_string(),
        |dirs| display_path(path, dirs.home_dir()),
    )
}

fn display_path(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(relative) if relative.as_os_str().is_empty() => "~".to_owned(),
        Ok(relative) => Path::new("~").join(relative).display().to_string(),
        Err(_) => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_home_prefix_with_tilde() {
        assert_eq!(
            display_path(
                Path::new("/Users/example/.claude/CLAUDE.md"),
                Path::new("/Users/example")
            ),
            "~/.claude/CLAUDE.md"
        );
    }

    #[test]
    fn keeps_path_outside_home_absolute() {
        assert_eq!(
            display_path(
                Path::new("/opt/agency/AGENTS.md"),
                Path::new("/Users/example")
            ),
            "/opt/agency/AGENTS.md"
        );
    }
}
