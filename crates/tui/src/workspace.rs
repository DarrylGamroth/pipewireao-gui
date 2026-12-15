use crossterm::event::KeyCode;
use pipewireao_gui::{
    workspace::{PanelTab, arrange::LayoutPanel},
    workspace_navigation::{Action, Group, Panel as WorkspacePanel, ViewGroups},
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
    Panel(Panel, bool),
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Panel {
    Session,
    Simulator(usize),
    Transaction,
    RequestHistory,
    Graph,
    EventLog,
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
    displayed: Vec<Panel>,
    opened: Vec<Panel>,
    pins: Vec<Panel>,
    retained_tiles: Vec<Panel>,
    // Presentation only. Never rewrite the arrangement, pins or open panels.
    pub maximized: bool,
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
            displayed: Vec::new(),
            opened: Vec::new(),
            pins: Vec::new(),
            retained_tiles: Vec::new(),
            maximized: false,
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
            &mut self.displayed,
            &mut self.pins,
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

    pub fn record_tiles(&mut self, panels: impl Iterator<Item = Panel>) {
        self.displayed.clear();
        self.displayed.extend(panels);
    }

    pub fn displayed(&self) -> &[Panel] {
        &self.displayed
    }

    pub fn pinned(&self, panel: Panel) -> bool {
        self.pins.contains(&panel)
    }

    pub fn unpin(&mut self, panel: Panel) {
        self.pins.retain(|&pin| pin != panel);
        self.retained_tiles.retain(|&tile| tile != panel);
    }

    pub fn forget_panel(&mut self, panel: Panel) {
        self.opened.retain(|&tile| tile != panel);
        self.unpin(panel);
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
        Action::SetVisibility(panel, !self.displayed.contains(&panel))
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
        let mut block = Block::bordered().title(title);
        if !self.pins.is_empty() && area.width >= 24 {
            block = block.title_top(Line::from("◆ Pinned    ".yellow()).right_aligned());
        }
        let [search, arrange, list] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(block.inner(area));
        frame.render_widget(Line::raw("[A] Arrange layout…").light_blue(), arrange);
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
            if let Some(item) = tree_item(group, query, "", active, &self.pins) {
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
                let marker = if self.displayed.contains(&panel) {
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
    pins: &[Panel],
) -> Option<TreeItem<'static, Item>> {
    let path = format!("{ancestors} {}", group.title);
    let mut children = Vec::new();
    for panel in &group.panels {
        if panel.matches(query, &path) {
            let marker = if pins.contains(&panel.id) {
                PIN_MARKER
            } else {
                ""
            };
            let label = Line::from(vec![marker.yellow(), Span::raw(panel.label.clone())]);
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
            .filter_map(|group| tree_item(group, query, &path, active, pins)),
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

pub fn groups(app: &App, displayed: &[Panel]) -> Vec<Group<Panel>> {
    catalog_groups(app)
        .into_iter()
        .map(|group| terminal_group(app, group, displayed))
        .collect()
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
                    out.push((LayoutPanel::Tab(panel.id), id, panel.title));
                }
            }
            collect(app, group.groups, out);
        }
    }
    let mut out = Vec::new();
    collect(app, catalog_groups(app), &mut out);
    out.push((
        LayoutPanel::RequestHistory,
        Panel::RequestHistory,
        "Request history".into(),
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
        PanelTab::Graph => Panel::Graph,
        PanelTab::EventLog => Panel::EventLog,
        PanelTab::View(id) => Panel::Simulator(app.simulators.iter().position(|v| v.id() == id)?),
        _ => return None,
    })
}

fn terminal_group(app: &App, group: Group<PanelTab>, displayed: &[Panel]) -> Group<Panel> {
    let mut panels: Vec<_> = group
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
                visible: displayed.contains(&id),
                chart: panel.chart,
                removable: panel.removable,
            })
        })
        .collect();
    if group.id == "rtc" {
        panels.push(WorkspacePanel {
            id: Panel::RequestHistory,
            label: "Request history".into(),
            title: "Local request history".into(),
            status: String::new(),
            details: "Commands and outcomes for the attached RTC".into(),
            visible: displayed.contains(&Panel::RequestHistory),
            chart: false,
            removable: false,
        });
    }
    Group {
        id: group.id,
        title: group.title,
        panels,
        groups: group
            .groups
            .into_iter()
            .map(|group| terminal_group(app, group, displayed))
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

pub fn visible_panels(app: &App, slots: usize) -> Vec<Panel> {
    if let Some(mut ordered) = arranged_panels(app) {
        let focused = focused_panel(app);
        if let Some(panel) = focused.filter(|panel| !ordered.contains(panel)) {
            ordered.push(panel);
        }
        let mut selected = Vec::new();
        for panel in focused
            .into_iter()
            .chain(
                app.workspace
                    .pins
                    .iter()
                    .copied()
                    .filter(|panel| ordered.contains(panel)),
            )
            .chain(ordered.iter().copied())
        {
            if selected.len() == slots {
                break;
            }
            if !selected.contains(&panel) {
                selected.push(panel);
            }
        }
        ordered.retain(|panel| selected.contains(panel));
        return ordered;
    }
    let charts = (0..app.measurements.panel_count())
        .filter(|&index| app.page == Page::Measurements && app.measurements.panel_open(index))
        .map(Panel::Chart);
    let pins = app.workspace.pins.iter().copied();
    let retained = &app.workspace.retained_tiles;
    // Keep displayed pins through a resize and restore other pins when space opens up.
    let candidates = focused_panel(app)
        .into_iter()
        .chain(pins.clone().filter(|panel| retained.contains(panel)))
        .chain(retained.iter().copied())
        .chain(pins)
        .chain(app.workspace.opened.iter().copied())
        .chain(charts);
    let mut panels = Vec::new();
    for panel in candidates {
        if panels.len() == slots {
            break;
        }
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

pub fn apply(app: &mut App, action: Action<Panel>) {
    let (panel, visible) = match action {
        Action::Reveal(panel) => (panel, true),
        Action::SetVisibility(panel, visible) => (panel, visible),
        Action::Rename(_, _) => return,
        Action::RemoveView(panel) => return app.remove_panel_view(panel),
    };
    app.workspace.maximized = false;
    if let Some((id, _, _)) = layout_catalog(app)
        .into_iter()
        .find(|(_, candidate, _)| *candidate == panel)
    {
        app.workspace.arrangement.set_visibility(id, visible);
    }
    let displayed = app.workspace.displayed.clone();
    if matches!(action, Action::Reveal(_)) {
        app.focus_content();
    }
    if visible {
        if !app.workspace.opened.contains(&panel) {
            app.workspace.opened.push(panel);
        }
        reveal_tile(app, panel, displayed);
    } else {
        let was_focused = focused_panel(app) == Some(panel);
        app.workspace.forget_panel(panel);
        if let Panel::Chart(index) = panel {
            app.measurements.set_open(index, false);
        }
        if was_focused {
            let remaining = displayed.into_iter().filter(|&tile| tile != panel);
            let next = remaining.clone().next().or_else(|| {
                visible_panels(app, usize::MAX)
                    .into_iter()
                    .find(|&tile| tile != panel)
            });
            if let Some(next) = next {
                app.mirrors.close_settings();
                reveal_tile(app, next, remaining);
            } else {
                app.show_page(Page::Empty);
            }
        }
    }
}

#[cfg(test)]
mod tests;
