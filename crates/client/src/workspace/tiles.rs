//! Tiled workspace using the production panel identities and renderer.

use std::collections::HashSet;

use crate::view_panel::ViewPanel;
use egui_tiles::{Behavior, SimplificationOptions, Tile, TileId, Tiles, Tree};
use serde::{Deserialize, Serialize};

use super::{PanelAction, PanelTab, PanelViewer};

/// Presentation state only. Scientific state remains in the application's views.
pub struct TileWorkspace {
    tree: Tree<PanelTab>,
    panels: Vec<PanelLocation>,
    selected: Option<PanelTab>,
    maximized: Option<PanelTab>,
    pending_actions: Vec<PanelAction>,
    reveal_title: Option<PanelTab>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct PanelLocation {
    tab: PanelTab,
    visible: bool,
    detached: bool,
    window_rect: Option<egui::Rect>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct SavedTileWorkspace {
    tree: Tree<PanelTab>,
    panels: Vec<PanelLocation>,
    selected: Option<PanelTab>,
}

// Never prune a hidden panel's parent. Wrapping newly split panes in tabs keeps
// their drag handle and Detach menu available after arbitrary drag/drop edits.
const SIMPLIFICATION: SimplificationOptions = SimplificationOptions {
    all_panes_must_have_tabs: true,
    ..SimplificationOptions::OFF
};

impl TileWorkspace {
    /// Capture visible panel order for a new Arrange draft without changing geometry.
    pub fn arrange_layout(&self) -> super::arrange::Layout {
        fn collect(tiles: &Tiles<PanelTab>, id: TileId, output: &mut Vec<PanelTab>) {
            match tiles.get(id) {
                Some(Tile::Pane(tab)) => output.push(tab.clone()),
                Some(Tile::Container(container)) => {
                    for child in container.children() {
                        collect(tiles, *child, output);
                    }
                }
                None => {}
            }
        }
        let mut ordered = Vec::new();
        if let Some(root) = self.tree.root() {
            collect(&self.tree.tiles, root, &mut ordered);
        }
        super::arrange::Layout {
            template: super::arrange::Template::Auto,
            panels: ordered
                .into_iter()
                .filter(|tab| self.visible(tab))
                .map(super::arrange::LayoutPanel::Tab)
                .collect(),
        }
    }

    /// Apply an explicit template while retaining all registered panel identities.
    pub fn apply_arrange_layout(&mut self, layout: &super::arrange::Layout) {
        use super::arrange::{LayoutPanel, Template};
        let mut tiles = Tiles::default();
        let mut children = Vec::new();
        let mut admitted = HashSet::new();
        for panel in &layout.panels {
            if let LayoutPanel::Tab(tab) = panel
                && self.panels.iter().any(|known| known.tab == *tab)
                && admitted.insert(tab.clone())
            {
                let pane = tiles.insert_pane(tab.clone());
                children.push(tiles.insert_tab_tile(vec![pane]));
            }
        }
        let selected = layout.panels.iter().find_map(|panel| match panel {
            LayoutPanel::Tab(tab) if admitted.contains(tab) => Some(tab.clone()),
            _ => None,
        });
        let columns = layout.template.columns(children.len()).max(1);
        let mut hidden = Vec::new();
        for panel in &mut self.panels {
            panel.visible = admitted.contains(&panel.tab);
            panel.detached = false;
            if !panel.visible {
                let pane = tiles.insert_pane(panel.tab.clone());
                hidden.push(tiles.insert_tab_tile(vec![pane]));
            }
        }
        let root = if layout.template == Template::MainAndSidebar && children.len() > 1 {
            let main = children.remove(0);
            let sidebar = tiles.insert_vertical_tile(children);
            tiles.insert_container(egui_tiles::Container::Linear(
                egui_tiles::Linear::new_binary(
                    egui_tiles::LinearDir::Horizontal,
                    [main, sidebar],
                    2.0 / 3.0,
                ),
            ))
        } else {
            let root = tiles.insert_grid_tile(children);
            if let Some(Tile::Container(egui_tiles::Container::Grid(grid))) = tiles.get_mut(root) {
                grid.layout = egui_tiles::GridLayout::Columns(columns);
            }
            root
        };
        // Keep hidden registrations outside the template, so they cannot change its geometry.
        if let Some(Tile::Container(container)) = tiles.get_mut(root) {
            for child in hidden {
                container.add_child(child);
            }
        }
        self.tree = Tree::new(egui::Id::unique("pipewireao-tiles-workspace"), root, tiles);
        self.selected = selected;
        self.maximized = None;
        self.pending_actions.clear();
        self.sync_visibility();
    }

    /// Add an inspector view beside the graph without replacing the saved layout.
    pub fn register(&mut self, tab: PanelTab) {
        if self.panels.iter().any(|panel| panel.tab == tab) {
            return;
        }
        let parent = (!matches!(tab, PanelTab::Instance(..)))
            .then(|| self.tree.tiles.find_pane(&PanelTab::Graph))
            .flatten()
            .and_then(|pane| self.tree.tiles.parent_of(pane))
            .filter(|parent| {
                matches!(
                    self.tree.tiles.get(*parent),
                    Some(Tile::Container(egui_tiles::Container::Tabs(_)))
                )
            });
        let pane = self.tree.tiles.insert_pane(tab.clone());
        if let Some(parent) = parent {
            if let Some(Tile::Container(container)) = self.tree.tiles.get_mut(parent) {
                container.add_child(pane);
            }
        } else {
            let tabs = self.tree.tiles.insert_tab_tile(vec![pane]);
            if let Some(root) = self.tree.root()
                && let Some(Tile::Container(container)) = self.tree.tiles.get_mut(root)
            {
                container.add_child(tabs);
            }
        }
        self.panels.push(PanelLocation {
            tab,
            visible: true,
            detached: false,
            window_rect: None,
        });
        self.sync_visibility();
    }

    pub fn remove_view(&mut self, removed: &super::arrange::RemovedView) {
        self.remove_panels(&HashSet::from([super::instance_tab(
            &removed.id,
            removed.instance,
        )]));
        for (_, tile) in self.tree.tiles.iter_mut() {
            if let Tile::Pane(tab) = tile {
                removed.retain_tab(tab);
            }
        }
        for panel in &mut self.panels {
            removed.retain_tab(&mut panel.tab);
        }
        for target in [
            &mut self.selected,
            &mut self.maximized,
            &mut self.reveal_title,
        ] {
            if let Some(tab) = target
                && !removed.retain_tab(tab)
            {
                *target = None;
            }
        }
        for action in &mut self.pending_actions {
            match action {
                PanelAction::Hide(tab)
                | PanelAction::Dock(tab)
                | PanelAction::Detach(tab)
                | PanelAction::Maximize(tab)
                | PanelAction::Settings(tab, ..) => {
                    removed.retain_tab(tab);
                }
                PanelAction::Restore => {}
            }
        }
    }

    /// Remove session-only panels and any tile containers emptied by their removal.
    pub fn remove_panels(&mut self, tabs: &HashSet<PanelTab>) {
        for tab in tabs {
            if let Some(pane) = self.tree.tiles.find_pane(tab) {
                let mut parent = self.tree.tiles.parent_of(pane);
                self.tree.remove_recursively(pane);
                while let Some(id) = parent
                    && !self.tree.is_root(id)
                    && matches!(self.tree.tiles.get(id), Some(Tile::Container(container)) if container.is_empty())
                {
                    parent = self.tree.tiles.parent_of(id);
                    self.tree.remove_recursively(id);
                }
            }
        }
        self.panels.retain(|panel| !tabs.contains(&panel.tab));
        if self.selected.as_ref().is_some_and(|tab| tabs.contains(tab)) {
            self.selected = None;
        }
        if self
            .maximized
            .as_ref()
            .is_some_and(|tab| tabs.contains(tab))
        {
            self.maximized = None;
        }
        self.pending_actions.retain(|action| match action {
            PanelAction::Hide(tab)
            | PanelAction::Dock(tab)
            | PanelAction::Detach(tab)
            | PanelAction::Maximize(tab)
            | PanelAction::Settings(tab, ..) => !tabs.contains(tab),
            PanelAction::Restore => true,
        });
        self.sync_visibility();
    }

    #[cfg(test)]
    pub(super) fn new(choices: &[(PanelTab, String)], views: &[ViewPanel]) -> Self {
        Self::with_visibility(choices, views, |tab| {
            !matches!(tab, PanelTab::RtcTransaction | PanelTab::RequestHistory)
        })
    }

    pub fn with_visibility(
        choices: &[(PanelTab, String)],
        views: &[ViewPanel],
        is_visible: impl Fn(&PanelTab) -> bool,
    ) -> Self {
        let mut tiles = Tiles::default();
        let mut panels = Vec::new();
        let mut general = Vec::new();
        let mut mirrors = Vec::new();
        let mut first_pixel = None;
        let mut first_mirror = None;
        for (tab, _) in choices {
            if panels.iter().any(|panel: &PanelLocation| panel.tab == *tab) {
                continue;
            }
            let view = match tab {
                PanelTab::View(id) => views.iter().find(|view| view.id() == id),
                _ => None,
            };
            let mirror = matches!(
                tab,
                PanelTab::DmControl(_)
                    | PanelTab::DmApplied(_)
                    | PanelTab::DmOffset(_)
                    | PanelTab::DmResidual(_)
            ) || view.is_some_and(ViewPanel::has_dm_panels);
            let id = tiles.insert_pane(tab.clone());
            let visible = is_visible(tab);
            if mirror {
                if visible {
                    first_mirror.get_or_insert_with(|| tab.clone());
                }
                mirrors.push(id);
            } else {
                if visible
                    && view.is_some_and(|view| matches!(view.kind(), "ndarray" | "video_source"))
                {
                    first_pixel.get_or_insert_with(|| tab.clone());
                }
                general.push(id);
            }
            panels.push(PanelLocation {
                tab: tab.clone(),
                visible,
                detached: false,
                window_rect: None,
            });
        }
        let groups = vec![
            tiles.insert_tab_tile(general),
            tiles.insert_tab_tile(mirrors),
        ];
        let root = tiles.insert_grid_tile(groups);
        let selected = first_pixel.clone().or_else(|| {
            panels
                .iter()
                .find(|panel| panel.visible)
                .map(|panel| panel.tab.clone())
        });
        let mut workspace = Self {
            tree: Tree::new(egui::Id::unique("pipewireao-tiles-workspace"), root, tiles),
            panels,
            selected,
            maximized: None,
            pending_actions: Vec::new(),
            reveal_title: None,
        };
        workspace.sync_visibility();
        for tab in [first_pixel, first_mirror].into_iter().flatten() {
            workspace.activate(&tab);
        }
        workspace
    }

    pub fn capture(&self) -> SavedTileWorkspace {
        SavedTileWorkspace {
            tree: self.tree.clone(),
            panels: self.panels.clone(),
            selected: self.selected.clone(),
        }
    }

    /// Reconcile by exact panel identity. Unknown panes never bind new sources.
    pub(super) fn restore(
        &mut self,
        saved: SavedTileWorkspace,
        compatible: impl Fn(&PanelTab) -> bool,
    ) {
        if !valid_saved_tree(&saved) {
            return;
        }
        let migrate_controls_focus = saved.selected == Some(PanelTab::RtcGraphControls);
        let defaults = std::mem::take(&mut self.panels);
        self.tree = Tree::new(
            egui::Id::unique("pipewireao-tiles-workspace"),
            saved.tree.root().unwrap(),
            saved.tree.tiles,
        );
        self.panels = saved.panels;
        self.selected = saved.selected;
        self.maximized = None;
        self.pending_actions.clear();
        let removed: Vec<_> = self
            .panels
            .iter()
            .filter(|panel| {
                !compatible(&panel.tab) || !defaults.iter().any(|known| known.tab == panel.tab)
            })
            .map(|panel| panel.tab.clone())
            .collect();
        for tab in removed {
            if self.selected.as_ref() == Some(&tab) {
                self.selected = None;
            }
            if let Some(id) = self.tree.tiles.find_pane(&tab) {
                self.tree.remove_recursively(id);
            }
            self.panels.retain(|panel| panel.tab != tab);
        }
        for panel in defaults {
            if self.panels.iter().any(|known| known.tab == panel.tab) {
                continue;
            }
            let pane = self.tree.tiles.insert_pane(panel.tab.clone());
            let tabs = self.tree.tiles.insert_tab_tile(vec![pane]);
            if let Some(root) = self.tree.root()
                && let Some(Tile::Container(container)) = self.tree.tiles.get_mut(root)
            {
                container.add_child(tabs);
            }
            self.panels.push(panel);
        }
        if self
            .selected
            .as_ref()
            .is_some_and(|tab| !self.panels.iter().any(|panel| panel.tab == *tab))
        {
            self.selected = None;
        }
        self.sync_visibility();
        if migrate_controls_focus {
            // Only the retired selection changes focus. Retain all other saved
            // geometry and presentations, including Session's window rectangle.
            self.set_visible(PanelTab::RtcSession, true);
            self.dock(&PanelTab::RtcSession);
        }
    }

    /// A Hide queued by the display must also gate controls later in this frame.
    pub fn admits(&self, tab: &PanelTab) -> bool {
        self.visible(tab)
            && !self
                .pending_actions
                .iter()
                .any(|action| matches!(action, PanelAction::Hide(hidden) if hidden == tab))
    }

    /// Display panes in active tabs/splits, visible detached windows or maximization.
    pub fn displayed(&self, tab: &PanelTab) -> bool {
        if !self.admits(tab) {
            return false;
        }
        if let Some(maximized) = self.maximized.as_ref().filter(|tab| self.visible(tab)) {
            return maximized == tab;
        }
        self.panels
            .iter()
            .any(|panel| panel.tab == *tab && panel.detached)
            || self
                .tree
                .tiles
                .find_pane(tab)
                .is_some_and(|id| self.tree.active_tiles().contains(&id))
    }

    pub fn visible(&self, tab: &PanelTab) -> bool {
        self.panels
            .iter()
            .any(|panel| panel.tab == *tab && panel.visible)
    }

    pub fn set_visible(&mut self, tab: PanelTab, visible: bool) {
        let Some(panel) = self.panels.iter_mut().find(|panel| panel.tab == tab) else {
            return;
        };
        panel.visible = visible;
        if !visible {
            if self.selected.as_ref() == Some(&tab) {
                self.selected = None;
            }
            if self.maximized.as_ref() == Some(&tab) {
                self.maximized = None;
            }
        }
        self.sync_visibility();
    }

    /// Reveal a registered panel without moving it or retargeting detached focus.
    pub fn reveal(&mut self, tab: &PanelTab) {
        self.set_visible(tab.clone(), true);
        self.maximized = None;
        if self
            .panels
            .iter()
            .any(|panel| panel.tab == *tab && !panel.detached)
        {
            self.activate(tab);
            self.reveal_title = Some(tab.clone());
            self.selected = Some(tab.clone());
        }
    }

    pub fn selected_target(&self) -> Option<PanelTab> {
        if let Some(tab) = self.maximized.as_ref().filter(|tab| self.admits(tab)) {
            return Some(tab.clone());
        }
        let selected = self.selected.as_ref()?;
        let id = self.tree.tiles.find_pane(selected)?;
        (self.admits(selected)
            && self
                .panels
                .iter()
                .any(|panel| panel.tab == *selected && panel.visible && !panel.detached)
            && self.tree.active_tiles().contains(&id))
        .then(|| selected.clone())
    }

    /// Panels presented in the main viewport, including an explicit maximization.
    /// Ordinary detached panels keep their combined local display and settings.
    pub fn docked_visible(&self) -> HashSet<PanelTab> {
        self.panels
            .iter()
            .filter(|panel| {
                panel.visible && (!panel.detached || self.maximized.as_ref() == Some(&panel.tab))
            })
            .map(|panel| panel.tab.clone())
            .collect()
    }

    fn apply(&mut self, action: PanelAction) {
        match action {
            PanelAction::Hide(tab) => self.set_visible(tab, false),
            PanelAction::Dock(tab) => {
                self.maximized = None;
                self.dock(&tab);
            }
            PanelAction::Detach(tab) => {
                self.maximized = None;
                self.detach(&tab);
            }
            PanelAction::Maximize(tab) if self.visible(&tab) => self.maximized = Some(tab),
            PanelAction::Maximize(_) | PanelAction::Restore => self.maximized = None,
            PanelAction::Settings(..) => {} // The workspace host owns the settings popup.
        }
    }

    /// Commit presentation changes after both display and Settings have painted.
    pub(super) fn queue(&mut self, action: PanelAction) {
        self.pending_actions.push(action);
    }

    pub fn finish_frame(&mut self) {
        for action in std::mem::take(&mut self.pending_actions) {
            self.apply(action);
        }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, viewer: &mut PanelViewer<'_>) {
        if let Some(mut tab) = self.maximized.clone().filter(|tab| self.visible(tab)) {
            viewer.maximized = true;
            viewer.detached = self
                .panels
                .iter()
                .any(|panel| panel.tab == tab && panel.detached);
            show_panel(ui, viewer, &mut tab);
            return;
        }
        viewer.maximized = false;
        viewer.detached = false;
        self.sync_visibility();
        self.tree.ui(
            &mut TileBehavior {
                viewer,
                selected: &mut self.selected,
                reveal_title: self.reveal_title.take(),
                scroll_to_tab: None,
            },
            ui,
        );
        let context = ui.ctx().clone();
        viewer.detached = true;
        for panel in &mut self.panels {
            if !panel.visible || !panel.detached {
                continue;
            }
            let mut open = true;
            let mut tab = panel.tab.clone();
            let mut window = egui::Window::new(tab.title(viewer.renderer.views))
                .id(egui::Id::unique(("pipewireao-detached-tile", &tab)))
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .default_size(egui::vec2(800.0, 600.0));
            if let Some(rect) = panel.window_rect {
                window = window.default_rect(rect);
            }
            if let Some(shown) = window.show(&context, |ui| {
                show_panel(ui, viewer, &mut tab);
            }) {
                let rect = shown.response.rect;
                if rect.is_finite() && rect.is_positive() {
                    panel.window_rect = Some(rect);
                }
            }
            if !open {
                viewer.panel_actions.push(PanelAction::Hide(tab));
            }
        }
    }

    fn activate(&mut self, tab: &PanelTab) {
        self.tree
            .make_active(|_, tile| matches!(tile, Tile::Pane(candidate) if candidate == tab));
    }

    pub fn detach(&mut self, tab: &PanelTab) {
        let Some(panel) = self.panels.iter_mut().find(|panel| panel.tab == *tab) else {
            return;
        };
        panel.detached = true;
        if self.selected.as_ref() == Some(tab) {
            self.selected = None;
        }
        self.sync_visibility();
    }

    fn dock(&mut self, tab: &PanelTab) {
        let Some(panel) = self.panels.iter_mut().find(|panel| panel.tab == *tab) else {
            return;
        };
        panel.detached = false;
        self.sync_visibility();
        self.activate(tab);
        // Dock is an explicit return to the main workspace, unlike window focus.
        self.selected = Some(tab.clone());
    }

    fn sync_visibility(&mut self) {
        // Resolve identities afresh: egui_tiles may wrap/move nodes during a
        // drag. Pane identity remains authoritative even if its TileId changes.
        for panel in &self.panels {
            if let Some(id) = self.tree.tiles.find_pane(&panel.tab) {
                self.tree.set_visible(id, panel.visible && !panel.detached);
            }
        }
        if let Some(root) = self.tree.root() {
            sync_container_visibility(&mut self.tree.tiles, root);
        }
    }
}

fn valid_saved_tree(saved: &SavedTileWorkspace) -> bool {
    if saved.panels.len() > 512 || saved.tree.tiles.len() > 2048 {
        return false;
    }
    let Some(root) = saved.tree.root() else {
        return false;
    };
    if !matches!(saved.tree.tiles.get(root), Some(Tile::Container(_))) {
        return false;
    }
    let mut locations = HashSet::new();
    if saved.panels.iter().any(|panel| {
        !locations.insert(panel.tab.clone())
            || panel
                .window_rect
                .is_some_and(|rect| !rect.is_finite() || !rect.is_positive())
    }) {
        return false;
    }
    let mut visited = HashSet::new();
    let mut panes = HashSet::new();
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            return false;
        }
        match saved.tree.tiles.get(id) {
            Some(Tile::Pane(tab)) => {
                if !panes.insert(tab.clone()) {
                    return false;
                }
            }
            Some(Tile::Container(container)) => pending.extend(container.children().copied()),
            None => return false,
        }
    }
    visited.len() == saved.tree.tiles.len() && panes == locations
}

fn sync_container_visibility(tiles: &mut Tiles<PanelTab>, id: TileId) -> bool {
    let Some(Tile::Container(container)) = tiles.get(id) else {
        return tiles.is_visible(id);
    };
    let children = container.children_vec();
    let mut visible = false;
    for child in children {
        visible |= sync_container_visibility(tiles, child);
    }
    tiles.set_visible(id, visible);
    visible
}

fn show_panel(ui: &mut egui::Ui, viewer: &mut PanelViewer<'_>, tab: &mut PanelTab) {
    let id = viewer.id(tab);
    ui.scope_builder(egui::UiBuilder::new().scope_id(id), |ui| {
        egui::ScrollArea::both().show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::same(4))
                .show(ui, |ui| {
                    ui.expand_to_include_rect(ui.available_rect_before_wrap());
                    viewer.ui(ui, tab);
                });
        });
    });
}

struct TileBehavior<'a, 'b> {
    viewer: &'a mut PanelViewer<'b>,
    selected: &'a mut Option<PanelTab>,
    reveal_title: Option<PanelTab>,
    scroll_to_tab: Option<TileId>,
}

impl Behavior<PanelTab> for TileBehavior<'_, '_> {
    fn pane_ui(
        &mut self,
        ui: &mut egui::Ui,
        _id: TileId,
        tab: &mut PanelTab,
    ) -> egui_tiles::UiResponse {
        // Splitter grab regions extend into adjacent panels. Their clicks and
        // reset gesture belong to the layout, not the neighboring Settings.
        let content_rect = ui
            .available_rect_before_wrap()
            .shrink(ui.style().interaction.resize_grab_radius_side);
        if ui.is_enabled()
            && ui.rect_contains_pointer(content_rect)
            && ui.input(|input| input.pointer.any_click())
        {
            *self.selected = Some(tab.clone());
            self.viewer.navigation.select(tab.clone());
        }
        show_panel(ui, self.viewer, tab);
        egui_tiles::UiResponse::None
    }

    fn top_bar_right_ui(
        &mut self,
        tiles: &Tiles<PanelTab>,
        ui: &mut egui::Ui,
        group: TileId,
        tabs: &egui_tiles::Tabs,
        _scroll_offset: &mut f32,
    ) {
        self.scroll_to_tab = None;
        // Nested groups draw their own controls on their own tab bars.
        if let Some(tab) = tabs.next_active(tiles).and_then(|id| tiles.get_pane(&id)) {
            // A very narrow window can clip a tab group's logical right edge.
            // Keep the pinned controls and scroll arrow on the visible bar.
            let available = ui.available_rect_before_wrap();
            let visible = available
                .intersect(ui.clip_rect())
                .intersect(ui.ctx().content_rect());
            if visible.is_positive() {
                let clipped_width = available.right() - visible.right();
                if clipped_width > 0.0 {
                    ui.add_space(clipped_width);
                }
                ui.push_id(tab, |ui| {
                    self.viewer.show_panel_actions(ui, tab, visible.width());
                });
                let active = tabs.next_active(tiles);
                let layout = (active, ui.available_width().round() as i32);
                let changed = ui.data_mut(|data| {
                    let key = ui.scope_id().with(("active-tab-viewport", group));
                    let previous = data.get_temp::<(Option<TileId>, i32)>(key);
                    data.insert_temp(key, layout);
                    previous != Some(layout)
                });
                if changed || self.reveal_title.as_ref() == Some(tab) {
                    self.scroll_to_tab = active;
                }
            }
        }
    }

    fn tab_title_for_pane(&mut self, tab: &PanelTab) -> egui::WidgetText {
        tab.title(self.viewer.renderer.views).into()
    }

    fn tab_title_for_tile(&mut self, tiles: &Tiles<PanelTab>, id: TileId) -> egui::WidgetText {
        match tiles.get(id) {
            Some(Tile::Pane(tab)) => self.tab_title_for_pane(tab),
            Some(Tile::Container(container)) => {
                // Dragged groups can become tabs, including in saved layouts.
                // Name the panels displayed inside, not the split direction.
                container
                    .active_children(tiles)
                    .filter(|child| tiles.is_visible(*child))
                    .map(|child| self.tab_title_for_tile(tiles, child).text().to_owned())
                    .collect::<Vec<_>>()
                    .join(" + ")
                    .into()
            }
            None => "".into(),
        }
    }

    fn is_tab_closable(&self, tiles: &Tiles<PanelTab>, id: TileId) -> bool {
        tiles.get_pane(&id).is_some()
    }

    fn on_tab_close(&mut self, tiles: &mut Tiles<PanelTab>, id: TileId) -> bool {
        if let Some(tab) = tiles.get_pane(&id) {
            self.viewer
                .panel_actions
                .push(PanelAction::Hide(tab.clone()));
        }
        // Visibility retains the tile and parent; never let the library remove it.
        false
    }

    fn on_tab_button(
        &mut self,
        tiles: &mut Tiles<PanelTab>,
        id: TileId,
        response: egui::Response,
    ) -> egui::Response {
        response.ctx.accesskit_node_builder(response.id, |node| {
            node.set_role(egui::Role::Tab);
        });
        if self.scroll_to_tab == Some(id) {
            response.scroll_to_me_animation(
                Some(egui::Align::Center),
                egui::style::ScrollAnimation::none(),
            );
        }
        if response.clicked()
            && let Some(tab) = active_panel(tiles, id)
        {
            *self.selected = Some(tab.clone());
            self.viewer.navigation.select(tab);
        }
        if response.secondary_clicked()
            && let Some(tab) = tiles.get_pane(&id).filter(|tab| tab.has_settings())
            && let Some(position) = response.interact_pointer_pos()
        {
            egui::Popup::close_all(&response.ctx);
            self.viewer.panel_actions.push(PanelAction::Settings(
                tab.clone(),
                position,
                response.layer_id,
            ));
        }
        response
    }

    fn simplification_options(&self) -> SimplificationOptions {
        SIMPLIFICATION
    }
}

fn active_panel(tiles: &Tiles<PanelTab>, id: TileId) -> Option<PanelTab> {
    if !tiles.is_visible(id) {
        return None;
    }
    match tiles.get(id)? {
        Tile::Pane(tab) => Some(tab.clone()),
        Tile::Container(container) => container
            .active_children(tiles)
            .find_map(|child| active_panel(tiles, child)),
    }
}

#[cfg(test)]
#[path = "tiles/tests.rs"]
mod tests;
