use std::collections::HashMap;

use crossterm::event::KeyCode;
use pipewireao_gui::{
    operator_view::SourceBinding,
    view_panel::DeformableMirrorValues,
    workspace::{
        PanelTab,
        panel_routing::{PanelRoute, ViewRole},
        view_tabs,
    },
    workspace_navigation::{Action, Group, Panel, ViewGroups},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Style, Stylize},
    text::Line,
    widgets::{Block, Clear},
};
use tui_tree_widget::{Tree, TreeItem, TreeState};

use crate::app::{App, Page};

const SIDEBAR_WIDTH: u16 = 30;
const MIN_CONTENT_WIDTH: u16 = 64;

#[derive(Clone, Hash, Eq, PartialEq)]
enum Item {
    Group(String),
    Panel(PanelTab),
}

pub struct Workspace {
    shown: bool,
    compact: bool,
    pub focused: bool,
    query: String,
    searching: Option<String>,
    tree: TreeState<Item>,
    search_tree: TreeState<Item>,
    initialized: bool,
    visibility: HashMap<PanelTab, bool>,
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
        }
    }
}

impl Workspace {
    pub fn resize(&mut self, width: u16) {
        self.compact = width < SIDEBAR_WIDTH + MIN_CONTENT_WIDTH;
    }

    pub fn visible(&self) -> bool {
        self.shown && (!self.compact || self.focused)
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

    fn tree(&mut self) -> &mut TreeState<Item> {
        if self.query.trim().is_empty() {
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
        if let Some(previous) = &self.searching {
            match key {
                KeyCode::Enter => self.searching = None,
                KeyCode::Esc => {
                    self.query = previous.clone();
                    self.searching = None;
                    self.search_tree = TreeState::default();
                }
                KeyCode::Backspace => {
                    self.query.pop();
                    self.search_tree = TreeState::default();
                }
                KeyCode::Char(character) if self.query.len() < 160 => {
                    self.query.push(character);
                    self.search_tree = TreeState::default();
                }
                _ => {}
            }
            return None;
        }
        match key {
            KeyCode::Char('h') => self.toggle(),
            KeyCode::Esc | KeyCode::Tab | KeyCode::F(2) => self.leave(),
            KeyCode::Char('/') => self.searching = Some(self.query.clone()),
            KeyCode::Up => {
                self.tree().key_up();
            }
            KeyCode::Down => {
                self.tree().key_down();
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
            self.searching = Some(self.query.clone());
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
    ) -> Rect {
        if self.compact {
            frame.render_widget(Clear, area);
        }
        let title = if self.focused {
            "Workspace".light_blue().bold()
        } else {
            "Workspace".bold()
        };
        let block = Block::bordered().title(title);
        let [search, list] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(block.inner(area));
        frame.render_widget(block, area);
        let prompt = if self.query.is_empty() && !self.searching() {
            "/ Search panels and bindings".to_owned()
        } else {
            format!(
                "{}{}",
                if self.searching() { "Search  " } else { "/ " },
                self.query
            )
        };
        frame.render_widget(Line::raw(prompt), search);

        self.visibility.clear();
        let mut items = Vec::new();
        for group in groups {
            if let Some(item) = tree_item(
                group,
                &self.query,
                "",
                active,
                can_toggle,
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
        if self.query.trim().is_empty() {
            if !self.initialized {
                self.initialized = true;
                open_groups(&items, &[], &mut self.tree);
            }
        } else if self.search_tree.selected().is_empty() {
            open_groups(&items, &[], &mut self.search_tree);
            let exact = groups
                .iter()
                .find_map(|group| exact_title(group, self.query.trim()))
                .and_then(|id| panel_path(&items, id));
            if let Some(path) = exact.or_else(|| first_panel(&items)) {
                self.search_tree.select(path);
            }
        }
        let follow_active = !self.focused && self.query.trim().is_empty();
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
            let label = Line::raw(format!("{prefix}{}", panel.label));
            let label = if &panel.id == active {
                label.bold().light_blue()
            } else {
                label
            };
            children.push(TreeItem::new_leaf(Item::Panel(panel.id.clone()), label));
        }
    }
    children.extend(
        group
            .groups
            .iter()
            .filter_map(|group| tree_item(group, query, &path, active, can_toggle, visibility)),
    );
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

fn panel(id: PanelTab, label: &str, details: String, visible: bool) -> Panel<PanelTab> {
    Panel {
        id,
        label: label.into(),
        title: label.into(),
        status: String::new(),
        details,
        visible,
    }
}

fn source_details(id: &str, source: Option<&SourceBinding>) -> String {
    source.map_or_else(
        || id.to_owned(),
        |source| format!("{id} {} {}", source.node_name, source.media_name),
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
        views
            .parent(authored_group(view.id()), view.kind())
            .panels
            .push(panel(
                PanelTab::View(view.id().into()),
                view.title(),
                source_details(view.id(), view.source_binding()),
                app.measurements.panel_open(index),
            ));
    }
    for (kind, panel) in app.wfs.workspace_panels() {
        if let PanelTab::View(id) = &panel.id {
            views.parent(authored_group(id), kind).panels.push(panel);
        }
    }
    for view in &app.mirrors.views {
        let products: Vec<_> = view_tabs(view)
            .filter_map(|id| {
                let index = app.mirrors.panel_index(&id)?;
                let PanelRoute::View(_, role) = id.route() else {
                    return None;
                };
                let source = view.dm_product_source_binding(match role {
                    ViewRole::Primary => DeformableMirrorValues::Demanded,
                    ViewRole::Values(product) => product,
                    ViewRole::ShapeControl => DeformableMirrorValues::EngineeringOffset,
                });
                Some(panel(
                    id,
                    role.label(),
                    source_details(view.id(), source),
                    app.mirrors.panel_open(index),
                ))
            })
            .collect();
        if !products.is_empty() {
            views
                .parent(authored_group(view.id()), view.kind())
                .groups
                .push(Group::new(
                    format!("view.{}", view.id()),
                    view.title(),
                    products,
                ));
        }
    }
    let mut groups = vec![Group::new(
        "rtc",
        "RTC",
        vec![
            panel(PanelTab::RtcSession, "Session", "RTC session".into(), false),
            panel(
                PanelTab::RtcTransaction,
                "Transaction",
                "RTC transaction".into(),
                false,
            ),
        ],
    )];
    groups.extend(views.finish());
    groups.extend([
        Group::new(
            "graph",
            "PipeWire",
            vec![panel(
                PanelTab::Graph,
                "Graph",
                "PipeWire graph".into(),
                false,
            )],
        ),
        Group::new(
            "diagnostics",
            "Diagnostics",
            vec![panel(PanelTab::EventLog, "Event log", String::new(), false)],
        ),
    ]);
    groups
}

pub fn active(app: &App) -> PanelTab {
    match app.page {
        Page::Sessions => PanelTab::RtcSession,
        Page::Transaction => PanelTab::RtcTransaction,
        Page::Graph => PanelTab::Graph,
        Page::EventLog => PanelTab::EventLog,
        Page::Measurements => app
            .measurements
            .views()
            .get(app.measurements.selected)
            .map_or(PanelTab::RtcSession, |view| {
                PanelTab::View(view.id().into())
            }),
        Page::Wfs => app
            .wfs
            .workspace_panels()
            .find(|(_, panel)| panel.visible)
            .map_or(PanelTab::RtcSession, |(_, panel)| panel.id),
        Page::Mirrors => app
            .mirrors
            .views
            .iter()
            .flat_map(view_tabs)
            .find(|id| app.mirrors.panel_index(id) == Some(app.mirrors.selected()))
            .unwrap_or(PanelTab::RtcSession),
    }
}

pub fn apply(app: &mut App, action: Action<PanelTab>) {
    let (id, visible) = match action {
        Action::Reveal(id) | Action::SetVisibility(id, true) => (id, true),
        Action::SetVisibility(id, false) => (id, false),
    };
    if let Some(index) = app.mirrors.panel_index(&id) {
        if visible {
            app.mirrors.select_panel(index);
            app.show_page(Page::Mirrors);
        } else {
            app.mirrors.hide_panel(index);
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
                    app.measurements.select(index);
                    app.show_page(Page::Measurements);
                }
            } else if let Some(index) = app.wfs.sensor_index(&id) {
                app.wfs.select_sensor(index);
                app.show_page(Page::Wfs);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
