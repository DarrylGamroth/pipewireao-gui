//! Target-neutral icon buttons for panel actions.

/// The shared action icons used by panel and workspace controls.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Icon {
    /// Arrange workspace panels.
    Arrange,
    /// Plot a live ndarray source independently of configured views.
    /// Create an independent display of the selected source.
    Add,
    /// Remove a linked display from the workspace.
    Remove,
    /// Save local display preferences and layout.
    Save,
    /// Acknowledge a successful workspace save.
    Saved,
    /// Open panel help.
    Help,
    /// A panel is shown.
    Visible,
    /// Return a panel to the workspace.
    Dock,
    /// Move a panel into a detached window.
    Undock,
    /// Maximize a panel.
    Maximize,
    /// Restore the panel layout.
    Restore,
}

/// Add a 24 point vector icon button with an accessible name and hover label.
pub fn button(ui: &mut egui::Ui, icon: Icon, label: &str) -> egui::Response {
    icon_button(ui, icon, label, false)
}

/// Compact artwork with the same pointer target and keyboard behaviour.
pub fn workspace_button(ui: &mut egui::Ui, icon: Icon, label: &str) -> egui::Response {
    icon_button(ui, icon, label, true)
}

fn icon_button(ui: &mut egui::Ui, icon: Icon, label: &str, compact: bool) -> egui::Response {
    let (_, response) = ui.allocate_exact_size(egui::Vec2::splat(24.0), egui::Sense::click());
    paint_button(ui, response, icon, label, compact)
}

/// Paint an action with a caller-provided hit target, including on graph canvases.
pub(crate) fn paint_button(
    ui: &egui::Ui,
    response: egui::Response,
    icon: Icon,
    label: &str,
    compact: bool,
) -> egui::Response {
    let rect = response.rect;
    let mut stroke = ui.style().interact(&response).fg_stroke;
    if compact {
        if response.hovered() {
            ui.painter()
                .rect_filled(rect.shrink(1.0), 4.0, ui.visuals().widgets.hovered.bg_fill);
        } else if !response.has_focus() {
            stroke.color = stroke.color.gamma_multiply(0.84);
        }
    }
    paint(ui.painter(), rect, icon, stroke, compact);
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, response.enabled(), label));
    response.on_hover_text(label)
}

fn paint(
    painter: &egui::Painter,
    rect: egui::Rect,
    icon: Icon,
    stroke: egui::Stroke,
    compact: bool,
) {
    let center = rect.center();
    let scale = if compact { 0.78 } else { 1.0 };
    let point = |x: f32, y: f32| center + egui::vec2(x - 12.0, y - 12.0) * scale;
    let line = |from, to| painter.line_segment([from, to], stroke);

    match icon {
        Icon::Arrange => {
            for x in [3.0, 14.0] {
                for y in [3.0, 14.0] {
                    painter.rect_stroke(
                        egui::Rect::from_min_max(point(x, y), point(x + 7.0, y + 7.0)),
                        1.0,
                        stroke,
                        egui::StrokeKind::Inside,
                    );
                }
            }
        }
        Icon::Add | Icon::Remove => {
            line(point(5.0, 12.0), point(19.0, 12.0));
            if icon == Icon::Add {
                line(point(12.0, 5.0), point(12.0, 19.0));
            }
        }
        Icon::Save => {
            painter.add(egui::Shape::closed_line(
                vec![
                    point(4.0, 4.0),
                    point(16.0, 4.0),
                    point(20.0, 8.0),
                    point(20.0, 20.0),
                    point(4.0, 20.0),
                ],
                stroke,
            ));
            for (top, bottom) in [(4.0, 9.0), (13.0, 20.0)] {
                painter.rect_stroke(
                    egui::Rect::from_min_max(point(8.0, top), point(16.0, bottom)),
                    0.0,
                    stroke,
                    egui::StrokeKind::Inside,
                );
            }
        }
        Icon::Saved => {
            line(point(4.0, 12.0), point(10.0, 18.0));
            line(point(10.0, 18.0), point(20.0, 6.0));
        }
        Icon::Help => {
            painter.circle_stroke(center, 9.0, stroke);
            painter.add(egui::Shape::line(
                vec![
                    point(9.0, 8.0),
                    point(11.0, 6.0),
                    point(14.0, 7.0),
                    point(15.0, 9.0),
                    point(14.0, 11.0),
                    point(12.0, 12.0),
                    point(12.0, 14.0),
                ],
                stroke,
            ));
            painter.circle_filled(point(12.0, 17.0), 1.0, stroke.color);
        }
        Icon::Visible => {
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                [
                    point(2.5, 12.0),
                    point(7.0, 3.5),
                    point(17.0, 3.5),
                    point(21.5, 12.0),
                ],
                false,
                egui::Color32::TRANSPARENT,
                stroke,
            ));
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                [
                    point(21.5, 12.0),
                    point(17.0, 20.5),
                    point(7.0, 20.5),
                    point(2.5, 12.0),
                ],
                false,
                egui::Color32::TRANSPARENT,
                stroke,
            ));
            painter.circle_stroke(center, 3.0 * scale, stroke);
        }
        Icon::Dock | Icon::Undock => {
            painter.rect_stroke(
                egui::Rect::from_min_max(point(3.0, 4.0), point(21.0, 20.0)),
                1.0,
                stroke,
                egui::StrokeKind::Inside,
            );
            line(point(3.0, 8.0), point(21.0, 8.0));
            let (from, to, wing) = if icon == Icon::Dock {
                (point(18.0, 11.0), point(9.0, 17.0), -1.0)
            } else {
                (point(9.0, 17.0), point(18.0, 11.0), 1.0)
            };
            line(from, to);
            line(to, to + egui::vec2(-5.0 * wing, 0.0));
            line(to, to + egui::vec2(0.0, 5.0 * wing));
        }
        Icon::Maximize => {
            let corners = [
                (point(4.0, 9.0), point(4.0, 4.0), point(9.0, 4.0)),
                (point(15.0, 4.0), point(20.0, 4.0), point(20.0, 9.0)),
                (point(20.0, 15.0), point(20.0, 20.0), point(15.0, 20.0)),
                (point(9.0, 20.0), point(4.0, 20.0), point(4.0, 15.0)),
            ];
            for (start, corner, end) in corners {
                line(start, corner);
                line(corner, end);
            }
        }
        Icon::Restore => {
            painter.rect_stroke(
                egui::Rect::from_min_max(point(7.0, 3.0), point(21.0, 17.0)),
                1.0,
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.rect_stroke(
                egui::Rect::from_min_max(point(3.0, 7.0), point(17.0, 21.0)),
                1.0,
                stroke,
                egui::StrokeKind::Inside,
            );
        }
    }
}
