//! Inspection of admitted samples. Cursor alignment uses source timestamps, never arrival time.
use super::*;
use std::fmt::Write as _;

impl TimeSeriesPanel {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.last_progress
            .map(|t| t + crate::view_panel::health::IDLE)
    }
    pub(in crate::view_panel) fn expire_history(&mut self, now: Instant) -> bool {
        if !self.stale && self.deadline().is_some_and(|d| now >= d) {
            self.stale = true;
            return true;
        }
        false
    }

    pub(super) fn cursor(&self) -> Option<&Measurement> {
        let target = self.cursor_ns?;
        let start = self.time_bounds()[0];
        let mut points = self.visible_history(start);
        if target < points.next()?.timestamp_ns || target > self.history.back()?.timestamp_ns {
            return None;
        }
        let i = self.history.partition_point(|p| p.timestamp_ns < target);
        let next = self.history.get(i)?;
        Some(
            i.checked_sub(1)
                .and_then(|j| self.history.get(j))
                .filter(|p| {
                    p.elapsed_seconds >= start
                        && p.timestamp_ns.abs_diff(target) <= next.timestamp_ns.abs_diff(target)
                })
                .unwrap_or(next),
        )
    }
    pub(super) fn inspection_toolbar(&mut self, ui: &mut egui::Ui, spec: &TimeSeriesView) {
        let mut summary = self.coverage(false);
        if self.presentation.graph != AnalysisGraph::default() {
            summary.push_str(" · ");
            summary.push_str(&self.presentation.graph.description());
        }
        let (readout, _) = egui::Sides::new().shrink_left().truncate().show(
            ui,
            |ui| ui.label(egui::RichText::new(summary).monospace().weak()),
            |ui| {
                let size = ui.spacing().icon_width;
                let arrow = egui::Atom::paint(egui::vec2(size * 0.7, size * 0.45), |ui, args| {
                    ui.painter().add(egui::Shape::rotated_triangle(
                        args.rect,
                        0.0,
                        ui.visuals().text_color(),
                    ));
                });
                egui::containers::menu::MenuButton::new(("Inspect", arrow))
                    .ui(ui, |ui| self.inspect_menu(ui, spec));
            },
        );
        readout.on_hover_ui(|ui| {
            ui.label(self.coverage(true));
            ui.weak("Missing counts refer to source sequence numbers. Acquisition skips use the device counter when supplied. Neither identifies where a loss occurred.");
        });
    }

    fn inspect_menu(&mut self, ui: &mut egui::Ui, spec: &TimeSeriesView) {
        let mut chart = ChartSettings { panel: self, spec };
        let mut changed = ui
            .checkbox(
                &mut chart.panel.presentation.link_cursor,
                "Link cursor by source timestamp",
            )
            .changed();
        let mut age = chart.cursor_age().unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            ui.label("Seconds before latest");
            if ui
                .add(
                    egui::DragValue::new(&mut age)
                        .speed(0.001)
                        .range(0.0..=chart.presentation().time_window_seconds),
                )
                .accessible_name("Seconds before latest")
                .changed()
            {
                match chart.set_cursor(Some(age)) {
                    Ok(()) => changed = true,
                    Err(error) => {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                }
            }
            if ui.button("Clear cursor").clicked() {
                changed = chart.set_cursor(None).is_ok();
            }
        });
        if changed && chart.presentation().link_cursor {
            ui.data_mut(|d| d.insert_temp(cursor_id(chart.panel.source), chart.cursor_timestamp()));
        }

        if ui
            .add_enabled(
                crate::export::available(ui.ctx())
                    && chart.panel.measurement_plot(spec).is_some()
                    && !chart.columns().is_empty(),
                egui::Button::new("Export window CSV…"),
            )
            .clicked()
            && let Some(csv) = chart.history_csv()
        {
            crate::export::queue_history(ui.ctx(), csv);
        }
        crate::export::show_status(ui);
    }
}

pub(super) fn cursor_id(source: Option<NodeIdentity>) -> egui::Id {
    egui::Id::unique("linked-source-time-ns").with(source.map(|s| s.connection_generation))
}

impl ChartSettings<'_> {
    pub fn link_cursor(&mut self, enabled: bool) {
        self.panel.presentation.link_cursor = enabled;
    }
    pub fn cursor_timestamp(&self) -> Option<i64> {
        self.panel.cursor_ns
    }
    pub fn follow_cursor(&mut self, t: Option<i64>) {
        if self.presentation().link_cursor {
            self.panel.cursor_ns = t;
        }
    }
    pub fn cursor_age(&self) -> Option<f64> {
        Some(
            (self.panel.history.back()?.timestamp_ns - self.panel.cursor()?.timestamp_ns) as f64
                * 1e-9,
        )
    }
    pub fn set_cursor(&mut self, seconds: Option<f64>) -> Result<(), String> {
        let Some(seconds) = seconds else {
            self.panel.cursor_ns = None;
            return Ok(());
        };
        let Some(last) = self.panel.history.back() else {
            return Err("Waiting for history".into());
        };
        if !seconds.is_finite() || !(0.0..=86400.).contains(&seconds) {
            return Err("Enter seconds before latest".into());
        }
        let old = self.panel.cursor_ns;
        self.panel.cursor_ns = Some(
            last.timestamp_ns
                .checked_sub((seconds * 1e9).round() as i64)
                .ok_or("Outside retained window")?,
        );
        let Some(point) = self.panel.cursor() else {
            self.panel.cursor_ns = old;
            return Err("Outside retained window".into());
        };
        self.panel.cursor_ns = Some(point.timestamp_ns);
        Ok(())
    }

    fn columns(&self) -> Vec<(usize, String)> {
        if let Some(axes) = self.panel.axes(self.spec) {
            let Some([x, y]) = self.panel.xy_indices(self.spec, axes) else {
                return vec![];
            };
            return vec![
                (x, format!("{} ({})", axes.x_axis_title, axes.x_units)),
                (y, format!("{} ({})", axes.y_axis_title, axes.y_units)),
            ];
        }
        self.channels()
            .iter()
            .zip(&self.presentation().selected_channels)
            .enumerate()
            .filter(|(_, (_, show))| **show)
            .map(|(i, (c, _))| {
                (
                    i,
                    format!(
                        "{} ({})",
                        c.title,
                        self.panel.channel_units(c.index, self.spec)
                    ),
                )
            })
            .collect()
    }

    pub fn coverage(&self) -> String {
        self.panel.coverage(true)
    }

    pub fn history_csv(&self) -> Option<String> {
        let plot = self.panel.measurement_plot(self.spec)?;
        let columns = self.columns();
        if columns.is_empty() {
            return None;
        }
        let mut csv = String::from("timestamp_ns,elapsed_s");
        let identity = self.panel.epoch;
        if identity.is_some() {
            csv.push_str(",source_sequence,acquisition_domain,acquisition_generation,acquisition_sequence,gap");
        }
        for (_, label) in &columns {
            let prefix = if label.trim_start().starts_with(['=', '+', '-', '@']) {
                "'"
            } else {
                ""
            };
            write!(csv, ",\"{prefix}{}\"", label.replace('"', "\"\"")).ok()?;
        }
        csv.push('\n');
        for point in self.panel.visible_history(plot.time_bounds[0]) {
            write!(csv, "{},{}", point.timestamp_ns, point.elapsed_seconds).ok()?;
            if let Some(epoch) = identity {
                write!(csv, ",{}", point.sequence).ok()?;
                if let Some(acquisition) = point.provenance.acquisition {
                    write!(
                        csv,
                        ",{:032x},{},{acquisition}",
                        u128::from_be_bytes(epoch.domain),
                        epoch.generation
                    )
                    .ok()?;
                } else {
                    csv.push_str(",,,");
                }
                write!(csv, ",{}", u8::from(point.gap)).ok()?;
            }
            for (i, _) in &columns {
                write!(csv, ",{}", point.values[*i]).ok()?;
            }
            csv.push('\n');
        }
        Some(csv)
    }
}

/// Population statistics of observed values, in their source units.
#[derive(Debug, PartialEq)]
pub struct Statistics {
    pub channel: String,
    pub count: usize,
    pub cursor: Option<f64>,
    pub mean: f64,
    pub sd: f64,
    pub rms: f64,
    pub low: f64,
    pub high: f64,
}
impl Statistics {
    pub const HEADERS: [&'static str; 8] =
        ["Channel", "n", "Mean", "σ", "RMS", "Min", "Max", "Cursor"];
    pub fn cell(&self, i: usize) -> String {
        let number = |x: f64| format!("{x:.5e}");
        match i {
            0 => self.channel.clone(),
            1 => self.count.to_string(),
            2 => number(self.mean),
            3 => number(self.sd),
            4 => number(self.rms),
            5 => number(self.low),
            6 => number(self.high),
            _ => self.cursor.map_or_else(|| "—".into(), number),
        }
    }
}
impl super::super::ViewPanel {
    /// Observed span, requested span and discontinuities for either renderer.
    pub fn history_coverage(&self) -> Option<String> {
        let super::super::ViewState::TimeSeries { panel, .. } = &self.state else {
            return None;
        };
        (!panel.history.is_empty()).then(|| panel.coverage(false))
    }

    /// A statistics panel shares the chart source and processing path.
    pub fn analysis_rows(&self) -> Option<Vec<Statistics>> {
        let super::super::ViewState::TimeSeries { panel, spec } = &self.state else {
            return None;
        };
        (panel.presentation.runtime == Some(ChartKind::Analysis) && !panel.history.is_empty())
            .then(|| panel.statistics(spec))
    }
}
impl TimeSeriesPanel {
    fn coverage(&self, details: bool) -> String {
        let [start, _] = self.time_bounds();
        let mut p = self.visible_history(start);
        let Some(first) = p.next() else {
            return "No samples".into();
        };
        let span = self.history.back().unwrap().elapsed_seconds - first.elapsed_seconds;
        // Ignore the break leading into the window. A flagged break can
        // have consecutive sequence numbers, while one skip can span many.
        let observed = p.len() + 1;
        let mut gaps = 0;
        let mut missing = 0_u64;
        let mut longest = 0;
        let mut previous = first;
        let mut pauses = 0;
        let mut flags = 0;
        let mut acquisition_skips = 0u64;
        let mut acquisition_repeats = 0;
        let mut acquisition_pairs = 0;
        for point in p {
            if point.gap {
                gaps += 1;
                if details {
                    flags += usize::from(point.provenance.discontinuity);
                    if point.provenance.paused {
                        pauses += 1;
                    } else {
                        let skipped = point
                            .sequence
                            .saturating_sub(previous.sequence)
                            .saturating_sub(1);
                        missing += skipped;
                        longest = longest.max(skipped);
                    }
                }
            }
            if details
                && !point.provenance.paused
                && let Some((a, b)) = previous
                    .provenance
                    .acquisition
                    .zip(point.provenance.acquisition)
            {
                acquisition_pairs += 1;
                acquisition_skips =
                    acquisition_skips.saturating_add(b.saturating_sub(a).saturating_sub(1));
                acquisition_repeats += usize::from(b <= a);
            }
            previous = point;
        }
        if !details {
            // Size the field from the configured window, including rounding.
            // At most 65,536 retained samples can contribute gaps.
            let window = self.presentation.time_window_seconds;
            let width = format!("{window:.3}").len();
            return format!("{span:width$.3} / {window} s · gaps {gaps:5}");
        }
        let mut label = format!(
            "{span:.3} / {} s · {gaps} gap{}",
            self.presentation.time_window_seconds,
            if gaps == 1 { "" } else { "s" }
        );
        if pauses > 0 {
            let _ = write!(label, " · pauses {pauses}");
        }
        if flags > 0 {
            let _ = write!(label, " · flags {flags}");
        }
        if acquisition_pairs > 0 {
            let _ = write!(label, " · acquisition skips {acquisition_skips}");
            if acquisition_repeats > 0 {
                let _ = write!(label, " · repeated or reversed {acquisition_repeats}");
            }
        }
        if gaps > 0 {
            let _ = write!(label, " · {observed} observed · {missing} missing");
            if longest > 0 {
                let _ = write!(label, " · longest skip {longest}");
            }
        }
        label
    }

    pub(super) fn statistics(&self, spec: &TimeSeriesView) -> Vec<Statistics> {
        let cursor = self.cursor();
        let samples = self.visible_history(self.time_bounds()[0]);
        let count = samples.len();
        if count == 0 {
            return vec![];
        }
        self.channels(spec)
            .iter()
            .zip(&self.presentation.selected_channels)
            .enumerate()
            .filter(|(_, (_, show))| **show)
            .map(|(i, (channel, _))| {
                let (mut mean, mut sum, mut low, mut high) =
                    (0., 0., f64::INFINITY, f64::NEG_INFINITY);
                for (k, p) in samples.clone().enumerate() {
                    let x = p.values[i];
                    let delta = x - mean;
                    mean += delta / (k + 1) as f64;
                    sum += delta * (x - mean);
                    low = low.min(x);
                    high = high.max(x);
                }
                let sd = (sum / count as f64).sqrt();
                Statistics {
                    channel: format!(
                        "{} ({})",
                        channel.title,
                        crate::units::compact_units(self.channel_units(channel.index, spec))
                    ),
                    count,
                    cursor: cursor.map(|p| p.values[i]),
                    mean,
                    sd,
                    rms: sd.hypot(mean),
                    low,
                    high,
                }
            })
            .collect()
    }
    pub(super) fn draw_statistics(&self, ui: &mut egui::Ui, spec: &TimeSeriesView, id: egui::Id) {
        let rows = self.statistics(spec);
        if rows.is_empty() {
            ui.weak("Select channels in Settings");
            return;
        }
        let transpose = ui.available_width() < 980.;
        let (count, widths) = if transpose {
            let channel_width = ((ui.available_width() - 96.) / rows.len() as f32)
                .clamp(142., 360.)
                .floor();
            (
                Statistics::HEADERS.len() - 1,
                std::iter::once(82.)
                    .chain(std::iter::repeat_n(channel_width, rows.len()))
                    .collect(),
            )
        } else {
            (
                rows.len(),
                vec![230., 64., 112., 112., 112., 112., 112., 112.],
            )
        };
        egui_table::Table::new()
            .id_salt(id.with(("statistics", transpose)))
            .num_sticky_cols(1)
            .num_rows(count as u64)
            .columns(
                widths
                    .into_iter()
                    .map(|width| egui_table::Column::new(width).range(width..=f32::INFINITY))
                    .collect::<Vec<_>>(),
            )
            .headers([egui_table::HeaderRow::new(26.)])
            .show(ui, &mut Table { rows, transpose });
    }
}

struct Table {
    rows: Vec<Statistics>,
    transpose: bool,
}

impl egui_table::TableDelegate for Table {
    fn header_cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::HeaderCellInfo) {
        let column = cell.group_index;
        let label = if !self.transpose {
            Statistics::HEADERS[column]
        } else if column == 0 {
            "Metric"
        } else {
            &self.rows[column - 1].channel
        };
        ui.add(egui::Label::new(egui::RichText::new(label).strong()).truncate())
            .on_hover_text(label);
    }
    fn default_row_height(&self) -> f32 {
        26.
    }
    fn cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::CellInfo) {
        let row = cell.row_nr as usize;
        let column = cell.col_nr;
        let text = if !self.transpose {
            self.rows[row].cell(column)
        } else if column == 0 {
            Statistics::HEADERS[row + 1].to_owned()
        } else {
            self.rows[column - 1].cell(row + 1)
        };
        ui.add(egui::Label::new(egui::RichText::new(&text).monospace()).truncate())
            .on_hover_text(text);
    }
}
