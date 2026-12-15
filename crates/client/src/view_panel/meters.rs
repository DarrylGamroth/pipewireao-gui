//! Compact scientific readouts shared by scalar images, WFS and mirror maps.
//! Image and WFS numbers stay instantaneous. Mirrors use their existing filtered values.
//! No meter feeds the image, recorded values or control path.

use super::readout_envelope::{AttackDirection, ReadoutEnvelope};
use crate::array_display::ScalarFrame;

#[derive(Clone, Copy)]
pub(crate) enum Channel {
    MeanFlux,
    SlopeX,
    SlopeY,
    Magnitude,
    Minimum,
    Maximum,
    Range,
    Rms,
    RmsSquared,
    Deviation,
}

impl Channel {
    fn symbol(self) -> &'static str {
        match self {
            Self::MeanFlux => "⟨F⟩",
            Self::SlopeX => "x",
            Self::SlopeY => "y",
            Self::Magnitude => "‖s‖",
            Self::Range => "Range",
            Self::Minimum => "Min",
            Self::Maximum => "Max",
            Self::Rms => "RMS",
            Self::RmsSquared => "RMS²",
            Self::Deviation => "σ",
        }
    }

    fn paint_symbol(self, ui: &egui::Ui, center: egui::Pos2, rotated: bool) {
        let color = ui.visuals().text_color();
        // The bundled monospace font contains the double bars in ‖s‖.
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let size = font.size;
        let mut job = egui::text::LayoutJob::simple_singleline(self.symbol().into(), font, color);
        if self.formula().is_some() {
            // Lower the smaller suffix on the same line, independent of Unicode subscript support.
            let mut sub =
                egui::text::TextFormat::simple(egui::FontId::proportional(0.75 * size), color);
            sub.line_height = Some(0.55 * size);
            job.append("rms", 0.0, sub);
        }
        let label = ui.painter().layout_job(job);
        let rect = egui::Align2::CENTER_CENTER.anchor_size(center, label.size());
        let mut text = egui::epaint::TextShape::new(rect.min, label, color);
        if rotated {
            text = text
                .with_angle_and_anchor(-std::f32::consts::FRAC_PI_2, egui::Align2::CENTER_CENTER);
        }
        ui.painter().add(text);
    }

    fn formula(self) -> Option<&'static str> {
        match self {
            Self::SlopeX => Some("RMS(x) = √⟨x²⟩"),
            Self::SlopeY => Some("RMS(y) = √⟨y²⟩"),
            Self::Magnitude => Some("RMS(‖s‖) = √⟨x² + y²⟩"),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    value: f64,
    limit: f64,
    // A signed interval stores the lower endpoint. Ordinary levels start at zero.
    start: Option<f64>,
}

impl Level {
    pub(crate) fn new(value: f64, limit: f64) -> Option<Self> {
        (value.is_finite() && value >= 0. && limit.is_finite() && limit > 0.).then_some(Self {
            value,
            limit,
            start: None,
        })
    }

    pub(crate) fn signed(value: f64, limit: f64) -> Option<Self> {
        if !value.is_finite() {
            return None;
        }
        Self::range(value.min(0.), value.max(0.), limit)
    }

    pub(crate) fn range(min: f64, max: f64, limit: f64) -> Option<Self> {
        (min.is_finite() && max.is_finite() && min <= max && limit.is_finite() && limit > 0.)
            .then_some(Self {
                value: max,
                limit,
                start: Some(min),
            })
    }

    pub fn is_signed(self) -> bool {
        self.start.is_some()
    }

    fn bounds(self) -> (f32, f32) {
        let unit = |v: f64| (v / self.limit).clamp(-1., 1.) as f32;
        match self.start {
            Some(min) => (0.5 + 0.5 * unit(min), 0.5 + 0.5 * unit(self.value)),
            None => (0., unit(self.value)),
        }
    }

    /// Segment illumination at a position measured from the bottom or left.
    pub fn illumination(self, position: f32, segments: f32) -> f32 {
        let (low, high) = self.bounds();
        // A constant nonzero command or an interval entirely beyond one limit
        // still has an endpoint to show. Never invent a span back to zero.
        if low == high && self.is_signed() && self.value != 0.0 {
            let bin = (low * segments).floor().min(segments - 1.0);
            return if (position * segments).floor() == bin {
                1.0
            } else {
                0.0
            };
        }
        let half = 0.5 / segments;
        let overlap = (position + half).min(high) - (position - half).max(low);
        (overlap * segments).clamp(0.0, 1.0)
    }

    fn tint(self, position: f32) -> egui::Color32 {
        // One palette for every meter. Signed distances run outwards from zero.
        colour(if self.is_signed() {
            (position * 2.0 - 1.0).abs()
        } else {
            position
        })
    }

    /// RGB at a normalized position in the meter, independent of alarm status.
    pub fn rgb(self, position: f32) -> [u8; 3] {
        let [r, g, b, _] = self.tint(position).to_array();
        [r, g, b]
    }
}

/// Matched minimum, maximum and RMS with the same attack directions in both clients.
#[derive(Clone, Default)]
pub struct MirrorMeters(ReadoutEnvelope<3>);

impl MirrorMeters {
    pub fn is_settling(&self) -> bool {
        self.0.is_settling()
    }

    pub(super) fn update(
        &mut self,
        time: f64,
        scope: egui::Id,
        snapshot: egui::Id,
        targets: [f64; 3],
    ) -> Option<[f64; 3]> {
        use AttackDirection::{Higher, Lower};
        self.0
            .update(time, scope, snapshot, targets, [Lower, Higher, Higher])
    }
}

/// Display-only persistence for one measurement.
#[derive(Clone, Default)]
pub(crate) struct Meter {
    envelope: ReadoutEnvelope<1>,
}

impl Meter {
    pub(crate) fn update(
        &mut self,
        ui: &egui::Ui,
        frame: &dyn ScalarFrame,
        region: impl std::hash::Hash + std::fmt::Debug,
        value: f64,
    ) -> Option<Level> {
        let level = self.sample(ui.input(|i| i.time), frame, region, value);
        if self.is_settling() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
        }
        level
    }

    /// Whether the held value still needs repainting.
    pub fn is_settling(&self) -> bool {
        self.envelope.is_settling()
    }

    fn sample(
        &mut self,
        time: f64,
        frame: &dyn ScalarFrame,
        region: impl std::hash::Hash + std::fmt::Debug,
        value: f64,
    ) -> Option<Level> {
        let scope = egui::Id::unique((
            frame.node_identity(),
            frame.columns(),
            frame.rows(),
            frame.shared_sample().and_then(|(_, plane)| plane),
            region,
        ));
        let sample = egui::Id::unique(frame.sample_revision());
        self.advance(time, scope, sample, value)
    }

    fn filtered(
        &mut self,
        time: f64,
        scope: egui::Id,
        sample: egui::Id,
        value: f64,
    ) -> Option<f64> {
        if !time.is_finite() || !value.is_finite() || value < 0.0 {
            *self = Self::default();
            return None;
        }
        let [shown] =
            self.envelope
                .update(time, scope, sample, [value], [AttackDirection::Higher])?;
        Some(shown)
    }

    fn advance(
        &mut self,
        time: f64,
        scope: egui::Id,
        sample: egui::Id,
        value: f64,
    ) -> Option<Level> {
        let shown = self.filtered(time, scope, sample, value)?;
        // A stable power-of-two ceiling allows readings to fall without the
        // bar re-normalizing itself to full scale at every frame.
        let [peak] = self.envelope.peak()?;
        let limit = peak.log2().ceil().exp2().min(f64::MAX).max(peak);
        Level::new(shown, limit)
    }
}

/// Mean flux, RMS x, RMS y and RMS magnitude for one detector view.
#[derive(Clone, Default)]
pub struct ShackHartmannMeters([Meter; 4]);

impl ShackHartmannMeters {
    pub fn is_settling(&self) -> bool {
        self.0.iter().any(Meter::is_settling)
    }

    pub(super) fn readings(
        &mut self,
        time: f64,
        frame: &dyn ScalarFrame,
        id: &str,
        statistics: Option<super::shack_hartmann::input::SensorStatistics>,
    ) -> [(String, Option<Level>); 4] {
        let numbers = statistics.map_or([f32::NAN; 4], |s| {
            [s.mean_flux, s.slope_rms_x, s.slope_rms_y, s.slope_rms]
        });

        let mut levels: [_; 4] =
            std::array::from_fn(|i| self.0[i].sample(time, frame, id, numbers[i].into()));
        // Slopes share one scale so the two axes can be compared directly.
        let slope_limit = levels[1..]
            .iter()
            .flatten()
            .map(|l| l.limit)
            .fold(0.0, f64::max);
        for level in levels[1..].iter_mut().flatten() {
            level.limit = slope_limit;
        }
        std::array::from_fn(|i| {
            let value = numbers[i];
            let precision = if i == 0 { 3 } else { 4 };
            let number = if value.is_finite() {
                format!("{value:.precision$}")
            } else {
                "—".into()
            };
            (number, levels[i])
        })
    }
}

/// Reserve the same label space for every channel, including missing readings.
#[derive(Clone, Copy)]
pub(crate) struct Strip {
    pub(crate) rect: egui::Rect,
    pitch: f32,
    label_height: f32,
    rotated: bool,
}

impl Strip {
    /// Fit labels under the tracks without reducing the image area.
    pub(crate) fn fit(ui: &egui::Ui, channels: usize, available: f32, height: f32) -> Option<Self> {
        if channels == 0 {
            return None;
        }
        let line = ui
            .text_style_height(&egui::TextStyle::Body)
            .max(ui.text_style_height(&egui::TextStyle::Monospace));
        // Leave room for ‖s‖ with its subscript. Rotating the group trades
        // some track height for a narrower column while keeping baselines aligned.
        let upright = (line * 2.8).max(42.0);
        let rotated = upright * channels as f32 > available;
        let pitch = if rotated {
            (line * 1.9).max(30.0)
        } else {
            upright
        };
        let width = pitch * channels as f32;
        let label_height = if rotated { upright } else { line };
        (width <= available && height >= label_height + 3.0 * line).then(|| Self {
            rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height)),
            pitch,
            label_height,
            rotated,
        })
    }

    pub(crate) fn split(self, channels: usize) -> (Self, Self) {
        let (a, b) = self
            .rect
            .split_left_right_at_x(self.rect.left() + self.pitch * channels as f32);
        (Self { rect: a, ..self }, Self { rect: b, ..self })
    }
}

struct Grid {
    columns: usize,
    cell: egui::Vec2,
    gap: egui::Vec2,
}

impl Grid {
    fn new(ui: &egui::Ui, width: f32, count: usize) -> Self {
        let gap = ui.spacing().item_spacing;
        let stride = super::layout::readout_width(ui);
        let columns = (((width + gap.x) / stride).floor() as usize)
            .min(count)
            .max(1);
        let height = ui.text_style_height(&egui::TextStyle::Body)
            + ui.text_style_height(&egui::TextStyle::Monospace)
            + 17.0;
        let cell = egui::vec2((width + gap.x) / columns as f32 - gap.x, height);
        Self { columns, cell, gap }
    }

    fn height(&self, count: usize) -> f32 {
        let rows = count.div_ceil(self.columns);
        rows as f32 * self.cell.y + rows.saturating_sub(1) as f32 * self.gap.y
    }
}

pub(crate) fn height(ui: &egui::Ui, width: f32, count: usize) -> f32 {
    Grid::new(ui, width, count).height(count)
}

/// Cool through warm encodes position in the display range, never a fault.
fn colour(fraction: f32) -> egui::Color32 {
    let stops = [
        [54., 142., 244.],
        [28., 206., 183.],
        [157., 222., 90.],
        [254., 192., 61.],
        [251., 102., 64.],
    ];
    let x = fraction.clamp(0.0, 1.0) * 4.0;
    let i = (x as usize).min(3);
    let component = |c: usize| egui::lerp(stops[i][c]..=stops[i + 1][c], x - i as f32) as u8;
    egui::Color32::from_rgb(component(0), component(1), component(2))
}

fn paint_level(ui: &egui::Ui, track: egui::Rect, vertical: bool, level: Level) {
    let extent = if vertical {
        track.height()
    } else {
        track.width()
    };
    let segments = (extent / 7.0).round().clamp(8.0, 90.0);
    let step = extent / segments;
    let segments = if level.is_signed() {
        (segments / 2.0).ceil() * 2.0
    } else {
        segments
    };
    let background = ui.visuals().panel_fill;
    let mut mesh = egui::Mesh::default();
    for i in 0..segments as usize {
        let low = i as f32 * step;
        let high = low + (step - 1.5).max(0.5);
        let mut r = track;
        if vertical {
            r.min.y = track.bottom() - high;
            r.max.y = track.bottom() - low;
        } else {
            r.min.x = track.left() + low;
            r.max.x = track.left() + high;
        }
        let position = (i as f32 + 0.5) / segments;
        let tint = level.tint(position);
        let lit = level.illumination(position, segments);
        mesh.add_colored_rect(r, background.lerp_to_gamma(tint, 0.16 + 0.84 * lit));
    }
    ui.painter().add(mesh);
    if level.is_signed() {
        let center = track.center();
        let offset = if vertical {
            egui::vec2(track.width() * 0.5 + 1.0, 0.0)
        } else {
            egui::vec2(0.0, track.height() * 0.5 + 1.0)
        };
        ui.painter().line_segment(
            [center - offset, center + offset],
            (1.0, ui.visuals().text_color()),
        );
    }
}

pub(crate) fn show<'a>(
    ui: &mut egui::Ui,
    strip: Option<Strip>,
    items: impl ExactSizeIterator<Item = (&'a str, String, Option<Channel>, Option<Level>)>,
) {
    let count = items.len();
    if count == 0 {
        return;
    }
    let available = ui.available_width();
    let grid = Grid::new(ui, available, count);
    let size = egui::vec2(available, grid.height(count));
    let (area, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let mut channel = 0;
    let mut slopes = egui::Rect::NOTHING;
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut paired_end = false;
    for (index, (label, value, caption, level)) in items.enumerate() {
        let offset = egui::vec2((index % grid.columns) as f32, (index / grid.columns) as f32);
        let rect = egui::Rect::from_min_size(area.min + offset * (grid.cell + grid.gap), grid.cell);
        let mut content = rect.shrink2(egui::vec2(4.0, 2.0));
        if strip.is_some() {
            content.max.y -= 11.0;
        }
        // Minimum and maximum are adjacent in the measurement list. When they
        // fit on one row, put the single range track under both numbers.
        let paired_start =
            matches!(caption, Some(Channel::Range)) && index % grid.columns + 1 < grid.columns;
        let mut bounds = content;
        if paired_start {
            bounds.max.x += grid.cell.x + grid.gap.x;
        }
        if !paired_end {
            ui.painter().rect_stroke(
                bounds.expand2(egui::vec2(4.0, 2.0)),
                4.0,
                ui.visuals().widgets.noninteractive.bg_stroke,
                egui::StrokeKind::Inside,
            );
            if strip.is_none() && caption.is_none() {
                content.min.y += 5.5;
            }
        }
        paired_end = paired_start;
        let mut cell = ui.new_child(egui::UiBuilder::new().max_rect(content));
        cell.spacing_mut().item_spacing.y = 0.0;
        cell.add(egui::Label::new(label).truncate());
        cell.add(egui::Label::new(egui::RichText::new(&value).monospace()).truncate());
        let Some(caption) = caption else {
            continue;
        };
        let track = if let Some(strip) = strip {
            let w = strip.pitch;
            let left = strip.rect.left() + channel as f32 * w;
            channel += 1;
            let mut top = strip.rect.top() + 4.0;
            if caption.formula().is_some() || matches!(caption, Channel::MeanFlux) {
                let heading = egui::Rect::from_min_size(
                    egui::pos2(left, strip.rect.top()),
                    egui::vec2(w, ui.text_style_height(&egui::TextStyle::Body)),
                );
                top += heading.height();
                if matches!(caption, Channel::MeanFlux) {
                    ui.painter().text(
                        heading.center(),
                        egui::Align2::CENTER_CENTER,
                        "Flux",
                        font.clone(),
                        ui.visuals().text_color(),
                    );
                } else {
                    slopes = slopes.union(heading);
                }
            }
            let label_height = strip.label_height;
            let bottom = strip.rect.bottom() - label_height - 5.0;
            let track = egui::Rect::from_min_max(
                egui::pos2(left + w * 0.22, top),
                egui::pos2(left + w * 0.78, bottom),
            );
            let center = egui::pos2(track.center().x, strip.rect.bottom() - label_height * 0.5);
            caption.paint_symbol(ui, center, strip.rotated);
            track
        } else {
            egui::Rect::from_min_max(
                content.left_bottom() - egui::vec2(0.0, 10.0),
                bounds.right_bottom() - egui::vec2(0.0, 2.0),
            )
        };
        if let Some(level) = level {
            paint_level(ui, track, strip.is_some(), level);
            let hover = |ui: &mut egui::Ui| {
                if matches!(caption, Channel::Range)
                    && let Some(min) = level.start
                {
                    // Fixed-width fields keep changing signs and exponents from
                    // resizing the tooltip between frames.
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    for (name, reading) in [("Minimum", min), ("Maximum", level.value)] {
                        let number = crate::array_display::format_level(reading);
                        ui.monospace(format!("{name}  {number:>12}"));
                    }
                } else {
                    ui.label(format!("{label}  {value}"));
                }
                if let Some(formula) = caption.formula() {
                    ui.monospace(formula);
                    ui.label("Average over valid subapertures");
                }
                let max = crate::array_display::format_level(level.limit);
                if level.is_signed() {
                    ui.label(format!("Bar range  ±{max}"));
                } else {
                    ui.label(format!("Bar range  0 – {max}"));
                }
                ui.label("50 ms attack · 600 ms fade");
            };
            let id = response.id.with(index);
            ui.interact(rect.union(bounds), id, egui::Sense::hover())
                .on_hover_ui(hover);
            if strip.is_some() {
                ui.interact(track, id.with("bar"), egui::Sense::hover())
                    .on_hover_ui_at_pointer(hover);
            }
        }
    }
    if slopes.is_positive() {
        let title = ui.painter().layout_no_wrap(
            "Slope RMS".into(),
            font.clone(),
            ui.visuals().text_color(),
        );
        let heading = if slopes.width() >= title.size().x {
            "Slope RMS"
        } else {
            "RMS"
        };
        ui.painter().text(
            slopes.center(),
            egui::Align2::CENTER_CENTER,
            heading,
            font,
            ui.visuals().text_color(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;

    #[test]
    fn small_signals_attack_then_fade_on_a_held_scale_and_reset_on_loss() {
        let mut meter = Meter::default();
        let id = egui::Id::unique;
        let peak = 2.0f64.powi(-24);
        assert_eq!(meter.advance(0.0, id(1), id(1), 0.0), None);
        let up = meter.advance(0.05, id(1), id(2), peak).unwrap();
        assert!(meter.envelope.is_settling());
        assert_eq!(up.limit, peak);
        assert!((up.value / peak - (1.0 - (-1.0_f64).exp())).abs() < 1e-10);
        assert_eq!(meter.advance(0.05, id(1), id(2), 100.0), Some(up));
        let down = meter.advance(0.65, id(1), id(3), 0.0).unwrap();
        assert_eq!(down.limit, peak);
        assert!((down.value / up.value - (-1.0_f64).exp()).abs() < 1e-10);
        assert_eq!(meter.advance(0.7, id(1), id(4), f64::NAN), None);
        assert_eq!(meter.advance(0.8, id(1), id(5), 3.0), Level::new(3.0, 4.0));
        assert_eq!(meter.advance(0.9, id(2), id(6), 0.5), Level::new(0.5, 0.5));
        assert_eq!(meter.advance(1.0, id(2), id(7), -1.0), None);
    }

    #[test]
    fn hovering_a_vertical_channel_identifies_its_value_and_scale() {
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
        for (space, rotated) in [(140.0, false), (95.0, true)] {
            let mut bounds = egui::Rect::NOTHING;
            let mut draw = || {
                ctx.run_test_ui(
                    egui::RawInput {
                        events: vec![egui::Event::PointerMoved(egui::pos2(19.0, 90.0))],
                        ..Default::default()
                    },
                    |ui| {
                        let mut strip = Strip::fit(ui, 3, space, 300.0).unwrap();
                        strip.rect = ui
                            .allocate_exact_size(strip.rect.size(), egui::Sense::hover())
                            .0;
                        bounds = strip.rect;
                        show(
                            ui,
                            Some(strip),
                            [
                                (
                                    "Slope RMS X",
                                    "0.125".into(),
                                    Some(Channel::SlopeX),
                                    Level::new(0.125, 0.5),
                                ),
                                (
                                    "Slope RMS Y",
                                    "0.25".into(),
                                    Some(Channel::SlopeY),
                                    Level::new(0.25, 0.5),
                                ),
                                (
                                    "RMS magnitude",
                                    "0.28".into(),
                                    Some(Channel::Magnitude),
                                    Level::new(0.28, 0.5),
                                ),
                            ]
                            .into_iter(),
                        );
                    },
                )
            };
            draw();
            draw();
            let out = draw();
            for (index, caption) in ["xrms", "yrms", "‖s‖rms"].into_iter().enumerate() {
                let label = out
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.text() == caption => Some(t),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing {caption}"));
                let glyphs = &label.galley.rows[0].glyphs;
                let suffix = &glyphs[glyphs.len() - 3];
                assert!(suffix.pos.y > glyphs[0].pos.y);
                assert!(suffix.font_height < glyphs[0].font_height);
                assert_eq!(label.angle != 0.0, rotated);
                let width = bounds.width() / 3.0;
                let cell = egui::Rect::from_min_size(
                    bounds.min + egui::vec2(index as f32 * width, 0.0),
                    egui::vec2(width, bounds.height()),
                );
                assert!(
                    cell.expand(0.5).contains_rect(label.visual_bounding_rect()),
                    "{caption} {:?} in {cell:?}",
                    label.visual_bounding_rect()
                );
            }
            for text in [
                "Slope RMS",
                "Slope RMS X  0.125",
                "RMS(x) = √⟨x²⟩",
                "Bar range  0 – 0.5",
            ] {
                assert!(
                    out.shapes.iter().any(
                        |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == text)
                    ),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn signed_range_spans_only_the_observed_interval_and_colours_both_ends_equally() {
        let level = Level::range(-1., 1., 2.).unwrap();
        let rms = Level::new(1., 2.).unwrap();
        for i in 0..=16 {
            let fraction = i as f32 / 16.;
            assert_eq!(level.rgb(0.5 - fraction * 0.5), rms.rgb(fraction));
            assert_eq!(level.rgb(0.5 + fraction * 0.5), rms.rgb(fraction));
        }
        let track = |min, max| {
            let l = Level::range(min, max, 4.).unwrap();
            std::array::from_fn::<_, 8, _>(|i| l.illumination((i as f32 + 0.5) / 8., 8.))
        };
        assert_eq!(track(-2., 1.), [0., 0., 1., 1., 1., 0., 0., 0.]);
        assert_eq!(track(1., 3.), [0., 0., 0., 0., 0., 1., 1., 0.]);
        assert_eq!(track(-3., -1.), [0., 1., 1., 0., 0., 0., 0., 0.]);
        assert_eq!(track(1., 1.), [0., 0., 0., 0., 0., 1., 0., 0.]);
        assert_eq!(track(5., 6.), [0., 0., 0., 0., 0., 0., 0., 1.]);
        assert!(Level::range(1., -1., 4.).is_none());
    }

    #[test]
    fn extrema_fill_only_between_zero_and_the_signed_value() {
        let segments = |value| {
            let level = Level::signed(value, 2.0).unwrap();
            [0.125, 0.375, 0.625, 0.875].map(|p| level.illumination(p, 4.0))
        };
        assert_eq!(segments(-3.0), [1., 1., 0., 0.]);
        assert_eq!(segments(-0.5), [0., 0.5, 0., 0.]);
        assert_eq!(segments(0.), [0.; 4]);
        assert_eq!(segments(1.), [0., 0., 1., 0.]);
        assert_eq!(segments(3.), [0., 0., 1., 1.]);
        assert!(Level::signed(f64::NAN, 2.0).is_none());
        assert!(Level::signed(-1., 0.).is_none());
    }

    #[test]
    fn range_uses_colour_and_bars_grow_from_the_bottom_or_left() {
        let ctx = egui::Context::default();
        for side in [true, false] {
            let mut bounds = egui::Rect::NOTHING;
            let output = ctx.run_test_ui(Default::default(), |ui| {
                let (rect, _) = ui.allocate_exact_size(
                    if side {
                        egui::vec2(18.0, 420.0)
                    } else {
                        egui::vec2(210.0, 10.0)
                    },
                    egui::Sense::hover(),
                );
                bounds = rect;
                paint_level(ui, rect, side, Level::new(0.5, 1.0).unwrap());
            });
            let mesh = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Mesh(m) => Some(m),
                    _ => None,
                })
                .expect("meter");
            let vertices = &mesh.vertices;
            let first = vertices[0];
            let mid = vertices[vertices.len() / 2 - 4];
            let last = vertices.last().unwrap();
            assert!(first.color.b() > first.color.r());
            assert!(mid.color.g() > mid.color.b());
            assert!(last.color.r() < 100);
            let lit = mesh.calc_bounds();
            assert!(bounds.expand(0.1).contains_rect(lit));
            if side {
                assert!(first.pos.y > mid.pos.y && mid.pos.y > last.pos.y);
                assert!(lit.height() >= 415.);
            } else {
                assert!(first.pos.x < mid.pos.x && mid.pos.x < last.pos.x);
                assert!(lit.width() >= 205.);
            }
        }
    }
}
