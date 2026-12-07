use std::collections::{HashMap, HashSet};

use crossterm::event::KeyCode;
use pipewireao_gui::{
    workspace::{PanelTab, view_tabs},
    workspace_navigation::{Action, Group, ViewGroups},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Clear},
};
use tui_tree_widget::{Tree, TreeItem, TreeState};

use crate::{
    app::{App, Page},
    text_input::TextInput,
};

const SIDEBAR_WIDTH: u16 = 30;
const MIN_CONTENT_WIDTH: u16 = 64;
pub const PIN_MARKER: &str = "◆ ";

#[derive(Clone, Hash, Eq, PartialEq)]
enum Item {
    Group(String),
    Panel(PanelTab),
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Panel {
    Session,
    Transaction,
    RequestHistory,
    Graph,
    EventLog,
    Mirror(usize),
    Wfs(usize),
    Chart(usize),
}

impl Panel {
    pub fn focus(self, app: &mut App) {
        app.focus_content();
        self.reveal(app);
    }

    fn reveal(self, app: &mut App) {
        match self {
            Self::Session => app.show_page(Page::Sessions),
            Self::Transaction => app.show_page(Page::Transaction),
            Self::RequestHistory => app.show_page(Page::RequestHistory),
            Self::Graph => app.show_page(Page::Graph),
            Self::EventLog => app.show_page(Page::EventLog),
            Self::Mirror(index) => {
                app.mirrors.select_panel(index);
                app.show_page(Page::Mirrors);
            }
            Self::Wfs(index) => {
                app.wfs.select_sensor(index);
                app.show_page(Page::Wfs);
            }
            Self::Chart(index) => {
                app.measurements.select(index);
                app.show_page(Page::Measurements);
            }
        }
    }
}

pub struct Workspace {
    shown: bool,
    compact: bool,
    pub focused: bool,
    query: String,
    searching: Option<TextInput>,
    tree: TreeState<Item>,
    search_tree: TreeState<Item>,
    initialized: bool,
    visibility: HashMap<PanelTab, bool>,
    pins: Vec<Panel>,
    retained_tiles: Vec<Panel>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            shown: true,
            compact: false,
            focused: false,
            query: String::new(),
            searching: None,
            tree: TreeState::default(),
            search_tree: TreeState::default(),
            initialized: false,
            visibility: HashMap::new(),
            pins: Vec::new(),
            retained_tiles: Vec::new(),
        }
    }
}

impl Workspace {
    pub fn pinned(&self, panel: Panel) -> bool {
        self.pins.contains(&panel)
    }

    pub fn unpin(&mut self, panel: Panel) {
        self.pins.retain(|&pin| pin != panel);
        self.retained_tiles.retain(|&tile| tile != panel);
    }

    pub fn toggle_pin(&mut self, panel: Panel) {
        if self.pinned(panel) {
            self.unpin(panel);
        } else {
            self.pins.push(panel);
        }
    }

    pub fn clear_retained_tiles(&mut self) {
        self.retained_tiles.clear();
    }

    pub fn resize(&mut self, width: u16) {
        self.compact = width < SIDEBAR_WIDTH + MIN_CONTENT_WIDTH;
    }

    pub fn visible(&self) -> bool {
        self.shown && (!self.compact || self.focused)
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    pub fn toggle(&mut self) {
        self.shown = !self.visible();
        self.focused = self.shown;
        self.searching = None;
    }

    pub fn toggle_focus(&mut self) {
        self.shown = true;
        self.focused = !self.focused;
    }

    pub fn searching(&self) -> bool {
        self.searching.is_some()
    }

    pub fn regions(&self, area: Rect) -> [Rect; 2] {
        if !self.visible() {
            [Rect::default(), area]
        } else if self.compact {
            [area, area]
        } else {
            Layout::horizontal([Constraint::Length(SIDEBAR_WIDTH), Constraint::Fill(1)]).areas(area)
        }
    }

    fn query(&self) -> &str {
        self.searching.as_ref().map_or(&self.query, TextInput::text)
    }

    fn tree(&mut self) -> &mut TreeState<Item> {
        if self.query().trim().is_empty() {
            &mut self.tree
        } else {
            &mut self.search_tree
        }
    }

    pub fn leave(&mut self) {
        self.focused = false;
        self.searching = None;
    }

    fn toggle_panel(&self, panel: PanelTab) -> Option<Action<PanelTab>> {
        self.visibility
            .get(&panel)
            .map(|visible| Action::SetVisibility(panel, !visible))
    }

    pub fn key(&mut self, key: KeyCode) -> Option<Action<PanelTab>> {
        if let Some(input) = &mut self.searching {
            match key {
                KeyCode::Enter => {
                    self.query = input.text().to_owned();
                    self.searching = None;
                }
                KeyCode::Esc => {
                    self.searching = None;
                    self.search_tree = TreeState::default();
                }
                key => {
                    if input.key(key, 160) {
                        self.search_tree = TreeState::default();
                    }
                }
            }
            return None;
        }
        match key {
            KeyCode::Char('h') => self.toggle(),
            KeyCode::Esc | KeyCode::Tab | KeyCode::F(2) => self.leave(),
            KeyCode::Char('/') => self.searching = Some(self.query.clone().into()),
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
            KeyCode::Left => {
                self.tree().key_left();
            }
            KeyCode::Right => {
                self.tree().key_right();
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if let Some(Item::Panel(panel)) = self.tree().selected().last().cloned() {
                    return if key == KeyCode::Enter {
                        Some(Action::Reveal(panel))
                    } else {
                        self.toggle_panel(panel)
                    };
                }
                self.tree().toggle_selected();
            }
            _ => {}
        }
        None
    }

    pub fn click(
        &mut self,
        position: Position,
        area: Rect,
        search: Rect,
    ) -> Option<Action<PanelTab>> {
        self.focused = true;
        if search.contains(position) {
            self.searching = Some(self.query.clone().into());
        } else if let Some(path) = self.tree().rendered_at(position).map(<[_]>::to_vec) {
            self.tree().select(path.clone());
            if let Some(Item::Panel(panel)) = path.last() {
                // The tree indents two columns per level and uses two for the branch symbol.
                let offset = position.x - area.x.saturating_add(1);
                let checkbox = 2 * path.len() as u16;
                return if (checkbox..checkbox + 3).contains(&offset)
                    && self.visibility.contains_key(panel)
                {
                    self.toggle_panel(panel.clone())
                } else {
                    Some(Action::Reveal(panel.clone()))
                };
            }
            self.tree().toggle_selected();
        }
        None
    }

    pub fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        groups: &[Group<PanelTab>],
        active: &PanelTab,
        can_toggle: &impl Fn(&PanelTab) -> bool,
        pinned: &impl Fn(&PanelTab) -> bool,
    ) -> Rect {
        if self.compact {
            frame.render_widget(Clear, area);
        }
        let title = if self.focused {
            "Workspace".light_blue().bold()
        } else {
            "Workspace".bold()
        };
        let mut block = Block::bordered().title(title);
        if !self.pins.is_empty() {
            block = block.title_top(Line::from("◆ Pinned".yellow()).right_aligned());
        }
        let [search, list] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(block.inner(area));
        frame.render_widget(block, area);
        if let Some(input) = &self.searching {
            input.draw(frame, search, "Search  ", Style::new());
        } else {
            let prompt = if self.query.is_empty() {
                "/ Search panels and bindings".to_owned()
            } else {
                format!("/ {}", self.query)
            };
            frame.render_widget(Line::raw(prompt), search);
        }

        self.visibility.clear();
        let query = self
            .searching
            .as_ref()
            .map_or(self.query.as_str(), TextInput::text);
        let mut items = Vec::new();
        for group in groups {
            if let Some(item) = tree_item(
                group,
                query,
                "",
                active,
                can_toggle,
                pinned,
                &mut self.visibility,
            ) {
                items.push(item);
            }
        }
        if items.is_empty() {
            // Render an empty tree to invalidate the click targets from the previous search.
            frame.render_stateful_widget(Tree::new(&items).expect("empty tree"), list, self.tree());
            frame.render_widget(Line::raw("No matching panels"), list);
            return search;
        }
        if self.query().trim().is_empty() {
            if !self.initialized {
                self.initialized = true;
                open_groups(&items, &[], &mut self.tree);
            }
        } else if self.search_tree.selected().is_empty() {
            open_groups(&items, &[], &mut self.search_tree);
            let exact = groups
                .iter()
                .find_map(|group| exact_title(group, self.query().trim()))
                .and_then(|id| panel_path(&items, id));
            if let Some(path) = exact.or_else(|| first_panel(&items)) {
                self.search_tree.select(path);
            }
        }
        let follow_active = !self.focused && self.query().trim().is_empty();
        let tree = self.tree();
        if follow_active || tree.selected().is_empty() {
            if let Some(path) = panel_path(&items, active).filter(|path| {
                (1..path.len()).all(|length| tree.opened().contains(&path[..length]))
            }) {
                tree.select(path);
            } else if tree.selected().is_empty() {
                tree.select(vec![items[0].identifier().clone()]);
            }
        }
        let highlight = if self.focused {
            Style::new().reversed()
        } else {
            Style::new()
        };
        frame.render_stateful_widget(
            Tree::new(&items)
                .expect("unique workspace panel identities")
                .highlight_style(highlight),
            list,
            self.tree(),
        );
        search
    }
}

fn tree_item(
    group: &Group<PanelTab>,
    query: &str,
    ancestors: &str,
    active: &PanelTab,
    can_toggle: &impl Fn(&PanelTab) -> bool,
    pinned: &impl Fn(&PanelTab) -> bool,
    visibility: &mut HashMap<PanelTab, bool>,
) -> Option<TreeItem<'static, Item>> {
    let path = format!("{ancestors} {}", group.title);
    let mut children = Vec::new();
    for panel in &group.panels {
        if panel.matches(query, &path) {
            let toggle = can_toggle(&panel.id);
            let prefix = if toggle {
                visibility.insert(panel.id.clone(), panel.visible);
                if panel.visible { "[x] " } else { "[ ] " }
            } else {
                ""
            };
            let marker = if pinned(&panel.id) { PIN_MARKER } else { "" };
            let label = Line::from(vec![
                Span::raw(prefix),
                marker.yellow(),
                Span::raw(panel.label.clone()),
            ]);
            let label = if &panel.id == active {
                label.bold().light_blue()
            } else {
                label
            };
            children.push(TreeItem::new_leaf(Item::Panel(panel.id.clone()), label));
        }
    }
    children.extend(group.groups.iter().filter_map(|group| {
        tree_item(group, query, &path, active, can_toggle, pinned, visibility)
    }));
    if children.is_empty() {
        return None;
    }
    Some(
        TreeItem::new(Item::Group(group.id.clone()), group.title.clone(), children)
            .expect("unique workspace group"),
    )
}

fn open_groups(items: &[TreeItem<'_, Item>], parents: &[Item], tree: &mut TreeState<Item>) {
    for item in items.iter().filter(|item| !item.children().is_empty()) {
        let mut path = parents.to_vec();
        path.push(item.identifier().clone());
        tree.open(path.clone());
        open_groups(item.children(), &path, tree);
    }
}

fn find_path(items: &[TreeItem<'_, Item>], matches: &impl Fn(&Item) -> bool) -> Option<Vec<Item>> {
    for item in items {
        if matches(item.identifier()) {
            return Some(vec![item.identifier().clone()]);
        }
        if let Some(path) = find_path(item.children(), matches) {
            return Some(
                std::iter::once(item.identifier().clone())
                    .chain(path)
                    .collect(),
            );
        }
    }
    None
}

fn exact_title<'a>(group: &'a Group<PanelTab>, query: &str) -> Option<&'a PanelTab> {
    group
        .panels
        .iter()
        .find(|panel| {
            panel.title.eq_ignore_ascii_case(query) || panel.label.eq_ignore_ascii_case(query)
        })
        .map(|panel| &panel.id)
        .or_else(|| {
            group
                .groups
                .iter()
                .find_map(|child| exact_title(child, query))
        })
}

fn first_panel(items: &[TreeItem<'_, Item>]) -> Option<Vec<Item>> {
    find_path(items, &|item| matches!(item, Item::Panel(_)))
}

fn panel_path(items: &[TreeItem<'_, Item>], id: &PanelTab) -> Option<Vec<Item>> {
    find_path(
        items,
        &|item| matches!(item, Item::Panel(panel) if panel == id),
    )
}

pub fn groups(app: &App) -> Vec<Group<PanelTab>> {
    let document = app.mirrors.document();
    let mut views = ViewGroups::new(document.map_or(&[], |doc| doc.groups()));
    let authored_group = |id: &str| {
        document
            .and_then(|doc| doc.views().iter().find(|spec| spec.id() == id))
            .and_then(|spec| spec.group())
    };
    for (index, view) in app.measurements.views().iter().enumerate() {
        views.add_view(
            view,
            authored_group(view.id()),
            |_| Some(app.measurements.panel_open(index)),
            |_| view.measurement_status(),
        );
    }
    app.wfs.add_to_workspace(&mut views, authored_group);
    for view in &app.mirrors.views {
        views.add_view(
            view,
            authored_group(view.id()),
            |id| {
                app.mirrors.panel_index(id).map(|index| {
                    app.mirrors.panel_open(index) || app.workspace.pinned(Panel::Mirror(index))
                })
            },
            |_| "",
        );
    }
    views.finish_catalog(false, |_| false, |_| "")
}

fn panel_tab(app: &App, panel: Panel) -> Option<PanelTab> {
    Some(match panel {
        Panel::RequestHistory => return None,
        Panel::Session => PanelTab::RtcSession,
        Panel::Transaction => PanelTab::RtcTransaction,
        Panel::Graph => PanelTab::Graph,
        Panel::EventLog => PanelTab::EventLog,
        Panel::Chart(index) => PanelTab::View(app.measurements.views().get(index)?.id().into()),
        Panel::Wfs(index) => PanelTab::View(app.wfs.view_id(index)?.into()),
        Panel::Mirror(index) => app
            .mirrors
            .views
            .iter()
            .flat_map(view_tabs)
            .find(|tab| app.mirrors.panel_index(tab) == Some(index))?,
    })
}

pub fn active(app: &App) -> PanelTab {
    let selected = match app.page {
        Page::Mirrors => Some(Panel::Mirror(app.mirrors.selected())),
        Page::Measurements => Some(Panel::Chart(app.measurements.selected)),
        _ => focused_panel(app),
    };
    selected
        .and_then(|panel| panel_tab(app, panel))
        .unwrap_or(PanelTab::RtcSession)
}

pub fn focused_panel(app: &App) -> Option<Panel> {
    let index = app.mirrors.selected();
    match app.page {
        Page::Sessions => Some(Panel::Session),
        Page::Transaction => Some(Panel::Transaction),
        Page::RequestHistory => Some(Panel::RequestHistory),
        Page::Graph => Some(Panel::Graph),
        Page::EventLog => Some(Panel::EventLog),
        Page::Mirrors if app.mirrors.panel_open(index) => Some(Panel::Mirror(index)),
        Page::Wfs if app.wfs.has_sensors() => Some(Panel::Wfs(app.wfs.selected())),
        Page::Measurements if app.measurements.selected_is_open() => {
            Some(Panel::Chart(app.measurements.selected))
        }
        _ => None,
    }
}

pub fn focus_tile(app: &mut App, panel: Panel, tiles: impl IntoIterator<Item = Panel>) {
    if focused_panel(app) == Some(panel) {
        app.focus_content();
        return;
    }
    let mut retained = std::mem::take(&mut app.workspace.retained_tiles);
    for tile in tiles {
        if !retained.contains(&tile) {
            retained.push(tile);
        }
    }
    panel.focus(app);
    app.workspace.retained_tiles = retained;
}

pub fn visible_panels(app: &App, slots: usize) -> Vec<Panel> {
    let charts = (0..app.measurements.views().len())
        .filter(|&index| app.page == Page::Measurements && app.measurements.panel_open(index))
        .map(Panel::Chart);
    let candidates = focused_panel(app)
        .into_iter()
        .chain(app.workspace.retained_tiles.iter().copied())
        .chain(app.workspace.pins.iter().copied())
        .chain(charts);
    let mut panels = Vec::new();
    for panel in candidates {
        if panels.len() == slots {
            break;
        }
        let valid = match panel {
            Panel::Mirror(index) => index < app.mirrors.panel_count(),
            Panel::Wfs(index) => app.wfs.has_sensor(index),
            Panel::Chart(index) => app.measurements.panel_open(index),
            _ => true,
        };
        if valid && !panels.contains(&panel) {
            panels.push(panel);
        }
    }
    panels.sort_unstable();
    panels
}

pub fn pinned_tabs(app: &App) -> HashSet<PanelTab> {
    app.workspace
        .pins
        .iter()
        .filter_map(|&panel| panel_tab(app, panel))
        .collect()
}

pub fn apply(app: &mut App, action: Action<PanelTab>) {
    if matches!(action, Action::Reveal(_)) {
        app.focus_content();
    }
    let (id, visible) = match action {
        Action::Reveal(id) | Action::SetVisibility(id, true) => (id, true),
        Action::SetVisibility(id, false) => (id, false),
    };
    if let Some(index) = app.mirrors.panel_index(&id) {
        if visible {
            Panel::Mirror(index).reveal(app);
        } else {
            app.workspace.unpin(Panel::Mirror(index));
            app.mirrors.hide_panel(index);
            if app.page == Page::Mirrors
                && !app.mirrors.panel_open(app.mirrors.selected())
                && let Some(&Panel::Mirror(next)) = app
                    .workspace
                    .pins
                    .iter()
                    .find(|pin| matches!(pin, Panel::Mirror(_)))
            {
                app.mirrors.select_panel(next);
            }
        }
        return;
    }
    match id {
        PanelTab::RtcSession => app.show_page(Page::Sessions),
        PanelTab::RtcTransaction => app.show_page(Page::Transaction),
        PanelTab::Graph => app.show_page(Page::Graph),
        PanelTab::EventLog => app.show_page(Page::EventLog),
        PanelTab::View(id) => {
            if let Some(index) = app
                .measurements
                .views()
                .iter()
                .position(|view| view.id() == id)
            {
                app.measurements.set_open(index, visible);
                if visible {
                    Panel::Chart(index).reveal(app);
                } else {
                    app.workspace.unpin(Panel::Chart(index));
                }
            } else if let Some(index) = app.wfs.sensor_index(&id) {
                Panel::Wfs(index).reveal(app);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
