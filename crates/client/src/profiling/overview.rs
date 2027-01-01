//! egui views over the same bounded intervals and scheduling rows as the TUI.
use super::{CountAxis, HeatChart, HeatRange, Inspection, Monitor, Profile, Role};
use egui::{Align2, Color32, FontId, Rect, Sense, Stroke, Ui, pos2, vec2};
use std::sync::Arc;

// Stable columns keep live counts, precision changes and warnings from
// moving the plot. Truncated fields retain their full text on hover.
pub(super) fn field(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add(egui::Label::new(text).truncate())
}

/// Elide long names before the numeric columns. The row tooltip has the full text.
pub(super) fn paint_label(
    painter: &egui::Painter,
    center_left: egui::Pos2,
    width: f32,
    name: String,
    font: FontId,
    color: Color32,
) {
    let mut job = egui::text::LayoutJob::simple_singleline(name, font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let label = painter.layout_job(job);
    let rect = Align2::LEFT_CENTER.anchor_size(center_left, label.size());
    painter.galley(rect.min, label, color);
}

pub(super) fn show_fields(ui: &mut Ui, cells: &[super::TimingField], hint: &str) {
    let width = ui.available_width().min(ui.clip_rect().width());
    let cols = cells.len().min(if width >= 784. {
        8
    } else if cells.len() == 6 && width >= 520. {
        6
    } else if cells.len() == 6 && width >= 280. {
        3
    } else if width >= 280. {
        4
    } else {
        2
    });
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(4., 1.);
        for row in cells.chunks(cols) {
            ui.columns(cols, |columns| {
                for (col, cell) in columns.iter_mut().zip(row) {
                    field(col, egui::RichText::new(cell.label).size(12.));
                    let color = if cell.alert {
                        col.visuals().warn_fg_color
                    } else {
                        col.visuals().strong_text_color()
                    };
                    field(
                        col,
                        egui::RichText::new(&cell.value)
                            .monospace()
                            .size(if width < 360. { 11.5 } else { 13. })
                            .color(color),
                    )
                    .on_hover_text(format!("{}   {}\n{hint}", cell.label, cell.value));
                }
            });
            ui.add_space(3.);
        }
    });
}

impl super::Profile {
    pub(crate) fn show_fields(&self, ui: &mut Ui) {
        show_fields(
            ui,
            &self.correlated_fields(),
            "Margin is the time left in the frame period.\nStage span runs from the first traced host stage to the last.\nOverlap counts time inside two or more traced host stages.\nTo receipt runs from the last traced stage to command receipt.",
        );
    }
}

impl super::Timing {
    pub(super) fn show_trace_header(&self, ui: &mut Ui) {
        let mut hint = self.group.clone();
        if let Some(frame) = &self.frame {
            hint.push_str(&format!(" · generation {}", frame.generation));
        }
        if self.role == Role::Stage {
            hint.push_str("\n0 µs is the first recorded stage. The call number is independent of the WFS frame and PipeWire cycle.");
        } else if self.period > 0
            && self.status.is_empty()
            && self.end.saturating_sub(self.start) > self.period
        {
            hint.push_str(&format!(
                "\n{} µs over period",
                super::us(self.end - self.start - self.period)
            ));
        }
        show_fields(ui, &self.trace_header(), &hint);
    }

    pub(super) fn show_frame_statistics(&self, ui: &mut Ui, f: &super::FrameSummary) {
        show_fields(
            ui,
            &self.frame_fields(f),
            &format!("{} timed frames", self.elapsed.n),
        );
    }
}

impl Monitor {
    pub(crate) fn overview(
        &self,
        ui: &mut Ui,
        p: &Profile,
        display: &Inspection,
        window: super::LatencyWindow,
        range: &mut Option<HeatRange>,
    ) -> Option<Result<super::FrameSelection, &'static str>> {
        if self.sources.is_empty() {
            ui.label(p.summary());
            return None;
        }
        let mut pick = None;
        // Measure outside the scroll area. Scrolling must not resize the chart.
        let pinned = display.selection.is_some();
        let mut height = ui.available_height().min(ui.clip_rect().height());
        if pinned {
            // Keep both scroll regions usable, including when many traces are enabled.
            height = (height * 0.54).min((height - 295.).max(114.));
        }
        egui::ScrollArea::vertical()
            .max_height(height)
            .id_salt("latency-history")
            .show(ui, |ui| {
                let mut crosshair = HeatCrosshair::default();
                let height = height / self.sources.len() as f32;
                for (source, h) in self.sources.iter().enumerate() {
                    let Some(row) = p
                        .rows
                        .iter()
                        .find(|r| r.group == h.current.group && r.node_id == h.current.node_id)
                    else {
                        continue;
                    };
                    let Some(frame) = &row.frame else { continue };
                    let top = ui.cursor().top();
                    if !pinned {
                        show_fields(
                            ui,
                            &row.heatmap_fields(window.label()),
                            &format!("{} · generation {}", row.label(), frame.generation),
                        );
                        row.show_frame_statistics(ui, frame);
                    }
                    let charts = display.heat_charts(self, p, source);
                    if charts.is_empty() {
                        ui.label("Add a trace in Settings → Heatmap traces.");
                        return;
                    }
                    let available = (height - (ui.cursor().top() - top)) / charts.len() as f32;
                    for (index, chart) in charts.into_iter().enumerate() {
                        let bin = display.heat_bin(index);
                        let top = ui.cursor().top();
                        let marker = chart.frame_marker(self, p, display, bin);
                        ui.horizontal(|ui| {
                            if let Some(mark) = &marker {
                                ui.strong(&mark.label);
                            } else {
                                ui.strong("Latency history");
                                ui.label(format!("{} s", display.heat.seconds()));
                                ui.label(if h.has_intervals() {
                                    format!("{} µs bins", bin.micros())
                                } else {
                                    "Legacy log bins".into()
                                });
                            }
                            field(ui, &chart.name).on_hover_text(&chart.name);
                        });
                        if !pinned {
                            ui.horizontal_wrapped(|ui| {
                                for l in &chart.lines {
                                    let (rect, _) =
                                        ui.allocate_exact_size(vec2(15., 12.), Sense::hover());
                                    if l.maximum {
                                        ui.painter().circle_filled(
                                            rect.center(),
                                            l.width + 0.5,
                                            l.color,
                                        );
                                    } else {
                                        ui.painter().hline(
                                            rect.x_range(),
                                            rect.center().y,
                                            Stroke::new(l.width * 0.75, l.color),
                                        );
                                    }
                                    ui.label(&l.name);
                                }
                            });
                        }
                        let header = ui.cursor().top() - top;
                        let footer = ui.text_style_height(&egui::TextStyle::Monospace)
                            + 2. * ui.spacing().item_spacing.y;
                        if let Some((from, to, index)) = chart.show(
                            ui,
                            display,
                            bin,
                            if pinned {
                                (available - header - ui.spacing().item_spacing.y).max(119.)
                            } else {
                                (available - header - footer).max(186.)
                            },
                            marker.as_ref(),
                            p.mode.frames(),
                            range,
                            &mut crosshair,
                        ) {
                            pick = Some(
                                self.select_chart(&chart, from, to, index..=index, bin)
                                    .ok_or("No retained trace matches this selection."),
                            );
                        }
                    }
                }
                if !pinned {
                    crosshair.paint(ui, display.heat.seconds());
                }
            });
        pick
    }

    pub(crate) fn scheduling(&self, ui: &mut Ui, show_async: bool) {
        ui.strong("PipeWire scheduling");
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(WAIT, "■");
            ui.label("Signal to start");
            ui.colored_label(WORK, "■");
            ui.label("Processing");
        });
        field(ui, "Times in µs · bars show share of period")
            .on_hover_text("The driver covers the entire graph cycle.");
        if self.schedule.is_empty() {
            ui.label("Waiting for PipeWire cycles");
            return;
        }
        egui::ScrollArea::both()
            .id_salt("scheduling")
            .show(ui, |ui| {
                // Put the bar under the node name in a narrow tile so the
                // current wait and work times remain beside the node.
                let available = ui.available_width();
                let compact = available < 910.;
                // Keep wait/work pairs together when a fourth column fits.
                let numbers = if available >= 458. { 328. } else { 159. };
                let name_width = (available - numbers).clamp(116., 204.);
                let wait_x = if compact {
                    name_width
                } else {
                    available - 586.
                };
                // Only draw complete columns. Hover keeps the entire row accessible.
                let width = available.max(wait_x + 159.);
                let visible = match width - wait_x {
                    space if space >= 585. => 6,
                    space if space >= 399. => 5,
                    space if space >= 328. => 4,
                    _ => 2,
                };
                let at = [
                    6.,
                    if compact { 6. } else { name_width },
                    wait_x,
                    wait_x + 78.,
                    wait_x + 159.,
                    wait_x + 243.,
                    wait_x + 328.,
                    wait_x + 399.,
                ];
                let font = FontId::monospace(12.);
                let text = ui.visuals().text_color();
                let dim = ui.visuals().weak_text_color();
                let (head, _) = ui.allocate_exact_size(vec2(width, 22.), Sense::hover());
                for (off, label) in at.iter().take(visible + 2).zip([
                    "Node",
                    if compact { "" } else { "Period used" },
                    "Wait",
                    "Work",
                    "Wait p99",
                    "Work p99",
                    "Xruns",
                    "State",
                ]) {
                    ui.painter().text(
                        head.left_center() + vec2(*off, 0.),
                        Align2::LEFT_CENTER,
                        label,
                        font.clone(),
                        dim,
                    );
                }
                let mut group = "";
                for row in self
                    .schedule
                    .iter()
                    .filter(|s| show_async || s.role != Role::Async)
                {
                    if group != row.driver {
                        group = &row.driver;
                        if row.role != Role::Driver {
                            ui.strong(self.driver_label(group));
                        }
                    }
                    let driver = row.role == Role::Driver;
                    let (rect, response) = ui.allocate_exact_size(
                        vec2(width, if compact { 34. } else { 25. }),
                        Sense::hover(),
                    );
                    let painter = ui.painter_at(rect);
                    if driver {
                        painter.rect_filled(rect, 3., ui.visuals().faint_bg_color);
                    }
                    let y = rect.center().y - if compact { 4. } else { 0. };
                    let x = |i: usize| rect.left() + at[i];
                    let name = if driver {
                        row.name.clone()
                    } else {
                        format!(
                            "   {}",
                            row.name.strip_prefix("Async · ").unwrap_or(&row.name)
                        )
                    };
                    paint_label(
                        &painter,
                        pos2(x(0), y),
                        name_width - 11.,
                        name,
                        FontId::proportional(13.),
                        if driver {
                            ui.visuals().strong_text_color()
                        } else {
                            text
                        },
                    );
                    let status = row.status_text();
                    let fmt = |n: Option<u64>| {
                        n.map(|v| format!("{:.2}", v as f64 / 1000.))
                            .unwrap_or("—".into())
                    };
                    let valid = row.status.is_empty();
                    let label = if driver && valid {
                        format!("Cycle #{}", row.cycle)
                    } else {
                        status
                    };
                    let last = row.last;
                    let values = [
                        fmt(last.filter(|_| !driver).map(|v| v.1)),
                        fmt(last.map(|v| v.2)),
                        fmt(row.wait_p99),
                        fmt(row.elapsed_p99),
                        row.xruns.to_string(),
                        label,
                    ];
                    for (i, value) in values.iter().take(visible).enumerate() {
                        let color = if i == 5 && !valid || i == 4 && row.xruns > 0 {
                            ui.visuals().warn_fg_color
                        } else if !valid && i < 2 {
                            dim
                        } else {
                            text
                        };
                        painter.text(
                            pos2(x(i + 2), y),
                            Align2::LEFT_CENTER,
                            value,
                            font.clone(),
                            color,
                        );
                    }
                    let w = x(2) - x(1) - 14.;
                    let (y, half) = if compact {
                        (rect.bottom() - 6., 3.)
                    } else {
                        (y, 5.)
                    };
                    let bar = |a: f32, b: f32| {
                        Rect::from_min_max(
                            pos2(x(1) + w * a, y - half),
                            pos2(x(1) + w * b, y + half),
                        )
                    };
                    painter.rect_filled(bar(0., 1.), 2., text.linear_multiply(0.09));
                    if valid && let Some((_, wait, work)) = last {
                        let fraction = |ns: u64| (ns as f32 / row.period.max(1) as f32).min(1.);
                        let total = wait.saturating_add(work);
                        if wait > 0 {
                            painter.rect_filled(bar(0., fraction(wait)), 1., WAIT);
                        }
                        painter.rect_filled(
                            bar(fraction(wait), fraction(total)),
                            1.,
                            if total > row.period {
                                ui.visuals().error_fg_color
                            } else {
                                WORK
                            },
                        );
                    }
                    response.on_hover_text(format!(
                        "{} · node {} · {} · #{}\nPeriod {:.3} µs · {}\n\
                     Wait p99 {} µs · Work p99 {} µs · Xruns {}\n\
                     Wait is signal to processing start. Work includes preemption.",
                        row.name,
                        row.node_id.unwrap_or_default(),
                        self.driver_label(group),
                        row.cycle,
                        row.period as f64 / 1000.,
                        row.status_text(),
                        values[2],
                        values[3],
                        values[4]
                    ));
                }
            });
    }
}
const WAIT: Color32 = Color32::from_rgb(151, 148, 180);
const WORK: Color32 = Color32::from_rgb(57, 149, 222);
// Paint after layout so hovering the last trace updates the first in the same pass.
#[derive(Default)]
struct HeatCrosshair {
    time: Option<u64>,
    plots: Vec<(Rect, Arc<HeatChart>)>,
}

impl HeatCrosshair {
    fn paint(self, ui: &Ui, seconds: usize) {
        let Some(time) = self.time else { return };
        let color = ui.visuals().strong_text_color();
        let p = ui.painter();
        for (area, chart) in self.plots {
            let h = &chart.map;
            let Some(c) = h.columns.get(h.columns.partition_point(|c| c.end <= time)) else {
                continue;
            };
            if time < c.start || h.seconds_ago(time) > seconds as f64 {
                continue;
            }
            let x = area.right() - (h.seconds_ago(time) as f32 / seconds as f32) * area.width();
            // Keep the guide legible on both light and dark palette stops.
            p.vline(
                x,
                area.y_range(),
                Stroke::new(2.5, Color32::from_black_alpha(130)),
            );
            p.extend(egui::Shape::dashed_line(
                &[pos2(x, area.top()), pos2(x, area.bottom())],
                Stroke::new(1.5, Color32::WHITE),
                3.,
                3.,
            ));
            let width = area.width() - 146.;
            if width > 90. {
                paint_label(
                    p,
                    pos2(area.left() + 146., area.top() - 19.),
                    width,
                    chart.cursor_summary(HeatRange {
                        start: c.start,
                        end: c.end,
                    }),
                    FontId::monospace(12.),
                    color,
                );
            }
        }
    }
}

impl HeatChart {
    #[allow(clippy::too_many_arguments)]
    fn show(
        self: &Arc<Self>,
        ui: &mut Ui,
        display: &Inspection,
        bin: super::BinWidth,
        height: f32,
        marker: Option<&super::FrameMarker>,
        tracing: bool,
        range: &mut Option<HeatRange>,
        crosshair: &mut HeatCrosshair,
    ) -> Option<(u64, u64, usize)> {
        let h = &self.map;
        let options = &display.heat;
        let seconds = options.seconds();
        let mut picked = None;
        let width = ui.available_width().min(ui.clip_rect().width());
        if width < 185. {
            return None;
        }
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click_and_drag());
        let side = if options.side && width > 520. {
            (width * 0.18).clamp(130., 226.)
        } else {
            0.
        };
        let bar_width = if width >= 300. { 80. } else { 54. };
        let margin = side + bar_width;
        let peak = h
            .columns
            .iter()
            .filter(|c| !c.is_gap())
            .flat_map(|c| c.counts(bin))
            .map(|(_, n)| n)
            .max()
            .unwrap_or_default();
        let scale = super::HeatScale::new(options, peak);
        let area = Rect::from_min_max(
            rect.min + vec2(62., 26.),
            rect.max - vec2(margin, if options.rate { 49. } else { 29. }),
        );
        if ui.is_rect_visible(rect) {
            crosshair.plots.push((area, Arc::clone(self)));
        }
        let p = ui.painter_at(rect);
        let x = |age: f64| area.right() - (age as f32 / seconds as f32) * area.width();
        let axis = self.axis(bin, options, display.hide_period);
        let y = |bin| area.top() + axis.edge(bin) as f32 * area.height();
        let font = FontId::monospace(12.);
        let text = ui.visuals().text_color();
        let dark = ui.visuals().dark_mode;
        let grid = Stroke::new(1., text.linear_multiply(0.15));
        p.rect_filled(area, 1., text.linear_multiply(0.04));
        p.text(
            pos2(area.left(), rect.top()),
            Align2::LEFT_TOP,
            if axis.logarithmic {
                "Latency · µs · log"
            } else {
                "Latency · µs"
            },
            font.clone(),
            text,
        );
        let right = rect.right() - bar_width;
        let bar = Rect::from_min_max(
            pos2(right + 10., area.top()),
            pos2(rect.right(), area.bottom()),
        );
        let title = if options.share {
            "%"
        } else if self.traced {
            "Calls"
        } else {
            "Frames"
        };
        p.text(
            pos2(bar.left(), rect.top()),
            Align2::LEFT_TOP,
            title,
            font.clone(),
            text,
        );
        crate::scalar_viewport::paint_colorbar(ui, bar, scale.palette, Some(scale.limits));
        if bar_width > 60. {
            for (frac, label) in scale.ticks((bar.height() / 26.) as usize) {
                if frac > 0. && frac < 1. {
                    let at = bar.bottom() - 16. - frac as f32 * (bar.height() - 32.);
                    p.hline(
                        bar.left() + 24.0..=bar.left() + 29.,
                        at,
                        Stroke::new(1., text),
                    );
                    p.text(
                        pos2(bar.left() + 31., at),
                        Align2::LEFT_CENTER,
                        label,
                        font.clone(),
                        text,
                    );
                }
            }
        }
        let base = rect.bottom() - 29.;
        let step = options.tick_step((area.width() / 56.) as usize);
        for age in 0..=seconds {
            let at = x(age as f64);
            let major = age % step == 0;
            if major || area.width() >= 480. {
                p.vline(
                    at,
                    base..=base + if major { 5. } else { 2. },
                    Stroke::new(1., text.linear_multiply(0.6)),
                );
            }
            if !major {
                continue;
            }
            p.vline(at, area.y_range(), grid);
            p.text(
                pos2(if age == 0 { at + 8. } else { at }, base + 8.),
                match age {
                    0 => Align2::RIGHT_TOP,
                    _ => Align2::CENTER_TOP,
                },
                if age == 0 {
                    "Latest".into()
                } else {
                    format!("-{age} s")
                },
                font.clone(),
                text,
            );
        }
        for (pos, label) in axis.ticks((area.height() / 29.) as usize) {
            let at = area.top() + pos as f32 * area.height();
            p.hline(area.x_range(), at, grid);
            p.text(
                pos2(area.left() - 7., at),
                Align2::RIGHT_CENTER,
                label,
                font.clone(),
                text,
            );
        }
        let mut cursor = None;
        let mut readout = if response.hover_pos().is_some_and(|pt| area.contains(pt)) {
            "No recorded interval here".to_owned()
        } else if width < 545. {
            "Hover for interval and bin counts".to_owned()
        } else if !tracing {
            "Drag to select a range · Enable Detailed tracing in Settings to inspect frames"
                .to_owned()
        } else {
            "Drag to select a time range · Click a populated cell to inspect traces".to_owned()
        };
        let mut totals = std::collections::BTreeMap::new();
        let rate_limit = self.rate_limit();
        let column_at = |px: f32| {
            let age = ((area.right() - px) / area.width()).clamp(0., 1.) as f64 * seconds as f64;
            let t = h.latest().saturating_sub((age * 1e9) as u64);
            h.columns.get(
                h.columns
                    .partition_point(|c| c.end <= t)
                    .min(h.columns.len().saturating_sub(1)),
            )
        };
        if response.dragged()
            && let (Some(a), Some(b)) =
                ui.input(|i| (i.pointer.press_origin(), i.pointer.interact_pos()))
            && area.contains(a)
            && let (Some(first), Some(last)) = (column_at(a.x), column_at(b.x))
        {
            *range = Some(HeatRange {
                start: first.start.min(last.start),
                end: first.end.max(last.end),
            });
        }

        if options.rate {
            p.text(
                pos2(area.left() - 7., base - 9.),
                Align2::RIGHT_CENTER,
                format!("{rate_limit:.0} Hz"),
                font.clone(),
                text,
            );
        }
        for (j, c) in h.columns.iter().enumerate() {
            let l = x(h.seconds_ago(c.start)).max(area.left());
            let r = x(h.seconds_ago(c.end));
            if r <= l {
                continue;
            }
            let gap = c.is_gap();
            if options.rate
                && let Some(hz) = self.rates[j]
            {
                p.rect_filled(
                    Rect::from_min_max(
                        pos2(l, base - 16. * (hz / rate_limit) as f32),
                        pos2(r, base),
                    ),
                    0.,
                    text.linear_multiply(0.46),
                );
            }
            let in_range = range.is_none_or(|sel| sel.includes(c.start, c.end));
            if gap {
                p.rect_filled(
                    Rect::from_min_max(pos2(l, area.top()), pos2(r, area.bottom())),
                    0.,
                    text.linear_multiply(0.08),
                );
            } else {
                for (i, n) in c.counts(bin) {
                    if side > 0. && in_range {
                        let total = totals.entry(i).or_insert(0u64);
                        *total = total.saturating_add(n);
                    }
                    p.rect_filled(
                        Rect::from_min_max(pos2(l, y(i + 1)), pos2(r, y(i))),
                        0.,
                        {
                            let [r, g, b] = scale.rgb(n, c.timed());
                            Color32::from_rgb(r, g, b)
                        }
                        .gamma_multiply(if in_range { 1. } else { 0.31 }),
                    );
                }
            }
            if options.events && (c.late > 0 || c.missing > 0 || c.overflow > 0) {
                p.hline(
                    l..=r,
                    area.top(),
                    Stroke::new(4., ui.visuals().error_fg_color),
                );
            }
            if let Some(pt) = response.hover_pos()
                && area.contains(pt)
                && (l..r).contains(&pt.x)
            {
                let index = axis.bin_at(((pt.y - area.top()) / area.height()) as f64);
                let count = c
                    .counts(bin)
                    .find(|&(i, _)| i == index)
                    .map_or(0, |(_, n)| n);
                if tracing && !gap && count > 0 {
                    response
                        .clone()
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if response.clicked() {
                        picked = Some((c.start, c.end, index));
                    }
                }
                // Center the guide on the visible part of the interval.
                let cutoff = h.latest().saturating_sub(seconds as u64 * 1_000_000_000);
                crosshair.time = Some(c.start.max(cutoff).midpoint(c.end));
                cursor = Some(pos2((l + r) * 0.5, (y(index) + y(index + 1)) * 0.5));
                let detail = if gap {
                    "Interval detail unavailable".into()
                } else {
                    format!(
                        "{} · {count} of {} {}",
                        axis.band(index, index),
                        c.timed(),
                        if self.traced { "calls" } else { "frames" }
                    )
                };
                readout = format!(
                    "{detail} · {:.2}–{:.2} s ago",
                    h.seconds_ago(c.end),
                    h.seconds_ago(c.start)
                );
                if options.rate
                    && let Some(rate) = self.rates[j]
                {
                    readout.push_str(&format!(" · {rate:.0} Hz"));
                }
                let mut info = String::new();
                for l in &self.lines {
                    if let Some(v) = l.values[j] {
                        info.push_str(&format!("{}  {v:.3} µs\n", l.name));
                    }
                }
                if !info.is_empty() && range.is_none() {
                    response.clone().on_hover_text(info);
                }
                let totals = format!(
                    "{} late · {} missing · {} overflow",
                    c.late, c.missing, c.overflow
                );
                if width >= 735. {
                    readout.push_str(" · ");
                    readout.push_str(&totals);
                } else {
                    response.clone().on_hover_text(totals);
                }
            }
        }
        for l in &self.lines {
            let mut previous: Option<f32> = None;
            for (c, v) in h.columns.iter().zip(&l.values) {
                let Some(us) = v else {
                    previous = None;
                    continue;
                };
                let a = x(h.seconds_ago(c.start)).max(area.left());
                let b = x(h.seconds_ago(c.end));
                let y = area.top() + axis.position(*us).clamp(0., 1.) as f32 * area.height();
                let stroke = Stroke::new(l.width * 0.75, l.color);
                if l.maximum {
                    p.circle_filled(pos2((a + b) * 0.5, y), l.width + 0.5, l.color);
                } else {
                    if let Some(prev) = previous {
                        p.vline(a, prev.min(y)..=prev.max(y), stroke);
                    }
                    p.hline(a..=b, y, stroke);
                    previous = Some(y);
                }
            }
        }
        if let Some(span) = *range {
            for time in [span.start, span.end] {
                p.vline(
                    x(h.seconds_ago(time)).max(area.left()),
                    area.y_range(),
                    Stroke::new(1.5, text),
                );
            }
            readout = format!(
                "{:.2}–{:.2} s ago   {}",
                h.seconds_ago(span.end),
                h.seconds_ago(span.start),
                self.summary(span)
            );
        }
        let mut highlighted = None;
        if side > 0. {
            let left = area.right() + 13.;
            let right = right - 5.;
            let counts = CountAxis::new(totals.values().copied().max().unwrap_or_default());
            let count_x = |n| left + (right - left) * counts.fraction(n) as f32;
            p.text(
                pos2(left, rect.top()),
                Align2::LEFT_TOP,
                if self.traced {
                    "Calls · log"
                } else {
                    "Frames · log"
                },
                font.clone(),
                text,
            );
            let mut previous = left - 2.;
            for n in counts.ticks() {
                let at = count_x(n);
                p.vline(at, area.y_range(), grid);
                let label = n.to_string();
                let w = label.len() as f32 * 7.5;
                let start = (at - w / 2.).min(right - w);
                if start >= previous {
                    p.text(
                        pos2(start, area.bottom() + 8.),
                        Align2::LEFT_TOP,
                        label,
                        font.clone(),
                        text,
                    );
                    previous = start + w + 4.;
                }
            }
            for (k, n) in totals {
                let bar = Rect::from_min_max(pos2(left, y(k + 1)), pos2(count_x(n), y(k)));
                let inset = (bar.height() * 0.1).min(0.6);
                p.rect_filled(
                    bar.shrink2(vec2(0., inset)),
                    0.,
                    Color32::from_rgb(77, 139, 221),
                );
                if response.hover_pos().is_some_and(|pos| bar.contains(pos)) {
                    highlighted = Some(bar.center().y);
                    if tracing {
                        response
                            .clone()
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                    }
                    if tracing
                        && response.clicked()
                        && let (Some(first), Some(last)) = (h.columns.front(), h.columns.back())
                    {
                        picked = Some((
                            range.map_or(first.start, |t| t.start),
                            range.map_or(last.end, |t| t.end),
                            k,
                        ));
                    }
                    readout = format!(
                        "{} · {} observations in visible intervals{}",
                        axis.band(k, k),
                        n,
                        if tracing { " · Click to inspect" } else { "" }
                    );
                }
            }
        }
        if !display.hide_period && !self.traced {
            let period = h.current.period as f64 / 1000.;
            let at = area.top() + axis.position(period) as f32 * area.height();
            let warning = if dark {
                Color32::from_rgb(255, 115, 111)
            } else {
                Color32::from_rgb(208, 52, 50)
            };
            p.extend(egui::Shape::dashed_line(
                &[pos2(area.left(), at), pos2(right - 5., at)],
                Stroke::new(1.5, warning),
                6.,
                4.,
            ));
            p.text(
                pos2(area.left() + 4., at - 3.),
                Align2::LEFT_BOTTOM,
                format!("{period} µs period"),
                font.clone(),
                warning,
            );
        }
        if let Some(mark) = marker {
            let age = h.seconds_ago(mark.received);
            if age <= seconds as f64 {
                let at = x(age);
                let gold = Color32::from_rgb(255, 202, 77);
                p.vline(at, area.y_range(), Stroke::new(3., Color32::BLACK));
                p.vline(at, area.y_range(), Stroke::new(1.5, gold));
                for &i in &mark.bins {
                    let point = pos2(at, y(i).midpoint(y(i + 1)));
                    p.circle_filled(point, 5., gold);
                    p.circle_stroke(point, 5., Stroke::new(1.5, Color32::BLACK));
                }
            }
        }
        if let Some(at) = highlighted.or_else(|| cursor.map(|point| point.y)) {
            p.extend(egui::Shape::dashed_line(
                &[pos2(area.left(), at), pos2(right - 5., at)],
                Stroke::new(1., text.linear_multiply(0.7)),
                3.,
                3.,
            ));
        }
        if let Some(point) = cursor {
            p.circle_stroke(point, 5., Stroke::new(1.5, text));
        }
        if h.columns.is_empty() || self.traced && !h.columns.iter().any(|c| c.timed() > 0) {
            p.text(
                area.center(),
                Align2::CENTER_CENTER,
                if self.traced {
                    "No matched calls · use Detailed tracing"
                } else {
                    "Waiting for next interval"
                },
                font,
                text,
            );
        }
        if display.selection.is_some() {
            if response.hovered() {
                response.on_hover_text(readout);
            }
        } else {
            field(ui, egui::RichText::new(&readout).monospace()).on_hover_text(
            "Red ticks mark late, missing or out-of-range frames. Shaded gaps lack timing detail.",
        );
        }
        picked
    }
}
