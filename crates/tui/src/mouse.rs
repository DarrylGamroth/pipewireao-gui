use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};

use crate::{
    app::{App, Focus},
    mirror_view::Grid,
};

#[derive(Clone, Copy)]
pub enum Button {
    Graph,
    Mirrors,
    Attach,
    Disconnect,
}

#[derive(Clone, Copy)]
pub enum List {
    Sessions,
    Nodes,
    Mirrors,
}

#[derive(Default)]
pub struct MouseTargets {
    pub buttons: Vec<(Rect, Button)>,
    lists: Vec<(Rect, List, usize, usize)>,
    pub grid: Option<Grid>,
}

impl MouseTargets {
    pub fn list(&mut self, area: Rect, list: List, offset: usize, count: usize) {
        self.lists.push((area, list, offset, count));
    }

    pub fn handle(&self, app: &mut App, event: MouseEvent) -> bool {
        if app.edit.is_some() {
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
                Button::Graph => app.mirrors.open = false,
                Button::Mirrors => app.mirrors.open = true,
                Button::Attach => app.select(),
                Button::Disconnect => app.disconnect(),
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
            match list {
                List::Sessions => app.focus = Focus::Sessions,
                List::Nodes => app.focus = Focus::Graph,
                List::Mirrors => {}
            }
            if let Some(forward) = step {
                let key = match (list, forward) {
                    (List::Mirrors, true) => KeyCode::Right,
                    (List::Mirrors, false) => KeyCode::Left,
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
                    }
                }
            }
            return true;
        }
        let Some(grid) = self
            .grid
            .as_ref()
            .filter(|grid| grid.area.contains(position))
        else {
            return false;
        };
        if let Some(forward) = step {
            app.mirrors.select_actuator(forward);
            return true;
        }
        let Some(sample) = app.mirrors.sample() else {
            return false;
        };
        if let Some(index) = grid.actuator_at(
            position,
            sample.layout.command_positions(),
            app.mirrors.actuator,
        ) {
            app.mirrors.actuator = index;
            return true;
        }
        false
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
        app.focus = Focus::Graph;
        let mut targets = MouseTargets::default();
        targets.list(Rect::new(1, 5, 10, 4), List::Sessions, 4, app.entries.len());
        targets
            .buttons
            .push((Rect::new(0, 2, 9, 1), Button::Mirrors));
        let click = MouseEventKind::Down(MouseButton::Left);
        assert!(targets.handle(&mut app, event(click, 2, 6)));
        assert!(app.focus == Focus::Sessions);
        assert_eq!(app.session_row, 5);
        assert!(targets.handle(&mut app, event(MouseEventKind::ScrollUp, 2, 6)));
        assert_eq!(app.session_row, 4);

        app.edit = Some(crate::app::Edit::Input("pending".into()));
        assert!(!targets.handle(&mut app, event(click, 2, 2)));
        assert!(!app.mirrors.open);
        app.edit = None;
        assert!(targets.handle(&mut app, event(click, 2, 2)));
        assert!(app.mirrors.open);
        assert!(!targets.handle(&mut app, event(MouseEventKind::Moved, 2, 2)));
    }
}
