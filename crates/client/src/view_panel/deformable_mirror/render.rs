//! Read-only actuator maps with optional scalar B-spline filtering.

mod smooth;

use egui::{self, Color32, Pos2, Rect, Stroke};

use super::input::{ActuatorCorrectionRole, ActuatorHealth, ActuatorMapInput};

pub(in crate::view_panel) use smooth::SmoothedMap;

#[derive(Default)]
pub(in crate::view_panel) struct MapRenderOptions<'a> {
    pub(in crate::view_panel) show_correction_roles: bool,
    pub(in crate::view_panel) smoothing: Option<&'a mut SmoothedMap>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::view_panel) struct ActuatorHighlights<'a> {
    pub(in crate::view_panel) selected: Option<usize>,
    pub(in crate::view_panel) hovered: Option<usize>,
    pub(in crate::view_panel) clipping: &'a [f32],
}

pub(in crate::view_panel) fn automatic_symmetric_limit(values: &[f32]) -> f32 {
    positive_symmetric_limit(
        values
            .iter()
            .copied()
            .filter(|value| value.is_finite())
            .map(f32::abs)
            .fold(0.0_f32, f32::max),
    )
}

fn positive_symmetric_limit(limit: f32) -> f32 {
    if limit.is_finite() && limit > 0.0 {
        limit
    } else {
        1.0e-6
    }
}

pub(in crate::view_panel) fn paint_actuator_map(
    painter: &egui::Painter,
    rect: Rect,
    input: ActuatorMapInput<'_>,
    symmetric_limit: f32,
    colormap: &crate::operator_view::ScalarColormap,
    highlights: ActuatorHighlights<'_>,
    options: MapRenderOptions<'_>,
) {
    paint_background(painter, rect);
    let layout = input.layout();
    let pupil = layout_viewport(rect, layout);
    let smoothed = options
        .smoothing
        .is_some_and(|smoothing| smoothing.paint(painter, pupil, input, symmetric_limit, colormap));
    if !smoothed {
        for actuator in &layout.actuators {
            let position = map_position(pupil, actuator.position, layout.display_radius);
            let radius = actuator_radius(pupil, layout, actuator.index);
            let value = input.value(actuator.index).expect("validated pupil values");
            let fill = if input.health(actuator.index) == Some(ActuatorHealth::Dead) {
                Color32::from_gray(38)
            } else {
                value_color(value, symmetric_limit, colormap)
            };
            painter.circle_filled(position, radius, fill);
        }
    }
    // Keep the pupil visible without inventing a physical mirror-edge outline.
    // Draw selection and constraint feedback afterward so neither is hidden.
    let radii = match layout.boundary {
        super::input::MapBoundary::IllustrativeFaceSheet => [layout.display_radius, 0.0],
        super::input::MapBoundary::DefaultPupil => [1.0, 0.0],
        super::input::MapBoundary::Pupil {
            outer_radius,
            inner_radius,
        } => [outer_radius, inner_radius],
    };
    for radius in radii.into_iter().filter(|radius| *radius > 0.0) {
        for stroke in boundary_strokes() {
            painter.circle_stroke(
                map_position(pupil, layout.pupil_center, layout.display_radius),
                pupil.width() * 0.46 * (radius / layout.display_radius),
                stroke,
            );
        }
    }
    for actuator in &layout.actuators {
        let clipping = highlights
            .clipping
            .get(actuator.index)
            .copied()
            .unwrap_or(0.0);
        let selected = highlights.selected == Some(actuator.index);
        let hovered = highlights.hovered == Some(actuator.index);
        if options.show_correction_roles
            || input.health(actuator.index).is_some()
            || clipping > 1.0e-3
            || selected
            || hovered
        {
            paint_actuator_marker(
                painter,
                map_position(pupil, actuator.position, layout.display_radius),
                actuator_radius(pupil, layout, actuator.index),
                (
                    options
                        .show_correction_roles
                        .then(|| input.correction_role(actuator.index))
                        .flatten(),
                    input.health(actuator.index),
                ),
                clipping,
                selected,
                hovered,
            );
        }
    }
}

fn actuator_radius(viewport: Rect, layout: &super::input::ActuatorMapLayout, index: usize) -> f32 {
    viewport.width() * 0.46 * layout.map_radii[index]
}

fn boundary_strokes() -> [Stroke; 2] {
    // A dark backing keeps the same aperture contour legible over every palette.
    [
        Stroke::new(3.0, Color32::from_gray(14)),
        Stroke::new(1.2, Color32::from_gray(170)),
    ]
}

pub(in crate::view_panel) fn nearest_map_actuator(
    rect: Rect,
    input: ActuatorMapInput<'_>,
    pointer: Pos2,
) -> Option<usize> {
    let layout = input.layout();
    let pupil = layout_viewport(rect, layout);
    layout
        .actuators
        .iter()
        .map(|actuator| {
            (
                actuator.index,
                map_position(pupil, actuator.position, layout.display_radius).distance(pointer),
            )
        })
        .filter(|(index, distance)| {
            *distance <= pupil.width() * 0.46 * layout.map_radii[*index] * 1.2
        })
        .min_by(|(_, left), (_, right)| left.total_cmp(right))
        .map(|(index, _)| index)
}

pub(super) fn show_actuator_legends(ui: &mut egui::Ui) {
    show_correction_role_legend(ui);
    ui.horizontal_wrapped(|ui| {
        ui.strong("Device health:");
        for health in [
            ActuatorHealth::Healthy,
            ActuatorHealth::Degraded,
            ActuatorHealth::Dead,
            ActuatorHealth::Unknown,
        ] {
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
                paint_legend_backdrop(ui.painter(), rect);
                paint_device_health_marker(ui.painter(), rect.center(), 6.0, health);
                ui.label(health.label());
            });
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.strong("Actuator range:");
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(18.0), egui::Sense::hover());
        paint_legend_backdrop(ui.painter(), rect);
        paint_clipping_marker(ui.painter(), rect.center(), 5.0, 1.0);
        ui.label("Clipping");
    });
}

pub(super) fn show_correction_role_legend(ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        ui.strong("Correction role:").on_hover_text("Assignment is separate from device health. Gray rings indicate unknown correction assignment.");
        for role in [
            ActuatorCorrectionRole::DirectlyControlled,
            ActuatorCorrectionRole::Extrapolated,
            ActuatorCorrectionRole::NoCorrection,
        ] {
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
                paint_legend_backdrop(ui.painter(), rect);
                paint_correction_role_marker(ui.painter(), rect.center(), 6.0, role);
                ui.label(role.label());
            });
        }
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
            paint_legend_backdrop(ui.painter(), rect);
            ui.painter().circle_stroke(rect.center(), 6.0, egui::Stroke::new(1.0_f32, Color32::from_gray(150)));
            ui.label("Unavailable");
        });
    });
}

fn paint_legend_backdrop(painter: &egui::Painter, rect: Rect) {
    // Show the unchanged marker colors against the actuator map's dark field.
    painter.rect_filled(rect, 2.0, Color32::from_gray(28));
}

pub(super) fn values_as_csv(values: &[f32]) -> String {
    let mut text = String::from("actuator_index,value\n");
    for (index, value) in values.iter().enumerate() {
        text.push_str(&format!("{index},{value:.9}\n"));
    }
    text
}

// Include actuator footprints, emphasis rings and the supplied pupil. These
// bounds describe the display, never an inferred physical mirror perimeter.
pub(super) fn map_bounds(layout: &super::input::ActuatorMapLayout) -> Rect {
    let pupil_radius = match layout.boundary {
        super::input::MapBoundary::IllustrativeFaceSheet => layout.display_radius,
        super::input::MapBoundary::DefaultPupil => 1.0,
        super::input::MapBoundary::Pupil { outer_radius, .. } => outer_radius,
    } / layout.display_radius;
    let center = Pos2::new(
        layout.pupil_center[0] / layout.display_radius,
        layout.pupil_center[1] / layout.display_radius,
    );
    let mut bounds = Rect::from_center_size(center, egui::Vec2::splat(2.0 * pupil_radius));
    for (actuator, radius) in layout.actuators.iter().zip(&layout.map_radii) {
        bounds = bounds.union(Rect::from_center_size(
            Pos2::new(
                actuator.position[0] / layout.display_radius,
                actuator.position[1] / layout.display_radius,
            ),
            egui::Vec2::splat(2.0 * 1.45 * radius),
        ));
    }
    bounds
}

fn layout_viewport(rect: Rect, layout: &super::input::ActuatorMapLayout) -> Rect {
    let bounds = map_bounds(layout);
    let available = egui::vec2(
        (rect.width() - 14.0).max(0.0),
        (rect.height() - 14.0).max(0.0),
    );
    let scale = (available.x / bounds.width()).min(available.y / bounds.height());
    Rect::from_center_size(
        rect.center() - bounds.center().to_vec2() * scale,
        egui::Vec2::splat(scale / 0.46),
    )
}

fn paint_background(painter: &egui::Painter, rect: Rect) {
    painter.rect_filled(rect, 4.0, Color32::from_gray(14));
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0_f32, Color32::from_gray(70)),
        egui::StrokeKind::Inside,
    );
}

fn map_position(rect: Rect, position: [f32; 2], display_radius: f32) -> Pos2 {
    Pos2::new(
        rect.center().x + position[0] / display_radius * rect.width() * 0.46,
        rect.center().y + position[1] / display_radius * rect.height() * 0.46,
    )
}

fn paint_actuator_marker(
    painter: &egui::Painter,
    position: Pos2,
    radius: f32,
    metadata: (Option<ActuatorCorrectionRole>, Option<ActuatorHealth>),
    clipping: f32,
    selected: bool,
    hovered: bool,
) {
    if metadata == (None, None) {
        painter.circle_stroke(
            position,
            radius,
            Stroke::new(1.0_f32, Color32::from_gray(150)),
        );
    }
    if let Some(role) = metadata.0 {
        paint_correction_role_marker(painter, position, radius, role);
    }
    if let Some(health) = metadata.1 {
        paint_device_health_marker(painter, position, radius, health);
    }
    paint_clipping_marker(painter, position, radius, clipping);

    if selected {
        painter.circle_stroke(
            position,
            radius * 1.25,
            Stroke::new((radius * 0.35).clamp(0.75, 2.0), Color32::WHITE),
        );
    }
    if hovered {
        painter.circle_stroke(
            position,
            radius * 1.45,
            Stroke::new(
                (radius * 0.4).clamp(0.75, 2.4),
                Color32::from_rgb(255, 235, 115),
            ),
        );
    }
}

fn paint_clipping_marker(painter: &egui::Painter, position: Pos2, radius: f32, intensity: f32) {
    if intensity <= 1.0e-3 {
        return;
    }
    painter.circle_stroke(
        position,
        radius * 1.1,
        Stroke::new((radius * 0.35).clamp(0.75, 2.8), clipping_color(intensity)),
    );
}

fn clipping_color(intensity: f32) -> Color32 {
    let alpha = (255.0 * intensity.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(255, 55, 45, alpha)
}

fn paint_correction_role_marker(
    painter: &egui::Painter,
    position: Pos2,
    radius: f32,
    role: ActuatorCorrectionRole,
) {
    let stroke = Stroke::new(1.25_f32, role_color(role));
    match role {
        ActuatorCorrectionRole::DirectlyControlled => {
            painter.circle_stroke(position, radius, stroke);
        }
        ActuatorCorrectionRole::Extrapolated => {
            let extent = radius * 0.95;
            painter.add(egui::Shape::closed_line(
                vec![
                    position + egui::vec2(0.0, -extent),
                    position + egui::vec2(extent * 0.87, extent * 0.5),
                    position + egui::vec2(-extent * 0.87, extent * 0.5),
                ],
                stroke,
            ));
        }
        ActuatorCorrectionRole::NoCorrection => {
            painter.rect_stroke(
                Rect::from_center_size(position, egui::Vec2::splat(radius * 1.55)),
                0.0,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
    }
}

fn paint_device_health_marker(
    painter: &egui::Painter,
    position: Pos2,
    radius: f32,
    health: ActuatorHealth,
) {
    let color = health_color(health);
    match health {
        ActuatorHealth::Healthy => {
            painter.circle_filled(position, (radius * 0.18).max(1.1), color);
        }
        ActuatorHealth::Degraded => {
            painter.line_segment(
                [
                    position + egui::vec2(-radius * 0.45, 0.0),
                    position + egui::vec2(radius * 0.45, 0.0),
                ],
                Stroke::new(2.0_f32, color),
            );
        }
        ActuatorHealth::Dead => {
            for diagonal in [-1.0_f32, 1.0] {
                painter.line_segment(
                    [
                        position + egui::vec2(-radius * 0.55, diagonal * radius * 0.55),
                        position + egui::vec2(radius * 0.55, -diagonal * radius * 0.55),
                    ],
                    Stroke::new(2.2_f32, color),
                );
            }
        }
        ActuatorHealth::Unknown => {
            painter.text(
                position,
                egui::Align2::CENTER_CENTER,
                "?",
                egui::FontId::monospace((radius * 1.15).max(7.0)),
                color,
            );
        }
    }
}

fn role_color(role: ActuatorCorrectionRole) -> Color32 {
    match role {
        ActuatorCorrectionRole::DirectlyControlled => Color32::from_rgb(205, 220, 225),
        ActuatorCorrectionRole::Extrapolated => Color32::from_rgb(80, 205, 240),
        ActuatorCorrectionRole::NoCorrection => Color32::from_rgb(175, 135, 235),
    }
}

fn health_color(health: ActuatorHealth) -> Color32 {
    match health {
        ActuatorHealth::Healthy => Color32::from_rgb(85, 210, 125),
        ActuatorHealth::Degraded => Color32::from_rgb(245, 180, 55),
        ActuatorHealth::Dead => Color32::from_rgb(245, 75, 75),
        ActuatorHealth::Unknown => Color32::from_rgb(175, 175, 175),
    }
}

fn value_color(
    value: f32,
    symmetric_limit: f32,
    colormap: &crate::operator_view::ScalarColormap,
) -> Color32 {
    if !value.is_finite() {
        return Color32::from_gray(70);
    }
    let fraction = (value / positive_symmetric_limit(symmetric_limit)).clamp(-1.0, 1.0);
    crate::colormap::sample(((fraction + 1.0) * 0.5 * 255.0).round() as u8, colormap)
}

#[cfg(test)]
mod tests;
