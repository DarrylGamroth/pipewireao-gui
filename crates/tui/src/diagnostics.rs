use crossterm::event::KeyCode;
use pipewireao_gui::{
    event_log::{EventLog, EventLogEntry},
    rtc::{
        RtcLastOutcome, RtcSnapshot,
        request_history::{
            RequestIdentity, command_target, current, issue_detail, operation_label, outcome_label,
            request, request_context, request_identity, request_values,
        },
    },
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::Line,
    widgets::{Block, Paragraph, Row, Table, TableState, Wrap},
};

use crate::mouse::{List, MouseTargets};

#[derive(Default)]
pub struct LogScroll {
    offset: usize,
    page: usize,
    retained: usize,
    total: usize,
}

impl LogScroll {
    fn update(&mut self, page: usize, retained: usize, total: usize) {
        if self.offset != 0 {
            self.offset = self.offset.saturating_add(total.saturating_sub(self.total));
        }
        self.page = page;
        self.retained = retained;
        self.total = total;
        self.offset = self.offset.min(retained.saturating_sub(page));
    }

    pub fn key(&mut self, key: KeyCode) -> bool {
        let max = self.retained.saturating_sub(self.page);
        self.offset = match key {
            KeyCode::Up => self.offset.saturating_add(1),
            KeyCode::Down => self.offset.saturating_sub(1),
            KeyCode::PageUp => self.offset.saturating_add(self.page),
            KeyCode::PageDown => self.offset.saturating_sub(self.page),
            KeyCode::Home => max,
            KeyCode::End => 0,
            _ => return false,
        }
        .min(max);
        true
    }
}

pub fn draw_event_log(
    frame: &mut Frame<'_>,
    area: Rect,
    log: &EventLog,
    scroll: &mut LogScroll,
    export_path: Option<&str>,
    mouse: &mut MouseTargets,
) {
    let [table, input] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(u16::from(export_path.is_some())),
    ])
    .areas(area);
    if let Some(path) = export_path {
        frame.render_widget(Paragraph::new(format!("Save log to  {path}▏")), input);
        if !input.is_empty() {
            let column = (13 + path.chars().count()).min(usize::from(input.width - 1));
            frame.set_cursor_position((input.x + column as u16, input.y));
        }
    }
    let height = table.height.saturating_sub(3);
    scroll.update(
        usize::from(height),
        log.entries().len(),
        log.total_entries(),
    );
    mouse.event_log = table;
    render_event_log(frame, table, log.entries(), scroll.offset);
}

fn render_event_log<'a>(
    frame: &mut Frame<'_>,
    area: Rect,
    entries: impl DoubleEndedIterator<Item = &'a EventLogEntry> + ExactSizeIterator,
    offset: usize,
) {
    let block = Block::bordered().title("Event log");
    let inner = block.inner(area);
    if entries.len() == 0 {
        frame.render_widget(Paragraph::new("No events recorded").block(block), area);
        return;
    }
    let header = inner.height > 1;
    let compact = inner.width < 54;
    let height = usize::from(inner.height.saturating_sub(u16::from(header)));
    let start = entries.len().saturating_sub(offset.saturating_add(height));
    let rows = entries.skip(start).take(height).map(|entry| {
        let timestamp = if compact {
            entry
                .timestamp
                .split_once('T')
                .map_or(entry.timestamp.as_str(), |(_, time)| time)
        } else {
            entry.timestamp.as_str()
        };
        let row = Row::new([
            timestamp.into(),
            entry.source.into(),
            entry.message.replace('\n', " "),
        ]);
        if entry.error {
            row.style(Style::new().fg(Color::Red))
        } else {
            row
        }
    });
    let mut table = Table::new(
        rows,
        [
            Constraint::Length(if compact { 13 } else { 24 }),
            Constraint::Length(9),
            Constraint::Fill(1),
        ],
    )
    .column_spacing(2)
    .block(block);
    if header {
        table = table.header(Row::new(["Time (UTC)", "Source", "Message"]).bold());
    }
    frame.render_widget(table, area);
}

#[derive(Default)]
pub struct RequestHistory {
    selected: Option<RequestIdentity>,
    detail_offset: u16,
}

impl RequestHistory {
    fn row(&self, snapshot: &RtcSnapshot) -> usize {
        snapshot
            .history
            .iter()
            .rev()
            .position(|outcome| self.selected.as_ref() == Some(&request_identity(request(outcome))))
            .unwrap_or_default()
    }

    pub fn select(&mut self, snapshot: &RtcSnapshot, row: usize) {
        self.selected = snapshot
            .history
            .iter()
            .rev()
            .nth(row)
            .map(|outcome| request_identity(request(outcome)));
        self.detail_offset = 0;
    }

    pub fn key(&mut self, snapshot: &RtcSnapshot, key: KeyCode) -> bool {
        let row = self.row(snapshot);
        let last = snapshot.history.len().saturating_sub(1);
        match key {
            KeyCode::Up => self.select(snapshot, row.saturating_sub(1)),
            KeyCode::Down => self.select(snapshot, (row + 1).min(last)),
            KeyCode::Home => self.select(snapshot, 0),
            KeyCode::End => self.select(snapshot, last),
            KeyCode::PageUp => self.detail_offset = self.detail_offset.saturating_sub(3),
            KeyCode::PageDown => self.detail_offset = self.detail_offset.saturating_add(3),
            _ => return false,
        }
        true
    }

    pub fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        snapshot: &RtcSnapshot,
        mouse: &mut MouseTargets,
    ) {
        let block = Block::bordered().title("Local request history");
        if snapshot.history.is_empty() {
            frame.render_widget(
                Paragraph::new("No local requests recorded.").block(block),
                area,
            );
            return;
        }
        let [table, details] = Layout::vertical([
            Constraint::Length((snapshot.history.len() as u16 + 3).min(area.height / 2)),
            Constraint::Fill(1),
        ])
        .areas(area);
        let rows = snapshot.history.iter().rev().map(|outcome| {
            let issued = request(outcome);
            let id = if current(issued, snapshot) {
                issued.id.clone()
            } else {
                format!("{} · earlier", issued.id)
            };
            let row = Row::new([
                id,
                operation_label(&issued.command).into(),
                command_target(&issued.command),
                outcome_label(outcome).into(),
            ]);
            match outcome {
                RtcLastOutcome::Accepted { .. } => row,
                RtcLastOutcome::Rejected { .. } => row.fg(Color::Red),
                RtcLastOutcome::Unknown { .. } => row.fg(Color::Yellow),
            }
        });
        let count = snapshot.history.len();
        let mut state = TableState::default().with_selected(self.row(snapshot));
        let inner = block.inner(table);
        frame.render_stateful_widget(
            Table::new(
                rows,
                [
                    Constraint::Percentage(27),
                    Constraint::Percentage(20),
                    Constraint::Percentage(27),
                    Constraint::Percentage(26),
                ],
            )
            .block(block)
            .header(Row::new(["Request", "Operation", "Target", "Outcome"]).bold())
            .row_highlight_style(Style::new().reversed()),
            table,
            &mut state,
        );
        mouse.list(
            Rect::new(
                inner.x,
                inner.y.saturating_add(1),
                inner.width,
                inner.height.saturating_sub(1),
            ),
            List::History,
            state.offset(),
            count,
        );
        mouse.history_details = details;
        let outcome = &snapshot.history[count - 1 - self.row(snapshot)];
        let issued = request(outcome);
        let mut lines = vec![
            Line::raw(&issued.id),
            Line::raw(request_context(issued)),
            Line::raw(outcome_label(outcome)),
        ];
        if !current(issued, snapshot) {
            lines.push(Line::raw("Earlier session or connection generation").dim());
        }
        if let Some(detail) = issue_detail(outcome) {
            lines.push(Line::raw(detail));
        }
        lines.extend(request_values(&issued.command).into_iter().map(Line::raw));
        let mut detail_block = Block::bordered().title("Selected request");
        if snapshot.retired_outcomes > 0 {
            detail_block = detail_block.title_bottom(format!(
                "{} request outcomes not retained in history",
                snapshot.retired_outcomes,
            ));
        }
        let detail_width = usize::from(detail_block.inner(details).width.max(1));
        let lines_displayed: usize = lines
            .iter()
            .map(|line| line.width().max(1).div_ceil(detail_width))
            .sum();
        self.detail_offset = self.detail_offset.min(
            lines_displayed
                .saturating_sub(usize::from(detail_block.inner(details).height))
                .min(usize::from(u16::MAX)) as u16,
        );
        frame.render_widget(
            Paragraph::new(lines)
                .block(detail_block)
                .wrap(Wrap { trim: false })
                .scroll((self.detail_offset, 0)),
            details,
        );
    }
}

#[cfg(test)]
mod tests;
