use std::path::Path;

use anyhow::Result;
use directories::BaseDirs;
use ratatui::DefaultTerminal;
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::Modifier;
use ratatui::widgets::{Block, Borders, Cell, Row, Table, TableState};

use crate::agent::{Agent, Agents};

use crate::terminal::{
    clamp_index, confirm, header_row, next_index, prompt_choice, show_file, show_file_diff,
};

#[derive(Debug, Default)]
pub(crate) struct AgentTab {
    selected_row: usize,
}

impl AgentTab {
    pub(crate) fn selected(&self, agents: &Agents) -> Option<Agent> {
        agents.items().get(self.selected_row).cloned()
    }

    pub(crate) fn move_down(&mut self, agents: &Agents) {
        self.selected_row = next_index(self.selected_row, agents.items().len());
    }

    pub(crate) fn move_up(&mut self) {
        self.selected_row = self.selected_row.saturating_sub(1);
    }

    pub(crate) fn clamp(&mut self, agents: &Agents) {
        self.selected_row = clamp_index(self.selected_row, agents.items().len());
    }

    pub(crate) fn handle_enter(
        &self,
        terminal: &mut DefaultTerminal,
        agents: &mut Agents,
        logs: &mut Vec<String>,
    ) -> Result<()> {
        let Some(agent) = self.selected(agents) else {
            return Ok(());
        };
        let choices = ["diff", "view runtime", "view source", "overwrite", "cancel"];
        match prompt_choice(terminal, agent.name(), &choices)? {
            Some(0) => show_file_diff(
                terminal,
                agents.source(),
                agent.instruction().path(),
                &format!("{} Instruction diff", agent.name()),
            )
            .unwrap_or_else(|error| logs.push(format!("diff failed: {error:#}"))),
            Some(1) => show_file(
                terminal,
                agent.instruction().path(),
                &format!("{} Instruction", agent.name()),
                logs,
            )?,
            Some(2) => {
                let source = agents.source().to_path_buf();
                show_file(terminal, &source, "Instruction source", logs)?
            }
            Some(3)
                if confirm(
                    terminal,
                    &format!(
                        "overwrite Instruction at {}?",
                        agent.instruction().path().display()
                    ),
                )? =>
            {
                match agents.sync(agent.name()) {
                    Ok(_) => logs.push(format!("synced Instruction -> {}", agent.name())),
                    Err(error) => logs.push(format!(
                        "Instruction sync failed {}: {error:#}",
                        agent.name()
                    )),
                }
            }
            _ => {}
        }
        Ok(())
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
        let path = if agent.instruction().path().exists() {
            agent.instruction().path().to_path_buf()
        } else {
            agents.source().to_path_buf()
        };
        show_file(terminal, &path, agent.name(), logs)
    }

    pub(crate) fn render(&self, frame: &mut Frame, area: Rect, agents: &Agents) {
        let rows = agents.items().iter().map(|agent| {
            let sections = agent
                .instruction()
                .sections()
                .iter()
                .map(|section| section.heading())
                .collect::<Vec<_>>()
                .join(", ");
            Row::new([
                Cell::from(agent.name().to_owned()),
                Cell::from(if agent.installed() { "Yes" } else { "No" }),
                Cell::from(display_instruction_path(agent.instruction().path())),
                Cell::from(sections),
            ])
        });
        let table = Table::new(
            rows,
            [
                Constraint::Length(12),
                Constraint::Length(11),
                Constraint::Length(32),
                Constraint::Min(20),
            ],
        )
        .header(header_row(
            ["Agent", "Installed", "Instruction Path", "Sections"].map(str::to_owned),
        ))
        .block(Block::default().title("Instruction").borders(Borders::ALL))
        .row_highlight_style(ratatui::style::Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("> ");
        let mut state = TableState::new().with_selected(Some(self.selected_row));
        frame.render_stateful_widget(table, area, &mut state);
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
