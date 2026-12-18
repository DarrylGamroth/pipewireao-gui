//! Presentation of spectra computed by the observation graph. The UI never
//! estimates power from its independently paced, potentially sparse history.

use super::*;
use std::fmt::Write;

const HEADER: usize = 8;
// The graph publishes a packet per input sample, even between FFT hops.
// Source time can run much slower than wall time in the CPU simulator.
const STALE_AFTER: Duration = Duration::from_secs(3);

/// Local view controls. The graph owns acquisition, windowing and averaging.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SpectrumSettings {
    pub minimum_hz: f64,
    /// Zero follows the Nyquist frequency advertised by the producer.
    pub maximum_hz: f64,
    pub log_frequency: bool,
    pub log_density: bool,
    pub amplitude: bool,
    pub peaks: bool,
}

impl Default for SpectrumSettings {
    fn default() -> Self {
        Self {
            minimum_hz: 0.,
            maximum_hz: 0.,
            log_frequency: false,
            log_density: true,
            amplitude: false,
            peaks: true,
        }
    }
}

type SpectrumToggle = (&'static str, fn(&mut SpectrumSettings) -> &mut bool);
impl SpectrumSettings {
    pub fn valid(self) -> bool {
        self.minimum_hz.is_finite()
            && self.minimum_hz >= 0.
            && self.maximum_hz.is_finite()
            && (self.maximum_hz == 0. || self.maximum_hz > self.minimum_hz)
    }

    pub const TOGGLES: [SpectrumToggle; 4] = [
        ("Log frequency", |s| &mut s.log_frequency),
        ("Log density", |s| &mut s.log_density),
        ("Amplitude density", |s| &mut s.amplitude),
        ("Show peaks", |s| &mut s.peaks),
    ];
    pub const LIMITS: [&'static str; 2] = ["Minimum (Hz)", "Maximum (Hz, 0 = auto)"];
}

/// A single owned graph product. Retain no history of the repeated FFT bins.
#[derive(Clone)]
pub(super) struct Spectrum {
    frame: NdArrayFrameSnapshot,
    expires_at: Option<Instant>,
    rate: f64,
    n: usize,
    target: usize,
    used: usize,
    collected: usize,
    gaps: u64,
}

impl Spectrum {
    pub(super) fn decode(
        frame: &NdArrayFrameSnapshot,
        count: usize,
        spec: &TimeSeriesView,
    ) -> Result<Self, String> {
        if frame.native_rank != 1
            || frame.element_type != NdArrayElementType::F64Le
            || frame.native_shape.as_slice() != [count as u32]
            || count < HEADER
        {
            return Err("Spectrum requires a Float64 vector with a Welch header".into());
        }
        let integer = |index, max: usize| {
            let value = frame.value(index);
            if value >= 0. && value <= max as f64 && value.fract() == 0. {
                Ok(value as usize)
            } else {
                Err("Invalid spectrum header")
            }
        };
        let rate = frame.value(0);
        let n = integer(1, 65536)?;
        let hop = integer(2, n)?;
        let target = integer(3, 256)?;
        let used = integer(4, target)?;
        let collected = integer(5, n)?;
        let gaps = frame.value(6);
        let extent = integer(7, count)?;
        if !rate.is_finite()
            || rate / n as f64 <= 0.
            || n < 4
            || !n.is_multiple_of(2)
            || hop != n / 2
            || target == 0
            || extent == 0
            || !gaps.is_finite()
            || !(0.0..=9_007_199_254_740_992.0).contains(&gaps)
            || gaps.fract() != 0.
            || (used == 0 && collected == n)
            || (used > 0 && collected < hop)
            || extent.checked_mul(n / 2 + 1) != Some(count - HEADER)
            || spec.channels.iter().any(|c| c.index >= extent)
        {
            return Err("Invalid spectrum size, channel or estimator metadata".into());
        }
        if (HEADER..count).any(|i| {
            let v = frame.value(i);
            !v.is_finite() || v < 0. || (used == 0 && v != 0.)
        }) {
            return Err("Invalid spectrum density".into());
        }
        Ok(Self {
            frame: frame.clone(),
            expires_at: Some(Instant::now() + STALE_AFTER),
            rate,
            n,
            target,
            used,
            collected,
            gaps: gaps as u64,
        })
    }

    pub(super) fn same_sample(&self, frame: &NdArrayFrameSnapshot) -> bool {
        // Prefer the physical identity when available. Some bridges can
        // republish one acquisition under successive transport headers.
        if self.frame.acquisition.is_some() || frame.acquisition.is_some() {
            return self.frame.acquisition == frame.acquisition;
        }
        self.frame
            .header
            .zip(frame.header)
            .is_some_and(|(last, next)| {
                last.sequence == next.sequence
                    && last.timestamp_nanoseconds == next.timestamp_nanoseconds
            })
    }

    fn stale_at(&self, now: Instant) -> bool {
        self.expires_at.is_none_or(|expiry| now >= expiry)
    }

    fn step(&self) -> f64 {
        self.rate / self.n as f64
    }
    fn density(&self, channel: usize, bin: usize) -> f64 {
        self.frame.value(HEADER + channel * (self.n / 2 + 1) + bin)
    }
    fn caption(&self) -> String {
        let progress = if self.used == 0 {
            format!("Collecting {}/{} samples", self.collected, self.n)
        } else {
            format!("{}/{} averages", self.used, self.target)
        };
        format!("{progress} · Δf {:.3} Hz · {} gaps", self.step(), self.gaps)
    }
}

/// A trace in plot coordinates. Summary values always refer to linear power.
pub struct SpectrumTrace {
    pub index: usize,
    pub summary: String,
    pub points: Vec<(f64, f64)>,
    pub peak: Option<(f64, f64)>,
}

/// Identical plot coordinates, summary and labels for all three renderers.
pub struct SpectrumPlot {
    pub caption: String,
    pub traces: Vec<SpectrumTrace>,
    pub y_title: String,
    pub logarithmic: [bool; 2],
    /// Display all selected frequencies, including bins with zero power.
    pub frequency_bounds: [f64; 2],
    /// Avoid interpolating a line across bins omitted on a logarithmic axis.
    pub scatter: bool,
}

pub fn spectrum_tick(value: f64, logarithmic: bool) -> String {
    let value = if logarithmic {
        10f64.powf(value)
    } else {
        value
    };
    if value != 0. && !(0.001..1e5).contains(&value.abs()) {
        format!("{value:.1e}")
    } else {
        egui::emath::format_with_decimals_in_range(value, 0..=4)
    }
}

impl Spectrum {
    fn plot(
        &self,
        spec: &TimeSeriesView,
        selected: &[bool],
        options: SpectrumSettings,
    ) -> SpectrumPlot {
        // A stable nm scale keeps optical spectra comparable across panels
        // as the selected band and instantaneous vibration level change.
        let display_unit =
            DisplayUnit::for_range(&spec.units, if spec.units == "m OPD" { 1e-9 } else { 0. });
        let unit = display_unit.label();
        let scale = display_unit.factor();
        let mut result = SpectrumPlot {
            caption: self.caption(),
            traces: Vec::new(),
            y_title: if options.amplitude {
                format!("ASD ({unit}/√Hz)")
            } else {
                format!("PSD ({unit})²/Hz")
            },
            logarithmic: [options.log_frequency, options.log_density],
            frequency_bounds: [0., 1.],
            scatter: false,
        };
        if self.used == 0 {
            return result;
        }
        let df = self.step();
        let first = (options.minimum_hz / df).ceil() as usize;
        let last = if options.maximum_hz == 0. {
            self.n / 2
        } else {
            ((options.maximum_hz / df).floor() as usize).min(self.n / 2)
        };
        if first > last || (options.log_frequency && last == 0) {
            result.caption = "No frequency bins in this band".into();
            return result;
        }
        let x = |bin: usize| {
            let f = bin as f64 * df;
            if options.log_frequency { f.log10() } else { f }
        };
        let start = first.max(usize::from(options.log_frequency));
        result.frequency_bounds = [x(start), x(last)];
        for (index, channel) in spec
            .channels
            .iter()
            .enumerate()
            .filter(|(i, _)| selected[*i])
        {
            let psd = |bin| self.density(channel.index, bin) * scale * scale;
            let sum = (first..=last).map(psd).sum::<f64>();
            let rms = (sum * df).sqrt();
            if !rms.is_finite() {
                result.traces.clear();
                result.caption = "Spectrum outside display range".into();
                return result;
            }
            let mut summary = format!("{} · {rms:.3} {unit} RMS", channel.title);
            let ordinate = |power: f64| {
                if options.amplitude {
                    power.sqrt()
                } else {
                    power
                }
            };
            let display = |power: f64| {
                let y = ordinate(power);
                if options.log_density { y.log10() } else { y }
            };
            let peak = options
                .peaks
                .then(|| {
                    (first.max(1)..=last)
                        .max_by(|&a, &b| psd(a).total_cmp(&psd(b)))
                        .filter(|&bin| psd(bin) > 0.)
                })
                .flatten()
                .map(|bin| {
                    let _ = write!(summary, " · Peak {:.2} Hz", bin as f64 * df);
                    (x(bin), display(psd(bin)))
                });
            let points: Vec<_> = (start..=last)
                .filter_map(|bin| {
                    let y = display(psd(bin));
                    y.is_finite().then(|| (x(bin), y))
                })
                .collect();
            result.scatter |= points.len() != last + 1 - start || points.len() == 1;
            result.traces.push(SpectrumTrace {
                index,
                summary,
                points,
                peak,
            });
        }
        if result.traces.is_empty() {
            result.caption = "Select a spectrum channel".into();
        } else if result.traces.iter().all(|t| t.points.is_empty()) {
            result.caption = "No positive power on log scale".into();
        }
        result
    }

    fn csv(&self, spec: &TimeSeriesView) -> String {
        let mut text = String::from("frequency_hz");
        for channel in &spec.channels {
            let label = format!("{} PSD ({})²/Hz", channel.title, spec.units).replace('"', "\"\"");
            let _ = write!(text, ",\"{label}\"");
        }
        text.push('\n');
        for bin in 0..=self.n / 2 {
            let _ = write!(text, "{}", bin as f64 * self.step());
            for channel in &spec.channels {
                let _ = write!(text, ",{}", self.density(channel.index, bin));
            }
            text.push('\n');
        }
        text
    }
}
impl TimeSeriesPanel {
    pub(super) fn spectrum_deadline(&self) -> Option<Instant> {
        self.spectrum.as_ref()?.expires_at
    }

    pub(in crate::view_panel) fn expire_spectrum(&mut self, now: Instant) -> bool {
        if let Some(s) = &mut self.spectrum
            && s.expires_at.is_some()
            && s.stale_at(now)
        {
            s.expires_at = None;
            return true;
        }
        false
    }

    pub(super) fn spectrum_stale(&self) -> bool {
        self.spectrum
            .as_ref()
            .is_some_and(|s| s.stale_at(Instant::now()))
    }

    fn displayed_spectrum(&self) -> Option<&Spectrum> {
        if self.awaiting_resume {
            return None;
        }
        self.frozen_spectrum.as_ref().or_else(|| {
            self.spectrum
                .as_ref()
                .filter(|s| !s.stale_at(Instant::now()))
        })
    }

    // Keep receiving live packets during a freeze so resuming cannot give
    // the last cached packet a new lifetime. Sample bytes are shared.
    pub(super) fn toggle_spectrum_freeze(&mut self) {
        if self.frozen_spectrum.take().is_none() {
            self.frozen_spectrum = self.displayed_spectrum().cloned();
        }
    }

    fn exportable_spectrum(&self) -> Option<&Spectrum> {
        self.displayed_spectrum().filter(|s| s.used > 0)
    }

    pub(in crate::view_panel) fn spectrum_plot(
        &self,
        spec: &TimeSeriesView,
    ) -> Option<SpectrumPlot> {
        let mut plot = self.displayed_spectrum()?.plot(
            spec,
            &self.presentation.selected_channels,
            self.presentation.spectrum?,
        );
        if self.frozen_spectrum.is_some() {
            if self.spectrum_stale() {
                plot.caption = format!("Frozen · {DATA_STALE} · {}", plot.caption);
            } else {
                plot.caption = format!("Frozen · {}", plot.caption);
            }
        }
        Some(plot)
    }

    pub(super) fn draw_spectrum(
        &self,
        ui: &mut egui::Ui,
        spec: &TimeSeriesView,
        panel_id: egui::Id,
    ) {
        let Some(data) = self.spectrum_plot(spec) else {
            let status = self.status();
            ui.colored_label(
                crate::view_panel::layout::data_status_color(ui, status),
                status,
            );
            return;
        };
        if self.spectrum_stale() {
            ui.colored_label(ui.visuals().warn_fg_color, &data.caption);
        } else {
            ui.weak(&data.caption);
        }
        let [log_x, log_y] = data.logarithmic;
        ui.horizontal_wrapped(|ui| {
            for trace in &data.traces {
                ui.colored_label(channel_color(trace.index), &trace.summary);
            }
        });
        if data.traces.iter().all(|trace| trace.points.is_empty()) {
            return;
        }
        egui_plot::Plot::new(panel_id.with("spectrum"))
            .id(panel_id.with(("spectrum", log_x, log_y, &data.y_title)))
            .include_x(data.frequency_bounds[0])
            .include_x(data.frequency_bounds[1])
            .x_axis_label("Frequency (Hz)")
            .y_axis_label(&data.y_title)
            .allow_scroll(false)
            .allow_drag(false)
            .allow_zoom(false)
            .allow_boxed_zoom(false)
            .x_axis_formatter(move |mark, _| spectrum_tick(mark.value, log_x))
            .y_axis_formatter(move |mark, _| spectrum_tick(mark.value, log_y))
            .label_formatter(move |position| {
                let point = match position {
                    egui_plot::HoverPosition::NearDataPoint { position, .. }
                    | egui_plot::HoverPosition::Elsewhere { position } => position,
                };
                Some(format!(
                    "{} Hz · {}",
                    spectrum_tick(point.x, log_x),
                    spectrum_tick(point.y, log_y)
                ))
            })
            .show(ui, |plot| {
                for trace in data.traces {
                    let color = channel_color(trace.index);
                    let title = &spec.channels[trace.index].title;
                    let points = trace
                        .points
                        .into_iter()
                        .map(|(x, y)| [x, y])
                        .collect::<Vec<_>>();
                    if data.scatter {
                        plot.points(
                            egui_plot::Points::new(title, points)
                                .radius(2.)
                                .color(color),
                        );
                    } else {
                        plot.line(egui_plot::Line::new(title, points).color(color));
                    }
                    if let Some((x, y)) = trace.peak {
                        plot.points(
                            egui_plot::Points::new("", vec![[x, y]])
                                .radius(4.)
                                .color(color)
                                .allow_hover(false),
                        );
                    }
                }
            });
    }

    pub(super) fn spectrum_settings(&mut self, ui: &mut egui::Ui, spec: &TimeSeriesView) {
        Section::new("Spectrum")
            .keywords("Minimum Maximum Hz frequency log density amplitude peaks freeze reset RMS")
            .default_open(true)
            .show(ui, |ui| {
                let mut frozen = self.frozen_spectrum.is_some();
                let can_freeze = self.displayed_spectrum().is_some() || frozen;
                let settings = self.presentation.spectrum.as_mut().unwrap();
                show_settings_grid(ui, &spec.id, |ui| {
                    for (index, label) in SpectrumSettings::LIMITS.into_iter().enumerate() {
                        let label = ui.label(label);
                        let mut value = [settings.minimum_hz, settings.maximum_hz][index];
                        if ui
                            .add(
                                egui::DragValue::new(&mut value)
                                    .range(0.0..=f64::MAX)
                                    .speed(0.1),
                            )
                            .labelled_by(label.id)
                            .changed()
                            && !settings.set_limit(index, value)
                        {
                            ui.end_row();
                            ui.colored_label(
                                ui.visuals().warn_fg_color,
                                "Maximum must exceed minimum or be zero",
                            );
                        }
                        ui.end_row();
                    }
                    for (label, toggle) in SpectrumSettings::TOGGLES {
                        settings_checkbox(ui, toggle(settings), label);
                    }
                    settings_checkbox_enabled(ui, can_freeze, &mut frozen, "Freeze spectrum");
                });
                if frozen != self.frozen_spectrum.is_some() {
                    self.toggle_spectrum_freeze();
                }
                if ui.button("Reset display").clicked() {
                    self.reset_spectrum_display();
                }
            });
        Section::new("Channels").default_open(true).show(ui, |ui| {
            show_settings_grid(ui, "spectrum-channels", |ui| {
                for (channel, visible) in spec
                    .channels
                    .iter()
                    .zip(&mut self.presentation.selected_channels)
                {
                    settings_checkbox(ui, visible, &channel.title);
                }
            });
        });
        Section::new("Estimator")
            .keywords("Hann FFT overlap sample rate averages gaps")
            .default_open(true)
            .show(ui, |ui| {
                ui.weak("Shared analysis graph · Hann · 50% overlap");
                if let Some(s) = self.displayed_spectrum() {
                    ui.label(s.estimator());
                }
            });
        Section::new("Export")
            .keywords("CSV save download")
            .show(ui, |ui| {
                if ui
                    .add_enabled(
                        crate::export::available(ui.ctx()) && self.exportable_spectrum().is_some(),
                        egui::Button::new("Export spectrum CSV…"),
                    )
                    .on_hover_text(
                        "Save all configured channels and frequency bins in the source PSD units.",
                    )
                    .clicked()
                    && let Some(s) = self.exportable_spectrum()
                {
                    crate::export::queue_spectrum(ui.ctx(), s.csv(spec));
                }
                crate::export::show_status(ui);
            });
    }
}

impl SpectrumSettings {
    /// Update a band edge only when the full band remains ordered.
    pub fn set_limit(&mut self, index: usize, value: f64) -> bool {
        let mut updated = *self;
        match index {
            0 => updated.minimum_hz = value,
            1 => updated.maximum_hz = value,
            _ => return false,
        }
        if !updated.valid() {
            return false;
        }
        *self = updated;
        true
    }
}

impl Spectrum {
    fn estimator(&self) -> String {
        format!(
            "{} Hz · {} samples · {} averages",
            self.rate, self.n, self.target
        )
    }
}

impl ChartSettings<'_> {
    pub fn spectrum_settings(&mut self) -> Option<&mut SpectrumSettings> {
        self.panel.presentation.spectrum.as_mut()
    }
    pub fn spectrum_estimator(&self) -> Option<String> {
        Some(self.panel.displayed_spectrum()?.estimator())
    }
    pub fn spectrum_csv(&self) -> Option<String> {
        Some(self.panel.exportable_spectrum()?.csv(self.spec))
    }
    pub fn reset_spectrum_display(&mut self) {
        self.panel.reset_spectrum_display();
    }
}

impl TimeSeriesPanel {
    fn reset_spectrum_display(&mut self) {
        if let Some(settings) = &mut self.presentation.spectrum {
            *settings = SpectrumSettings::default();
            self.presentation.selected_channels.fill(true);
            self.frozen_spectrum = None;
        }
    }
}
