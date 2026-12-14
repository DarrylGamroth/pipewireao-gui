use std::hash::Hash;

use crossterm::event::KeyCode;
use pipewireao_gui::settings_search::matches;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Style, Stylize},
    text::{Line, Span, Text},
    widgets::{Block, Paragraph, Wrap},
};
use tui_tree_widget::{Tree, TreeItem, TreeState};

use crate::text_input::TextInput;

#[derive(Clone, Eq, Hash, PartialEq)]
enum Item<G, F> {
    Section(G),
    Field(F),
}

pub struct Row<F> {
    pub field: F,
    pub label: String,
    pub value: String,
    pub editable: bool,
    keywords: String,
}

impl<F> Row<F> {
    pub fn new(field: F, label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            field,
            label: label.into(),
            value: value.into(),
            editable: true,
            keywords: String::new(),
        }
    }

    pub fn read_only(field: F, label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            editable: false,
            ..Self::new(field, label, value)
        }
    }

    pub fn editable(mut self, editable: bool) -> Self {
        self.editable = editable;
        self
    }

    pub fn keywords(mut self, keywords: String) -> Self {
        self.keywords = keywords;
        self
    }

    pub fn toggle(field: F, label: impl Into<String>, value: bool) -> Self {
        Self::new(field, label, if value { "On" } else { "Off" })
    }
}

pub struct Section<G, F> {
    id: G,
    title: String,
    rows: Vec<Row<F>>,
    pub children: Vec<Self>,
}

impl<G: Clone + Eq + Hash, F: Clone + Eq + Hash> Section<G, F> {
    pub fn new(id: G, title: impl Into<String>, rows: Vec<Row<F>>) -> Self {
        Self {
            id,
            title: title.into(),
            rows,
            children: Vec::new(),
        }
    }

    pub fn push(&mut self, row: Row<F>) {
        self.rows.push(row);
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.children.is_empty()
    }

    fn filter(&mut self, query: &str, parent: &str) -> bool {
        let title = format!("{parent} {}", self.title);
        self.rows
            .retain(|row| matches(query, &format!("{title} {} {}", row.label, row.keywords)));
        self.children
            .retain_mut(|child| child.filter(query, &title));
        !self.is_empty()
    }

    fn visit_rows(
        &self,
        path: &mut Vec<Item<G, F>>,
        visit: &mut impl FnMut(&[Item<G, F>], &Row<F>),
    ) {
        path.push(Item::Section(self.id.clone()));
        for row in &self.rows {
            visit(path, row);
        }
        for child in &self.children {
            child.visit_rows(path, visit);
        }
        path.pop();
    }

    fn item(self, width: usize) -> TreeItem<'static, Item<G, F>> {
        let title = Text::from(wrapped_lines(self.title, width));
        let width = width.saturating_sub(2);
        let children = self
            .rows
            .into_iter()
            .map(|row| {
                TreeItem::new_leaf(
                    Item::Field(row.field),
                    setting_text(row.label, row.value, width, row.editable),
                )
            })
            .chain(self.children.into_iter().map(|child| child.item(width)))
            .collect();
        TreeItem::new(Item::Section(self.id), title, children).expect("unique settings rows")
    }
}

pub struct Edit<F, T> {
    pub field: F,
    pub token: T,
    label: String,
    changed: bool,
    mode: EditMode,
    pub text: TextInput,
}

enum EditMode {
    Text(usize),
    Choices(Vec<(String, String)>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputMode {
    Search,
    Text,
    Choices,
}

enum Input<F, T> {
    Search(TextInput),
    Edit(Edit<F, T>),
}

pub enum Action<F, T> {
    Activate(Row<F>, KeyCode),
    Apply(Edit<F, T>),
}

pub struct Settings<G, F, T = ()> {
    tree: TreeState<Item<G, F>>,
    search_tree: TreeState<Item<G, F>>,
    query: String,
    input: Option<Input<F, T>>,
    error: Option<String>,
}

impl<G: Clone + Eq + Hash, F: Clone + Eq + Hash, T> Default for Settings<G, F, T> {
    fn default() -> Self {
        Self {
            tree: TreeState::default(),
            search_tree: TreeState::default(),
            query: String::new(),
            input: None,
            error: None,
        }
    }
}

impl<G: Clone + Eq + Hash, F: Clone + Eq + Hash, T> Settings<G, F, T> {
    pub fn open(&mut self, path: impl IntoIterator<Item = G>) {
        self.tree
            .open(path.into_iter().map(Item::Section).collect());
    }

    pub fn section_open(&self, id: G) -> bool {
        let tree = if self.query.is_empty() {
            &self.tree
        } else {
            &self.search_tree
        };
        tree.opened().contains(&vec![Item::Section(id)])
    }

    pub fn entering_text(&self) -> bool {
        self.input.is_some()
    }

    // These keys belong to the settings tree while its pane has focus.
    pub fn handles(&self, key: KeyCode) -> bool {
        self.entering_text()
            || matches!(
                key,
                KeyCode::Up
                    | KeyCode::Down
                    | KeyCode::Left
                    | KeyCode::Right
                    | KeyCode::Enter
                    | KeyCode::Home
                    | KeyCode::End
                    | KeyCode::Char('/')
            )
    }

    fn tree(&mut self) -> &mut TreeState<Item<G, F>> {
        if self.query.is_empty() {
            &mut self.tree
        } else {
            &mut self.search_tree
        }
    }

    pub fn click(&mut self, position: Position) -> bool {
        let tree = self.tree();
        let Some(path) = tree.rendered_at(position).map(<[_]>::to_vec) else {
            return false;
        };
        if let Some(Item::Section(_)) = path.last() {
            tree.toggle(path.clone());
        }
        tree.select(path);
        true
    }

    pub fn input_mode(&self) -> Option<InputMode> {
        match &self.input {
            Some(Input::Search(_)) => Some(InputMode::Search),
            Some(Input::Edit(edit)) => Some(match edit.mode {
                EditMode::Text(_) => InputMode::Text,
                EditMode::Choices(_) => InputMode::Choices,
            }),
            None => None,
        }
    }

    pub fn begin_edit(&mut self, row: Row<F>, token: T) {
        self.begin_text_edit(row, token, 160);
    }

    pub fn begin_text_edit(&mut self, row: Row<F>, token: T, limit: usize) {
        self.edit_input(row, token, EditMode::Text(limit));
    }

    pub fn begin_choices(&mut self, row: Row<F>, token: T, choices: Vec<(String, String)>) {
        self.edit_input(row, token, EditMode::Choices(choices));
    }

    fn edit_input(&mut self, row: Row<F>, token: T, mode: EditMode) {
        let mut text = TextInput::from(row.value);
        text.select_all();
        self.input = Some(Input::Edit(Edit {
            field: row.field,
            label: row.label,
            token,
            changed: false,
            mode,
            text,
        }));
    }

    pub fn show_error(&mut self, error: impl Into<String>) {
        self.error = Some(error.into());
    }

    pub fn reject(&mut self, edit: Edit<F, T>, error: impl Into<String>) {
        self.show_error(error);
        self.input = Some(Input::Edit(edit));
    }

    fn filtered(&self, mut sections: Vec<Section<G, F>>) -> Vec<Section<G, F>> {
        if !self.query.is_empty() {
            sections.retain_mut(|section| section.filter(&self.query, ""));
        }
        sections
    }

    fn search(&mut self, text: &str, sections: Vec<Section<G, F>>) {
        self.query = text.trim().to_lowercase();
        self.search_tree = TreeState::default();
        if self.query.is_empty() {
            return;
        }
        let mut first = None;
        let mut exact = None;
        for section in self.filtered(sections) {
            section.visit_rows(&mut Vec::new(), &mut |path, row| {
                for depth in 1..=path.len() {
                    self.search_tree.open(path[..depth].to_vec());
                }
                let mut path = path.to_vec();
                path.push(Item::Field(row.field.clone()));
                if exact.is_none() && row.label.to_lowercase().contains(&self.query) {
                    exact = Some(path.clone());
                }
                first.get_or_insert(path);
            });
        }
        if let Some(path) = exact.or(first) {
            self.search_tree.select(path);
        }
    }

    pub fn key(
        &mut self,
        key: KeyCode,
        sections: impl FnOnce() -> Vec<Section<G, F>>,
        is_choice: impl FnOnce(F) -> bool,
    ) -> Option<Action<F, T>> {
        if let Some(input) = &mut self.input {
            match key {
                KeyCode::Esc => {
                    self.input = None;
                    self.error = None;
                }
                KeyCode::Enter => match self.input.take().expect("settings input active") {
                    Input::Search(text) => self.search(text.text(), sections()),
                    Input::Edit(edit) if edit.changed => return Some(Action::Apply(edit)),
                    Input::Edit(_) => {}
                },
                key => match input {
                    Input::Search(text) => {
                        text.key(key, 160);
                    }
                    Input::Edit(edit) => match &edit.mode {
                        EditMode::Text(limit) => edit.changed |= edit.text.key(key, *limit),
                        EditMode::Choices(choices) => {
                            if !choices.is_empty()
                                && matches!(
                                    key,
                                    KeyCode::Left | KeyCode::Right | KeyCode::Char(' ')
                                )
                            {
                                let index = choices
                                    .iter()
                                    .position(|(value, _)| value == edit.text.text());
                                let next = match (index, key) {
                                    (Some(index), KeyCode::Left) => {
                                        (index + choices.len() - 1) % choices.len()
                                    }
                                    (Some(index), _) => (index + 1) % choices.len(),
                                    (None, _) => 0,
                                };
                                edit.text = choices[next].0.clone().into();
                                edit.changed = true;
                            }
                        }
                    },
                },
            }
            return None;
        }
        match key {
            KeyCode::Char('/') => self.input = Some(Input::Search(self.query.clone().into())),
            KeyCode::Up => {
                self.tree().key_up();
            }
            KeyCode::Down => {
                self.tree().key_down();
            }
            KeyCode::Home => {
                self.tree().select_first();
            }
            KeyCode::End => {
                self.tree().select_last();
            }
            KeyCode::Enter | KeyCode::Left | KeyCode::Right => {
                if let Some(Item::Field(field)) = self.tree().selected().last().cloned() {
                    if key != KeyCode::Enter && !is_choice(field.clone()) {
                        if key == KeyCode::Left {
                            self.tree().key_left();
                        }
                        return None;
                    }
                    self.error = None;
                    let mut sections = self.filtered(sections());
                    while let Some(section) = sections.pop() {
                        if let Some(row) = section
                            .rows
                            .into_iter()
                            .find(|row| row.field == field && row.editable)
                        {
                            return Some(Action::Activate(row, key));
                        }
                        sections.extend(section.children);
                    }
                } else {
                    match key {
                        KeyCode::Enter => {
                            self.tree().toggle_selected();
                        }
                        KeyCode::Left => {
                            self.tree().key_left();
                        }
                        KeyCode::Right => {
                            self.tree().key_right();
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        None
    }

    pub fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        title: &str,
        sections: Vec<Section<G, F>>,
        status: &str,
    ) -> Rect {
        let block = Block::bordered().title(format!("Settings · {title}"));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let status = self.error.as_deref().unwrap_or(status);
        let [search, list, note] = Layout::vertical([
            Constraint::Length(u16::from(!inner.is_empty())),
            Constraint::Fill(1),
            Constraint::Length(if status.is_empty() {
                0
            } else {
                2.min(inner.height)
            }),
        ])
        .areas(inner);
        match &self.input {
            Some(Input::Search(text)) => {
                text.draw(frame, search, "Search settings  ", Style::new())
            }
            Some(Input::Edit(edit)) => match &edit.mode {
                EditMode::Text(_) => {
                    edit.text
                        .draw(frame, search, &format!("{}  ", edit.label), Style::new())
                }
                EditMode::Choices(choices) => {
                    let label = choices
                        .iter()
                        .find(|(value, _)| value == edit.text.text())
                        .map_or("Unknown", |(_, label)| label.as_str());
                    frame.render_widget(Line::raw(format!("{}  {label}", edit.label)), search);
                }
            },
            None => {
                let prompt = if self.query.is_empty() {
                    "/ Search settings".to_owned()
                } else {
                    format!("/ Search settings  {}", self.query)
                };
                frame.render_widget(Line::raw(prompt), search);
            }
        }
        let label = Span::raw(status);
        let label = if self.error.is_some() {
            label.light_red()
        } else {
            label
        };
        frame.render_widget(Paragraph::new(label).wrap(Wrap { trim: true }), note);
        let width = usize::from(list.width).saturating_sub(2);
        let items: Vec<_> = self
            .filtered(sections)
            .into_iter()
            .map(|section| section.item(width))
            .collect();
        if let Some(first) = items.first() {
            let tree = self.tree();
            if tree.selected().is_empty() {
                tree.select(vec![first.identifier().clone()]);
            }
            frame.render_stateful_widget(
                Tree::new(&items)
                    .expect("unique settings sections")
                    .highlight_style(Style::new().reversed()),
                list,
                tree,
            );
            list
        } else {
            frame.render_widget(Line::raw("No matching settings"), list);
            Rect::default()
        }
    }
}

pub(crate) fn wrapped_lines(text: String, width: usize) -> Vec<Line<'static>> {
    if Line::raw(&text).width() <= width {
        return vec![Line::raw(text)];
    }
    let line = Line::raw(&text);
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut used = 0;
    for grapheme in line.styled_graphemes(Style::default()) {
        let columns = Span::raw(grapheme.symbol).width();
        if used > 0 && used + columns > width.max(1) {
            lines.push(Line::raw(std::mem::take(&mut current)));
            used = 0;
        }
        current.push_str(grapheme.symbol);
        used += columns;
    }
    lines.push(Line::raw(current));
    lines
}

pub(crate) fn setting_text(
    label: String,
    value: String,
    width: usize,
    editable: bool,
) -> Text<'static> {
    if value.is_empty() {
        let text = Text::raw(label);
        return if editable { text } else { text.dim() };
    }
    let text = if Line::raw(label.as_str()).width() + Line::raw(value.as_str()).width() + 2 > width
    {
        let mut lines = Vec::new();
        lines.extend(wrapped_lines(label, width));
        lines.extend(wrapped_lines(value, width));
        Text::from(lines)
    } else {
        let label_width = width.saturating_sub(value.chars().count() + 2);
        let label: String = label.chars().take(label_width).collect();
        Text::raw(format!("{label:<label_width$}  {value}"))
    };
    if editable { text } else { text.dim() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn long_modal_basis_titles_keep_the_unit_visible_in_a_narrow_tree() {
        let mut terminal = Terminal::new(TestBackend::new(36, 10)).unwrap();
        let mut settings = Settings::<_, _, ()>::default();
        settings.open(["shape"]);
        settings.open(["shape", "basis"]);
        terminal
            .draw(|frame| {
                let mut shape = Section::new("shape", "Shape contributions", vec![]);
                shape.children.push(Section::new(
                    "basis",
                    "Owner calibrated mirror basis (nm OPD)",
                    vec![Row::new("piston", "Piston", "0")],
                ));
                settings.draw(frame, frame.area(), "Tweeter", vec![shape], "");
            })
            .unwrap();
        let rows: Vec<String> = terminal
            .backend()
            .buffer()
            .content
            .chunks(36)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect())
            .collect();
        assert!(rows.iter().any(|row| row.contains("(nm OPD)")), "{rows:#?}");
        assert!(rows.iter().any(|row| row.contains("Piston")));
    }
}
