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

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Item<G, F> {
    Section(G),
    Field(F),
}

pub struct Row<F> {
    pub field: F,
    pub label: String,
    pub value: String,
    pub editable: bool,
}

impl<F> Row<F> {
    pub fn new(field: F, label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            field,
            label: label.into(),
            value: value.into(),
            editable: true,
        }
    }

    pub fn read_only(field: F, label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            editable: false,
            ..Self::new(field, label, value)
        }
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

impl<G: Copy + Eq + Hash, F: Copy + Eq + Hash> Section<G, F> {
    pub fn new(id: G, title: impl Into<String>, rows: Vec<Row<F>>) -> Self {
        Self {
            id,
            title: title.into(),
            rows,
            children: Vec::new(),
        }
    }

    fn filter(&mut self, query: &str, parent: &str) -> bool {
        let title = format!("{parent} {}", self.title);
        self.rows
            .retain(|row| matches(query, &format!("{title} {}", row.label)));
        self.children
            .retain_mut(|child| child.filter(query, &title));
        !self.rows.is_empty() || !self.children.is_empty()
    }

    fn visit_rows(
        &self,
        path: &mut Vec<Item<G, F>>,
        visit: &mut impl FnMut(&[Item<G, F>], &Row<F>),
    ) {
        path.push(Item::Section(self.id));
        for row in &self.rows {
            visit(path, row);
        }
        for child in &self.children {
            child.visit_rows(path, visit);
        }
        path.pop();
    }

    fn item(self, width: usize) -> TreeItem<'static, Item<G, F>> {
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
        TreeItem::new(Item::Section(self.id), self.title, children).expect("unique settings rows")
    }
}

pub struct Edit<F, T> {
    pub field: F,
    pub token: T,
    label: String,
    unchanged: bool,
    pub text: String,
}

enum Input<F, T> {
    Search(String),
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

impl<G: Copy + Eq + Hash, F: Copy + Eq + Hash, T> Default for Settings<G, F, T> {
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

impl<G: Copy + Eq + Hash, F: Copy + Eq + Hash, T> Settings<G, F, T> {
    pub fn open(&mut self, path: impl IntoIterator<Item = G>) {
        self.tree
            .open(path.into_iter().map(Item::Section).collect());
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

    pub fn begin_edit(&mut self, row: Row<F>, token: T) {
        self.input = Some(Input::Edit(Edit {
            field: row.field,
            label: row.label,
            token,
            unchanged: true,
            text: row.value,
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
                path.push(Item::Field(row.field));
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
                    Input::Search(text) => self.search(&text, sections()),
                    Input::Edit(edit) if !edit.unchanged => return Some(Action::Apply(edit)),
                    Input::Edit(_) => {}
                },
                KeyCode::Backspace | KeyCode::Char(_) => {
                    let (text, replace) = match input {
                        Input::Search(text) => (text, false),
                        Input::Edit(edit) => (&mut edit.text, std::mem::take(&mut edit.unchanged)),
                    };
                    if replace {
                        text.clear();
                    } else if key == KeyCode::Backspace {
                        text.pop();
                    }
                    if let KeyCode::Char(character) = key
                        && text.len() < 160
                    {
                        text.push(character);
                    }
                }
                _ => {}
            }
            return None;
        }
        match key {
            KeyCode::Char('/') => self.input = Some(Input::Search(self.query.clone())),
            KeyCode::Up => {
                self.tree().key_up();
            }
            KeyCode::Down => {
                self.tree().key_down();
            }
            KeyCode::Enter | KeyCode::Left | KeyCode::Right => {
                if let Some(Item::Field(field)) = self.tree().selected().last().copied() {
                    if key != KeyCode::Enter && !is_choice(field) {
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
        let instruction = match &self.input {
            Some(Input::Search(text)) => Line::raw(format!("Search settings  {text}")),
            Some(Input::Edit(edit)) => Line::from(vec![
                Span::raw(format!("{}  ", edit.label)),
                Span::raw(edit.text.as_str()).style(if edit.unchanged {
                    Style::new().reversed()
                } else {
                    Style::new()
                }),
            ]),
            None if self.query.is_empty() => Line::raw("/ Search settings"),
            None => Line::raw(format!("/ Search settings  {}", self.query)),
        };
        frame.render_widget(instruction, search);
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
                tree.select(vec![*first.identifier()]);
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

fn setting_text(label: String, value: String, width: usize, editable: bool) -> Text<'static> {
    if value.is_empty() {
        let text = Text::raw(label);
        return if editable { text } else { text.dim() };
    }
    let text = if Line::raw(label.as_str()).width() + Line::raw(value.as_str()).width() + 2 > width
    {
        let mut lines = Vec::new();
        for text in [&label, &value] {
            let mut start = 0;
            let mut used = 0;
            for (index, character) in text.char_indices() {
                let columns = Span::raw(&*character.encode_utf8(&mut [0; 4])).width();
                if index > start && used + columns > width.max(1) {
                    lines.push(Line::raw(text[start..index].to_owned()));
                    start = index;
                    used = 0;
                }
                used += columns;
            }
            lines.push(Line::raw(text[start..].to_owned()));
        }
        Text::from(lines)
    } else {
        let label_width = width.saturating_sub(value.chars().count() + 2);
        let label: String = label.chars().take(label_width).collect();
        Text::raw(format!("{label:<label_width$}  {value}"))
    };
    if editable { text } else { text.dim() }
}
