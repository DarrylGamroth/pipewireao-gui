//! Bounded histories of already measured, frame-associated scalar channels.

use egui_plot::{GridInput, GridMark};
use std::{borrow::Cow, collections::VecDeque, time::Duration};
use web_time::Instant;

mod analysis;
mod transform;
pub use analysis::Statistics;
pub use transform::{AnalysisGraph, Operation};
mod channels;
mod runtime;
pub use runtime::{ChartKind, ChartSource};
mod controls;
pub use controls::{ChartSetting, ChartSettings};
mod input;
mod plot;
pub use plot::series_color;
mod spectrum;
use input::InputContract;
pub use spectrum::{SpectrumPlot, SpectrumSettings, spectrum_tick};

use serde::{Deserialize, Serialize};

/// Stable series-slot palette, also used for published pyramid pupil indices.
pub fn channel_color(index: usize) -> egui::Color32 {
    egui::Color32::from(egui::ecolor::Hsva::new(
        (index as f32 * 0.618_034).fract(),
        0.7,
        0.85,
        1.,
    ))
}

fn default_persistence() -> u8 {
    30
}

const TIME_WINDOW_RANGE: std::ops::RangeInclusive<f64> = 0.001..=86400.0;

use crate::settings_search::Section;
use crate::{
    array_display::ScalarFrame,
    client::{
        ClientSnapshot, ConnectionStatus, NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout,
        NodeIdentity, SourceMatchCriteria,
    },
    operator_view::{TimeSeriesChannel, TimeSeriesView},
    units::DisplayUnit,
};

use super::{
    finite_panel_extent,
    header::PanelDetails,
    layout::{
        AWAITING_DATA, DATA_STALE, DATA_UNAVAILABLE, PanelArea, PanelContent, paint_data_status,
        settings_checkbox, settings_checkbox_enabled, settings_value, show_panel_content,
        show_settings_grid,
    },
};

/// Saved display choices; scientific samples and source clocks are never persisted.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TimeSeriesPresentation {
    /// Local display override. The configured ID and source are immutable.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default)]
    pub link_cursor: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    period: Option<f64>,
    /// Local signal processing, never submitted to a producer.
    #[serde(default)]
    pub graph: AnalysisGraph,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preset_schema: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    runtime: Option<ChartKind>,
    /// Local display preferences for an owner-published frequency spectrum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spectrum: Option<SpectrumSettings>,
    /// Visibility of each declared channel, in declaration order.
    pub selected_channels: Vec<bool>,
    /// Maximum width of the trailing visible interval in source seconds.
    pub time_window_seconds: f64,
    /// Intensity of the oldest X–Y stroke as a percentage of the newest.
    #[serde(default = "default_persistence")]
    pub persistence: u8,
    /// Keep collecting bounded history while this chart is an inactive open tab.
    #[serde(default)]
    pub background_history: bool,
    /// Explicitly keep a local subscription even when unchecked in Workspace.
    #[serde(default)]
    pub record_hidden: bool,
    /// Explicit exploratory source; resolved uniquely across connection generations.
    #[serde(default)]
    pub selected_source: Option<SourceMatchCriteria>,
    /// Optional scalar channel overrides, bounded to 64 distinct logical indices.
    #[serde(default)]
    pub channels: Option<Vec<TimeSeriesChannel>>,
    /// Explicit input units used to label scalar values.
    #[serde(default)]
    pub units: Option<String>,
    /// Optional override for the declared X/Y aspect ratio.
    #[serde(default)]
    pub xy_equal_axes: Option<bool>,
    /// User override for automatic X/Y plot bounds; absent retains configuration.
    #[serde(default)]
    pub xy_auto_scale: Option<bool>,
    /// User-selected fixed X and Y min/max pairs in the input units.
    /// A fixed plot without applicable bounds captures its first sample.
    #[serde(default)]
    pub xy_range: Option<[[f64; 2]; 2]>,
    /// Saved axis choices for an X/Y chart.
    #[serde(default)]
    pub xy_axes: Option<crate::operator_view::XyAxes>,
    /// Source-published names selected for the displayed scalar channels.
    #[serde(default)]
    pub channel_names: Option<Vec<String>>,
    /// Source-published names selected for X and Y, independent of array positions.
    #[serde(default)]
    pub xy_channels: Option<[String; 2]>,
}

pub(super) fn binary_indicator_value(
    frame: &NdArrayFrameSnapshot,
    count: usize,
) -> Result<u8, &'static str> {
    if frame.native_rank != 1
        || count != 1
        || !matches!(
            frame.element_type,
            NdArrayElementType::Bool8 | NdArrayElementType::U8
        )
        || frame.bytes[0] > 1
    {
        return Err("Indicator requires one Bool8 or U8 value of 0 or 1");
    }
    Ok(frame.bytes[0])
}

#[derive(Clone, Copy, Default)]
struct Provenance {
    acquisition: Option<u64>,
    paused: bool,
    discontinuity: bool,
}

struct Measurement {
    sequence: u64,
    provenance: Provenance,
    gap: bool,
    timestamp_ns: i64,
    elapsed_seconds: f64,
    values: Vec<f64>,
}

/// Axis labels and channel selection for drawing admitted measurements.
pub enum MeasurementAxes<'a> {
    Time {
        x_title: Cow<'a, str>,
        y_title: &'a str,
        x_unit: DisplayUnit<'a>,
        y_unit: DisplayUnit<'a>,
        channels: &'a [TimeSeriesChannel],
        selected: &'a [bool],
    },
    Xy {
        x_title: &'a str,
        y_title: &'a str,
        x_unit: DisplayUnit<'a>,
        y_unit: DisplayUnit<'a>,
        indices: [usize; 2],
        equal_axes_aspect: Option<f64>,
        range: Option<[[f64; 2]; 2]>,
    },
}

/// Read-only access to the same trailing history shown by the graphical plot.
pub struct MeasurementPlot<'a> {
    /// Schema of the admitted source, for source-specific display conventions.
    pub schema: &'a str,
    pub axes: MeasurementAxes<'a>,
    pub time_bounds: [f64; 2],
    pub cursor: Option<(f64, &'a [f64])>,
    pub status: &'static str,
    history: &'a VecDeque<Measurement>,
    persistence: u8,
}

/// A contiguous run of X–Y segments. Adjacent runs share one endpoint.
pub struct TrailBand {
    pub samples: std::ops::RangeInclusive<usize>,
    pub strength: f32,
}

// Age is measured on the source clock, so pausing also freezes the trail.
// Group similar intensities to bound the number of paths and terminal layers.
fn trail_bands(history: &VecDeque<Measurement>, start: f64, persistence: u8) -> Vec<TrailBand> {
    let first = history.partition_point(|p| p.elapsed_seconds < start);
    let Some(latest) = history.back() else {
        return vec![];
    };
    let span = latest.elapsed_seconds - start;
    let floor = f32::from(persistence) / 100.;
    let mut bands: Vec<TrailBand> = Vec::new();
    for (index, sample) in history.range(first..).enumerate().skip(1) {
        if sample.gap {
            if index == 1 {
                bands.push(TrailBand {
                    samples: 0..=0,
                    strength: floor,
                });
            }
            bands.push(TrailBand {
                samples: index..=index,
                strength: floor,
            });
            continue;
        }
        let fraction = if span > 0. {
            ((sample.elapsed_seconds - start) / span).clamp(0., 1.)
        } else {
            1.
        };
        // Keep the whole cloud visible, reserving the brightest shades for recent motion.
        let level = (fraction.powi(2) * 15.).round() as f32 / 15.;
        let strength = floor + (1. - floor) * level;
        if let Some(last) = bands.last_mut()
            && last.strength == strength
            && *last.samples.end() == index - 1
        {
            last.samples = *last.samples.start()..=index;
        } else {
            bands.push(TrailBand {
                samples: index - 1..=index,
                strength,
            });
        }
    }
    bands
}

impl MeasurementPlot<'_> {
    /// Indices of the first observed samples after each missing interval.
    pub fn gaps(&self) -> Vec<usize> {
        self.history
            .iter()
            .skip_while(|p| p.elapsed_seconds < self.time_bounds[0])
            .enumerate()
            .skip(1)
            .filter_map(|(i, p)| p.gap.then_some(i))
            .collect()
    }
    /// Indices into points(), ordered oldest to newest for overpainting.
    pub fn trail_bands(&self) -> Vec<TrailBand> {
        trail_bands(self.history, self.time_bounds[0], self.persistence)
    }

    pub fn points(&self) -> impl ExactSizeIterator<Item = (f64, &[f64])> + DoubleEndedIterator {
        let first = self
            .history
            .partition_point(|point| point.elapsed_seconds < self.time_bounds[0]);
        self.history
            .range(first..)
            .map(|point| (point.elapsed_seconds, point.values.as_slice()))
    }
}

/// Egui's base-ten grid, with the step size chosen for the available drawing area.
pub fn measurement_grid(bounds: [f64; 2], extent: u16) -> Vec<GridMark> {
    let span = bounds[1] - bounds[0];
    if extent == 0 || !span.is_finite() || span <= 0.0 {
        return Vec::new();
    }
    egui_plot::log_grid_spacer(10)(GridInput {
        bounds: bounds.into(),
        base_step_size: span / f64::from(extent),
    })
}

/// Decimal tick label using the precision of the grid step.
pub fn measurement_tick_label(mark: GridMark) -> String {
    let decimals = (-mark.step_size.log10().round() as usize).min(16);
    egui::emath::format_with_decimals_in_range(mark.value, decimals..=decimals)
}

pub(super) enum IndicatorState<'a> {
    Current {
        label: &'a str,
        expires_at: Option<Instant>,
    },
    Stale,
}

pub(super) struct TimeSeriesPanel {
    spectrum: Option<spectrum::Spectrum>,
    frozen_spectrum: Option<spectrum::Spectrum>,
    pub(super) source: Option<NodeIdentity>,
    history: VecDeque<Measurement>,
    transform: transform::Pipeline,
    last_revision: Option<u64>,
    last_header: Option<(u64, i64)>,
    last_values: Option<Vec<f64>>,
    last_indicator_received: Option<Instant>,
    origin: Option<(u64, i64)>,
    error: Option<String>,
    pub(super) runtime_title: Option<String>,
    pub(super) presentation: TimeSeriesPresentation,
    last_progress: Option<Instant>,
    stale: bool,
    disconnected: bool,
    cursor_ns: Option<i64>,
    paused: bool,
    break_next: bool,
    epoch: Option<crate::client::SampleAcquisition>,
    awaiting_resume: bool,
    reset_plot: bool,
    input_contract: Option<InputContract>,
    input_changed: bool,
    source_channels: Option<crate::client::NdArrayChannels>,
    channels_changed: bool,
    channel_error: Option<String>,
    channel_graph_revision: Option<u64>,
    channel_format: Option<InputContract>,
    channel_result: Result<(), String>,
    resolved_channels: Vec<TimeSeriesChannel>,
    resolved_axes: Option<crate::operator_view::XyAxes>,
}

impl TimeSeriesPanel {
    pub(super) fn selection(&self) -> &Option<crate::client::SourceMatchCriteria> {
        &self.presentation.selected_source
    }
    fn period(&self, spec: &TimeSeriesView) -> Option<f64> {
        if self.presentation.selected_source.is_none() {
            spec.sample_period_seconds
        } else {
            self.presentation.period
        }
    }

    fn capacity(&self, spec: &TimeSeriesView) -> usize {
        // Preserve deliberately small explicit budgets. The old default retained
        // only four seconds of 500 Hz telemetry.
        if spec.history_capacity != 2048 {
            return spec.history_capacity;
        }
        let period = self.period(spec);
        period.map_or(8192, |dt| {
            ((self.presentation.time_window_seconds / dt).ceil() + 1.).clamp(2048., 65536.) as usize
        })
    }

    fn time_bounds(&self) -> [f64; 2] {
        let latest = self
            .history
            .back()
            .map_or(0., |point| point.elapsed_seconds);
        let oldest = self
            .history
            .front()
            .map_or(0., |point| point.elapsed_seconds);
        let start = (latest - self.presentation.time_window_seconds).max(oldest);
        [start, latest.max(start + 0.001)]
    }

    fn xy_indices(
        &self,
        spec: &TimeSeriesView,
        axes: &crate::operator_view::XyAxes,
    ) -> Option<[usize; 2]> {
        let channels = self.channels(spec);
        Some([
            channels
                .iter()
                .position(|channel| channel.index == axes.x_index)?,
            channels
                .iter()
                .position(|channel| channel.index == axes.y_index)?,
        ])
    }

    fn time_labels<'a>(&'a self, spec: &'a TimeSeriesView) -> (&'a str, &'a str) {
        if self.presentation.selected_source.is_some() {
            return ("Elapsed time (s)", "Value");
        }
        let value = if spec.expected_schema == crate::schemas::PYRAMID_PUPIL_FLUX_ADU_F64_V1
            && matches!(
                crate::units::display_units(&spec.y_axis_title),
                "ADU" | crate::units::ADU_PER_EXPOSURE
            ) {
            &spec.title
        } else {
            &spec.y_axis_title
        };
        (&spec.time_axis_title, value)
    }

    fn visible_history(&self, start: f64) -> impl ExactSizeIterator<Item = &Measurement> + Clone {
        let first = self
            .history
            .partition_point(|point| point.elapsed_seconds < start);
        self.history.range(first..)
    }

    fn time_display_axis<'a>(
        &'a self,
        spec: &'a TimeSeriesView,
        [start, end]: [f64; 2],
    ) -> (Cow<'a, str>, DisplayUnit<'static>) {
        let (title, _) = self.time_labels(spec);
        // Explicit time titles describe the owner clock and its unit.
        let magnitude = if title == "Elapsed time (s)"
            && (spec.sample_period_seconds.is_none() || self.presentation.selected_source.is_some())
        {
            start.abs().max(end.abs())
        } else {
            0.0
        };
        let unit = DisplayUnit::for_range("s", magnitude);
        let title = if unit.label() == "s" {
            Cow::Borrowed(title)
        } else {
            Cow::Owned(format!("Elapsed time ({})", unit.label()))
        };
        (title, unit)
    }

    fn time_value_unit<'a>(
        &'a self,
        spec: &'a TimeSeriesView,
        start: f64,
        visible_channels: &[bool],
    ) -> DisplayUnit<'a> {
        let magnitude = self
            .visible_history(start)
            .flat_map(|point| {
                point
                    .values
                    .iter()
                    .zip(visible_channels)
                    .filter_map(|(value, visible)| visible.then_some(value.abs()))
            })
            .fold(0.0, f64::max);
        let units = if visible_channels.contains(&true) {
            self.units_for_channels(spec, |index| visible_channels.get(index) == Some(&true))
        } else {
            self.units(spec)
        };
        DisplayUnit::for_range(units, magnitude)
    }

    fn xy_display_units<'a>(
        &'a self,
        spec: &'a TimeSeriesView,
        axes: &'a crate::operator_view::XyAxes,
        fixed_range: Option<[[f64; 2]; 2]>,
    ) -> [DisplayUnit<'a>; 2] {
        let magnitudes = if let Some(range) = fixed_range {
            range.map(|[min, max]| min.abs().max(max.abs()))
        } else if let Some([x, y]) = self.xy_indices(spec, axes) {
            let [start, _] = self.time_bounds();
            self.visible_history(start)
                .fold([0.0_f64; 2], |[x_max, y_max], point| {
                    [
                        x_max.max(point.values[x].abs()),
                        y_max.max(point.values[y].abs()),
                    ]
                })
        } else {
            [0.0; 2]
        };
        let units = [axes.x_units.as_str(), axes.y_units.as_str()];
        if self.presentation.xy_equal_axes.unwrap_or(axes.equal_axes) {
            DisplayUnit::for_pair(units, magnitudes)
        } else {
            std::array::from_fn(|axis| DisplayUnit::for_range(units[axis], magnitudes[axis]))
        }
    }

    fn equal_axes_aspect(&self, axes: &crate::operator_view::XyAxes) -> Option<f64> {
        self.presentation
            .xy_equal_axes
            .unwrap_or(axes.equal_axes)
            .then(|| {
                // Label prefixes can change as the visible data changes.
                let [x, y] = DisplayUnit::for_pair([&axes.x_units, &axes.y_units], [0.0; 2]);
                if x.label() == y.label() {
                    y.factor() / x.factor()
                } else {
                    1.0
                }
            })
    }

    pub(super) fn measurement_plot<'a>(
        &'a self,
        spec: &'a TimeSeriesView,
    ) -> Option<MeasurementPlot<'a>> {
        if spec.indicator().is_some()
            || self.history.is_empty()
            || self.error.is_some()
            || self.awaiting_resume
        {
            return None;
        }
        let time_bounds = self.time_bounds();
        let axes = if spec.is_xy() {
            let axes = self.axes(spec)?;
            let indices = self.xy_indices(spec, axes)?;
            let range = self.xy_range(spec);
            let [x_unit, y_unit] = self.xy_display_units(spec, axes, range);
            MeasurementAxes::Xy {
                x_title: &axes.x_axis_title,
                y_title: &axes.y_axis_title,
                x_unit,
                y_unit,
                indices,
                equal_axes_aspect: self.equal_axes_aspect(axes),
                range,
            }
        } else {
            let (_, y_title) = self.time_labels(spec);
            let (x_title, x_unit) = self.time_display_axis(spec, time_bounds);
            MeasurementAxes::Time {
                x_title,
                y_title,
                x_unit,
                y_unit: self.time_value_unit(
                    spec,
                    time_bounds[0],
                    &self.presentation.selected_channels,
                ),
                channels: self.channels(spec),
                selected: &self.presentation.selected_channels,
            }
        };
        Some(MeasurementPlot {
            schema: self
                .input_contract
                .as_ref()
                .map_or(spec.expected_schema.as_str(), |contract| {
                    contract.schema.as_str()
                }),
            axes,
            time_bounds,
            history: &self.history,
            cursor: self
                .cursor()
                .map(|p| (p.elapsed_seconds, p.values.as_slice())),
            status: self.status(),
            persistence: self.presentation.persistence,
        })
    }

    pub(super) fn new(spec: &TimeSeriesView) -> Self {
        Self {
            source: None,
            history: VecDeque::new(),
            spectrum: None,
            frozen_spectrum: None,
            transform: Default::default(),
            last_revision: None,
            last_header: None,
            last_values: None,
            last_indicator_received: None,
            origin: None,
            error: None,
            runtime_title: None,
            last_progress: None,
            stale: false,
            disconnected: false,
            cursor_ns: None,
            presentation: TimeSeriesPresentation {
                name: String::new(),
                link_cursor: false,
                period: None,
                graph: AnalysisGraph::default(),
                preset_schema: None,
                runtime: None,
                spectrum: spec.is_spectrum().then(SpectrumSettings::default),
                selected_channels: vec![true; spec.channel_count()],
                time_window_seconds: 10.0,
                persistence: default_persistence(),
                background_history: false,
                record_hidden: false,
                selected_source: None,
                channels: None,
                units: None,
                xy_equal_axes: None,
                xy_auto_scale: None,
                xy_range: None,
                xy_axes: None,
                channel_names: spec.named_channels().map(<[String]>::to_vec),
                xy_channels: spec.xy_channels.clone(),
            },
            paused: false,
            break_next: false,
            epoch: None,
            awaiting_resume: false,
            reset_plot: true,
            input_contract: None,
            input_changed: false,
            source_channels: None,
            channels_changed: false,
            channel_error: None,
            channel_graph_revision: None,
            channel_format: None,
            channel_result: Ok(()),
            resolved_channels: Vec::new(),
            resolved_axes: None,
        }
    }

    fn clear_history(&mut self) {
        self.awaiting_resume = false;
        self.reset_plot = true;
        if self.presentation.spectrum.is_some() {
            self.spectrum = None;
            self.frozen_spectrum = None;
        }
        self.history.clear();
        self.transform = Default::default();
        self.origin = None;
        self.last_header = None;
        self.break_next = false;
        self.last_values = None;
        self.last_indicator_received = None;
        self.last_progress = None;
        self.stale = false;
        self.cursor_ns = None;
    }

    pub(super) fn clear(&mut self) {
        self.clear_history();
        self.last_revision = None;
        self.error = None;
    }

    pub(super) fn pause_observation(&mut self) {
        self.awaiting_resume = true;
    }

    pub(super) fn update(&mut self, snapshot: &ClientSnapshot, spec: &TimeSeriesView) {
        let source = (snapshot.connection_status == ConnectionStatus::Connected)
            .then(|| {
                self.presentation
                    .selected_source
                    .as_ref()
                    .map_or_else(
                        || snapshot.resolve_ndarray_source(&spec.source),
                        |criteria| {
                            super::resolve_source_match(
                                snapshot,
                                criteria,
                                crate::client::NodeSnapshot::is_ndarray_source,
                            )
                        },
                    )
                    .and_then(|node| node.identity)
            })
            .flatten();
        self.disconnected = snapshot.connection_status != ConnectionStatus::Connected;
        if self.source != source {
            self.clear();
            self.input_contract = None;
            self.input_changed = false;
            self.source = source;
            self.source_channels = None;
            self.channels_changed = false;
            self.channel_error = None;
            self.channel_graph_revision = None;
            self.channel_format = None;
            self.channel_result = Ok(());
            self.resolved_channels.clear();
            self.resolved_axes = None;
        }
        let Some(source) = source else {
            self.error = Some("Measurement source unavailable".into());
            return;
        };
        let Some(frame) = snapshot.ndarray_frame(source) else {
            // Keep retained history on resuming an inactive tab until a new
            // sample can be admitted. A bound source may publish later.
            if !self.awaiting_resume {
                if spec.indicator().is_some() {
                    self.clear();
                } else {
                    self.clear_history();
                    self.error = None;
                }
            }
            return;
        };
        if spec.indicator().is_none()
            && !spec.is_spectrum()
            && let Err(error) = self.reconcile_channels(snapshot, frame, spec)
        {
            self.clear_history();
            self.error = Some(error);
            return;
        }
        if !spec.is_spectrum() && spec.indicator().is_none() {
            if self.last_header.is_some()
                && !match (self.epoch, frame.acquisition) {
                    (Some(a), Some(b)) => a.same_epoch(b),
                    (None, None) => true,
                    _ => false,
                }
            {
                self.clear();
            }
            self.epoch = frame.acquisition;
        }
        if self.last_revision != Some(frame.sample_revision)
            && !self.paused
            && !spec.is_spectrum()
            && spec.indicator().is_none()
            && (self.last_revision.is_none() || self.last_header.is_some())
            && let Some(history) = snapshot.history.get(&source)
        {
            let graph = self.presentation.graph;
            let warmup = graph
                .stages
                .iter()
                .filter(|op| matches!(op, Operation::Mean | Operation::Rms | Operation::Demean))
                .count()
                * graph.window.saturating_sub(1);
            let window = crate::client::HistoryWindow {
                seconds: self.presentation.time_window_seconds,
                period: self.period(spec),
                limit: self.capacity(spec),
                warmup,
            };
            history.visit(frame, self.last_header, window, |point| {
                if self.admit(point, spec).is_err() {
                    self.clear_history();
                }
            });
        }
        self.ingest(frame, spec);
    }

    fn ingest(&mut self, frame: &NdArrayFrameSnapshot, spec: &TimeSeriesView) {
        if self.last_revision == Some(frame.sample_revision) {
            return;
        }
        self.last_revision = Some(frame.sample_revision);
        if let Err(error) = self.admit(frame, spec) {
            self.clear_history();
            self.error = Some(error);
        }
    }

    fn admit(&mut self, frame: &NdArrayFrameSnapshot, spec: &TimeSeriesView) -> Result<(), String> {
        if self
            .presentation
            .preset_schema
            .as_ref()
            .is_some_and(|s| s != &frame.schema)
        {
            return Err("Chart source schema changed".into());
        }
        if frame.schema == crate::schemas::WELCH_PSD_F64_V1 && !spec.is_spectrum() {
            return Err("Use a spectrum panel to display a Welch spectrum".into());
        }
        if (spec.is_spectrum() || self.presentation.selected_source.is_none())
            && frame.schema != spec.expected_schema
        {
            return Err(format!(
                "Schema unavailable: expected {}, observed {}",
                spec.expected_schema, frame.schema
            ));
        }
        if self.presentation.selected_source.is_some() {
            let contract = InputContract::from(frame);
            if self.input_changed
                || self
                    .input_contract
                    .as_ref()
                    .is_some_and(|latched| *latched != contract)
            {
                self.input_changed = true;
                return Err(
                    "Input schema or scalar format/shape changed; reload source to accept".into(),
                );
            }
        }
        if !(1..=2).contains(&frame.native_rank)
            || !matches!(
                frame.layout,
                NdArrayLayout::RowMajor | NdArrayLayout::ColumnMajor
            )
        {
            return Err(
                "Measurement requires a rank-one or rank-two scalar ndarray with a known layout"
                    .into(),
            );
        }
        let count = frame.validate()?;
        let header = frame.header.ok_or("Measurement SPA Header unavailable")?;
        if header.corrupted {
            return Err("Measurement SPA Header marks a corrupted frame".into());
        }
        if spec.is_spectrum() {
            // The queue can re-deliver the last source packet with a new
            // adapter revision. Only source progress renews the deadline.
            if let Some(previous) = self.spectrum.as_ref()
                && previous.same_sample(frame)
            {
                return Ok(());
            }
            self.spectrum = Some(spectrum::Spectrum::decode(frame, count, spec)?);
            self.awaiting_resume = false;
            self.error = None;
            return Ok(());
        }
        let timestamp = header
            .timestamp_nanoseconds
            .filter(|time| *time >= 0)
            .ok_or("Measurement SPA Header timestamp unavailable")?;
        let indicator = spec.indicator().is_some();
        let values = if indicator {
            vec![f64::from(binary_indicator_value(frame, count)?)]
        } else {
            self.channels(spec)
                .iter()
                .map(|channel| {
                    if channel.index >= count {
                        return Err(format!(
                            "Channel {} index {} is absent from this frame",
                            channel.title, channel.index
                        ));
                    }
                    let value = frame.value(channel.index);
                    value
                        .is_finite()
                        .then_some(value)
                        .ok_or_else(|| format!("Channel {} is not finite", channel.title))
                })
                .collect::<Result<Vec<_>, _>>()?
        };
        let provenance = Provenance {
            acquisition: frame.acquisition.map(|a| a.sequence),
            paused: self.break_next,
            discontinuity: header.discontinuity,
        };
        let mut gap = !self.history.is_empty()
            && (self.break_next
                || header.discontinuity
                || self
                    .history
                    .back()
                    .and_then(|p| p.provenance.acquisition)
                    .zip(provenance.acquisition)
                    .is_some_and(|(prev, next)| prev.checked_add(1) != Some(next))
                || self
                    .last_header
                    .is_some_and(|(seq, _)| seq.checked_add(1) != Some(header.sequence)));
        if let Some((sequence, time)) = self.last_header {
            if header.sequence == sequence {
                return if timestamp == time && self.last_values.as_ref() == Some(&values) {
                    Ok(())
                } else {
                    Err(
                        "Repeated SPA Header sequence has inconsistent timestamp or channel values"
                            .into(),
                    )
                };
            }
            // A forward DISCONT packet is a measured point after a delivery gap.
            // Only a regressing source clock starts a new history.
            if header.sequence < sequence || timestamp <= time {
                gap = false;
                self.clear_history();
            }
        }
        if self.presentation.selected_source.is_some() && self.input_contract.is_none() {
            self.input_contract = Some(InputContract::from(frame));
        }
        self.last_header = Some((header.sequence, timestamp));
        self.awaiting_resume = false;
        self.error = None;
        if indicator {
            self.last_values = Some(values);
            self.last_indicator_received = Some(Instant::now());
            return Ok(());
        }
        self.last_progress = Some(Instant::now());
        self.stale = false;
        self.last_values = Some(values.clone());
        if self.paused {
            self.break_next = true;
            return Ok(());
        }
        let (sequence_origin, time_origin) =
            *self.origin.get_or_insert((header.sequence, timestamp));
        let period = self.period(spec);
        let elapsed_seconds = period.map_or_else(
            || (timestamp - time_origin) as f64 * 1e-9,
            |period| (header.sequence - sequence_origin) as f64 * period,
        );
        if !elapsed_seconds.is_finite() {
            return Err("Measurement elapsed time is not finite".into());
        }
        self.break_next = false;
        if gap {
            self.transform.reset();
        }
        let mut values = values;
        self.transform.apply(self.presentation.graph, &mut values)?;
        while self.history.len() >= self.capacity(spec) {
            self.history.pop_front();
        }
        self.history.push_back(Measurement {
            sequence: header.sequence,
            provenance,
            gap,
            timestamp_ns: timestamp,
            elapsed_seconds,
            values,
        });
        if self.history.len() == 1 {
            self.capture_xy_range(spec);
        }
        Ok(())
    }

    pub(super) fn indicator_state<'a>(
        &self,
        spec: &'a TimeSeriesView,
        snapshot: &ClientSnapshot,
        now: Instant,
    ) -> Option<IndicatorState<'a>> {
        let labels = spec.indicator()?;
        if self.error.is_some()
            || self.awaiting_resume
            || snapshot.connection_status != ConnectionStatus::Connected
            || snapshot.ndarray_frame(self.source?)?.sample_revision != self.last_revision?
        {
            return None;
        }
        let label = match self.last_values.as_deref()? {
            [0.0] => &labels.zero,
            [1.0] => &labels.one,
            _ => return None,
        };
        let expires_at = self
            .last_indicator_received
            .zip(labels.stale_after_ms)
            .map(|(time, limit)| time + Duration::from_millis(u64::from(limit.get())));
        if expires_at.is_some_and(|expiry| now >= expiry) {
            Some(IndicatorState::Stale)
        } else {
            Some(IndicatorState::Current { label, expires_at })
        }
    }

    pub(super) fn status(&self) -> &'static str {
        if self.disconnected {
            "Disconnected"
        } else if self.error.is_some() || self.source.is_none() {
            DATA_UNAVAILABLE
        } else if self.awaiting_resume || (self.history.is_empty() && self.spectrum.is_none()) {
            AWAITING_DATA
        } else if self.paused {
            "Paused"
        } else if self.stale || self.spectrum_stale() {
            DATA_STALE
        } else {
            "Observed measurements"
        }
    }

    pub(super) fn background_history_enabled(&self) -> bool {
        self.presentation.background_history
    }

    pub(super) fn presentation(&self) -> TimeSeriesPresentation {
        let mut saved = self.presentation.clone();
        if saved.channel_names.is_some() {
            // Persist selected names, never source-derived meaning or positions.
            saved.channels = None;
            saved.units = None;
            saved.xy_axes = None;
        }
        saved
    }

    pub(super) fn restore(
        &mut self,
        saved: &TimeSeriesPresentation,
        spec: &TimeSeriesView,
    ) -> bool {
        if (!saved.name.is_empty() && !input::valid_text(&saved.name, 160))
            || saved
                .preset_schema
                .as_deref()
                .is_some_and(|s| saved.runtime.is_none() || !input::valid_text(s, 256))
            || !saved.graph.valid()
            || ((spec.is_spectrum() || spec.indicator().is_some())
                && (saved.graph != AnalysisGraph::default() || saved.record_hidden))
            || saved
                .period
                .is_some_and(|dt| saved.runtime.is_none() || !dt.is_finite() || dt <= 0.)
            || saved.runtime != self.presentation.runtime
            || (saved.runtime.is_some()
                && (saved.selected_source.is_none()
                    || (saved.channels.is_none() && saved.channel_names.is_none())))
            || saved.persistence > 100
            || saved.spectrum.is_some() != spec.is_spectrum()
            || saved.spectrum.is_some_and(|s| {
                !s.valid()
                    || saved.selected_source.is_some()
                    || saved.channel_names.is_some()
                    || saved.channels.is_some()
                    || saved.units.is_some()
                    || saved.background_history
                    || saved.record_hidden
                    || saved.xy_equal_axes.is_some()
            })
        {
            return false;
        }
        if spec.indicator().is_some() {
            return *saved == self.presentation;
        }
        if saved
            .xy_range
            .is_some_and(|range| !spec.is_xy() || !valid_xy_range(range))
            || saved.xy_auto_scale.is_some() && !spec.is_xy()
        {
            return false;
        }
        if let Some(names) = &saved.channel_names {
            let valid_name = |name: &String| {
                !name.is_empty()
                    && name.len() <= 255
                    && name.as_bytes()[0].is_ascii_lowercase()
                    && name.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'
                    })
            };
            if names.is_empty()
                || names.len() > 64
                || !names.iter().all(valid_name)
                || names
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    != names.len()
                || saved.selected_channels.len() != names.len()
                || saved.channels.is_some()
                || saved.xy_axes.is_some()
                || saved.units.is_some()
                || !saved.time_window_seconds.is_finite()
                || !(0.001..=86400.).contains(&saved.time_window_seconds)
                || saved.xy_channels.as_ref().is_some_and(|axes| {
                    !spec.is_xy()
                        || axes[0] == axes[1]
                        || axes.iter().any(|name| !names.contains(name))
                })
                || (spec.is_xy() && saved.xy_channels.is_none())
                || saved
                    .selected_source
                    .as_ref()
                    .is_some_and(|source| !input::valid_source(source))
            {
                return false;
            }
            self.presentation = saved.clone();
            self.source = None;
            self.input_contract = None;
            self.input_changed = false;
            self.source_channels = None;
            self.channels_changed = false;
            self.channel_error = None;
            self.channel_graph_revision = None;
            self.channel_format = None;
            self.channel_result = Ok(());
            self.resolved_channels.clear();
            self.resolved_axes = None;
            self.clear();
            return true;
        }
        if saved.xy_channels.is_some()
            || (saved.selected_source.is_none() && spec.named_channels().is_some())
        {
            return false;
        }
        let count = saved
            .channels
            .as_ref()
            .map_or(spec.channels.len(), Vec::len);
        if (spec.is_xy() && saved.selected_source.is_some() && saved.xy_axes.is_none())
            || saved.xy_axes.is_some() && !spec.is_xy()
            || saved
                .xy_axes
                .as_ref()
                .or(spec.xy_axes.as_ref())
                .is_some_and(|axes| {
                    !spec.is_xy()
                        || axes.x_index == axes.y_index
                        || [axes.x_index, axes.y_index].iter().any(|index| {
                            !saved
                                .channels
                                .as_deref()
                                .unwrap_or(&spec.channels)
                                .iter()
                                .any(|channel| channel.index == *index)
                        })
                        || [
                            &axes.x_axis_title,
                            &axes.y_axis_title,
                            &axes.x_units,
                            &axes.y_units,
                        ]
                        .iter()
                        .any(|text| !input::valid_text(text, 160))
                })
            || saved.selected_channels.len() != count
            || saved
                .channels
                .as_deref()
                .is_some_and(|channels| !input::valid_channels(channels))
            || saved
                .units
                .as_deref()
                .is_some_and(|units| !input::valid_text(units, 160))
            || saved
                .selected_source
                .as_ref()
                .is_some_and(|source| !input::valid_source(source))
            || !saved.time_window_seconds.is_finite()
            || !TIME_WINDOW_RANGE.contains(&saved.time_window_seconds)
        {
            return false;
        }
        self.presentation = saved.clone();
        self.source = None;
        self.input_contract = None;
        self.input_changed = false;
        self.source_channels = None;
        self.channels_changed = false;
        self.channel_error = None;
        self.channel_graph_revision = None;
        self.channel_format = None;
        self.channel_result = Ok(());
        self.resolved_channels.clear();
        self.resolved_axes = None;
        self.clear();
        true
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        spec: &TimeSeriesView,
        snapshot: &ClientSnapshot,
        details: &PanelDetails,
        content: PanelContent,
        panel_id: egui::Id,
    ) {
        if spec.is_spectrum() {
            let now = Instant::now();
            self.expire_spectrum(now);
            if let Some(deadline) = self.spectrum_deadline() {
                ui.ctx().request_repaint_after(deadline - now);
            }
        }
        if self.presentation.link_cursor
            && let Some(timestamp) =
                ui.data(|d| d.get_temp::<Option<i64>>(analysis::cursor_id(self.source)))
        {
            self.cursor_ns = timestamp;
        }
        if let Some(deadline) = self.deadline() {
            self.expire_history(Instant::now());
            if !self.stale {
                ui.ctx()
                    .request_repaint_after(deadline.saturating_duration_since(Instant::now()));
            }
        }
        show_panel_content(
            ui,
            egui::vec2(640.0, 360.0),
            content,
            panel_id,
            |area, ui| match area {
                PanelArea::Display => {
                    if spec.is_spectrum() {
                        self.draw_spectrum(ui, spec, panel_id);
                    } else if spec.indicator().is_some() || self.history.is_empty() {
                        let available = ui.available_size_before_wrap();
                        let size = egui::vec2(
                            finite_panel_extent(available.x, 640.0),
                            finite_panel_extent(available.y, 360.0),
                        );
                        let (canvas, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                        let now = Instant::now();
                        let (label, color) = match self.indicator_state(spec, snapshot, now) {
                            Some(IndicatorState::Current { label, expires_at }) => {
                                if let Some(expiry) = expires_at {
                                    ui.ctx().request_repaint_after(expiry - now);
                                }
                                (label, ui.visuals().text_color())
                            }
                            Some(IndicatorState::Stale) => ("Stale", ui.visuals().warn_fg_color),
                            None => {
                                paint_data_status(
                                    ui,
                                    canvas,
                                    4.0,
                                    if spec.indicator().is_some() {
                                        DATA_UNAVAILABLE
                                    } else {
                                        self.status()
                                    },
                                );
                                return;
                            }
                        };
                        ui.painter().text(
                            canvas.center(),
                            egui::Align2::CENTER_CENTER,
                            label,
                            egui::TextStyle::Heading.resolve(ui.style()),
                            color,
                        );
                    } else {
                        if self.awaiting_resume || self.error.is_some() || self.stale || self.paused
                        {
                            ui.weak(self.status())
                                .on_hover_text("Showing retained history");
                        }
                        if self.presentation.channel_names.is_none()
                            || self.source_channels.is_some()
                        {
                            self.inspection_toolbar(ui, spec);
                            if self.presentation.runtime == Some(ChartKind::Analysis) {
                                self.draw_statistics(ui, spec, panel_id);
                            } else {
                                self.plot(ui, spec, panel_id);
                            }
                        }
                    }
                }
                PanelArea::Settings => {
                    egui::ScrollArea::vertical()
                        .id_salt(("series-settings", &spec.id))
                        .show(ui, |ui| {
                            if spec.indicator().is_none() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("Chart name");
                                    let mut name = self.presentation.name.clone();
                                    let edit = egui::TextEdit::singleline(&mut name)
                                        .hint_text("Automatic").desired_width(150.).char_limit(160);
                                    if ui.add(edit).accessible_name("Chart name").changed()
                                        && (name.trim().is_empty() || input::valid_text(&name, 160))
                                    {
                                        self.presentation.name = if name.trim().is_empty() { String::new() } else { name };
                                    }
                                    if ui.button("Reset name").clicked() {
                                        self.presentation.name.clear();
                                    }
                                });
                            }
                            if spec.is_spectrum() {
                                if let Some(error) = &self.error {
                                    ui.colored_label(ui.visuals().warn_fg_color, error);
                                }
                                self.spectrum_settings(ui, spec);
                                details.show(ui);
                                return;
                            }
                            if spec.indicator().is_none() {
                                self.source_settings(ui, spec, snapshot);
                            }
                            if let Some(error) = self.error.as_deref().filter(|error| *error != DATA_UNAVAILABLE) {
                                ui.colored_label(ui.visuals().warn_fg_color, error);
                            }
                            if spec.indicator().is_some() {
                                details.show(ui);
                                return;
                            }
                            self.transform_settings(ui,spec);
                            self.xy_settings(ui, spec);
                            self.xy_plot_settings(ui, spec);
                            if !spec.is_xy() {
                                Section::new("Channels").keywords("Index Label Add channel Remove Units")
                                    .default_open(true)
                                    .show(ui, |ui| self.channel_settings(ui, spec));
                            }
                            Section::new("History").keywords("Time window Persistence Pause history Retained frames Clear Background history")
                                .default_open(true)
                                .show(ui, |ui| {
                                    let mut settings = ChartSettings { panel: self, spec };
                                    show_settings_grid(ui, ("series-history", &spec.id), |ui| {
                                        for field in ChartSetting::history(settings.is_xy()) {
                                            match field {
                                                ChartSetting::TimeWindow => {
                                                    ui.label(field.label());
                                                    let mut seconds = settings.presentation().time_window_seconds;
                                                    if ui.add(egui::DragValue::new(&mut seconds)
                                                        .range(TIME_WINDOW_RANGE).speed(0.1)).changed() {
                                                        let _ = settings.set_time_window(seconds);
                                                    }
                                                    ui.end_row();
                                                }
                                                ChartSetting::Persistence => {
                                                    let mut value = settings.presentation().persistence;
                                                    let label = ui.label(field.label());
                                                    if ui.add(egui::Slider::new(&mut value, 0..=100))
                                                        .labelled_by(label.id)
                                                        .on_hover_text(ChartSetting::PERSISTENCE_HELP).changed() {
                                                        let _ = settings.set_persistence(value);
                                                    }
                                                    ui.end_row();
                                                }
                                                ChartSetting::Background | ChartSetting::RecordHidden | ChartSetting::Pause => {
                                                    let mut enabled = settings.toggle_state(field).expect("History toggle");
                                                    let response = settings_checkbox(ui, &mut enabled, field.label());
                                                    if response.changed() {
                                                        settings.activate(field);
                                                    }
                                                    if field == ChartSetting::RecordHidden {
                                                        response.on_hover_text("Continue observing even when unchecked in Workspace. Removing the view stops collection.");
                                                    } else if field == ChartSetting::Background {
                                                        response.on_hover_text("Keep collecting on other pages and inactive tabs.");
                                                    }
                                                }
                                                ChartSetting::RetainedFrames => {
                                                    ui.label(field.label());
                                                    let (retained, capacity) = settings.retained_frames();
                                                    settings_value(ui, &format!("{retained} / {capacity}"));
                                                    ui.end_row();
                                                    ui.label("Observed span");
                                                    ui.add(egui::Label::new(egui::RichText::new(settings.coverage()).weak()).wrap());
                                                    ui.end_row();
                                                }
                                                ChartSetting::Clear => {
                                                    if ui.button(field.label()).clicked() {
                                                        settings.activate(field);
                                                    }
                                                    ui.end_row();
                                                }
                                                _ => unreachable!("History fields"),
                                            }
                                        }
                                    });
                                });
                            self.source_metadata(ui, spec);
                            details.show(ui);
                        });
                }
            },
        );
    }
}

fn valid_xy_range(ranges: [[f64; 2]; 2]) -> bool {
    ranges.iter().all(|range| {
        range.iter().all(|value| value.is_finite())
            && range[0] < range[1]
            && (range[1] - range[0]).is_finite()
    })
}

#[cfg(test)]
mod tests;
