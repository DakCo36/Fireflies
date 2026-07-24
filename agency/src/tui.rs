use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use directories::BaseDirs;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table, TableState, Wrap};
use ratatui::{DefaultTerminal, Frame};
use serde::{Deserialize, Serialize};
use similar::{Algorithm, DiffOp, capture_diff_slices};

use crate::agency::{Agency, InstructionRow, TableRow};

const RULES_TAB: usize = 0;
const SKILLS_TAB: usize = 1;
const LOCAL_SKILLS_TAB: usize = 0;
const UPSTREAM_SKILLS_TAB: usize = 1;
const SKILL_FILE: &str = "SKILL.md";
const UI_STATE_DIRECTORY: &str = "agency";
const UI_STATE_FILE: &str = "ui-state.json";
const RULES_TAB_ID: &str = "rules";
const SKILLS_TAB_ID: &str = "skills";
const LOCAL_SKILLS_TAB_ID: &str = "local";
const UPSTREAM_SKILLS_TAB_ID: &str = "upstream";
const APP_LABEL: &str = concat!("Agency (", env!("CARGO_PKG_VERSION"), ")");
const RULES_TAB_LABEL: &str = " Rules ";
const SKILLS_TAB_LABEL: &str = " Skills ";
const HEADER_MINIMUM_GAP: u16 = 2;
const TAB_BAR_BACKGROUND: Color = Color::Rgb(40, 42, 50);
const ACTIVE_TAB_BACKGROUND: Color = Color::Rgb(57, 60, 70);
const ACTIVE_TAB_FOREGROUND: Color = Color::Rgb(245, 245, 247);
const INACTIVE_TAB_FOREGROUND: Color = Color::Rgb(174, 176, 184);

pub fn run(agency: Agency) -> Result<()> {
    let mut app = App::new(agency);
    ratatui::run(|terminal| app.run(terminal))
}

struct App {
    agency: Agency,
    state_path: Option<PathBuf>,
    active_primary_tab: usize,
    active_skills_tab: usize,
    selected_row: usize,
    selected_col: usize,
    upstream_selected_row: usize,
    logs: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct UiState {
    primary_tab: String,
    skills_tab: String,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            primary_tab: RULES_TAB_ID.to_owned(),
            skills_tab: LOCAL_SKILLS_TAB_ID.to_owned(),
        }
    }
}

impl App {
    fn new(agency: Agency) -> Self {
        Self::with_state_path(agency, default_ui_state_path())
    }

    fn with_state_path(agency: Agency, state_path: Option<PathBuf>) -> Self {
        let state = state_path.as_deref().map(load_ui_state).unwrap_or_default();
        Self {
            agency,
            state_path,
            active_primary_tab: match state.primary_tab.as_str() {
                SKILLS_TAB_ID => SKILLS_TAB,
                _ => RULES_TAB,
            },
            active_skills_tab: match state.skills_tab.as_str() {
                UPSTREAM_SKILLS_TAB_ID => UPSTREAM_SKILLS_TAB,
                _ => LOCAL_SKILLS_TAB,
            },
            selected_row: 0,
            selected_col: 0,
            upstream_selected_row: 0,
            logs: vec![
                "Tab Rules/Skills  Shift-Tab Local/Upstream  Enter menu/view  q quit".to_owned(),
            ],
        }
    }

    fn run(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        loop {
            terminal.draw(|frame| render(frame, self))?;
            let key = read_key()?;
            match key.code {
                KeyCode::Char('q') | KeyCode::Esc => {
                    if confirm(terminal, "Exit Agency?")? {
                        return Ok(());
                    }
                }
                KeyCode::Tab => self.switch_primary_tab(),
                KeyCode::BackTab => self.switch_skills_tab(),
                KeyCode::Down | KeyCode::Char('j') => self.move_down(),
                KeyCode::Up | KeyCode::Char('k') => self.move_up(),
                KeyCode::Right | KeyCode::Char('l') => self.move_right(),
                KeyCode::Left | KeyCode::Char('h') => self.move_left(),
                KeyCode::Char('r') => self.refresh(),
                KeyCode::Char('v') => self.show_selected_content(terminal)?,
                KeyCode::Char('u') => self.show_upstream_local_diff(terminal)?,
                KeyCode::Enter => self.handle_enter(terminal)?,
                _ => {}
            }
        }
    }

    fn total_local_rows(&self) -> usize {
        self.agency
            .local_rows()
            .map(|(_, rows)| rows.len())
            .unwrap_or_default()
    }

    fn in_instructions(&self) -> bool {
        self.active_primary_tab == RULES_TAB
    }

    fn selected_instruction(&self) -> Option<InstructionRow> {
        self.in_instructions()
            .then(|| self.agency.instructions().get(self.selected_row).cloned())
            .flatten()
    }

    fn selected_skill(&self) -> Result<Option<TableRow>> {
        if self.active_primary_tab != SKILLS_TAB {
            return Ok(None);
        }
        let rows = if self.active_skills_tab == UPSTREAM_SKILLS_TAB {
            self.agency.upstream_rows()?.1
        } else {
            self.agency.local_rows()?.1
        };
        let index = if self.active_skills_tab == UPSTREAM_SKILLS_TAB {
            self.upstream_selected_row
        } else {
            self.selected_row
        };
        Ok(rows.get(index).cloned())
    }

    fn selected_target_name(&self) -> Result<Option<String>> {
        if self.in_instructions()
            || self.active_skills_tab == UPSTREAM_SKILLS_TAB
            || self.selected_col < 2
        {
            return Ok(None);
        }
        Ok(self.agency.local_rows()?.0.get(self.selected_col).cloned())
    }

    fn move_down(&mut self) {
        if self.in_instructions() {
            self.selected_row = next_index(self.selected_row, self.agency.instructions().len());
        } else if self.active_skills_tab == UPSTREAM_SKILLS_TAB {
            let count = self
                .agency
                .upstream_rows()
                .map(|(_, rows)| rows.len())
                .unwrap_or_default();
            self.upstream_selected_row = next_index(self.upstream_selected_row, count);
        } else {
            self.selected_row = next_index(self.selected_row, self.total_local_rows());
        }
    }

    fn move_up(&mut self) {
        if !self.in_instructions() && self.active_skills_tab == UPSTREAM_SKILLS_TAB {
            self.upstream_selected_row = self.upstream_selected_row.saturating_sub(1);
        } else {
            self.selected_row = self.selected_row.saturating_sub(1);
        }
    }

    fn move_right(&mut self) {
        if self.in_instructions() || self.active_skills_tab != LOCAL_SKILLS_TAB {
            return;
        }
        let columns = self
            .agency
            .local_rows()
            .map(|(headers, _)| headers.len())
            .unwrap_or_default();
        self.selected_col = next_index(self.selected_col, columns);
    }

    fn move_left(&mut self) {
        if !self.in_instructions() && self.active_skills_tab == LOCAL_SKILLS_TAB {
            self.selected_col = self.selected_col.saturating_sub(1);
        }
    }

    fn switch_primary_tab(&mut self) {
        self.active_primary_tab = if self.active_primary_tab == RULES_TAB {
            SKILLS_TAB
        } else {
            RULES_TAB
        };
        self.clamp_selection();
        self.persist_tab_state();
        self.log(if self.active_primary_tab == RULES_TAB {
            "tab -> rules"
        } else {
            "tab -> skills"
        });
    }

    fn switch_skills_tab(&mut self) {
        if self.active_primary_tab != SKILLS_TAB {
            return;
        }
        self.active_skills_tab = if self.active_skills_tab == LOCAL_SKILLS_TAB {
            UPSTREAM_SKILLS_TAB
        } else {
            LOCAL_SKILLS_TAB
        };
        self.clamp_selection();
        self.persist_tab_state();
        self.log(if self.active_skills_tab == LOCAL_SKILLS_TAB {
            "skills tab -> local"
        } else {
            "skills tab -> upstream"
        });
    }

    fn persist_tab_state(&mut self) {
        let Some(state_path) = self.state_path.as_deref() else {
            return;
        };
        let state = UiState {
            primary_tab: if self.active_primary_tab == RULES_TAB {
                RULES_TAB_ID
            } else {
                SKILLS_TAB_ID
            }
            .to_owned(),
            skills_tab: if self.active_skills_tab == LOCAL_SKILLS_TAB {
                LOCAL_SKILLS_TAB_ID
            } else {
                UPSTREAM_SKILLS_TAB_ID
            }
            .to_owned(),
        };
        if let Err(error) = save_ui_state(state_path, &state) {
            self.log(format!("save tab state failed: {error:#}"));
        }
    }

    fn refresh(&mut self) {
        match self.agency.reload() {
            Ok(()) => {
                self.clamp_selection();
                self.log("refreshed");
            }
            Err(error) => self.log(format!("refresh failed: {error:#}")),
        }
    }

    fn clamp_selection(&mut self) {
        let selected_row_count = if self.in_instructions() {
            self.agency.instructions().len()
        } else {
            self.total_local_rows()
        };
        self.selected_row = clamp_index(self.selected_row, selected_row_count);
        let upstream_count = self
            .agency
            .upstream_rows()
            .map(|(_, rows)| rows.len())
            .unwrap_or_default();
        self.upstream_selected_row = clamp_index(self.upstream_selected_row, upstream_count);
        let column_count = self
            .agency
            .local_rows()
            .map(|(headers, _)| headers.len())
            .unwrap_or_default();
        self.selected_col = clamp_index(self.selected_col, column_count);
    }

    fn handle_enter(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        if self.in_instructions() {
            return self.handle_instruction_enter(terminal);
        }
        if self.active_skills_tab == UPSTREAM_SKILLS_TAB {
            return self.handle_upstream_enter(terminal);
        }
        let Some(row) = self.selected_skill()? else {
            return Ok(());
        };
        let Some(target_name) = self.selected_target_name()? else {
            return self.show_skill(terminal, &row, row.source_path.as_deref(), &row.skill);
        };
        let status = row
            .cells
            .get(self.selected_col)
            .map(String::as_str)
            .unwrap_or("-");

        if status == "missing" {
            let choices = ["copy", "view source", "cancel"];
            match prompt_choice(terminal, "missing skill", &choices)? {
                Some(0) => self.copy_skill(&row, &target_name, false),
                Some(1) => self.show_skill(terminal, &row, row.source_path.as_deref(), "source")?,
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
                    self.copy_skill(&row, &target_name, true);
                }
            }
            "view runtime" => self.show_skill(
                terminal,
                &row,
                row.target_paths.get(&target_name).map(PathBuf::as_path),
                "runtime",
            )?,
            "diff" => self.show_skill_diff(terminal, &row, &target_name)?,
            "view source" => {
                self.show_skill(terminal, &row, row.source_path.as_deref(), "source")?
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
                    self.delete_skill(&row, &target_name);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_upstream_enter(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        let Some(row) = self.selected_skill()? else {
            return Ok(());
        };
        let choices = ["copy to local", "diff local", "view source", "cancel"];
        match prompt_choice(terminal, &format!("{} upstream", row.skill), &choices)? {
            Some(0) => {
                let destination = self.agency.local_upstream_copy_path(&row.skill);
                let overwrite = destination.exists() || destination.is_symlink();
                if !overwrite
                    || confirm(
                        terminal,
                        &format!("overwrite local skill at {}?", destination.display()),
                    )?
                {
                    match self.agency.copy_upstream_to_local(&row, overwrite) {
                        Ok(_) => self.log(format!("copied upstream {} -> local", row.skill)),
                        Err(error) => {
                            self.log(format!("local copy failed {}: {error:#}", row.skill))
                        }
                    }
                }
            }
            Some(1) => self.show_upstream_local_diff(terminal)?,
            Some(2) => self.show_skill(
                terminal,
                &row,
                row.source_path.as_deref(),
                "upstream source",
            )?,
            _ => {}
        }
        Ok(())
    }

    fn handle_instruction_enter(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        let Some(row) = self.selected_instruction() else {
            return Ok(());
        };
        let choices = ["diff", "view runtime", "view source", "overwrite", "cancel"];
        match prompt_choice(terminal, &format!("{} Rules", row.name), &choices)? {
            Some(0) => show_file_diff(
                terminal,
                self.agency.instructions_source(),
                &row.path,
                &format!("{} Rules diff", row.name),
            )
            .unwrap_or_else(|error| self.log(format!("diff failed: {error:#}"))),
            Some(1) => self.show_file(terminal, &row.path, &format!("{} runtime", row.name))?,
            Some(2) => {
                let source = self.agency.instructions_source().to_path_buf();
                self.show_file(terminal, &source, "Rules source")?
            }
            Some(3)
                if confirm(
                    terminal,
                    &format!("overwrite Rules at {}?", row.path.display()),
                )? =>
            {
                match self.agency.sync_instruction(&row.name) {
                    Ok(_) => self.log(format!("synced Rules -> {}", row.name)),
                    Err(error) => self.log(format!("Rules sync failed {}: {error:#}", row.name)),
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn show_selected_content(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        if let Some(row) = self.selected_instruction() {
            let path = if row.path.exists() {
                row.path
            } else {
                self.agency.instructions_source().to_path_buf()
            };
            return self.show_file(terminal, &path, &row.name);
        }
        let Some(row) = self.selected_skill()? else {
            return Ok(());
        };
        let path = if let Some(target_name) = self.selected_target_name()? {
            row.target_paths
                .get(&target_name)
                .or(row.source_path.as_ref())
        } else {
            row.source_path
                .as_ref()
                .or_else(|| row.target_paths.values().next())
        };
        let path = path.cloned();
        self.show_skill(terminal, &row, path.as_deref(), &row.skill)
    }

    fn show_skill(
        &mut self,
        terminal: &mut DefaultTerminal,
        row: &TableRow,
        path: Option<&Path>,
        title: &str,
    ) -> Result<()> {
        let Some(path) = path else {
            self.log(format!("no content path for {}", row.skill));
            return Ok(());
        };
        self.show_file(terminal, &path.join(SKILL_FILE), title)
    }

    fn show_file(
        &mut self,
        terminal: &mut DefaultTerminal,
        path: &Path,
        title: &str,
    ) -> Result<()> {
        if !path.exists() {
            self.log(format!("missing file: {}", path.display()));
            return Ok(());
        }
        match read_lines(path) {
            Ok(lines) => show_pager(terminal, title, &lines),
            Err(error) => {
                self.log(format!("view failed: {error:#}"));
                Ok(())
            }
        }
    }

    fn show_skill_diff(
        &mut self,
        terminal: &mut DefaultTerminal,
        row: &TableRow,
        target_name: &str,
    ) -> Result<()> {
        let Some(source) = row.source_path.as_ref() else {
            self.log(format!("no source path for {}", row.skill));
            return Ok(());
        };
        let Some(target) = row.target_paths.get(target_name) else {
            self.log(format!("no runtime path for {} {target_name}", row.skill));
            return Ok(());
        };
        if let Err(error) = show_file_diff(
            terminal,
            &source.join(SKILL_FILE),
            &target.join(SKILL_FILE),
            &format!("{} diff", row.skill),
        ) {
            self.log(format!("diff failed: {error:#}"));
        }
        Ok(())
    }

    fn show_upstream_local_diff(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        if self.in_instructions() {
            return Ok(());
        }
        let Some(row) = self.selected_skill()? else {
            return Ok(());
        };
        let upstream = if row.origin == "upstream" {
            row.source_path.clone()
        } else {
            self.agency.upstream_skill_path(&row.skill)
        };
        let Some(upstream) = upstream else {
            self.log(format!("no upstream source for {}", row.skill));
            return Ok(());
        };
        let local = self.agency.local_upstream_copy_path(&row.skill);
        if !local.exists() {
            self.log(format!(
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
            self.log(format!("diff failed: {error:#}"));
        }
        Ok(())
    }

    fn copy_skill(&mut self, row: &TableRow, target_name: &str, overwrite: bool) {
        match self.agency.copy_skill(row, target_name, overwrite) {
            Ok(_) => self.log(format!("copied {} -> {target_name}", row.skill)),
            Err(error) => self.log(format!("copy failed {}: {error:#}", row.skill)),
        }
        self.clamp_selection();
    }

    fn delete_skill(&mut self, row: &TableRow, target_name: &str) {
        match self.agency.delete_skill(row, target_name) {
            Ok(_) => self.log(format!("deleted {} from {target_name}", row.skill)),
            Err(error) => self.log(format!("delete failed {}: {error:#}", row.skill)),
        }
        self.clamp_selection();
    }

    fn log(&mut self, message: impl Into<String>) {
        self.logs.push(message.into());
    }
}

fn default_ui_state_path() -> Option<PathBuf> {
    BaseDirs::new().map(|dirs| {
        dirs.config_dir()
            .join(UI_STATE_DIRECTORY)
            .join(UI_STATE_FILE)
    })
}

fn load_ui_state(path: &Path) -> UiState {
    fs::read_to_string(path)
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())
        .unwrap_or_default()
}

fn save_ui_state(path: &Path, state: &UiState) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create UI state directory {}", parent.display()))?;
    }
    let content = serde_json::to_string_pretty(state).context("serialize UI state")?;
    fs::write(path, content).with_context(|| format!("write UI state {}", path.display()))
}

fn render(frame: &mut Frame, app: &App) {
    let [header, content, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(5),
        Constraint::Length(4),
    ])
    .areas(frame.area());
    render_header(frame, header, app);

    if app.active_primary_tab == RULES_TAB {
        render_rules(frame, content, app);
    } else {
        render_skills_page(frame, content, app);
    }

    let logs = app
        .logs
        .iter()
        .rev()
        .take(2)
        .rev()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    frame.render_widget(
        Paragraph::new(logs).block(Block::default().title("Log").borders(Borders::ALL)),
        footer,
    );
}

fn render_header(frame: &mut Frame, area: Rect, app: &App) {
    let bar_style = Style::default()
        .fg(INACTIVE_TAB_FOREGROUND)
        .bg(TAB_BAR_BACKGROUND);
    frame.render_widget(Block::default().style(bar_style), area);

    let tabs_area = Rect::new(area.x, area.y, area.width, 1);
    let active = primary_active_tab_style();
    let tabs = if app.active_primary_tab == RULES_TAB {
        Line::from(vec![
            Span::styled(RULES_TAB_LABEL, active),
            Span::styled(SKILLS_TAB_LABEL, bar_style),
        ])
    } else {
        Line::from(vec![
            Span::styled(RULES_TAB_LABEL, bar_style),
            Span::styled(SKILLS_TAB_LABEL, active),
        ])
    };
    frame.render_widget(Paragraph::new(tabs), tabs_area);

    let required_width = primary_tabs_width() + HEADER_MINIMUM_GAP + text_width(APP_LABEL);
    if area.width < required_width {
        return;
    }
    let label_width = text_width(APP_LABEL);
    let label_area = Rect::new(area.x + area.width - label_width, area.y, label_width, 1);
    frame.render_widget(
        Paragraph::new(APP_LABEL)
            .style(bar_style)
            .alignment(Alignment::Right),
        label_area,
    );
}

fn primary_tabs_width() -> u16 {
    text_width(RULES_TAB_LABEL) + text_width(SKILLS_TAB_LABEL)
}

fn text_width(text: &str) -> u16 {
    text.chars().count() as u16
}

fn render_skills_page(frame: &mut Frame, area: Rect, app: &App) {
    if app.active_skills_tab == LOCAL_SKILLS_TAB {
        render_skills(frame, area, app);
    } else {
        render_upstream(frame, area, app);
    }
}

fn render_rules(frame: &mut Frame, area: Rect, app: &App) {
    let rows = app.agency.instructions().iter().map(|row| {
        Row::new([
            Cell::from(row.name.clone()),
            Cell::from(row.status.clone()).style(status_style(&row.status)),
            Cell::from(row.path.display().to_string()),
        ])
    });
    let table = Table::new(
        rows,
        [
            Constraint::Length(12),
            Constraint::Length(10),
            Constraint::Min(20),
        ],
    )
    .header(header_row(["Target", "Status", "Path"].map(str::to_owned)))
    .block(Block::default().title("RULES").borders(Borders::ALL))
    .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED))
    .highlight_symbol("> ");
    let mut state = TableState::new().with_selected(Some(app.selected_row));
    frame.render_stateful_widget(table, area, &mut state);
}

fn render_skills(frame: &mut Frame, area: Rect, app: &App) {
    let Ok((headers, rows)) = app.agency.local_rows() else {
        frame.render_widget(Paragraph::new("failed to build local rows"), area);
        return;
    };
    let rows = table_rows(rows);
    let mut widths = vec![Constraint::Min(16), Constraint::Min(24)];
    widths.extend(app.agency.targets().iter().map(|_| Constraint::Length(10)));
    let table = Table::new(rows, widths)
        .header(header_row(headers))
        .block(
            Block::default()
                .title(skills_title(
                    app,
                    format!("{} source skills", app.agency.source().skills.len()),
                ))
                .borders(Borders::ALL),
        )
        .row_highlight_style(Style::default().add_modifier(Modifier::BOLD))
        .cell_highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("> ");
    let selected = Some((app.selected_row, app.selected_col));
    let mut state = TableState::new().with_selected_cell(selected);
    frame.render_stateful_widget(table, area, &mut state);
}

fn render_upstream(frame: &mut Frame, area: Rect, app: &App) {
    let Ok((headers, rows)) = app.agency.upstream_rows() else {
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
            .title(skills_title(
                app,
                format!("{} sources", app.agency.upstream_sources().len()),
            ))
            .borders(Borders::ALL),
    )
    .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED))
    .highlight_symbol("> ");
    let mut state = TableState::new().with_selected(Some(app.upstream_selected_row));
    frame.render_stateful_widget(table, area, &mut state);
}

fn skills_title(app: &App, detail: String) -> Line<'static> {
    let inactive = Style::default().fg(Color::DarkGray);
    let local_style = if app.active_skills_tab == LOCAL_SKILLS_TAB {
        secondary_active_tab_style()
    } else {
        inactive
    };
    let upstream_style = if app.active_skills_tab == UPSTREAM_SKILLS_TAB {
        secondary_active_tab_style()
    } else {
        inactive
    };
    Line::from(vec![
        Span::styled(" Skills ", cyan_bold()),
        Span::raw("  "),
        Span::styled(" Local ", local_style),
        Span::raw("  "),
        Span::styled(" Upstream ", upstream_style),
        Span::styled(format!("  {detail} "), inactive),
    ])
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

fn header_row(headers: impl IntoIterator<Item = String>) -> Row<'static> {
    Row::new(headers).style(cyan_bold())
}

fn prompt_choice(
    terminal: &mut DefaultTerminal,
    title: &str,
    choices: &[&str],
) -> Result<Option<usize>> {
    let mut selected = 0;
    loop {
        terminal.draw(|frame| {
            let area = centered_rect(frame.area(), 70, 8);
            frame.render_widget(Clear, area);
            let buttons = choices
                .iter()
                .enumerate()
                .flat_map(|(index, choice)| {
                    let style = if index == selected {
                        Style::default()
                            .fg(Color::Black)
                            .bg(Color::White)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                    };
                    [Span::styled(format!(" {choice} "), style), Span::raw(" ")]
                })
                .collect::<Vec<_>>();
            let text = vec![
                Line::from("Choose an action"),
                Line::from("h/l move  Enter select  Esc cancel"),
                Line::from(""),
                Line::from(buttons),
            ];
            frame.render_widget(
                Paragraph::new(text)
                    .block(Block::default().title(title).borders(Borders::ALL))
                    .wrap(Wrap { trim: false }),
                area,
            );
        })?;
        match read_key()?.code {
            KeyCode::Esc | KeyCode::Char('q') => return Ok(None),
            KeyCode::Left | KeyCode::Char('h') => selected = selected.saturating_sub(1),
            KeyCode::Right | KeyCode::Char('l') => selected = next_index(selected, choices.len()),
            KeyCode::Enter => return Ok(Some(selected)),
            _ => {}
        }
    }
}

fn confirm(terminal: &mut DefaultTerminal, message: &str) -> Result<bool> {
    terminal.draw(|frame| {
        let area = centered_rect(frame.area(), 65, 7);
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(message.to_owned()),
                Line::from(""),
                Line::from("Press y to confirm, any other key to cancel"),
            ])
            .block(Block::default().title("Confirm").borders(Borders::ALL))
            .wrap(Wrap { trim: false }),
            area,
        );
    })?;
    Ok(matches!(read_key()?.code, KeyCode::Char('y' | 'Y')))
}

fn show_pager(terminal: &mut DefaultTerminal, title: &str, lines: &[String]) -> Result<()> {
    let mut offset = 0;
    loop {
        let mut visible_height = 1;
        terminal.draw(|frame| {
            visible_height = frame.area().height.saturating_sub(2).max(1) as usize;
            let visible = lines
                .iter()
                .skip(offset)
                .take(visible_height)
                .map(|line| Line::from(line.clone()))
                .collect::<Vec<_>>();
            frame.render_widget(
                Paragraph::new(visible)
                    .block(
                        Block::default()
                            .title(format!("{title}  j/k scroll  PgUp/PgDn  q close"))
                            .borders(Borders::ALL),
                    )
                    .wrap(Wrap { trim: false }),
                frame.area(),
            );
        })?;
        match read_key()?.code {
            KeyCode::Char('q') | KeyCode::Esc | KeyCode::Enter => return Ok(()),
            KeyCode::Down | KeyCode::Char('j') => offset = next_index(offset, lines.len()),
            KeyCode::Up | KeyCode::Char('k') => offset = offset.saturating_sub(1),
            KeyCode::PageDown => offset = (offset + visible_height).min(max_offset(lines.len())),
            KeyCode::PageUp => offset = offset.saturating_sub(visible_height),
            _ => {}
        }
    }
}

fn show_file_diff(
    terminal: &mut DefaultTerminal,
    left_path: &Path,
    right_path: &Path,
    title: &str,
) -> Result<()> {
    let left = read_lines(left_path)?;
    let right = read_lines(right_path)?;
    show_diff(terminal, title, &left, &right)
}

fn show_diff(
    terminal: &mut DefaultTerminal,
    title: &str,
    left: &[String],
    right: &[String],
) -> Result<()> {
    let rows = build_diff_rows(left, right);
    let mut offset = 0;
    loop {
        let mut visible_height = 1;
        terminal.draw(|frame| {
            let [header, content] =
                Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(frame.area());
            frame.render_widget(
                Paragraph::new(format!("{title}\nj/k scroll  PgUp/PgDn  q close"))
                    .style(cyan_bold()),
                header,
            );
            visible_height = content.height.max(1) as usize;
            let table_rows = rows
                .iter()
                .skip(offset)
                .take(visible_height)
                .map(DiffRow::table_row)
                .collect::<Vec<_>>();
            frame.render_widget(
                Table::new(
                    table_rows,
                    [Constraint::Percentage(50), Constraint::Percentage(50)],
                )
                .header(header_row(["--- source", "+++ runtime"].map(str::to_owned)))
                .column_spacing(3),
                content,
            );
        })?;
        match read_key()?.code {
            KeyCode::Char('q') | KeyCode::Esc | KeyCode::Enter => return Ok(()),
            KeyCode::Down | KeyCode::Char('j') => offset = next_index(offset, rows.len()),
            KeyCode::Up | KeyCode::Char('k') => offset = offset.saturating_sub(1),
            KeyCode::PageDown => offset = (offset + visible_height).min(max_offset(rows.len())),
            KeyCode::PageUp => offset = offset.saturating_sub(visible_height),
            _ => {}
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
struct DiffRow {
    left_number: Option<usize>,
    left: String,
    left_style: Style,
    right_number: Option<usize>,
    right: String,
    right_style: Style,
}

impl DiffRow {
    fn table_row(&self) -> Row<'static> {
        let left_number = self
            .left_number
            .map(|number| format!("{number:>4}"))
            .unwrap_or_else(|| "    ".to_owned());
        let right_number = self
            .right_number
            .map(|number| format!("{number:>4}"))
            .unwrap_or_else(|| "    ".to_owned());
        Row::new([
            Cell::from(format!("{left_number} {}", self.left)).style(self.left_style),
            Cell::from(format!("{right_number} {}", self.right)).style(self.right_style),
        ])
    }
}

fn build_diff_rows(left: &[String], right: &[String]) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    for operation in capture_diff_slices(Algorithm::Myers, left, right) {
        let old = operation.old_range();
        let new = operation.new_range();
        match operation {
            DiffOp::Equal { .. } => {
                for (left_index, right_index) in old.zip(new) {
                    rows.push(diff_row(
                        Some(left_index),
                        &left[left_index],
                        Style::default(),
                        Some(right_index),
                        &right[right_index],
                        Style::default(),
                    ));
                }
            }
            DiffOp::Delete { .. } => {
                for left_index in old {
                    rows.push(diff_row(
                        Some(left_index),
                        &left[left_index],
                        Style::default().fg(Color::Green),
                        None,
                        "",
                        Style::default().add_modifier(Modifier::DIM),
                    ));
                }
            }
            DiffOp::Insert { .. } => {
                for right_index in new {
                    rows.push(diff_row(
                        None,
                        "",
                        Style::default().add_modifier(Modifier::DIM),
                        Some(right_index),
                        &right[right_index],
                        Style::default().fg(Color::Red),
                    ));
                }
            }
            DiffOp::Replace { .. } => {
                let old = old.collect::<Vec<_>>();
                let new = new.collect::<Vec<_>>();
                for index in 0..old.len().max(new.len()) {
                    let left_index = old.get(index).copied();
                    let right_index = new.get(index).copied();
                    rows.push(diff_row(
                        left_index,
                        left_index.map(|value| left[value].as_str()).unwrap_or(""),
                        Style::default().fg(Color::Green),
                        right_index,
                        right_index.map(|value| right[value].as_str()).unwrap_or(""),
                        Style::default().fg(Color::Red),
                    ));
                }
            }
        }
    }
    rows
}

fn diff_row(
    left_number: Option<usize>,
    left: &str,
    left_style: Style,
    right_number: Option<usize>,
    right: &str,
    right_style: Style,
) -> DiffRow {
    DiffRow {
        left_number: left_number.map(|number| number + 1),
        left: left.to_owned(),
        left_style,
        right_number: right_number.map(|number| number + 1),
        right: right.to_owned(),
        right_style,
    }
}

fn read_lines(path: &Path) -> Result<Vec<String>> {
    Ok(fs::read_to_string(path)
        .with_context(|| format!("read {}", path.display()))?
        .lines()
        .map(str::to_owned)
        .collect())
}

fn read_key() -> Result<KeyEvent> {
    loop {
        if let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            return Ok(key);
        }
    }
}

fn centered_rect(area: Rect, percent_x: u16, height: u16) -> Rect {
    let width = area.width.saturating_mul(percent_x).saturating_div(100);
    let width = width.clamp(30.min(area.width), area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    )
}

fn next_index(current: usize, count: usize) -> usize {
    (current + 1).min(max_offset(count))
}

fn clamp_index(current: usize, count: usize) -> usize {
    current.min(max_offset(count))
}

fn max_offset(count: usize) -> usize {
    count.saturating_sub(1)
}

fn cyan_bold() -> Style {
    Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD)
}

fn primary_active_tab_style() -> Style {
    Style::default()
        .fg(ACTIVE_TAB_FOREGROUND)
        .bg(ACTIVE_TAB_BACKGROUND)
        .add_modifier(Modifier::BOLD)
}

fn secondary_active_tab_style() -> Style {
    Style::default()
        .fg(Color::Gray)
        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
}

fn status_style(value: &str) -> Style {
    match value {
        "ok" => Style::default().fg(Color::Green),
        "missing" => Style::default().fg(Color::Yellow),
        "stale" => Style::default().fg(Color::Magenta),
        "extra" => Style::default().fg(Color::Blue),
        _ => Style::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agency::{AgencyConfig, NamedPath};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use tempfile::tempdir;

    fn test_agency(root: &Path) -> Agency {
        let source = root.join("Skills");
        let skill = source.join("example");
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join(SKILL_FILE), "example").unwrap();
        let instructions_source = root.join("agents-template.md");
        fs::write(&instructions_source, "instructions").unwrap();
        let config = AgencyConfig::from_options(
            Some(root.to_path_buf()),
            Some(source),
            Vec::new(),
            true,
            Some(instructions_source),
            vec![NamedPath {
                name: "Runtime".to_owned(),
                path: root.join("runtime"),
            }],
            vec![NamedPath {
                name: "Codex".to_owned(),
                path: root.join("AGENTS.md"),
            }],
            false,
            false,
        )
        .unwrap();
        Agency::load(config).unwrap()
    }

    #[test]
    fn builds_side_by_side_myers_diff() {
        let left = vec!["same".to_owned(), "old".to_owned()];
        let right = vec!["same".to_owned(), "new".to_owned()];

        let rows = build_diff_rows(&left, &right);

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].left_number, Some(1));
        assert_eq!(rows[0].right_number, Some(1));
        assert_eq!(rows[1].left, "old");
        assert_eq!(rows[1].right, "new");
    }

    #[test]
    fn styles_status_cells() {
        assert_eq!(status_style("ok").fg, Some(Color::Green));
        assert_eq!(status_style("stale").fg, Some(Color::Magenta));
    }

    #[test]
    fn defaults_to_rules_without_saved_tab_state() {
        let root = tempdir().unwrap();
        let app = App::with_state_path(test_agency(root.path()), None);
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();

        terminal.draw(|frame| render(frame, &app)).unwrap();

        let screen = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(screen.contains("RULES"));
        assert!(screen.contains("Codex"));
        assert!(!screen.contains("LOCAL"));
    }

    #[test]
    fn restores_last_selected_tabs() {
        let root = tempdir().unwrap();
        let state_path = root.path().join("state/ui.json");
        let mut app = App::with_state_path(test_agency(root.path()), Some(state_path.clone()));
        app.switch_primary_tab();
        app.switch_skills_tab();

        let restored = App::with_state_path(test_agency(root.path()), Some(state_path));
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();

        terminal.draw(|frame| render(frame, &restored)).unwrap();

        let screen = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(screen.contains("Upstream"));
        assert!(screen.contains("0 sources"));
    }

    #[test]
    fn renders_skills_tab_with_local_and_upstream_subtabs() {
        let root = tempdir().unwrap();
        let mut app = App::with_state_path(test_agency(root.path()), None);
        app.switch_primary_tab();
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();

        terminal.draw(|frame| render(frame, &app)).unwrap();

        let screen = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        let rules_tab = screen.find("Rules").unwrap();
        let skills_tab = screen.find("Skills").unwrap();
        let local_subtab = screen.find("Local").unwrap();
        let upstream_subtab = screen.find("Upstream").unwrap();
        let skill_content = screen.find("example").unwrap();

        assert!(screen.contains("Agency"));
        assert!(screen.contains("Agency (0.0.1)"));
        let skills_start = text_width(RULES_TAB_LABEL);
        let active_tab_cell = terminal.backend().buffer().cell((skills_start, 0)).unwrap();
        assert_eq!(active_tab_cell.bg, ACTIVE_TAB_BACKGROUND);
        assert!(!screen.contains('╭'));
        assert!(rules_tab < skills_tab);
        assert!(skills_tab < local_subtab);
        assert!(local_subtab < upstream_subtab);
        assert!(upstream_subtab < skill_content);
        assert!(!screen.contains("AGENTS"));
    }

    #[test]
    fn hides_agency_label_before_it_overlaps_tabs() {
        let root = tempdir().unwrap();
        let app = App::with_state_path(test_agency(root.path()), None);
        let width = primary_tabs_width() + HEADER_MINIMUM_GAP + text_width(APP_LABEL) - 1;
        let backend = TestBackend::new(width, 20);
        let mut terminal = Terminal::new(backend).unwrap();

        terminal.draw(|frame| render(frame, &app)).unwrap();

        let screen = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(screen.contains("Rules"));
        assert!(screen.contains("Skills"));
        assert!(!screen.contains(APP_LABEL));
    }
}
