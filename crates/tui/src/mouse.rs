use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use pipewireao_gui::profiling::ProfileView;
use pipewireao_gui::rtc::{LoopIntent, SessionControl};
use ratatui::layout::{Position, Rect};

use crate::{
    app::{App, Edit, Page},
    mirror_view::Grid,
    workspace::{Panel, focus_tile},
};

pub enum Button {
    Connection,
    Discover,
    PageSize,
    Attach,
    Reconnect,
    RequestHistory,
    Sessions,
    ExportLog,
    Workspace,
    Disconnect,
    Loop(usize, LoopIntent),
    Session(SessionControl),
    TransactionGraph,
    EditTransactionRow(usize),
    ChooseTransactionTarget,
    ArtifactKey(KeyCode),
    AddTransactionProposal,
    RemoveTransactionRow(usize),
    KeepTransactionProposals,
    SubmitTransaction,
    DiscardTransaction,
    ReloadTransaction,
    CorrectionRoles,
    Settings,
    Page(bool),
    Maximize,
    ToggleMeasurement,
    ToggleWfsView,
    Zoom(KeyCode),
}

#[derive(Clone, Copy)]
pub enum List {
    Sessions,
    History,
    Nodes,
    WfsRows,
    Transaction,
    TransactionTargets,
    TransactionArtifacts,
}

#[derive(Default)]
pub struct MouseTargets {
    pub buttons: Vec<(Rect, Button)>,
    lists: Vec<(Rect, List, usize, usize)>,
    pub panels: Vec<(usize, Rect, Option<Grid>)>,
    pub tiles: Vec<(Panel, Rect)>,
    pub settings: Rect,
    pub workspace: Rect,
    pub workspace_search: Rect,
    pub workspace_arrange: Rect,
    pub workspace_add: Rect,
    pub workspace_save: Rect,
    pub wfs_maps: Vec<(Rect, Option<u32>)>,
    pub event_log: Rect,
    pub history_details: Rect,
    pub timeline: Option<Rect>,
    pub breakdown: Option<Rect>,
    pub independent_rows: Vec<u16>,
    pub breadcrumbs: Vec<(Rect, usize)>,
    pub profile_rows: Vec<(Rect, String, u16)>,
    pub heat_plots: Vec<(Rect, usize)>,
    pub heat_cells: Vec<(Rect, crate::profiling::HeatCell)>,
}

fn fraction(plot: Rect, position: Position) -> f64 {
    f64::from(position.x.saturating_sub(plot.x)) / f64::from(plot.width.saturating_sub(1).max(1))
}

fn waterfall_active(app: &App) -> bool {
    matches!(
        app.page,
        Page::Profiling(ProfileView::Trace | ProfileView::Controller)
    ) || (app.page == Page::Profiling(ProfileView::Overview)
        && app
            .profile_panels
            .get(&ProfileView::Overview)
            .is_some_and(|(inspection, _)| inspection.selection.is_some()))
}

impl MouseTargets {
    pub fn list(&mut self, area: Rect, list: List, offset: usize, count: usize) {
        self.lists.push((area, list, offset, count));
    }

    fn handle_transaction_picker(
        &self,
        app: &mut App,
        position: Position,
        step: Option<bool>,
    ) -> bool {
        if step.is_none()
            && matches!(app.edit, Some(Edit::Artifact(_)))
            && let Some((_, Button::ArtifactKey(key))) =
                self.buttons.iter().find(|(area, button)| {
                    area.contains(position) && matches!(button, Button::ArtifactKey(_))
                })
        {
            app.key(*key);
            return true;
        }
        let Some((area, list, offset, count)) =
            self.lists.iter().copied().find(|(area, list, _, _)| {
                area.contains(position)
                    && matches!(
                        (&app.edit, list),
                        (Some(Edit::TransactionTarget(_)), List::TransactionTargets)
                            | (Some(Edit::Artifact(_)), List::TransactionArtifacts)
                    )
            })
        else {
            return false;
        };
        if let Some(forward) = step {
            app.key(if forward { KeyCode::Down } else { KeyCode::Up });
            return true;
        }
        let index = offset + usize::from(position.y - area.y);
        if index >= count {
            return false;
        }
        match (&mut app.edit, list) {
            (Some(Edit::TransactionTarget(row)), List::TransactionTargets) => *row = index,
            (Some(Edit::Artifact(picker)), List::TransactionArtifacts) => picker.row = index,
            _ => return false,
        }
        app.key(KeyCode::Enter);
        true
    }

    pub fn handle(&self, app: &mut App, event: MouseEvent) -> bool {
        let position = Position::new(event.column, event.row);
        let waterfall_active = waterfall_active(app);
        if event.kind == MouseEventKind::Moved
            && app.page == Page::Profiling(ProfileView::Overview)
            && !waterfall_active
            && app.shortcut_help.is_none()
            && app.edit.is_none()
            && app.settings_input().is_none()
        {
            let (_, waterfall, _) = app.profile_controls();
            let focus = waterfall.heat_focus;
            let Some(cursor) = waterfall.heat.get_mut(focus) else {
                return false;
            };
            let previous = cursor.hover.take();
            let Some(&(area, index)) = self
                .heat_plots
                .iter()
                .find(|(area, _)| area.contains(position))
            else {
                return previous.is_some();
            };
            let hit = (
                usize::from(position.x - area.x),
                usize::from(position.y - area.y),
            );
            waterfall.heat_focus = index;
            waterfall.heat[index].hover = Some(hit);
            return index != focus || previous != Some(hit);
        }
        if matches!(
            event.kind,
            MouseEventKind::Moved
                | MouseEventKind::Drag(MouseButton::Left)
                | MouseEventKind::Up(MouseButton::Left)
        ) && waterfall_active
            && app.shortcut_help.is_none()
            && app.edit.is_none()
            && app.settings_input().is_none()
            && let Some(plot) = self.timeline
        {
            let (_, waterfall, _) = app.profile_controls();
            if waterfall.dragging()
                || (plot.contains(position) && !self.independent_rows.contains(&position.y))
            {
                return waterfall.pointer(fraction(plot, position), position.y, event.kind);
            }
            return waterfall.leave_plot();
        }
        let step = match event.kind {
            MouseEventKind::Down(MouseButton::Left) => None,
            MouseEventKind::ScrollUp => Some(false),
            MouseEventKind::ScrollDown => Some(true),
            _ => return false,
        };
        let cancelled_release = app.cancel_release_confirmation();
        self.handle_at(app, position, step) || cancelled_release
    }

    fn handle_at(&self, app: &mut App, position: Position, step: Option<bool>) -> bool {
        if app.shortcut_help.is_some() {
            return false;
        }
        if let Some(picker) = &mut app.measurements.picker {
            if let Some(key) = picker.list.mouse(position, step) {
                app.key(key);
            }
            return true;
        }
        if app.workspace.arrangement.editing() {
            let Some(picker) = &mut app.workspace.arrangement.picker else {
                return false;
            };
            if let Some(key) = picker.mouse(position, step) {
                app.key(key);
            }
            return true;
        }
        if let Some(Edit::TransactionGraph(picker)) = &mut app.edit {
            if let Some(key) = picker.mouse(position, step) {
                app.key(key);
            }
            return true;
        }
        if app.edit.is_some() {
            return self.handle_transaction_picker(app, position, step);
        }
        let choosing = app.settings_input() == Some(crate::settings::InputMode::Choices);
        if choosing && !self.settings.contains(position) {
            if step.is_none() {
                app.key(KeyCode::Esc);
            }
            return true;
        }
        if app.editing_settings() && !choosing {
            return false;
        }
        if step.is_none() && self.workspace_arrange.contains(position) {
            app.workspace.focused = true;
            crate::arrange::begin(app);
            return true;
        }
        if self.workspace.contains(position) {
            if step.is_none() && self.workspace_add.contains(position) {
                app.begin_add();
                return true;
            }
            if step.is_none() && self.workspace_save.contains(position) {
                crate::arrange::save_workspace(app);
                return true;
            }
            let action = if let Some(forward) = step {
                app.workspace.focused = true;
                app.workspace
                    .key(if forward { KeyCode::Down } else { KeyCode::Up })
            } else {
                app.workspace
                    .click(position, self.workspace, self.workspace_search)
            };
            if let Some(action) = action {
                crate::workspace::apply(app, action);
            }
            return true;
        }
        let panel = self.tiles.iter().find(|(_, area)| area.contains(position));
        if let Some(&(panel, _)) = panel {
            focus_tile(app, panel, self.tiles.iter().map(|&(panel, _)| panel));
        }
        if step.is_none()
            && let Some((_, button)) = self
                .buttons
                .iter()
                .find(|(area, _)| area.contains(position))
        {
            if !matches!(button, Button::Workspace) {
                app.workspace.leave();
            }
            match button {
                Button::Workspace => app.workspace.toggle(),
                Button::Connection => {
                    app.key(KeyCode::F(4));
                }
                Button::Discover => {
                    app.key(KeyCode::Char('r'));
                }
                Button::PageSize => {
                    app.key(KeyCode::F(5));
                }
                Button::Attach => {
                    app.key(KeyCode::Enter);
                }
                Button::Reconnect => {
                    app.key(KeyCode::Char('C'));
                }
                Button::RequestHistory => app.show_page(Page::RequestHistory),
                Button::Sessions => app.show_page(Page::Sessions),
                Button::ExportLog => app.begin_log_export(),
                Button::Disconnect => app.disconnect(),
                Button::Loop(row, intent) => app.act_on_loop(*row, intent),
                Button::Session(control) => app.session_control(*control),
                Button::TransactionGraph => app.choose_transaction_graph(),
                Button::EditTransactionRow(index) => {
                    app.transaction.row = *index;
                    app.begin_transaction_edit();
                }
                Button::ChooseTransactionTarget => app.choose_transaction_target(),
                Button::ArtifactKey(_) => return false,
                Button::AddTransactionProposal => app.add_transaction_proposal(),
                Button::RemoveTransactionRow(index) => app.remove_transaction_row(*index),
                Button::KeepTransactionProposals => app.keep_transaction_proposals(),
                Button::SubmitTransaction => app.submit_transaction(),
                Button::DiscardTransaction => app.discard_transaction(),
                Button::ReloadTransaction => app.reload_transaction(),
                Button::CorrectionRoles | Button::ToggleWfsView => app.toggle_panel_display(),
                Button::Settings => app.toggle_settings(),
                Button::Page(next) => crate::workspace::change_page(app, *next),
                Button::Maximize => app.toggle_maximize(),
                Button::ToggleMeasurement => app.toggle_measurement(),
                Button::Zoom(key) => app.wfs.zoom(*key),
            }
            return true;
        }
        app.workspace.leave();
        if let Some(forward) = step {
            if self.event_log.contains(position) {
                return app
                    .log_scroll
                    .key(if forward { KeyCode::Down } else { KeyCode::Up });
            }
            if self.history_details.contains(position) {
                return app.history.key(
                    app.rtc.snapshot_ref(),
                    if forward {
                        KeyCode::PageDown
                    } else {
                        KeyCode::PageUp
                    },
                );
            }
        }
        if self.settings.contains(position) {
            app.focus_settings();
            if let Some(forward) = step {
                app.key(if forward { KeyCode::Down } else { KeyCode::Up });
                return true;
            }
            let activate = match app.page {
                Page::Profiling(_) => app
                    .profile_settings
                    .as_mut()
                    .is_some_and(|s| s.click(position)),
                Page::Sessions => app.click_session_settings(position),
                Page::Mirrors => app
                    .mirrors
                    .settings
                    .as_mut()
                    .is_some_and(|settings| settings.click(position)),
                Page::Measurements => app
                    .measurements
                    .settings
                    .as_mut()
                    .is_some_and(|settings| settings.click(position)),
                Page::Wfs => app.wfs.click_settings(position),
                _ => false,
            };
            if activate {
                app.key(KeyCode::Enter);
            }
            return true;
        }
        if step.is_none()
            && let Some((_, cell)) = self
                .heat_cells
                .iter()
                .find(|(area, _)| area.contains(position))
        {
            app.inspect_frame(*cell);
            return true;
        }
        let waterfall_active = waterfall_active(app);
        if let Some(forward) = step
            && waterfall_active
            && self.breakdown.is_some_and(|r| r.contains(position))
        {
            app.profile_controls().1.scroll_breakdown(forward, 1);
            return true;
        }
        if step.is_none() && waterfall_active {
            if let Some((_, level)) = self.breadcrumbs.iter().find(|(r, _)| r.contains(position)) {
                app.profile_controls().1.back_to(*level);
                return true;
            }
            if let Some(plot) = self.timeline.filter(|r| r.contains(position))
                && !self.independent_rows.contains(&position.y)
            {
                let (inspection, waterfall, graph) = app.profile_controls();
                if !inspection.paused() {
                    inspection.toggle(graph);
                }
                waterfall.pointer(
                    fraction(plot, position),
                    position.y,
                    MouseEventKind::Down(MouseButton::Left),
                );
            }
        }
        if let Some((area, key, toggle_width)) = self
            .profile_rows
            .iter()
            .find(|(area, _, _)| area.contains(position))
        {
            if let Some(forward) = step {
                app.key(if forward { KeyCode::Down } else { KeyCode::Up });
            } else {
                app.profile_controls()
                    .1
                    .click(key, position.x - area.x < *toggle_width);
            }
            return true;
        }
        if let Some(&(area, zoom)) = self
            .wfs_maps
            .iter()
            .find(|(area, _)| area.contains(position))
        {
            if let Some(forward) = step {
                app.wfs.move_row(forward);
            } else {
                app.wfs.select_from_map(area, position, zoom);
            }
            return true;
        }
        if let Some(&(area, list, offset, count)) = self
            .lists
            .iter()
            .find(|(area, _, _, _)| area.contains(position))
        {
            if count == 0 {
                return false;
            }
            if let Some(forward) = step {
                app.key(if forward { KeyCode::Down } else { KeyCode::Up });
            } else {
                let index = offset + usize::from(position.y - area.y);
                if index < count {
                    match list {
                        List::Sessions => app.session_row = index,
                        List::History => app.history.select(app.rtc.snapshot_ref(), index),
                        List::Nodes => {
                            app.node_row = index;
                            app.toggle_graph();
                        }
                        List::WfsRows => app.wfs.select_row(index),
                        List::Transaction => app.transaction.row = index,
                        List::TransactionTargets | List::TransactionArtifacts => return false,
                    }
                }
            }
            return true;
        }
        let Some((panel, _, grid)) = self
            .panels
            .iter()
            .find(|(_, area, _)| area.contains(position))
        else {
            return panel.is_some();
        };
        if let Some(forward) = step {
            app.mirrors.select_actuator(forward);
            return true;
        }
        if let Some(grid) = grid
            && let Some(sample) = app.mirrors.sample(*panel)
            && let Some(index) = grid.actuator_at(
                position,
                sample.layout.command_positions(),
                app.mirrors.actuator(*panel),
            )
        {
            app.mirrors.set_actuator(*panel, index);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use pipewireao_gui::rtc::{RtcSessionEntry, RtcSessionVerification};

    fn event(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        }
    }

    #[test]
    fn connection_and_page_size_buttons_follow_keyboard_state() {
        let mut app = App::new(None, None);
        let mut targets = MouseTargets::default();
        targets
            .buttons
            .push((Rect::new(0, 0, 10, 1), Button::Connection));
        targets
            .buttons
            .push((Rect::new(0, 1, 10, 1), Button::PageSize));
        let click = MouseEventKind::Down(MouseButton::Left);
        assert!(targets.handle(&mut app, event(click, 1, 0)));
        assert!(app.connection_open);
        assert!(targets.handle(&mut app, event(click, 1, 0)));
        assert!(!app.connection_open);
        assert!(targets.handle(&mut app, event(click, 1, 1)));
        assert_eq!(app.workspace.page_limit, Some(1));
    }

    #[test]
    fn clicks_use_the_rendered_list_offset_and_respect_edits() {
        let mut app = App::new(None, None);
        app.entries = (0..10)
            .map(|_| RtcSessionEntry {
                record: None,
                verification: RtcSessionVerification::Unverified,
                detail: String::new(),
            })
            .collect();
        let mut targets = MouseTargets::default();
        app.key(KeyCode::F(4));
        targets.list(Rect::new(1, 5, 10, 4), List::Sessions, 4, app.entries.len());
        targets
            .buttons
            .push((Rect::new(0, 2, 9, 1), Button::Workspace));
        let click = MouseEventKind::Down(MouseButton::Left);
        assert!(targets.handle(&mut app, event(click, 2, 6)));
        assert_eq!(app.session_row, 5);
        assert!(targets.handle(&mut app, event(MouseEventKind::ScrollUp, 2, 6)));
        assert_eq!(app.session_row, 4);
        app.key(KeyCode::Esc);

        app.edit = Some(crate::app::Edit::Input("pending".into()));
        assert!(!targets.handle(&mut app, event(click, 2, 2)));
        assert!(app.workspace.visible());
        app.edit = None;
        assert!(targets.handle(&mut app, event(click, 2, 2)));
        assert!(!app.workspace.visible());
        assert!(!targets.handle(&mut app, event(MouseEventKind::Moved, 2, 2)));
    }
}
