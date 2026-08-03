use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::DefaultTerminal;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table, Wrap};
use similar::{Algorithm, DiffOp, capture_diff_slices};

pub(crate) fn show_file(
    terminal: &mut DefaultTerminal,
    path: &Path,
    title: &str,
    logs: &mut Vec<String>,
) -> Result<()> {
    if !path.exists() {
        logs.push(format!("missing file: {}", path.display()));
        return Ok(());
    }
    match read_lines(path) {
        Ok(lines) => show_pager(terminal, title, &lines),
        Err(error) => {
            logs.push(format!("view failed: {error:#}"));
            Ok(())
        }
    }
}

pub(crate) fn header_row(headers: impl IntoIterator<Item = String>) -> Row<'static> {
    Row::new(headers).style(cyan_bold())
}

pub(crate) fn prompt_choice(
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

pub(crate) fn confirm(terminal: &mut DefaultTerminal, message: &str) -> Result<bool> {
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

pub(crate) fn show_file_diff(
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

pub(crate) fn read_key() -> Result<KeyEvent> {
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

pub(crate) fn next_index(current: usize, count: usize) -> usize {
    (current + 1).min(max_offset(count))
}

pub(crate) fn clamp_index(current: usize, count: usize) -> usize {
    current.min(max_offset(count))
}

fn max_offset(count: usize) -> usize {
    count.saturating_sub(1)
}

pub(crate) fn cyan_bold() -> Style {
    Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD)
}

pub(crate) fn status_style(value: &str) -> Style {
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
}
