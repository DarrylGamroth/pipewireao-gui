//! Elapsed distributions share fixed logarithmic edges across rows and updates.
use super::{Distribution, Profile};
use egui::{Align2, Color32, FontId, Rect, pos2, vec2};

const PER_OCTAVE: f64 = 8.;
const BINS: usize = 266;
const MIN_LOG_SHARE: f32 = -4.0;

pub(super) fn coordinate(ns: u64) -> f64 {
    (ns.max(1) as f64).log2() * PER_OCTAVE
}
pub(super) fn micros(index: f64) -> f64 {
    (index / PER_OCTAVE).exp2() / 1000.
}

/// Eight equal log intervals per doubling, up to ten seconds.
/// Zero and one nanosecond share the first bin.
pub fn elapsed_counts(samples: impl Iterator<Item = u64>) -> Vec<u64> {
    let mut counts = [0u64; BINS];
    let mut end = 0;
    for ns in samples {
        let i = coordinate(ns) as usize;
        if let Some(count) = counts.get_mut(i) {
            *count = count.saturating_add(1);
            end = end.max(i + 1);
        }
    }
    counts[..end].to_vec()
}
pub(super) fn valid(counts: &[u64], n: u64) -> bool {
    (counts.is_empty() || n <= 4096) && valid_total(counts, n)
}

pub(super) fn valid_total(counts: &[u64], n: u64) -> bool {
    counts.is_empty()
        || (counts.len() <= BINS
            && counts.iter().try_fold(0u64, |sum, &n| sum.checked_add(n)) == Some(n))
}

fn height(count: u64, n: u64) -> f32 {
    if count == 0 {
        return 0.;
    }
    let log = (count as f32 / n.max(1) as f32).log10();
    (1. - log / MIN_LOG_SHARE).clamp(0., 1.)
}

pub fn histogram_tick(index: f64) -> String {
    label(micros(index))
}

/// Keep the highest bin in each cell. Even a single outlier remains visible.
pub fn histogram_bars(bins: &[u64], n: u64, (lo, hi): (usize, usize), width: usize) -> String {
    let mut cells = vec![0usize; width];
    if width > 0 && hi > lo {
        for (i, &count) in bins.iter().enumerate().take(hi).skip(lo) {
            if count != 0 {
                let x = width * (i - lo) / (hi - lo);
                cells[x] = cells[x].max(((height(count, n) * 8.).ceil() as usize).max(1));
            }
        }
    }
    cells
        .into_iter()
        .map(|h| [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][h])
        .collect()
}

pub(super) fn label(us: f64) -> String {
    if us < 0.1 {
        format!("{us:.3}")
    } else if us < 10. {
        format!("{us:.2}")
    } else {
        format!("{us:.0}")
    }
}
fn tint(i: usize) -> Color32 {
    let colors = [
        [66, 166, 246],
        [242, 154, 69],
        [45, 197, 157],
        [190, 139, 252],
        [249, 111, 139],
        [105, 196, 219],
    ];
    let [r, g, b] = colors[i % colors.len()];
    Color32::from_rgb(r, g, b)
}

impl super::Timing {
    /// Identify the measurement independently of the visible rows and sample values.
    pub fn distribution_color(&self, device: bool, algorithm: Option<usize>) -> Color32 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        if !device {
            use super::Role;
            match self.role {
                Role::Frame => return tint(0),
                Role::FramePhase if self.name == "Publication to receipt" => return tint(5),
                Role::FramePhase => return tint(1),
                Role::Stage if self.name == "Scheduling delay" => return tint(2),
                Role::Stage if self.name == "Controller processing" => return tint(4),
                _ => {}
            }
        }
        let mut id = DefaultHasher::new();
        (&self.group, &self.name, device, algorithm).hash(&mut id);
        tint(id.finish() as usize)
    }
}

struct Ridge<'a> {
    algorithm: Option<usize>,
    group: String,
    row: &'a super::Timing,
    device: bool,
    name: String,
    elapsed: Distribution,
    elapsed_bins: &'a [u64],
}

impl Profile {
    pub(super) fn distribution_rows(&self) -> impl Iterator<Item = &super::Timing> {
        use super::Role;
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .filter(|r| {
                r.role != super::Role::Stage
                    || !self
                        .histograms
                        .iter()
                        .any(|h| h.group == r.group && h.name == r.name)
                    || r.gpu.is_some()
            })
            .chain(&self.histograms)
            .filter(|r| !r.duplicates_monitor(self.rows.iter()))
            .collect();
        // Stable sort preserves the producer's execution plan for cumulative
        // histograms (no timestamps). Only compare trace offsets within a call.
        rows.sort_by_key(|r| {
            let (section, phase) = match r.role {
                Role::Frame => (0, 0),
                Role::FramePhase => (
                    0,
                    if r.name == "Publication to receipt" {
                        2
                    } else {
                        1
                    },
                ),
                Role::Stage => (
                    1,
                    match r.name.as_str() {
                        "Scheduling delay" => 0,
                        "Controller processing" => 1,
                        _ => 2,
                    },
                ),
                Role::Driver => (2, 0),
                Role::Follower => (2, 1),
                Role::Async => (2, 2),
            };
            let position = if r.role == Role::Stage {
                (r.cycle, r.start)
            } else {
                (0, 0)
            };
            (section, &r.group, phase, position)
        });
        rows.into_iter()
    }

    fn ridges(&self) -> impl Iterator<Item = Ridge<'_>> {
        self.distribution_rows()
            .flat_map(|row| {
                use super::Role;
                let group = match row.role {
                    Role::Driver => "PipeWire graph cycle".into(),
                    Role::Follower => "PipeWire node processing".into(),
                    Role::Async => "Async · previous activation".into(),
                    Role::Stage => row.source_name(),
                    Role::Frame => format!("End to end · {}", row.source_name()),
                    Role::FramePhase => format!("Frame phase · {}", row.source_name()),
                };
                let host = Ridge {
                    algorithm: None,
                    row,
                    group,
                    device: false,
                    name: row.label().trim_start_matches("Async · ").to_owned(),
                    elapsed: row.elapsed,
                    elapsed_bins: &row.elapsed_bins,
                };
                let replay = row.gpu.as_ref().map(|gpu| Ridge {
                    algorithm: None,
                    group: row.source_name(),
                    row,
                    device: true,
                    name: format!("GPU · {}", row.label()),
                    elapsed: gpu.elapsed,
                    elapsed_bins: &gpu.elapsed_bins,
                });
                let algorithms = row
                    .gpu
                    .iter()
                    .flat_map(|gpu| gpu.algorithms.iter())
                    .map(|span| Ridge {
                        algorithm: Some(span.first),
                        group: row.source_name(),
                        row,
                        device: true,
                        name: format!("GPU · {}", span.name(row)),
                        elapsed: span.elapsed,
                        elapsed_bins: &span.elapsed_bins,
                    });
                std::iter::once(host).chain(replay).chain(algorithms)
            })
            .filter(|r| !r.elapsed_bins.is_empty())
    }

    pub fn histogram_range(&self) -> Option<(usize, usize)> {
        self.visible_histogram_range(true)
    }

    pub fn visible_histogram_range(&self, show_async: bool) -> Option<(usize, usize)> {
        let mut low = BINS;
        let mut high = 0;
        for r in self
            .ridges()
            .filter(|r| show_async || r.row.role != super::Role::Async)
        {
            if let Some(i) = r.elapsed_bins.iter().position(|&x| x > 0) {
                low = low.min(i);
                high = high.max(r.elapsed_bins.len());
            }
        }
        if high == 0 {
            return None;
        }
        Some((low.saturating_sub(1) / 8 * 8, (high + 1).div_ceil(8) * 8))
    }

    pub fn histogram_lines(&self) -> Vec<String> {
        let mut lines = vec![self.summary()];
        if !self.histograms.is_empty() {
            lines.push("Controller histograms · since startup".into());
        }
        let Some((lo, hi)) = self.histogram_range() else {
            return lines;
        };
        lines.push("Elapsed µs · log time and share · height 0.01% to 100%".into());
        let scale = (0..=4)
            .map(|i| label(micros((lo + i * (hi - lo) / 4) as f64)))
            .collect::<Vec<_>>();
        lines.push(format!(
            "{:<12}{:<12}{:<12}{:<12}{}",
            scale[0], scale[1], scale[2], scale[3], scale[4]
        ));
        for row in self.ridges() {
            lines.push(format!("{} / {}  n {}", row.group, row.name, row.elapsed.n));
            let bars = histogram_bars(row.elapsed_bins, row.elapsed.n, (lo, hi), 48);
            lines.push(format!(
                "{bars}  p99 {:.3} µs",
                row.elapsed.p99 as f64 / 1000.
            ));
        }
        lines
    }

    pub(crate) fn show_histogram(
        &self,
        ui: &mut egui::Ui,
        window: super::LatencyWindow,
        show_async: bool,
    ) {
        ui.strong("Elapsed distributions")
            .on_hover_text(self.summary_for(window));
        if !self.histograms.is_empty() {
            super::overview::field(ui, "Controller histograms · since startup");
        }
        for row in &self.rows {
            if let Some(frame) = &row.frame
                && frame.cumulative
            {
                super::overview::field(ui, format!("WFS to command · {}", row.source_name()));
                row.show_frame_statistics(ui, frame);
            }
        }
        let Some((lo, hi)) = self.visible_histogram_range(show_async) else {
            ui.label("Waiting for completed samples");
            return;
        };
        super::overview::field(ui, "Log duration (µs) · log share · processing order").on_hover_text(
            "Share per bin from 0.01% to 100%. White dots mark p99. Horizontal position shows elapsed duration, not when the step began.",
        );
        let rows: Vec<_> = self
            .ridges()
            .filter(|r| show_async || r.row.role != super::Role::Async)
            .collect();
        egui::ScrollArea::both()
            .id_salt("distributions")
            .show(ui, |ui| {
                let width = ui.available_width().max(275.);
                let label_width = (width * 0.48).clamp(135., 310.);
                let step = 73.;
                let (rect, response) = ui.allocate_exact_size(
                    vec2(width, rows.len() as f32 * step + 55.),
                    egui::Sense::hover(),
                );
                let left = rect.left() + label_width;
                let w = width - label_width - 30.;
                let x = |i: f64| left + w * ((i - lo as f64) / (hi - lo) as f64) as f32;
                let paint = ui.painter();
                let font = FontId::proportional(13.);
                let text = ui.visuals().text_color();
                let stride = (72. * (hi - lo) as f32 / w).ceil().max(1.) as usize;
                for i in (lo..=hi).step_by(stride.next_power_of_two()) {
                    let a = x(i as f64);
                    paint.vline(
                        a,
                        rect.y_range(),
                        ui.visuals().widgets.noninteractive.bg_stroke,
                    );
                    paint.text(
                        pos2(a, rect.bottom() - 5.),
                        Align2::CENTER_BOTTOM,
                        label(micros(i as f64)),
                        font.clone(),
                        text,
                    );
                }
                let pointer = response.hover_pos();
                let mut tip = None;
                for (j, r) in rows.iter().enumerate() {
                    let y = rect.top() + 90. + j as f32 * step;
                    let color = r.row.distribution_color(r.device, r.algorithm);
                    let label = |offset, name, font, color| {
                        super::overview::paint_label(
                            paint,
                            pos2(rect.left(), y - offset),
                            label_width - 9.,
                            name,
                            font,
                            color,
                        )
                    };
                    label(57., r.group.clone(), font.clone(), text);
                    label(
                        36.,
                        r.name.clone(),
                        FontId::proportional(if label_width < 245. { 13. } else { 15. }),
                        color,
                    );
                    let mut stats = format!("p99 {:>9.3} µs", r.elapsed.p99 as f64 / 1000.);
                    if label_width >= 196. {
                        stats.push_str(&format!("  n {:>8}", r.elapsed.n));
                    }
                    label(15., stats, FontId::monospace(11.), text);
                    paint.hline(
                        left..=left + w,
                        y,
                        ui.visuals().widgets.noninteractive.bg_stroke,
                    );
                    let mut prev = y;
                    let top = |count| y - 86. * height(count, r.elapsed.n);
                    for (i, &count) in r.elapsed_bins.iter().enumerate().skip(lo) {
                        let a = x(i as f64);
                        let b = x((i + 1) as f64);
                        let h = top(count);
                        if count > 0 {
                            paint.rect_filled(
                                Rect::from_min_max(pos2(a, h), pos2(b, y)),
                                0.,
                                color.linear_multiply(0.28),
                            );
                            paint.hline(a..=b, h, (1.8, color));
                        }
                        if prev != h {
                            paint.vline(a, prev.min(h)..=prev.max(h), (1.4, color));
                        }
                        prev = h;
                    }
                    paint.vline(x(r.elapsed_bins.len() as f64), prev..=y, (1.4, color));
                    let p99 = coordinate(r.elapsed.p99);
                    if let Some(&n) = r.elapsed_bins.get(p99 as usize) {
                        paint.circle_filled(pos2(x(p99), top(n)), 3.4, Color32::WHITE);
                    }
                    if let Some(p) = pointer
                        && (y - step..y).contains(&p.y)
                        && p.x < left
                    {
                        tip = Some(format!(
                            "{} · {}\n{}\np99 {:.3} µs · n {}\n{}",
                            r.group,
                            r.name,
                            if r.device {
                                "CUDA event duration measured on the device."
                            } else {
                                r.row.measurement()
                            },
                            r.elapsed.p99 as f64 / 1000.,
                            r.elapsed.n,
                            r.row.group
                        ));
                    } else if let Some(p) = pointer
                        && (y - step..y).contains(&p.y)
                        && (left..left + w).contains(&p.x)
                    {
                        let i = lo + ((p.x - left) / w * (hi - lo) as f32) as usize;
                        let count = r.elapsed_bins.get(i).copied().unwrap_or_default();
                        tip = Some(format!(
                            "{} / {}\n{:.4}–{:.4} µs · {} of {} ({:.3}%)",
                            r.group,
                            r.name,
                            if i == 0 { 0. } else { micros(i as f64) },
                            micros((i + 1) as f64),
                            count,
                            r.elapsed.n,
                            100. * count as f64 / r.elapsed.n as f64
                        ));
                    }
                }
                if let Some(tip) = tip {
                    response.on_hover_text(tip);
                }
            });
    }
}
#[test]
fn log_edges_and_tail() {
    let bins = elapsed_counts([0, 1, 2, 4, 10_000_000_000].into_iter());
    assert_eq!(
        (bins[0], bins[8], bins[16], bins.last()),
        (2, 1, 1, Some(&1))
    );
    assert!(height(1, 4096) > 0.);
    assert_eq!(height(0, 4096), 0.);
}
