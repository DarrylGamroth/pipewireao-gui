//! Composited Shack-Hartmann detector canvas.

use egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

use super::{
    ShackHartmannFluxScale, ShackHartmannPresentation,
    input::{ShackHartmannData, SubapertureGeometry},
};
use crate::array_display::Viewport;
use crate::view_panel::image_region::{ImageRegion, region_at};

fn paint_subaperture_box(painter: &egui::Painter, rect: Rect, alpha: u8) {
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(100, 220, 255, alpha),
        ),
        egui::StrokeKind::Inside,
    );
}

/// Paints registered scientific overlays without replacing the pixel display.
pub(in crate::view_panel) fn paint_overlays(
    painter: &egui::Painter,
    canvas: Rect,
    viewport: Viewport,
    data: &dyn ShackHartmannData,
    presentation: &ShackHartmannPresentation,
) {
    paint_layers(painter, canvas, viewport, data, presentation, true);
}

pub(in crate::view_panel) fn paint_layers(
    painter: &egui::Painter,
    canvas: Rect,
    viewport: Viewport,
    data: &dyn ShackHartmannData,
    presentation: &ShackHartmannPresentation,
    mark_valid_centres: bool,
) {
    let Some(rect) = image_canvas(canvas, viewport) else {
        return;
    };
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(canvas));

    let alpha = (presentation.overlay_opacity * 255.0).round() as u8;
    let flux_colors = presentation
        .show_flux
        .then(|| {
            let settings = &presentation.flux;
            ShackHartmannFluxScale::effective(settings, flux_scale(data, settings))
                .map(|range| range.colors(settings))
        })
        .flatten();
    for index in 0..data.len() {
        let Some(geometry) = data.geometry(index) else {
            continue;
        };
        let Some(region) = subaperture_region(geometry) else {
            continue;
        };
        let region_rect = region.canvas_rect(rect);
        let center = region_rect.center();
        if presentation.show_flux
            && let Some(flux) = data.flux(index).filter(|flux| flux.is_finite())
        {
            let color = match data.validity(index) {
                Some(false) if presentation.show_validity => Some(ShackHartmannFluxScale::INVALID),
                Some(true) => flux_colors.as_ref().map(|color| color(flux)),
                _ => None,
            };
            if let Some([red, green, blue]) = color {
                painter.rect_filled(
                    region_rect,
                    0.0,
                    Color32::from_rgba_unmultiplied(red, green, blue, alpha),
                );
            }
        }
        if presentation.show_subapertures {
            paint_subaperture_box(&painter, region_rect, alpha);
        }
        if presentation.show_slope_vectors
            && data.validity(index) == Some(true)
            && let Some(slope) = data.slope_display(index)
        {
            let scale = 2.8 * presentation.slope_scale;
            let endpoint = center
                + egui::vec2(
                    slope[0] * rect.width() * scale,
                    slope[1] * rect.height() * scale,
                );
            paint_arrow(
                &painter,
                center,
                endpoint,
                Color32::from_rgba_unmultiplied(80, 255, 140, alpha),
            );
        }
        if presentation.show_validity
            && let Some(valid) = data.validity(index)
        {
            if valid {
                if !mark_valid_centres {
                    continue;
                }
                painter.circle_stroke(
                    center,
                    2.5,
                    Stroke::new(
                        1.0_f32,
                        Color32::from_rgba_unmultiplied(90, 255, 140, alpha),
                    ),
                );
            } else {
                let radius = 5.0;
                let stroke =
                    Stroke::new(2.0_f32, Color32::from_rgba_unmultiplied(255, 75, 75, alpha));
                painter.line_segment(
                    [center - Vec2::splat(radius), center + Vec2::splat(radius)],
                    stroke,
                );
                painter.line_segment(
                    [
                        center + egui::vec2(-radius, radius),
                        center + egui::vec2(radius, -radius),
                    ],
                    stroke,
                );
            }
        }
    }
}

pub(in crate::view_panel) fn flux_scale(
    data: &dyn ShackHartmannData,
    settings: &crate::array_display::ScaleSettings,
) -> Option<ShackHartmannFluxScale> {
    ShackHartmannFluxScale::automatic(
        settings,
        (0..data.len())
            .filter(|&index| data.validity(index) == Some(true))
            .filter_map(|index| data.flux(index)),
    )
}

pub(in crate::view_panel) fn subaperture_at(
    data: &dyn ShackHartmannData,
    canvas: Rect,
    viewport: Viewport,
    position: Pos2,
) -> Option<usize> {
    if !canvas.contains(position) {
        return None;
    }
    let rect = image_canvas(canvas, viewport)?;
    let index = region_at(
        rect,
        position,
        (0..data.len()).filter_map(|index| {
            data.geometry(index)
                .and_then(subaperture_region)
                .map(|region| (index, region))
        }),
    )?;
    Some(index)
}

/// The full-image rectangle underlying the cropped and scaled pixel canvas.
pub(in crate::view_panel) fn image_canvas(canvas: Rect, viewport: Viewport) -> Option<Rect> {
    let width = viewport.max_x - viewport.min_x;
    let height = viewport.max_y - viewport.min_y;
    if ![
        viewport.min_x,
        viewport.min_y,
        viewport.max_x,
        viewport.max_y,
    ]
    .into_iter()
    .all(f32::is_finite)
        || viewport.min_x < 0.0
        || viewport.min_y < 0.0
        || viewport.max_x > 1.0
        || viewport.max_y > 1.0
        || width <= 0.0
        || height <= 0.0
        || canvas.width() <= 0.0
        || canvas.height() <= 0.0
    {
        return None;
    }
    let size = egui::vec2(canvas.width() / width, canvas.height() / height);
    Some(Rect::from_min_size(
        canvas.min - egui::vec2(viewport.min_x * size.x, viewport.min_y * size.y),
        size,
    ))
}

pub(in crate::view_panel) fn subaperture_region(
    subaperture: impl Into<SubapertureGeometry>,
) -> Option<ImageRegion> {
    let subaperture = subaperture.into();
    ImageRegion::from_center_and_half_extent(subaperture.center, subaperture.half_extent)
}

fn paint_arrow(painter: &egui::Painter, start: Pos2, end: Pos2, color: Color32) {
    let stroke = Stroke::new(1.5_f32, color);
    painter.line_segment([start, end], stroke);
    let direction = end - start;
    let length = direction.length();
    if length < 2.0 {
        return;
    }
    let unit = direction / length;
    let perpendicular = egui::vec2(-unit.y, unit.x);
    let head = 4.5_f32.min(length * 0.45);
    painter.line_segment(
        [end, end - unit * head + perpendicular * head * 0.45],
        stroke,
    );
    painter.line_segment(
        [end, end - unit * head - perpendicular * head * 0.45],
        stroke,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;
    use crate::view_panel::shack_hartmann::fixture::{ShackHartmannFixture, Subaperture};

    #[test]
    fn subaperture_hit_test_uses_the_painted_region() {
        let fixture = ShackHartmannFixture::new();
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(500.0, 500.0));
        let subaperture = &fixture.subapertures[0];
        let position = subaperture_region(subaperture)
            .expect("fixture subaperture must be valid")
            .canvas_rect(canvas)
            .center();

        assert_eq!(
            subaperture_at(&fixture, canvas, Viewport::FULL, position),
            Some(0)
        );
        assert_eq!(
            subaperture_at(&fixture, canvas, Viewport::FULL, Pos2::ZERO),
            None
        );
    }

    #[test]
    fn zoomed_and_panned_regions_keep_hit_testing_registered() {
        let mut fixture = ShackHartmannFixture::new();
        fixture.subapertures = vec![Subaperture {
            center: [0.5, 0.5],
            half_extent: [0.05, 0.05],
            slope: [0.01, 0.02],
            flux: 0.7,
            valid: true,
        }];
        let canvas = Rect::from_min_size(Pos2::new(10.0, 20.0), egui::vec2(200.0, 300.0));
        let zoomed = Viewport {
            min_x: 0.25,
            min_y: 0.2,
            max_x: 0.75,
            max_y: 0.8,
        };
        let region = subaperture_region(&fixture.subapertures[0]).unwrap();
        let projected = region.canvas_rect(image_canvas(canvas, zoomed).unwrap());
        assert!((projected.center() - Pos2::new(110.0, 170.0)).length() < 0.001);
        assert!((projected.size() - egui::vec2(40.0, 50.0)).length() < 0.001);
        assert_eq!(
            subaperture_at(&fixture, canvas, zoomed, projected.center()),
            Some(0),
        );
        let panned = Viewport {
            min_x: 0.35,
            max_x: 0.85,
            ..zoomed
        };
        let moved = region.canvas_rect(image_canvas(canvas, panned).unwrap());
        assert!((moved.center() - Pos2::new(70.0, 170.0)).length() < 0.001);
        assert_eq!(
            subaperture_at(&fixture, canvas, panned, projected.center()),
            None
        );
        assert_eq!(
            subaperture_at(&fixture, canvas, panned, moved.center()),
            Some(0),
        );
        assert_eq!(
            subaperture_at(&fixture, canvas, panned, Pos2::new(0.0, 170.0)),
            None
        );
    }

    #[test]
    fn slope_arrow_uses_the_same_anisotropic_viewport_transform() {
        let mut fixture = ShackHartmannFixture::new();
        fixture.subapertures = vec![Subaperture {
            center: [0.5, 0.5],
            half_extent: [0.05, 0.05],
            slope: [0.01, 0.02],
            flux: 0.7,
            valid: true,
        }];
        let mut presentation = ShackHartmannPresentation::new(true);
        presentation.show_subapertures = false;
        presentation.show_flux = false;
        presentation.show_validity = false;
        let viewport = Viewport {
            min_x: 0.25,
            max_x: 0.75,
            min_y: 0.2,
            max_y: 0.8,
        };
        let canvas = Rect::from_min_size(Pos2::new(10.0, 20.0), egui::vec2(200.0, 300.0));
        let context = egui::Context::default();
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            paint_overlays(ui.painter(), canvas, viewport, &fixture, &presentation);
        });
        assert!(output.shapes.iter().any(|clipped| {
            if let egui::Shape::LineSegment { points, .. } = &clipped.shape {
                (points[0] - Pos2::new(110.0, 170.0)).length() < 0.001
                    && (points[1] - Pos2::new(121.2, 198.0)).length() < 0.001
                    && clipped.clip_rect == canvas
            } else {
                false
            }
        }));
    }

    #[test]
    fn flux_map_fills_exact_subapertures_and_excludes_invalid_flux_from_range() {
        let mut fixture = ShackHartmannFixture::new();
        fixture.subapertures = [(0.2, 0.5, true), (0.5, 9000.0, false), (0.8, 16.0, true)]
            .into_iter()
            .map(|(x, flux, valid)| Subaperture {
                center: [x, 0.5],
                half_extent: [0.1, 0.05],
                slope: [0.; 2],
                flux,
                valid,
            })
            .collect();
        let mut presentation = ShackHartmannPresentation::new(false);
        presentation.show_flux = true;
        presentation.overlay_opacity = 1.0;
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(180.0, 100.0));
        let context = egui::Context::default();
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            paint_overlays(
                ui.painter(),
                canvas,
                Viewport::FULL,
                &fixture,
                &presentation,
            );
        });
        for (subaperture, [red, green, blue]) in fixture.subapertures.iter().zip([
            ShackHartmannFluxScale::gradient(0.0),
            ShackHartmannFluxScale::INVALID,
            ShackHartmannFluxScale::gradient(1.0),
        ]) {
            let bounds = subaperture_region(subaperture).unwrap().canvas_rect(canvas);
            assert!(output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Rect(rect)
                    if rect.rect == bounds && rect.fill == Color32::from_rgb(red, green, blue))
            }));
        }
        assert_eq!(
            flux_scale(&fixture, &crate::array_display::ScaleSettings::flux())
                .map(|scale| (scale.low, scale.high)),
            Some((0.5, 16.0))
        );
    }
}
