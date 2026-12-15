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
    pub(super) fn analysis_settings(&mut self, ui: &mut egui::Ui, spec: &TimeSeriesView) {
        Section::new("Analysis")
            .keywords("statistics mean standard deviation RMS cursor link export CSV")
            .show(ui, |ui| {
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
                    ui.data_mut(|d| {
                        d.insert_temp(cursor_id(chart.panel.source), chart.cursor_timestamp())
                    });
                }
                for (label, value) in chart.statistics() {
                    ui.label(label);
                    ui.monospace(value);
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
            });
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

    /// Population statistics for visible channels in the trailing source-time window.
    pub fn statistics(&self) -> Vec<(String, String)> {
        let Some(plot) = self.panel.measurement_plot(self.spec) else {
            return vec![];
        };
        let point = self.panel.cursor();
        let mut rows = vec![];
        if let Some(p) = point {
            rows.push(("Cursor (ns)".into(), p.timestamp_ns.to_string()));
        }
        for (i, label) in self.columns() {
            let (mut mean, mut sum, mut low, mut high) = (0., 0., f64::INFINITY, f64::NEG_INFINITY);
            let n = plot.points().len();
            for (k, (_, values)) in plot.points().enumerate() {
                let x = values[i];
                let delta = x - mean;
                mean += delta / (k + 1) as f64;
                sum += delta * (x - mean);
                low = low.min(x);
                high = high.max(x);
            }
            if n == 0 {
                continue;
            }
            let sd = (sum / n as f64).sqrt();
            let rms = sd.hypot(mean);
            let sample = point
                .map(|p| format!("At cursor {} · ", p.values[i]))
                .unwrap_or_default();
            rows.push((label,format!("{sample}n {n} · mean {mean:.5e} · σ {sd:.5e} · RMS {rms:.5e} · min {low:.5e} · max {high:.5e}")));
        }
        rows
    }

    pub fn history_csv(&self) -> Option<String> {
        let plot = self.panel.measurement_plot(self.spec)?;
        let columns = self.columns();
        if columns.is_empty() {
            return None;
        }
        let mut csv = String::from("timestamp_ns,elapsed_s");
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
            for (i, _) in &columns {
                write!(csv, ",{}", point.values[*i]).ok()?;
            }
            csv.push('\n');
        }
        Some(csv)
    }
}
