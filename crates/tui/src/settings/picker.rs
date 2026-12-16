use crossterm::event::KeyCode;
use pipewireao_gui::settings_search::matches;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Style, Stylize},
    text::Line,
    widgets::Block,
};

use super::{TextInput, wrapped_lines};
use crate::navigation::list_row;

pub(crate) const SHORTCUTS: &[(&str, &str)] = &[
    ("↑↓", "Choose"),
    ("Type", "Filter"),
    ("Enter", "Select"),
    ("Esc", "Cancel"),
    ("PgUp/PgDn", "Page"),
    ("Home/End", "First/Last"),
];

/// Keep the candidates from opening time. A refresh must never move a
/// different source under a pending click or an Enter key.
pub(crate) struct Picker<V> {
    title: String,
    entries: Vec<(V, String, Option<String>)>,
    current: Option<usize>,
    filter: TextInput,
    visible: Vec<usize>,
    row: usize,
    offset: usize,
    area: Rect,
    hits: Vec<(Rect, usize)>,
}

impl<V> Picker<V> {
    pub fn new(title: String, choices: impl IntoIterator<Item = (V, String, bool)>) -> Self {
        Self::with_details(
            title,
            choices
                .into_iter()
                .map(|(v, label, current)| (v, label, current, None)),
        )
    }

    /// Search full bindings while only showing details for the highlighted row.
    pub fn with_details(
        title: String,
        choices: impl IntoIterator<Item = (V, String, bool, Option<String>)>,
    ) -> Self {
        let mut current = None;
        let entries: Vec<_> = choices
            .into_iter()
            .enumerate()
            .map(|(i, (value, label, selected, detail))| {
                if selected {
                    current = Some(i);
                }
                (value, label, detail)
            })
            .collect();
        Self {
            title,
            visible: (0..entries.len()).collect(),
            entries,
            current,
            filter: TextInput::default(),
            row: current.unwrap_or(0),
            offset: 0,
            area: Rect::default(),
            hits: Vec::new(),
        }
    }

    pub fn empty(&self) -> bool {
        self.visible.is_empty()
    }

    pub fn selected(&self) -> Option<&V> {
        self.visible
            .get(self.row)
            .map(|&index| &self.entries[index].0)
    }

    pub fn finish(mut self) -> Option<V> {
        let index = *self.visible.get(self.row)?;
        (Some(index) != self.current).then(|| self.entries.swap_remove(index).0)
    }

    pub fn key(&mut self, key: KeyCode) {
        let page = self.hits.len().max(1);
        if let Some(row) = list_row(self.row, self.visible.len(), key) {
            self.row = row;
            return;
        }
        self.row = match key {
            KeyCode::PageUp => self.row.saturating_sub(page),
            KeyCode::PageDown => (self.row + page).min(self.visible.len().saturating_sub(1)),
            _ if self.filter.key(key, 160) => {
                let query = self.filter.text().trim().to_lowercase();
                self.visible = self
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, label, detail))| {
                        matches(&query, detail.as_ref().unwrap_or(label))
                    })
                    .map(|(i, _)| i)
                    .collect();
                self.hits.clear();
                self.offset = 0;
                self.visible
                    .iter()
                    .position(|&i| Some(i) == self.current)
                    .unwrap_or(0)
            }
            _ => return,
        };
    }

    pub fn mouse(&mut self, position: Position, step: Option<bool>) -> Option<KeyCode> {
        if !self.area.contains(position) {
            return step.is_none().then_some(KeyCode::Esc);
        }
        if let Some(forward) = step {
            return Some(if forward { KeyCode::Down } else { KeyCode::Up });
        }
        self.click(position).then_some(KeyCode::Enter)
    }

    pub fn click(&mut self, position: Position) -> bool {
        if let Some(&(_, row)) = self.hits.iter().find(|(area, _)| area.contains(position)) {
            self.row = row;
            return true;
        }
        false
    }

    pub fn draw(&mut self, frame: &mut Frame<'_>, area: Rect) -> Rect {
        self.hits.clear();
        let mut block = Block::bordered().title(self.title.as_str().light_blue().bold());
        if !self.empty() {
            block = block.title_bottom(format!(" {} / {} ", self.row + 1, self.visible.len()));
        }
        let inner = block.inner(area);
        self.area = inner;
        let [search, list] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(inner);
        frame.render_widget(block, area);
        self.filter.draw(frame, search, "Filter  ", Style::new());
        if list.is_empty() {
            return inner;
        }
        if self.empty() {
            frame.render_widget(Line::raw("No matching choices").dim(), list);
            return inner;
        }
        let mut list = list;
        if list.height > 1
            && let Some(detail) = &self.entries[self.visible[self.row]].2
        {
            list.height -= 1;
            frame.render_widget(
                Line::raw(detail.as_str()).dim(),
                Rect::new(list.x, list.bottom(), list.width, 1),
            );
        }
        let width = usize::from(list.width.saturating_sub(2)).max(1);
        let lines = |row: usize| wrapped_lines(self.entries[self.visible[row]].1.clone(), width);
        // Keep the complete highlighted label in view, including wrapped node names.
        let mut top = self.row;
        let mut height = lines(top).len();
        while top > self.offset {
            height += lines(top - 1).len();
            if height > usize::from(list.height) {
                break;
            }
            top -= 1;
        }
        self.offset = top;
        let mut y = list.top();
        for row in top..self.visible.len() {
            let label = lines(row);
            let available = usize::from(list.bottom() - y);
            if row != top && label.len() > available {
                break;
            }
            let hit = Rect::new(list.x, y, list.width, label.len().min(available) as u16);
            self.hits.push((hit, row));
            let selected = Some(self.visible[row]) == self.current;
            let style = if row == self.row {
                Style::new().reversed()
            } else if selected {
                Style::new().light_blue()
            } else {
                Style::new()
            };
            frame.buffer_mut().set_style(hit, style);
            if selected {
                frame.render_widget("✓", hit);
            }
            for line in label.into_iter().take(available) {
                frame.render_widget(
                    line,
                    Rect::new(list.x + 2, y, list.width.saturating_sub(2), 1),
                );
                y += 1;
            }
            if y == list.bottom() {
                break;
            }
        }
        inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn paging_wraps_labels_and_both_lines_hit_the_same_choice() {
        let mut picker = Picker::new(
            "Source".into(),
            (0..8).map(|i| (i, format!("source {i} · detector"), i == 0)),
        );
        let mut terminal = Terminal::new(TestBackend::new(16, 7)).unwrap();
        let draw = |terminal: &mut Terminal<TestBackend>, picker: &mut Picker<usize>| {
            terminal
                .draw(|frame| {
                    picker.draw(frame, frame.area());
                })
                .unwrap();
        };
        draw(&mut terminal, &mut picker);
        assert_eq!(terminal.backend().buffer()[(1, 2)].symbol(), "✓");
        picker.key(KeyCode::PageDown);
        draw(&mut terminal, &mut picker);
        assert_eq!(picker.row, 2);
        assert_eq!(picker.offset, 1);
        picker.key(KeyCode::PageUp);
        assert_eq!(picker.row, 0);
        picker.key(KeyCode::End);
        draw(&mut terminal, &mut picker);
        assert!(!picker.click(Position::new(2, 1)));
        assert!(picker.click(Position::new(5, 2)));
        assert_eq!(picker.row, 6);
        assert!(picker.click(Position::new(3, 3)));
        assert_eq!(picker.finish(), Some(6));
    }

    #[test]
    fn filtering_invalidates_old_hit_areas_and_preserves_the_current_choice() {
        let mut picker = Picker::new(
            "Channel".into(),
            [(1, "RMS µm".into(), false), (2, "OPD µm".into(), true)],
        );
        let mut terminal = Terminal::new(TestBackend::new(24, 8)).unwrap();
        terminal
            .draw(|frame| {
                picker.draw(frame, frame.area());
            })
            .unwrap();
        for key in "µm rms!".chars().map(KeyCode::Char) {
            picker.key(key);
        }
        assert!(picker.empty());
        assert!(!picker.click(Position::new(3, 2)));
        picker.key(KeyCode::Backspace);
        assert_eq!(picker.visible, [0]);
        for _ in 0..3 {
            picker.key(KeyCode::Backspace);
        }
        assert_eq!(picker.visible, [0, 1]);
        assert_eq!(picker.finish(), None);
    }
}
