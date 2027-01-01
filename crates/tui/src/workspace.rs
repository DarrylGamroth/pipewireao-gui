use crossterm::event::KeyCode;
use pipewireao_gui::{
    workspace::{PanelTab, arrange::LayoutPanel},
    workspace_navigation::{Action, Group, Panel as WorkspacePanel, ViewGroups},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Style, Stylize},
    text::Line,
    widgets::{Block, Clear},
};
use tui_tree_widget::{Tree, TreeItem, TreeState};

use crate::{
    app::{App, Page},
    text_input::TextInput,
};

const SIDEBAR_WIDTH: u16 = 30;
const MIN_CONTENT_WIDTH: u16 = 64;

#[derive(Clone, Hash, Eq, PartialEq)]
enum Item {
    Group(String),
    Panel(Panel, bool),
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Panel {
    Session,
    Simulator(usize),
    Transaction,
    RequestHistory,
    Graph,
    Profiling(pipewireao_gui::profiling::ProfileView),
    EventLog,
    SatelliteSpots,
    Mirror(usize),
    Wfs(usize),
    Chart(usize),
}

impl Panel {
    #[cfg(test)]
    pub fn focus(self, app: &mut App) {
        app.focus_content();
        self.reveal(app);
    }

    fn reveal(self, app: &mut App) {
        match self {
            Self::Session => app.show_page(Page::Sessions),
            Self::Simulator(index) => app.show_page(Page::Simulator(index)),
            Self::Transaction => app.show_page(Page::Transaction),
            Self::RequestHistory => app.show_page(Page::RequestHistory),
            Self::Graph => app.show_page(Page::Graph),
            Self::Profiling(view) => app.show_page(Page::Profiling(view)),
            Self::SatelliteSpots => {
                app.satellite_spots.get_or_insert_with(Default::default);
                app.show_page(Page::SatelliteSpots);
            }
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
                app.measurements.set_open(index, true);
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
    reveal_created: Option<Panel>,
    checked: Vec<Panel>,
    opened: Vec<Panel>,
    page_size: usize,
    retained_tiles: Vec<Panel>,
    // Presentation only. Never rewrite the arrangement or open panels.
    pub maximized: bool,
    pub page_limit: Option<usize>,
    pub arrangement: crate::arrange::Arrangement,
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
            reveal_created: None,
            checked: Vec::new(),
            opened: Vec::new(),
            page_size: 0,
            retained_tiles: Vec::new(),
            maximized: false,
            page_limit: None,
            arrangement: crate::arrange::Arrangement::default(),
        }
    }
}

pub fn remove_index(indices: &mut Vec<usize>, removed: usize) {
    indices.retain_mut(|index| {
        if *index == removed {
            return false;
        }
        if *index > removed {
            *index -= 1;
        }
        true
    });
}

impl Workspace {
    // Visibility and paging are terminal preferences, independent of the RTC.
    pub fn replace_layout(&mut self, mut next: Self) -> Self {
        next.shown = self.shown;
        next.compact = self.compact;
        next.page_limit = self.page_limit;
        std::mem::replace(self, next)
    }

    pub fn cycle_page_limit(&mut self) {
        self.page_limit = match self.page_limit {
            None => Some(1),
            Some(1) => Some(2),
            Some(2) => Some(4),
            Some(4) => Some(6),
            _ => None,
        };
    }

    pub fn reveal_created_chart(&mut self, index: usize) {
        self.query.clear();
        self.searching = None;
        self.reveal_created = Some(Panel::Chart(index));
    }

    pub fn view_target(&self, active: Option<Panel>) -> Option<Panel> {
        if !self.focused {
            return active;
        }
        let tree = if self.query().trim().is_empty() {
            &self.tree
        } else {
            &self.search_tree
        };
        match tree.selected().last()? {
            Item::Panel(panel, _) => Some(*panel),
            _ => None,
        }
    }

    pub fn removed_view(&mut self, removed: Panel) {
        for entries in [
            &mut self.opened,
            &mut self.checked,
            &mut self.retained_tiles,
        ] {
            entries.retain_mut(|panel| {
                if *panel == removed {
                    return false;
                }
                match (panel, removed) {
                    (Panel::Chart(index), Panel::Chart(i))
                    | (Panel::Mirror(index), Panel::Mirror(i))
                    | (Panel::Wfs(index), Panel::Wfs(i))
                        if *index > i =>
                    {
                        *index -= 1
                    }
                    _ => {}
                }
                true
            });
        }
        self.tree.select(Vec::new());
        self.search_tree.select(Vec::new());
    }

    // Checkboxes describe the entire layout, including panels on other pages.
    pub fn record_layout(&mut self, panels: Vec<Panel>, slots: usize) {
        self.checked = panels;
        self.page_size = slots;
    }

    pub fn checked(&self) -> &[Panel] {
        &self.checked
    }

    pub fn pages(&self, focused: Option<Panel>) -> Option<(usize, usize)> {
        if self.maximized || self.page_size == 0 || self.checked.len() <= self.page_size {
            return None;
        }
        Some((
            page_index(&self.checked, focused, self.page_size),
            self.checked.len().div_ceil(self.page_size),
        ))
    }

    pub fn forget_panel(&mut self, panel: Panel) {
        self.opened.retain(|&tile| tile != panel);
        self.retained_tiles.retain(|&tile| tile != panel);
    }

    // Entering the charts page directly uses the configured set. Revealing a
    // single chart in the workspace retains only the tiles already on screen.
    pub fn retain_charts(&mut self, plots: &crate::measurements::Measurements) {
        self.retained_tiles.extend(
            (0..plots.panel_count())
                .filter(|&i| plots.panel_open(i))
                .map(Panel::Chart),
        );
    }

    pub fn clear_retained_tiles(&mut self) {
        self.retained_tiles.clear();
    }

    pub fn resize(&mut self, width: u16) {
        self.compact = width < SIDEBAR_WIDTH + MIN_CONTENT_WIDTH;
    }

    pub fn visible(&self) -> bool {
        self.shown && (self.focused || (!self.compact && !self.maximized))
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

    fn toggle_panel(&self, panel: Panel) -> Action<Panel> {
        Action::SetVisibility(panel, !self.checked.contains(&panel))
    }

    pub fn key(&mut self, key: KeyCode) -> Option<Action<Panel>> {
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
                if let Some(Item::Panel(panel, _)) = self.tree().selected().last().cloned() {
                    return if key == KeyCode::Enter {
                        Some(Action::Reveal(panel))
                    } else {
                        Some(self.toggle_panel(panel))
                    };
                }
                self.tree().toggle_selected();
            }
            _ => {}
        }
        None
    }

    pub fn click(&mut self, position: Position, area: Rect, search: Rect) -> Option<Action<Panel>> {
        self.focused = true;
        if search.contains(position) {
            self.searching = Some(self.query.clone().into());
        } else if let Some(path) = rendered_path(self.tree(), position).map(<[_]>::to_vec) {
            if let Some(Item::Panel(panel, removable)) = path.last() {
                let (remove, visibility) = row_actions(area, position.y);
                if *removable && remove.contains(position) {
                    return (!self.searching()).then_some(Action::RemoveView(*panel));
                }
                self.tree().select(path.clone());
                return Some(if visibility.contains(position) {
                    self.toggle_panel(*panel)
                } else {
                    Action::Reveal(*panel)
                });
            }
            self.tree().select(path);
            self.tree().toggle_selected();
        }
        None
    }

    pub fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        groups: &[Group<Panel>],
        active: Option<Panel>,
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
        let [search, _actions, list] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(block.inner(area));
        frame.render_widget(block, area);
        if let Some(input) = &self.searching {
            input.draw(frame, search, "Search  ", Style::new());
        } else {
            let prompt = if self.query.is_empty() {
                "/ Search".to_owned()
            } else {
                format!("/ {}", self.query)
            };
            frame.render_widget(Line::raw(prompt), search);
        }

        let query = self
            .searching
            .as_ref()
            .map_or(self.query.as_str(), TextInput::text);
        let mut items = Vec::new();
        for group in groups {
            if let Some(item) = tree_item(group, query, "", active) {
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
        let searching = self.searching();
        if let Some(panel) = self.reveal_created.take()
            && let Some(path) = panel_path(&items, &panel)
        {
            for length in 1..path.len() {
                self.tree.open(path[..length].to_vec());
            }
            self.tree.select(path);
        }
        let follow_active = !self.focused && self.query().trim().is_empty();
        let tree = self.tree();
        if follow_active || tree.selected().is_empty() {
            if let Some(path) = active
                .and_then(|panel| panel_path(&items, &panel))
                .filter(|path| {
                    (1..path.len()).all(|length| tree.opened().contains(&path[..length]))
                })
            {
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
        for y in list.top()..list.bottom() {
            let Some(path) = rendered_path(self.tree(), Position::new(list.x, y)) else {
                break;
            };
            if let Some(Item::Panel(panel, removable)) = path.last().cloned() {
                let (remove, visibility) = row_actions(area, y);
                if removable {
                    let minus = if searching {
                        " [-]".dim()
                    } else {
                        " [-]".light_blue()
                    };
                    frame.render_widget(minus, remove);
                }
                let marker = if self.checked.contains(&panel) {
                    " [x]"
                } else {
                    " [ ]"
                };
                frame.render_widget(marker, visibility);
            }
        }
        search
    }
}

// TreeState maps space below the final item to that item. Our rows are
// single-line, so never dispatch a click to a repeated path in blank space.
fn rendered_path(tree: &TreeState<Item>, position: Position) -> Option<&[Item]> {
    let path = tree.rendered_at(position)?;
    let above = Position::new(position.x, position.y.saturating_sub(1));
    (position.y == 0 || tree.rendered_at(above) != Some(path)).then_some(path)
}

fn row_actions(area: Rect, y: u16) -> (Rect, Rect) {
    let right = area.right().saturating_sub(1);
    let button = |offset| {
        if area.width >= offset + 2 {
            Rect::new(right - offset, y, 4, 1)
        } else {
            Rect::default()
        }
    };
    (button(8), button(4))
}

fn tree_item(
    group: &Group<Panel>,
    query: &str,
    ancestors: &str,
    active: Option<Panel>,
) -> Option<TreeItem<'static, Item>> {
    let path = format!("{ancestors} {}", group.title);
    let mut children = Vec::new();
    for panel in &group.panels {
        if panel.matches(query, &path) {
            let label = Line::raw(panel.label.clone());
            let label = if Some(panel.id) == active {
                label.bold().light_blue()
            } else {
                label
            };
            children.push(TreeItem::new_leaf(
                Item::Panel(panel.id, panel.removable),
                label,
            ));
        }
    }
    children.extend(
        group
            .groups
            .iter()
            .filter_map(|group| tree_item(group, query, &path, active)),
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

fn exact_title<'a>(group: &'a Group<Panel>, query: &str) -> Option<&'a Panel> {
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
    find_path(items, &|item| matches!(item, Item::Panel(..)))
}

fn panel_path(items: &[TreeItem<'_, Item>], id: &Panel) -> Option<Vec<Item>> {
    find_path(
        items,
        &|item| matches!(item, Item::Panel(panel, _) if panel == id),
    )
}

fn catalog_groups(app: &App) -> Vec<Group<PanelTab>> {
    let document = app.mirrors.document();
    let mut views = ViewGroups::new(document.map_or(&[], |doc| doc.groups()));
    let authored_group = |id: &str| {
        document
            .and_then(|doc| doc.views().iter().find(|spec| spec.id() == id))
            .and_then(|spec| spec.group())
    };
    for view in &app.simulators {
        views.add_view(view, authored_group(view.id()), |_| Some(false), |_| "");
    }
    for view in app.measurements.views() {
        views.add_view(
            view,
            authored_group(view.id()),
            |_| Some(false),
            |_| view.measurement_status(),
        );
    }
    app.wfs.add_to_workspace(&mut views, authored_group);
    for view in &app.mirrors.views {
        views.add_view(
            view,
            authored_group(view.id()),
            |id| app.mirrors.panel_index(id).map(|_| false),
            |_| "",
        );
    }
    views.finish_catalog(false, |_| false, |_| "")
}

pub fn groups(app: &App, checked: &[Panel]) -> Vec<Group<Panel>> {
    let mut groups: Vec<_> = catalog_groups(app)
        .into_iter()
        .map(|group| terminal_group(app, group, checked))
        .collect();
    groups.push(Group::new(
        "local-snapshots",
        "Local files",
        vec![WorkspacePanel {
            id: Panel::SatelliteSpots,
            label: "Satellite spots".into(),
            title: "Satellite spots".into(),
            status: String::new(),
            details: "F8 · Analyze saved snapshots".into(),
            visible: checked.contains(&Panel::SatelliteSpots),
            chart: false,
            removable: false,
        }],
    ));
    groups
}

pub fn layout_catalog(app: &App) -> Vec<(LayoutPanel, Panel, String)> {
    fn collect(
        app: &App,
        groups: Vec<Group<PanelTab>>,
        out: &mut Vec<(LayoutPanel, Panel, String)>,
    ) {
        for group in groups {
            for panel in group.panels {
                if let Some(id) = catalog_panel(app, &panel.id) {
                    // Keep the existing serialized terminal layout key.
                    let layout_id = if id == Panel::RequestHistory {
                        LayoutPanel::RequestHistory
                    } else {
                        LayoutPanel::Tab(panel.id)
                    };
                    out.push((layout_id, id, panel.title));
                }
            }
            collect(app, group.groups, out);
        }
    }
    let mut out = Vec::new();
    collect(app, catalog_groups(app), &mut out);
    out.push((
        LayoutPanel::SatelliteSpots,
        Panel::SatelliteSpots,
        "Satellite spots".into(),
    ));
    out
}

fn catalog_panel(app: &App, id: &PanelTab) -> Option<Panel> {
    if let Some(index) = app.mirrors.panel_index(id) {
        return Some(Panel::Mirror(index));
    }
    if let Some(index) = app.wfs.panel_index(id) {
        return Some(Panel::Wfs(index));
    }
    if let Some(index) = app.measurements.panel_index(id) {
        return Some(Panel::Chart(index));
    }
    Some(match id {
        PanelTab::RtcSession => Panel::Session,
        PanelTab::RtcTransaction => Panel::Transaction,
        PanelTab::RequestHistory => Panel::RequestHistory,
        PanelTab::Graph => Panel::Graph,
        PanelTab::Profiling(view) => Panel::Profiling(*view),
        PanelTab::EventLog => Panel::EventLog,
        PanelTab::View(id) => Panel::Simulator(app.simulators.iter().position(|v| v.id() == id)?),
        _ => return None,
    })
}

fn terminal_group(app: &App, group: Group<PanelTab>, checked: &[Panel]) -> Group<Panel> {
    let panels: Vec<_> = group
        .panels
        .into_iter()
        .filter_map(|panel| {
            let id = catalog_panel(app, &panel.id)?;
            Some(WorkspacePanel {
                id,
                label: panel.label,
                title: panel.title,
                status: panel.status,
                details: panel.details,
                visible: checked.contains(&id),
                chart: panel.chart,
                removable: panel.removable,
            })
        })
        .collect();
    Group {
        id: group.id,
        title: group.title,
        panels,
        groups: group
            .groups
            .into_iter()
            .map(|group| terminal_group(app, group, checked))
            .collect(),
    }
}

pub fn focused_panel(app: &App) -> Option<Panel> {
    let index = app.mirrors.selected();
    match app.page {
        Page::Sessions => Some(Panel::Session),
        Page::Simulator(index) if index < app.simulators.len() => Some(Panel::Simulator(index)),
        Page::Transaction => Some(Panel::Transaction),
        Page::RequestHistory => Some(Panel::RequestHistory),
        Page::Graph => Some(Panel::Graph),
        Page::Profiling(view) => Some(Panel::Profiling(view)),
        Page::SatelliteSpots => Some(Panel::SatelliteSpots),
        Page::EventLog => Some(Panel::EventLog),
        Page::Mirrors if app.mirrors.has_panels() => Some(Panel::Mirror(index)),
        Page::Wfs if app.wfs.has_sensors() => Some(Panel::Wfs(app.wfs.selected())),
        Page::Measurements if app.measurements.selected_is_open() => {
            Some(Panel::Chart(app.measurements.selected))
        }
        _ => None,
    }
}

pub fn focus_tile(app: &mut App, panel: Panel, tiles: impl IntoIterator<Item = Panel>) {
    app.focus_content();
    reveal_tile(app, panel, tiles);
}

fn reveal_tile(app: &mut App, panel: Panel, tiles: impl IntoIterator<Item = Panel>) {
    if focused_panel(app) == Some(panel) {
        return;
    }
    let mut retained = Vec::new();
    let previous = std::mem::take(&mut app.workspace.retained_tiles);
    for tile in tiles.into_iter().chain(previous) {
        if !retained.contains(&tile) {
            retained.push(tile);
        }
    }
    panel.reveal(app);
    app.workspace.retained_tiles = retained;
}

fn arranged_panels(app: &App) -> Option<Vec<Panel>> {
    app.workspace.arrangement.current.as_ref().map(|layout| {
        layout
            .panels
            .iter()
            .filter_map(|id| match id {
                LayoutPanel::Tab(tab) => catalog_panel(app, tab),
                LayoutPanel::SatelliteSpots => Some(Panel::SatelliteSpots),
                LayoutPanel::RequestHistory => Some(Panel::RequestHistory),
            })
            .collect()
    })
}

pub fn reconcile_arrangement(app: &mut App) {
    app.workspace.maximized = false;
    let Some(panels) = arranged_panels(app) else {
        return;
    };
    for index in 0..app.measurements.panel_count() {
        let visible = panels.contains(&Panel::Chart(index));
        if app.measurements.panel_open(index) != visible {
            app.measurements.set_open(index, visible);
        }
    }
    if focused_panel(app).is_some_and(|panel| panels.contains(&panel)) {
        return;
    }
    if let Some(&first) = panels.first() {
        focus_tile(app, first, []);
    } else {
        app.focus_content();
        app.show_page(Page::Empty);
    }
}

fn page_index(panels: &[Panel], focused: Option<Panel>, slots: usize) -> usize {
    panels
        .iter()
        .position(|&p| Some(p) == focused)
        .unwrap_or_default()
        / slots
}

pub fn page_slice(panels: &[Panel], focused: Option<Panel>, slots: usize) -> &[Panel] {
    if slots == 0 {
        return &[];
    }
    let start = page_index(panels, focused, slots) * slots;
    &panels[start..panels.len().min(start + slots)]
}

pub fn change_page(app: &mut App, next: bool) {
    let Some((current, count)) = app.workspace.pages(focused_panel(app)) else {
        return;
    };
    let page = if next {
        (current + 1) % count
    } else {
        (current + count - 1) % count
    };
    let target = app.workspace.checked[page * app.workspace.page_size];
    // Paging only moves focus. A newly opened sidebar (notably Shape control)
    // would resize the grid under the operator and skip or repeat a page.
    let settings_open = app.settings_open();
    focus_tile(app, target, app.workspace.checked.clone());
    if !settings_open && app.settings_open() {
        app.close_panel_settings();
    }
}

/// The layout order is independent of both terminal capacity and current focus.
pub fn layout_panels(app: &App) -> Vec<Panel> {
    if let Some(mut ordered) = arranged_panels(app) {
        if let Some(panel) = focused_panel(app).filter(|panel| !ordered.contains(panel)) {
            ordered.push(panel);
        }
        return ordered;
    }
    let candidates = focused_panel(app)
        .into_iter()
        .chain(app.workspace.retained_tiles.iter().copied())
        .chain(app.workspace.opened.iter().copied());
    let mut panels = Vec::new();
    for panel in candidates {
        let valid = match panel {
            Panel::Simulator(index) => index < app.simulators.len(),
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

#[cfg(test)]
pub fn visible_panels(app: &App, slots: usize) -> Vec<Panel> {
    page_slice(&layout_panels(app), focused_panel(app), slots).to_vec()
}

pub fn apply(app: &mut App, action: Action<Panel>) {
    let (panel, visible) = match action {
        Action::Reveal(panel) => (panel, true),
        Action::SetVisibility(panel, visible) => (panel, visible),
        Action::Rename(_, _) => return,
        Action::RemoveView(panel) => return app.remove_panel_view(panel),
    };
    app.workspace.maximized = false;
    let mut checked = layout_panels(app);
    if let Some((id, _, _)) = layout_catalog(app)
        .into_iter()
        .find(|(_, candidate, _)| *candidate == panel)
    {
        app.workspace.arrangement.set_visibility(id, visible);
    }
    if matches!(action, Action::Reveal(_)) {
        app.focus_content();
    }
    if visible {
        if !app.workspace.opened.contains(&panel) {
            app.workspace.opened.push(panel);
        }
        reveal_tile(app, panel, checked);
    } else {
        let was_focused = focused_panel(app) == Some(panel);
        app.workspace.forget_panel(panel);
        if panel == Panel::SatelliteSpots {
            app.satellite_spots = None;
        }
        if let Panel::Chart(index) = panel {
            app.measurements.set_open(index, false);
        }
        if was_focused {
            // Prefer the next neighbour, or the previous one at the end of the layout.
            let index = checked
                .iter()
                .position(|&tile| tile == panel)
                .unwrap_or_default();
            checked.retain(|&tile| tile != panel);
            if let Some(&next) = checked.get(index).or_else(|| checked.last()) {
                app.mirrors.close_settings();
                reveal_tile(app, next, checked);
            } else {
                app.show_page(Page::Empty);
            }
        }
    }
}

#[cfg(test)]
mod tests;
