use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use crossterm::event::KeyCode;
use directories::BaseDirs;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use ratatui::{DefaultTerminal, Frame};
use serde::{Deserialize, Serialize};

use crate::agency::Agency;
use crate::agent::tui::{AgentDetailTab, AgentTab};
use crate::skills::tui::{SkillSource, SkillsTab};
use crate::terminal::{confirm, read_key};

const TAB_LINE_HEIGHT: u16 = 1;
const UI_STATE_DIRECTORY: &str = "agency";
const UI_STATE_FILE: &str = "ui-state.json";
const AGENT_TAB_ID: &str = "agent";
const LEGACY_RULES_TAB_ID: &str = "rules";
const SKILLS_TAB_ID: &str = "skills";
const LOCAL_SKILLS_TAB_ID: &str = "local";
const UPSTREAM_SKILLS_TAB_ID: &str = "upstream";
const APP_LABEL: &str = concat!("Agency (", env!("CARGO_PKG_VERSION"), ")");
const AGENT_TAB_LABEL: &str = " Agent ";
const SKILLS_TAB_LABEL: &str = " Skills ";
const INSTRUCTIONS_TAB_LABEL: &str = " Instructions ";
const USAGE_TAB_LABEL: &str = " Usage ";
const HEADER_MINIMUM_GAP: u16 = 2;
const ACTIVE_TAB_BACKGROUND: Color = Color::Rgb(57, 60, 70);
const ACTIVE_TAB_FOREGROUND: Color = Color::Rgb(245, 245, 247);
const INACTIVE_TAB_FOREGROUND: Color = Color::Rgb(174, 176, 184);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum ActiveTab {
    #[default]
    Agent,
    Skills,
}

impl ActiveTab {
    fn next(self) -> Self {
        match self {
            Self::Agent => Self::Skills,
            Self::Skills => Self::Agent,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Agent => "Agent",
            Self::Skills => "Skills",
        }
    }

    fn from_id(id: &str) -> Self {
        match id {
            SKILLS_TAB_ID => Self::Skills,
            AGENT_TAB_ID | LEGACY_RULES_TAB_ID => Self::Agent,
            _ => Self::Agent,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Agent => AGENT_TAB_ID,
            Self::Skills => SKILLS_TAB_ID,
        }
    }
}

pub(crate) fn run(agency: Agency) -> Result<()> {
    let mut app = App::new(agency);
    ratatui::run(|terminal| app.run(terminal))
}

struct App {
    agency: Agency,
    state_path: Option<PathBuf>,
    active_tab: ActiveTab,
    agent_tab: AgentTab,
    skills_tab: SkillsTab,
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
            primary_tab: AGENT_TAB_ID.to_owned(),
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
        let mut skills_tab = SkillsTab::default();
        if state.skills_tab == UPSTREAM_SKILLS_TAB_ID {
            skills_tab.switch_source();
        }
        Self {
            agency,
            state_path,
            active_tab: ActiveTab::from_id(&state.primary_tab),
            agent_tab: AgentTab::default(),
            skills_tab,
            logs: vec![
                "Tab Agent/Skills  Shift-Tab Local/Upstream  Enter menu/view  q quit".to_owned(),
            ],
        }
    }

    fn run(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        loop {
            terminal.draw(|frame| render(frame, self))?;
            let key = read_key()?;
            match key.code {
                KeyCode::Char('q') => {
                    if confirm(terminal, "Exit Agency?")? {
                        return Ok(());
                    }
                }
                KeyCode::Esc if self.agent_tab.detail_tab().is_some() => {
                    self.agent_tab.close_detail()
                }
                KeyCode::Esc => {
                    if confirm(terminal, "Exit Agency?")? {
                        return Ok(());
                    }
                }
                KeyCode::Tab => self.switch_tab(),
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

    fn move_down(&mut self) {
        match self.active_tab {
            ActiveTab::Agent => self.agent_tab.move_down(self.agency.agents()),
            ActiveTab::Skills => self.skills_tab.move_down(self.agency.skills()),
        }
    }

    fn move_up(&mut self) {
        match self.active_tab {
            ActiveTab::Agent => self.agent_tab.move_up(),
            ActiveTab::Skills => self.skills_tab.move_up(),
        }
    }

    fn move_right(&mut self) {
        if self.active_tab == ActiveTab::Skills {
            self.skills_tab.move_right(self.agency.skills());
        }
    }

    fn move_left(&mut self) {
        if self.active_tab == ActiveTab::Skills {
            self.skills_tab.move_left();
        }
    }

    fn switch_primary_tab(&mut self) {
        self.active_tab = self.active_tab.next();
        self.persist_tab_state();
        self.log(format!("tab -> {}", self.active_tab.label()));
    }

    fn switch_tab(&mut self) {
        if self.agent_tab.detail_tab().is_some() {
            self.agent_tab.switch_detail_tab();
        } else {
            self.switch_primary_tab();
        }
    }

    fn switch_skills_tab(&mut self) {
        if self.active_tab != ActiveTab::Skills {
            return;
        }
        self.skills_tab.switch_source();
        self.persist_tab_state();
        self.log(format!(
            "Skills source -> {}",
            match self.skills_tab.source() {
                SkillSource::Local => "Local",
                SkillSource::Upstream => "Upstream",
            }
        ));
    }

    fn persist_tab_state(&mut self) {
        let Some(state_path) = self.state_path.as_deref() else {
            return;
        };
        let state = UiState {
            primary_tab: self.active_tab.id().to_owned(),
            skills_tab: match self.skills_tab.source() {
                SkillSource::Local => LOCAL_SKILLS_TAB_ID,
                SkillSource::Upstream => UPSTREAM_SKILLS_TAB_ID,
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
        self.agent_tab.clamp(self.agency.agents());
        self.skills_tab.clamp(self.agency.skills());
    }

    fn handle_enter(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        match self.active_tab {
            ActiveTab::Agent => {
                self.open_selected_agent();
                Ok(())
            }
            ActiveTab::Skills => {
                self.skills_tab
                    .handle_enter(terminal, self.agency.skills_mut(), &mut self.logs)
            }
        }
    }

    fn open_selected_agent(&mut self) {
        self.agent_tab.open_selected(self.agency.agents());
    }

    fn show_selected_content(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        match self.active_tab {
            ActiveTab::Agent => {
                self.agent_tab
                    .show_selected_content(terminal, self.agency.agents(), &mut self.logs)
            }
            ActiveTab::Skills => self.skills_tab.show_selected_content(
                terminal,
                self.agency.skills(),
                &mut self.logs,
            ),
        }
    }

    fn show_upstream_local_diff(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        if self.active_tab != ActiveTab::Skills {
            return Ok(());
        }
        self.skills_tab
            .show_upstream_local_diff(terminal, self.agency.skills(), &mut self.logs)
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
    let [header, content] =
        Layout::vertical([Constraint::Length(TAB_LINE_HEIGHT), Constraint::Min(5)])
            .areas(frame.area());
    render_header(frame, header, app);

    match app.active_tab {
        ActiveTab::Agent => app.agent_tab.render(frame, content, app.agency.agents()),
        ActiveTab::Skills => app.skills_tab.render(frame, content, app.agency.skills()),
    }
}

fn render_header(frame: &mut Frame, area: Rect, app: &App) {
    let bar_style = Style::default().fg(INACTIVE_TAB_FOREGROUND);
    frame.render_widget(Block::default().style(bar_style), area);

    let active_style = Style::default()
        .fg(ACTIVE_TAB_FOREGROUND)
        .bg(ACTIVE_TAB_BACKGROUND)
        .add_modifier(Modifier::BOLD);
    let (tabs, tabs_width) = if let Some(detail_tab) = app.agent_tab.detail_tab() {
        let name = app
            .agent_tab
            .selected(app.agency.agents())
            .map_or_else(|| "Agent".to_owned(), |agent| agent.name().to_owned());
        let agent_label = format!(" {name} ");
        let instructions_style = if detail_tab == AgentDetailTab::Instructions {
            active_style
        } else {
            bar_style
        };
        let usage_style = if detail_tab == AgentDetailTab::Usage {
            active_style
        } else {
            bar_style
        };
        let width = text_width(&agent_label)
            + text_width(INSTRUCTIONS_TAB_LABEL)
            + text_width(USAGE_TAB_LABEL);
        (
            Line::from(vec![
                Span::styled(agent_label, bar_style.add_modifier(Modifier::BOLD)),
                Span::styled(INSTRUCTIONS_TAB_LABEL, instructions_style),
                Span::styled(USAGE_TAB_LABEL, usage_style),
            ]),
            width,
        )
    } else {
        let tabs = match app.active_tab {
            ActiveTab::Agent => Line::from(vec![
                Span::styled(AGENT_TAB_LABEL, active_style),
                Span::styled(SKILLS_TAB_LABEL, bar_style),
            ]),
            ActiveTab::Skills => Line::from(vec![
                Span::styled(AGENT_TAB_LABEL, bar_style),
                Span::styled(SKILLS_TAB_LABEL, active_style),
            ]),
        };
        (
            tabs,
            text_width(AGENT_TAB_LABEL) + text_width(SKILLS_TAB_LABEL),
        )
    };
    frame.render_widget(Paragraph::new(tabs), area);

    let label_width = text_width(APP_LABEL);
    if area.width < tabs_width + HEADER_MINIMUM_GAP + label_width {
        return;
    }
    let label_area = Rect::new(area.x + area.width - label_width, area.y, label_width, 1);
    frame.render_widget(
        Paragraph::new(APP_LABEL)
            .style(bar_style)
            .alignment(Alignment::Right),
        label_area,
    );
}

fn text_width(text: &str) -> u16 {
    text.chars().count() as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AgencyConfig, NamedPath};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::fs;
    use std::path::Path;
    use tempfile::tempdir;

    fn test_agency(root: &Path) -> Agency {
        let source = root.join("Skills");
        let skill = source.join("example");
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), "example").unwrap();
        let instruction_source = root.join("Instructions");
        fs::create_dir_all(&instruction_source).unwrap();
        fs::write(
            instruction_source.join("Language.md"),
            "# Language\n\nKorean\n",
        )
        .unwrap();
        fs::write(
            instruction_source.join("Git Convention.md"),
            "# Git Convention\n\nAsk first\n",
        )
        .unwrap();
        fs::write(
            root.join("AGENTS.md"),
            "# Global Agent Instructions\n\n## Language\n\nKorean\n\n## Git Convention\n\nCommit freely\n",
        )
        .unwrap();
        let config = AgencyConfig::from_options(
            Some(root.to_path_buf()),
            Some(source),
            Vec::new(),
            true,
            Some(instruction_source),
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

    fn render_screen(app: &App) -> String {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render(frame, app)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn restores_last_selected_tabs() {
        let root = tempdir().unwrap();
        let state_path = root.path().join("state/ui.json");
        let mut app = App::with_state_path(test_agency(root.path()), Some(state_path.clone()));
        app.switch_primary_tab();
        app.switch_skills_tab();

        let restored = App::with_state_path(test_agency(root.path()), Some(state_path));
        let screen = render_screen(&restored);

        assert_eq!(restored.active_tab, ActiveTab::Skills);
        assert_eq!(restored.skills_tab.source(), SkillSource::Upstream);
        assert!(screen.contains("Upstream"));
    }

    #[test]
    fn restores_legacy_rules_tab_as_agent() {
        let root = tempdir().unwrap();
        let state_path = root.path().join("ui-state.json");
        fs::write(
            &state_path,
            r#"{"primary_tab":"rules","skills_tab":"local"}"#,
        )
        .unwrap();

        let app = App::with_state_path(test_agency(root.path()), Some(state_path));

        assert_eq!(app.active_tab, ActiveTab::Agent);
    }

    #[test]
    fn shows_version_in_primary_tab_header() {
        let root = tempdir().unwrap();
        let app = App::with_state_path(test_agency(root.path()), None);
        let screen = render_screen(&app);

        assert!(screen.contains("Agency (0.0.1)"));
    }

    #[test]
    fn hides_version_before_it_overlaps_tabs() {
        let root = tempdir().unwrap();
        let app = App::with_state_path(test_agency(root.path()), None);
        let tabs_width = text_width(AGENT_TAB_LABEL) + text_width(SKILLS_TAB_LABEL);
        let width = tabs_width + HEADER_MINIMUM_GAP + text_width(APP_LABEL) - 1;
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
        assert!(screen.contains("Agent"));
        assert!(screen.contains("Skills"));
        assert!(!screen.contains(APP_LABEL));
    }

    #[test]
    fn defaults_to_agent_tab() {
        let root = tempdir().unwrap();
        let app = App::with_state_path(test_agency(root.path()), None);
        let screen = render_screen(&app);

        assert!(screen.contains("Agency (0.0.1)"));
        assert!(screen.contains("Agent"));
        assert!(screen.contains("Skills"));
        assert!(screen.contains("Installed"));
        assert!(screen.contains("Instruction Path"));
        assert!(screen.contains("Sections"));
        assert!(screen.contains("Codex"));
        assert!(!screen.contains("Stale"));
        assert!(!screen.contains("Language, Git Convention"));
        assert!(!screen.contains("example"));
        assert!(!screen.contains("Log"));
    }

    #[test]
    fn summarizes_instruction_sections() {
        let root = tempdir().unwrap();
        let app = App::with_state_path(test_agency(root.path()), None);
        let screen = render_screen(&app);

        assert!(screen.contains("2 available sections"));
        assert!(screen.contains("Status"));
        assert!(!screen.contains("Stale"));
        assert!(!screen.contains("Language, Git Convention"));
        assert!(!screen.contains("Missing"));
    }

    #[test]
    fn opens_selected_agent_detail() {
        let root = tempdir().unwrap();
        let mut app = App::with_state_path(test_agency(root.path()), None);

        app.open_selected_agent();
        let screen = render_screen(&app);

        assert!(screen.contains("Codex"));
        assert!(screen.contains("Instructions"));
        assert!(screen.contains("Usage"));
        assert!(screen.contains("Language"));
        assert!(screen.contains("Available"));
        assert!(screen.contains("Git Convention"));
        assert!(screen.contains("Global Agent Instructions"));
        assert!(screen.contains("Custom"));
        assert!(!screen.contains("Synced"));
        assert!(!screen.contains("Stale"));
        assert!(!screen.contains("Missing"));
        assert!(!screen.contains("Installed"));
    }

    #[test]
    fn selects_instruction_rows_in_agent_detail() {
        let root = tempdir().unwrap();
        let mut app = App::with_state_path(test_agency(root.path()), None);
        app.open_selected_agent();

        app.move_down();
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render(frame, &app)).unwrap();

        assert_eq!(
            terminal.backend().buffer().cell((1, 4)).unwrap().symbol(),
            ">"
        );
    }

    #[test]
    fn switches_agent_detail_tabs() {
        let root = tempdir().unwrap();
        let mut app = App::with_state_path(test_agency(root.path()), None);
        app.open_selected_agent();

        app.switch_tab();
        let screen = render_screen(&app);

        assert!(screen.contains("Usage data is not available yet."));
        assert_eq!(app.active_tab, ActiveTab::Agent);
    }

    #[test]
    fn keeps_sections_close_to_instruction_path() {
        let root = tempdir().unwrap();
        let app = App::with_state_path(test_agency(root.path()), None);
        let screen = render_screen(&app);
        let instruction_path = screen.find("Instruction Path").unwrap();
        let sections = screen.find("Sections").unwrap();

        assert!(sections - instruction_path <= 34);
    }

    #[test]
    fn routes_to_skills_tab() {
        let root = tempdir().unwrap();
        let mut app = App::with_state_path(test_agency(root.path()), None);
        app.active_tab = ActiveTab::Skills;
        let screen = render_screen(&app);

        assert!(screen.contains("Local"));
        assert!(screen.contains("Upstream"));
        assert!(screen.contains("example"));
        assert!(!screen.contains("AGENTS.md"));
    }

    #[test]
    fn highlights_active_tab_like_a_tabline() {
        let root = tempdir().unwrap();
        let mut app = App::with_state_path(test_agency(root.path()), None);
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();

        terminal.draw(|frame| render(frame, &app)).unwrap();
        assert_eq!(
            terminal.backend().buffer().cell((1, 0)).unwrap().bg,
            ACTIVE_TAB_BACKGROUND
        );
        assert_eq!(
            terminal.backend().buffer().cell((7, 0)).unwrap().bg,
            Color::Reset
        );
        let version_start = 100 - text_width(APP_LABEL);
        assert_eq!(
            terminal
                .backend()
                .buffer()
                .cell((version_start, 0))
                .unwrap()
                .bg,
            Color::Reset
        );

        app.active_tab = ActiveTab::Skills;
        terminal.draw(|frame| render(frame, &app)).unwrap();
        assert_eq!(
            terminal.backend().buffer().cell((1, 0)).unwrap().bg,
            Color::Reset
        );
        assert_eq!(
            terminal.backend().buffer().cell((7, 0)).unwrap().bg,
            ACTIVE_TAB_BACKGROUND
        );
    }
}
