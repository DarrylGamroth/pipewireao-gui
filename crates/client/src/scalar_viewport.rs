//! Shared placement for scalar canvases and their external color scale.

use crate::operator_view::ScalarColormap;
use crate::view_panel::meters::Strip;

pub(crate) struct ScalarViewport {
    pub(crate) canvas: egui::Rect,
    pub(crate) colorbar: egui::Rect,
    pub(crate) secondary_colorbar: Option<egui::Rect>,
    pub(crate) image_capacity: egui::Vec2,
}

/// Places readouts in spare horizontal space when the scalar canvas can keep
/// its full height. Otherwise the readouts reserve a compact footer.
pub(crate) struct ReadoutLayout {
    canvas: egui::Rect,
    readouts: Option<egui::Rect>,
    pub(crate) meters: Option<Strip>,
    pub(crate) overview: Option<egui::Rect>,
}

impl ReadoutLayout {
    pub(crate) fn allocate(
        ui: &mut egui::Ui,
        available: egui::Vec2,
        native: egui::Vec2,
        preserve_aspect: bool,
        overview: Option<egui::Vec2>,
        has_secondary_colorbar: bool,
        readout_size: impl Fn(&egui::Ui, f32) -> (f32, usize),
    ) -> Self {
        let width = valid_extent(available.x, 640.0);
        let height = valid_extent(available.y, 480.0);
        let gap = ui.spacing().item_spacing;
        let side_width = crate::view_panel::layout::readout_width(ui);
        let (side_height, channels) = readout_size(ui, side_width);
        let side_canvas_width = (valid_extent(native.x, 1.0) * height
            / valid_extent(native.y, 1.0)
            + colorbar_space(ui, width, has_secondary_colorbar))
        .max(200.0);
        let overview = overview.filter(|size| {
            let readout_space = if side_height > 0.0 {
                side_height + gap.y
            } else {
                0.0
            };
            size.x <= side_width && size.y + readout_space <= height
        });
        let side_slack = width - side_canvas_width - gap.x - side_width;
        let mut meters = Strip::fit(ui, channels, side_slack - gap.x, height);
        let beside = preserve_aspect
            && (overview.is_some() || (side_height > 0.0 && side_height <= height))
            && side_slack >= 0.0
            && (channels == 0 || meters.is_some());

        if beside {
            let (area, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
            let meter_space = meters.map_or(0.0, |s| s.rect.width() + gap.x);
            let group_width = side_canvas_width + meter_space + gap.x + side_width;
            let left = area.center().x - group_width * 0.5;
            if let Some(strip) = &mut meters {
                strip.rect = strip
                    .rect
                    .translate(egui::vec2(left + side_canvas_width + gap.x, area.top()));
            }
            let side_left = left + side_canvas_width + meter_space + gap.x;
            let overview_space = overview.map_or(0.0, |size| {
                size.y + if side_height > 0.0 { gap.y } else { 0.0 }
            });
            let side_top = area.center().y - (side_height + overview_space) * 0.5;
            return Self {
                canvas: egui::Rect::from_min_size(
                    egui::pos2(left, area.top()),
                    egui::vec2(side_canvas_width, height),
                ),
                meters,
                readouts: (side_height > 0.0).then(|| {
                    egui::Rect::from_min_size(
                        egui::pos2(side_left, side_top + overview_space),
                        egui::vec2(side_width, side_height),
                    )
                }),
                overview: overview.map(|size| {
                    egui::Rect::from_min_size(
                        egui::pos2(side_left + (side_width - size.x) * 0.5, side_top),
                        size,
                    )
                }),
            };
        }

        let (footer_height, _) = readout_size(ui, width);
        let footer_space = if footer_height > 0.0 {
            footer_height + gap.y
        } else {
            0.0
        };
        let canvas_height = (height - footer_space).max(1.0);
        let (area, _) = ui.allocate_exact_size(
            egui::vec2(width, canvas_height + footer_space),
            egui::Sense::hover(),
        );
        // The numbers can wrap below while full-height meters still fit
        // beside the colour scale, without taking width from the fitted canvas.
        let canvas_width = valid_extent(native.x, 1.0) * canvas_height
            / valid_extent(native.y, 1.0)
            + colorbar_space(ui, width, has_secondary_colorbar);
        let mut canvas = egui::Rect::from_min_size(area.min, egui::vec2(width, canvas_height));
        let mut meters = if preserve_aspect && canvas_height >= 100.0 {
            Strip::fit(ui, channels, width - canvas_width - gap.x, canvas_height)
        } else {
            None
        };
        if let Some(strip) = &mut meters {
            canvas.min.x += (width - canvas_width - gap.x - strip.rect.width()) * 0.5;
            canvas.max.x = canvas.left() + canvas_width;
            strip.rect = strip
                .rect
                .translate(canvas.right_top().to_vec2() + egui::vec2(gap.x, 0.0));
        }
        Self {
            canvas,
            meters,
            overview: None,
            readouts: (footer_height > 0.0).then(|| {
                egui::Rect::from_min_size(
                    area.min + egui::vec2(0.0, canvas_height + gap.y),
                    egui::vec2(width, footer_height),
                )
            }),
        }
    }

    pub(crate) fn align_overview_to(&mut self, image_top: f32) {
        let Some(overview) = self.overview else {
            return;
        };
        let delta = egui::vec2(0.0, image_top - overview.top());
        let bottom = self
            .readouts
            .map_or(overview.bottom(), |rect| rect.bottom());
        if bottom + delta.y > self.canvas.bottom() {
            self.overview = None;
            return;
        }
        self.overview = Some(overview.translate(delta));
        self.readouts = self.readouts.map(|rect| rect.translate(delta));
    }

    pub(crate) fn show_canvas<R>(
        &self,
        ui: &mut egui::Ui,
        show: impl FnOnce(&mut egui::Ui, egui::Vec2) -> R,
    ) -> R {
        let mut canvas = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("scalar-canvas")
                .max_rect(self.canvas)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        show(&mut canvas, self.canvas.size())
    }

    pub(crate) fn footer_bottom(&self) -> Option<f32> {
        self.readouts
            .filter(|rect| rect.top() >= self.canvas.bottom())
            .map(|rect| rect.bottom())
    }

    pub(crate) fn show_readouts(&self, ui: &mut egui::Ui, show: impl FnOnce(&mut egui::Ui)) {
        if let Some(rect) = self.readouts {
            let mut readouts = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("scalar-readouts")
                    .max_rect(rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            show(&mut readouts);
        }
    }
}

fn colorbar_column(width: f32, paired: bool) -> f32 {
    if paired {
        64.0_f32.min(width * 0.2)
    } else {
        80.0_f32.min(width * 0.4)
    }
}

fn colorbar_gap(ui: &egui::Ui, width: f32) -> f32 {
    ui.spacing().item_spacing.x.min(width * 0.1)
}

fn secondary_bar_offset(ui: &egui::Ui, width: f32) -> f32 {
    colorbar_column(width, true) + colorbar_gap(ui, width).min(4.0)
}

fn colorbar_space(ui: &egui::Ui, width: f32, paired: bool) -> f32 {
    colorbar_column(width, paired)
        + colorbar_gap(ui, width)
        + if paired {
            secondary_bar_offset(ui, width)
        } else {
            0.0
        }
}

pub(crate) fn allocate(
    ui: &mut egui::Ui,
    available: egui::Vec2,
    native: egui::Vec2,
    preserve_aspect: bool,
    has_secondary_colorbar: bool,
) -> ScalarViewport {
    let available = egui::vec2(
        valid_extent(available.x, 640.0),
        valid_extent(available.y, 480.0),
    );
    // Fixed label space prevents changing live extrema from resizing the map.
    // Keep the gradient at the column's left edge; label space extends right.
    let column_width = colorbar_column(available.x, has_secondary_colorbar);
    let gap = colorbar_gap(ui, available.x);
    let scales_width = colorbar_space(ui, available.x, has_secondary_colorbar);
    let image_capacity = egui::vec2((available.x - scales_width).max(1.0), available.y);
    let canvas_size = fitted_size(native, image_capacity, preserve_aspect);
    let (area, _) = ui.allocate_exact_size(available, egui::Sense::hover());
    let size = egui::vec2(canvas_size.x + scales_width, canvas_size.y);
    let origin = area.center() - size * 0.5;
    let colorbar = egui::Rect::from_min_size(
        origin + egui::vec2(canvas_size.x + gap, 0.0),
        egui::vec2(column_width, canvas_size.y),
    );
    ScalarViewport {
        image_capacity,
        canvas: egui::Rect::from_min_size(origin, canvas_size),
        colorbar,
        secondary_colorbar: has_secondary_colorbar
            .then(|| colorbar.translate(egui::vec2(secondary_bar_offset(ui, available.x), 0.0))),
    }
}

/// Painting is separate from interaction: image levels remain draggable, while
/// DM scales retain their existing symmetric range controls in Settings.
pub(crate) fn paint_colorbar(
    ui: &egui::Ui,
    rect: egui::Rect,
    colormap: &ScalarColormap,
    levels: Option<(f64, f64)>,
) {
    paint_colorbar_with(ui, rect, levels, egui::Align::Min, "", |level| {
        crate::colormap::sample(level, colormap)
    });
}

pub(crate) fn paint_colorbar_with(
    ui: &egui::Ui,
    rect: egui::Rect,
    levels: Option<(f64, f64)>,
    align: egui::Align,
    suffix: &str,
    color: impl Fn(u8) -> egui::Color32,
) {
    let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
    let label_height = 16.0_f32.min(rect.height() * 0.25);
    let bar = egui::Align2([align, egui::Align::Center]).align_size_within_rect(
        egui::vec2(
            24.0_f32.min(rect.width()),
            (rect.height() - 2.0 * label_height).max(0.0),
        ),
        rect,
    );

    let mut mesh = egui::Mesh::default();
    for level in 0..=255_u8 {
        let y = egui::lerp(bar.bottom()..=bar.top(), f32::from(level) / 255.0);
        let color = color(level);
        mesh.colored_vertex(egui::pos2(bar.left(), y), color);
        mesh.colored_vertex(egui::pos2(bar.right(), y), color);
    }
    for segment in 0..255_u32 {
        let left = segment * 2;
        mesh.add_triangle(left, left + 1, left + 2);
        mesh.add_triangle(left + 1, left + 3, left + 2);
    }
    painter.add(egui::Shape::mesh(mesh));
    painter.rect_stroke(
        bar,
        0.0,
        egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
        egui::StrokeKind::Inside,
    );
    for (value, vertical_align) in [
        (levels.map(|(_, white)| white), egui::Align::Min),
        (levels.map(|(black, _)| black), egui::Align::Max),
    ] {
        let align = egui::Align2([align, vertical_align]);
        let position = align.pos_in_rect(&rect);
        painter.text(
            position,
            align,
            value.map_or_else(
                || "—".into(),
                |v| format!("{}{suffix}", crate::array_display::format_level(v)),
            ),
            egui::FontId::monospace(11.0),
            ui.visuals().text_color(),
        );
    }
}

pub(crate) fn fitted_size(
    native: egui::Vec2,
    available: egui::Vec2,
    square_pixels: bool,
) -> egui::Vec2 {
    let native = egui::vec2(valid_extent(native.x, 1.0), valid_extent(native.y, 1.0));
    let available = egui::vec2(
        valid_extent(available.x, native.x),
        valid_extent(available.y, native.y),
    );
    if !square_pixels {
        return available;
    }
    let scale = (available.x / native.x)
        .min(available.y / native.y)
        .max(f32::MIN_POSITIVE);
    egui::vec2((native.x * scale).max(1.0), (native.y * scale).max(1.0))
}

pub(crate) fn valid_extent(value: f32, unbounded_fallback: f32) -> f32 {
    if value.is_finite() {
        value.max(1.0)
    } else if value.is_infinite() && value.is_sign_positive() {
        unbounded_fallback.max(1.0)
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;
    use crate::view_panel::layout::{readout_block_height, show_readouts};

    #[test]
    fn flux_bar_is_to_the_right_of_the_detector_bar() {
        let ctx = egui::Context::default();
        let _ = ctx.run_test_ui(egui::RawInput::default(), |ui| {
            let size = egui::vec2(550.0, 265.0);
            let detector = egui::vec2(256.0, 256.0);
            let layout = allocate(ui, size, detector, true, true);
            let flux = layout.secondary_colorbar.unwrap();
            assert!(layout.canvas.right() < layout.colorbar.left());
            assert!(layout.colorbar.right() <= flux.left());
            assert!(flux.left() - layout.colorbar.right() <= 4.0);
            assert_eq!(flux.y_range(), layout.canvas.y_range());
            assert_eq!(layout.canvas.width(), layout.canvas.height());
            assert!(
                allocate(ui, size, detector, true, false)
                    .secondary_colorbar
                    .is_none()
            );
        });
    }

    #[test]
    fn meters_follow_image_height_even_when_numbers_move_to_the_footer() {
        let ctx = egui::Context::default();
        for (width, vertical, beside) in [
            (950., true, true),
            (700., true, false),
            (450., false, false),
        ] {
            ctx.run_test_ui(Default::default(), |ui| {
                let available = egui::vec2(width, 450.0);
                let layout = ReadoutLayout::allocate(
                    ui,
                    available,
                    egui::Vec2::splat(64.0),
                    true,
                    None,
                    false,
                    |_, _| (65.0, 4),
                );
                let numbers = layout.readouts.unwrap();
                assert_eq!(numbers.left() > layout.canvas.right(), beside);
                assert_eq!(layout.meters.is_some(), vertical);
                if let Some(strip) = layout.meters {
                    let strip = strip.rect;
                    assert_eq!(strip.y_range(), layout.canvas.y_range());
                    assert!(strip.left() > layout.canvas.right());
                    assert!(!strip.intersects(numbers));
                    assert!(strip.right() <= ui.min_rect().right());
                    assert!(strip.height() > 370.0);
                }
            });
        }
    }

    #[test]
    fn measurements_use_spare_width_and_leave_narrow_canvases_a_compact_footer() {
        let ctx = egui::Context::default();
        let labels = ["Minimum", "Maximum", "RMS"];
        for (width, beside) in [(580.0, true), (340.0, false)] {
            ctx.run_test_ui(egui::RawInput::default(), |ui| {
                let available = egui::vec2(width, 240.0);
                let native = egui::vec2(100.0, 100.0);
                let layout = ReadoutLayout::allocate(
                    ui,
                    available,
                    native,
                    true,
                    None,
                    false,
                    |ui, width| (readout_block_height(ui, width, labels), 0),
                );
                let readouts = layout.readouts.expect("selected measurements");
                if beside {
                    assert_eq!(layout.canvas.height(), available.y);
                    assert!(readouts.left() > layout.canvas.right());
                } else {
                    assert!(layout.canvas.height() < available.y);
                    assert!(readouts.top() > layout.canvas.bottom());
                }
                let mut readout_rect = None;
                layout.show_readouts(ui, |ui| {
                    readout_rect = Some(
                        show_readouts(
                            ui,
                            "measurements",
                            labels.map(|label| (label, "-1.234e-12".into())),
                        )
                        .rect,
                    );
                });
                assert!(readouts.expand(0.5).contains_rect(readout_rect.unwrap()));
                let no_readouts =
                    ReadoutLayout::allocate(ui, available, native, true, None, false, |_, _| {
                        (0.0, 0)
                    });
                assert!(no_readouts.readouts.is_none());
                assert_eq!(no_readouts.canvas.size(), available);
            });
        }
    }
}
