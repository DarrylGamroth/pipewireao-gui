use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};

use crate::{
    app::{App, Page},
    mirror_view::Grid,
};

#[derive(Clone, Copy)]
pub enum Button {
    Page(Page),
    Attach,
    Disconnect,
    SetLoop(usize, bool),
    CorrectionRoles,
    MirrorSettings,
    ChartSettings,
    PinMirror,
    ToggleMeasurement,
    ToggleMeasurementSelector,
    ToggleWfsView,
}

#[derive(Clone, Copy)]
pub enum List {
    Sessions,
    Nodes,
    Mirrors,
    Measurements,
    WfsSensors,
    WfsRows,
}

#[derive(Default)]
pub struct MouseTargets {
    pub buttons: Vec<(Rect, Button)>,
    lists: Vec<(Rect, List, usize, usize)>,
    pub panels: Vec<(usize, Rect, Option<Grid>)>,
    pub charts: Vec<(usize, Rect)>,
    pub settings: Rect,
    pub wfs_map: Rect,
}

impl MouseTargets {
    pub fn list(&mut self, area: Rect, list: List, offset: usize, count: usize) {
        self.lists.push((area, list, offset, count));
    }

    pub fn handle(&self, app: &mut App, event: MouseEvent) -> bool {
        if app.edit.is_some()
            || app
                .mirrors
                .settings
                .as_ref()
                .is_some_and(|settings| settings.entering_text())
            || app.page == Page::Measurements
                && app
                    .measurements
                    .settings
                    .as_ref()
                    .is_some_and(|settings| settings.entering_text())
        {
            return false;
        }
        let position = Position::new(event.column, event.row);
        let step = match event.kind {
            MouseEventKind::Down(MouseButton::Left) => None,
            MouseEventKind::ScrollUp => Some(false),
            MouseEventKind::ScrollDown => Some(true),
            _ => return false,
        };
        if step.is_none()
            && let Some((_, button)) = self
                .buttons
                .iter()
                .find(|(area, _)| area.contains(position))
        {
            match button {
                Button::Page(page) => app.show_page(*page),
                Button::Attach => app.select(),
                Button::Disconnect => app.disconnect(),
                Button::SetLoop(row, closed) => app.set_loop(*row, *closed),
                Button::CorrectionRoles => app.mirrors.toggle_correction_roles(),
                Button::MirrorSettings => app.mirrors.toggle_settings(),
                Button::ChartSettings => app.measurements.toggle_settings(),
                Button::PinMirror => app.mirrors.toggle_pin(),
                Button::ToggleMeasurement => app.measurements.toggle_selected(),
                Button::ToggleMeasurementSelector => app.measurements.toggle_selector(),
                Button::ToggleWfsView => app.wfs.toggle_view(),
            }
            return true;
        }
        if self.settings.contains(position) {
            if app.page == Page::Measurements && step.is_none() {
                return app
                    .measurements
                    .settings
                    .as_mut()
                    .is_some_and(|settings| settings.click(position));
            }
            return if let Some(forward) = step {
                app.key(if forward { KeyCode::Down } else { KeyCode::Up });
                true
            } else {
                app.mirrors
                    .settings
                    .as_mut()
                    .is_some_and(|settings| settings.click(position))
            };
        }
        if self.wfs_map.contains(position) {
            if let Some(forward) = step {
                app.wfs.move_row(forward);
            } else {
                app.wfs.select_from_map(self.wfs_map, position);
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
                let key = match (list, forward) {
                    (List::Mirrors, true) => KeyCode::Char(']'),
                    (List::Mirrors, false) => KeyCode::Char('['),
                    (List::WfsSensors, true) => KeyCode::Right,
                    (List::WfsSensors, false) => KeyCode::Left,
                    (_, true) => KeyCode::Down,
                    (_, false) => KeyCode::Up,
                };
                app.key(key);
            } else {
                let index = offset + usize::from(position.y - area.y);
                if index < count {
                    match list {
                        List::Sessions => app.session_row = index,
                        List::Nodes => app.node_row = index,
                        List::Mirrors => app.mirrors.select_panel(index),
                        List::Measurements => app.measurements.select(index),
                        List::WfsSensors => app.wfs.select_sensor(index),
                        List::WfsRows => app.wfs.select_row(index),
                    }
                }
            }
            return true;
        }
        if let Some(&(index, _)) = self.charts.iter().find(|(_, area)| area.contains(position)) {
            app.measurements.select(index);
            return true;
        }
        let Some((panel, _, grid)) = self
            .panels
            .iter()
            .find(|(_, area, _)| area.contains(position))
        else {
            return false;
        };
        app.mirrors.select_panel(*panel);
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
        targets.list(Rect::new(1, 5, 10, 4), List::Sessions, 4, app.entries.len());
        targets
            .buttons
            .push((Rect::new(0, 2, 9, 1), Button::Page(Page::Mirrors)));
        let click = MouseEventKind::Down(MouseButton::Left);
        assert!(targets.handle(&mut app, event(click, 2, 6)));
        assert_eq!(app.session_row, 5);
        assert!(targets.handle(&mut app, event(MouseEventKind::ScrollUp, 2, 6)));
        assert_eq!(app.session_row, 4);

        app.edit = Some(crate::app::Edit::Input("pending".into()));
        assert!(!targets.handle(&mut app, event(click, 2, 2)));
        assert!(app.page == Page::Sessions);
        app.edit = None;
        assert!(targets.handle(&mut app, event(click, 2, 2)));
        assert!(app.page == Page::Mirrors);
        assert!(!targets.handle(&mut app, event(MouseEventKind::Moved, 2, 2)));
    }
}
