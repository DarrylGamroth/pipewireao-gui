//! Chart controls for hosts that draw their own settings widgets.

use super::{TimeSeriesPanel, TimeSeriesPresentation, input};
use crate::{
    client::{ChannelDescription, ClientSnapshot, NodeSnapshot, SourceMatchCriteria},
    operator_view::{SourceBinding, TimeSeriesChannel, TimeSeriesView, XyAxes},
    units::DisplayUnit,
};

/// History and plot-range controls in their shared display order.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ChartSetting {
    Autoscale,
    CenterOnZero,
    EqualAxes,
    Bound { axis: usize, upper: bool },
    TimeWindow,
    Persistence,
    Background,
    RecordHidden,
    Pause,
    RetainedFrames,
    Clear,
}

impl ChartSetting {
    pub const PLOT_RANGE: [Self; 3] = [Self::Autoscale, Self::CenterOnZero, Self::EqualAxes];
    const HISTORY: [Self; 7] = [
        Self::TimeWindow,
        Self::Persistence,
        Self::Background,
        Self::RecordHidden,
        Self::Pause,
        Self::RetainedFrames,
        Self::Clear,
    ];

    pub const PERSISTENCE_HELP: &str =
        "Oldest stroke brightness. 0 fades to the background, 100 keeps the full trail bright.";
    pub fn history(xy: bool) -> impl Iterator<Item = Self> {
        Self::HISTORY
            .into_iter()
            .filter(move |item| xy || *item != Self::Persistence)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Autoscale => "Autoscale",
            Self::CenterOnZero => "Center on zero",
            Self::EqualAxes => "Equal axis scale",
            Self::Bound { axis, upper } => {
                [["X minimum", "X maximum"], ["Y minimum", "Y maximum"]][axis][usize::from(upper)]
            }
            Self::Persistence => "Persistence (%)",
            Self::TimeWindow => "Time window (s)",
            Self::RecordHidden => "Record when hidden",
            Self::Background => "Keep history in background",
            Self::Pause => "Pause history",
            Self::RetainedFrames => "Retained frames",
            Self::Clear => "Clear history",
        }
    }

    pub fn bounds(range: [[f64; 2]; 2]) -> impl Iterator<Item = (Self, f64)> {
        range
            .into_iter()
            .enumerate()
            .flat_map(|(axis, [minimum, maximum])| {
                [
                    (Self::Bound { axis, upper: false }, minimum),
                    (Self::Bound { axis, upper: true }, maximum),
                ]
            })
    }
}

pub struct ChartSettings<'a> {
    pub(in crate::view_panel) panel: &'a mut TimeSeriesPanel,
    pub(in crate::view_panel) spec: &'a TimeSeriesView,
}

impl ChartSettings<'_> {
    pub fn presentation(&self) -> &TimeSeriesPresentation {
        &self.panel.presentation
    }

    /// Set an independent chart name. Blank restores the automatically generated name.
    pub fn rename(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if !name.is_empty() && !input::valid_text(name, 160) {
            return Err("Use a single line of at most 160 bytes".into());
        }
        self.panel.presentation.name = name.to_owned();
        Ok(())
    }

    pub fn configured_source(&self) -> &SourceBinding {
        &self.spec.source
    }

    /// The authored binding is always available, including while disconnected.
    pub fn source_choices<'a>(
        configured: Option<&'a SourceBinding>,
        snapshot: &'a ClientSnapshot,
    ) -> impl Iterator<Item = (Option<&'a NodeSnapshot>, String)> {
        configured
            .into_iter()
            .map(|source| (None, format!("{} (configured)", source.node_name)))
            .chain(
                snapshot
                    .nodes
                    .iter()
                    .filter(move |node| {
                        node.is_ndarray_source()
                            && node.identity.is_some()
                            && configured.is_none_or(|source| {
                                node.name != source.node_name
                                    || node.media_name != source.media_name
                            })
                    })
                    .map(|node| {
                        (
                            Some(node),
                            if node.media_name.is_empty() {
                                node.name.clone()
                            } else {
                                format!("{} · {}", node.name, node.media_name)
                            },
                        )
                    }),
            )
    }

    pub fn selectable_sources<'a>(
        &'a self,
        snapshot: &'a ClientSnapshot,
    ) -> impl Iterator<Item = (Option<&'a NodeSnapshot>, String)> {
        Self::source_choices(
            self.presentation()
                .runtime
                .is_none()
                .then_some(&self.spec.source),
            snapshot,
        )
    }

    pub fn select_source(&mut self, node: Option<&NodeSnapshot>, snapshot: &ClientSnapshot) {
        if self.spec.is_spectrum() || (self.presentation().runtime.is_some() && node.is_none()) {
            return;
        }
        self.panel.select_source(
            node.map(SourceMatchCriteria::from_node),
            self.spec,
            snapshot,
        );
    }

    pub fn can_reload_source(&self) -> bool {
        self.panel.presentation.selected_source.is_some() || self.panel.channels_changed
    }

    pub fn reload_source(&mut self, snapshot: &ClientSnapshot) {
        self.panel.reset_input();
        self.panel.update(snapshot, self.spec);
    }

    pub fn is_xy(&self) -> bool {
        self.spec.is_xy()
    }

    pub fn axes(&self) -> Option<&XyAxes> {
        self.panel.axes(self.spec)
    }

    pub fn equal_axes(&self) -> bool {
        self.panel
            .presentation
            .xy_equal_axes
            .unwrap_or_else(|| self.spec.equal_axes())
    }

    fn set_equal_axes(&mut self, equal: bool) {
        self.panel.presentation.xy_equal_axes = Some(equal);
        self.panel.reset_plot = true;
    }

    pub fn set_axes(&mut self, axes: XyAxes) -> Result<(), &'static str> {
        self.panel
            .set_xy_axes(self.spec, axes)
            .then_some(())
            .ok_or("Select distinct X and Y indices and enter labels and units")
    }

    pub fn range(&self) -> Option<[[f64; 2]; 2]> {
        self.panel.xy_range(self.spec)
    }

    pub fn range_display_units(&self, range: [[f64; 2]; 2]) -> [DisplayUnit<'_>; 2] {
        self.axes()
            .map_or([DisplayUnit::for_range("", 0.0); 2], |axes| {
                self.panel.xy_display_units(self.spec, axes, Some(range))
            })
    }

    fn set_autoscale(&mut self, automatic: bool) {
        self.panel.set_xy_autoscale(self.spec, automatic);
    }

    pub fn set_range(&mut self, range: [[f64; 2]; 2]) -> Result<(), &'static str> {
        self.panel
            .set_xy_range(range)
            .then_some(())
            .ok_or("Enter finite bounds with minimum below maximum")
    }

    pub fn channels(&self) -> &[TimeSeriesChannel] {
        self.panel.channels(self.spec)
    }

    pub fn source_channels(&self) -> Option<&[ChannelDescription]> {
        Some(&self.panel.source_channels.as_ref()?.channels)
    }

    pub fn set_named_channels(
        &mut self,
        names: Vec<String>,
        axes: Option<[String; 2]>,
    ) -> Result<(), String> {
        let description = self
            .panel
            .source_channels
            .clone()
            .ok_or("Source channel descriptions unavailable")?;
        let visibility = self
            .panel
            .presentation
            .channel_names
            .as_ref()
            .filter(|previous| previous.len() != names.len())
            .map(|previous| {
                names
                    .iter()
                    .map(|name| {
                        previous
                            .iter()
                            .position(|prior| prior == name)
                            .and_then(|index| self.panel.presentation.selected_channels.get(index))
                            .copied()
                            .unwrap_or(true)
                    })
                    .collect()
            });
        self.panel
            .apply_named_channels(self.spec, &description, names, axes)?;
        if let Some(visibility) = visibility {
            self.panel.presentation.selected_channels = visibility;
        }
        Ok(())
    }

    pub fn set_channels(
        &mut self,
        channels: Vec<TimeSeriesChannel>,
        visible: Vec<bool>,
    ) -> Result<(), &'static str> {
        if self.spec.is_spectrum() {
            return Err("Spectrum channels are defined by the configured source");
        }
        if channels.len() != visible.len() || !input::valid_channels(&channels) {
            return Err("Enter distinct channel indices and nonempty labels");
        }
        self.panel.presentation.channels = Some(channels);
        self.panel.presentation.selected_channels = visible;
        self.panel.channel_graph_revision = None;
        self.panel.clear();
        Ok(())
    }

    pub fn toggle_channel(&mut self, index: usize) {
        if let Some(visible) = self.panel.presentation.selected_channels.get_mut(index) {
            *visible = !*visible;
        }
    }

    pub fn units(&self) -> &str {
        self.panel.units(self.spec)
    }

    pub fn set_units(&mut self, units: &str) -> Result<(), &'static str> {
        if self.spec.is_spectrum() {
            return Err("Spectrum units are defined by the configured source");
        }
        if !input::valid_text(units, 160) {
            return Err("Enter units up to 160 bytes");
        }
        self.panel.presentation.units = Some(units.to_owned());
        Ok(())
    }

    pub fn set_persistence(&mut self, value: u8) -> Result<(), &'static str> {
        if !self.is_xy() || value > 100 {
            return Err("Enter X–Y persistence from 0 to 100%");
        }
        self.panel.presentation.persistence = value;
        Ok(())
    }

    pub fn set_time_window(&mut self, seconds: f64) -> Result<(), &'static str> {
        if !super::TIME_WINDOW_RANGE.contains(&seconds) {
            return Err("Enter a time window between 0.001 and 86400 seconds");
        }
        self.panel.presentation.time_window_seconds = seconds;
        let capacity = self.panel.capacity(self.spec);
        self.panel
            .history
            .drain(..self.panel.history.len().saturating_sub(capacity));
        self.panel.reset_plot = true;
        Ok(())
    }

    pub fn toggle_state(&self, field: ChartSetting) -> Option<bool> {
        Some(match field {
            ChartSetting::Autoscale => self.range().is_none(),
            ChartSetting::EqualAxes => self.equal_axes(),
            ChartSetting::RecordHidden => self.presentation().record_hidden,
            ChartSetting::Background => self.presentation().background_history,
            ChartSetting::Pause if self.spec.is_spectrum() => self.panel.frozen_spectrum.is_some(),
            ChartSetting::Pause => self.panel.paused,
            _ => return None,
        })
    }

    pub fn activate(&mut self, field: ChartSetting) {
        if self.spec.is_spectrum() && field != ChartSetting::Pause {
            return;
        }
        match field {
            ChartSetting::Autoscale => self.set_autoscale(self.range().is_some()),
            ChartSetting::CenterOnZero => self.panel.center_xy_on_zero(self.spec),
            ChartSetting::EqualAxes => self.set_equal_axes(!self.equal_axes()),
            ChartSetting::RecordHidden => self.panel.presentation.record_hidden ^= true,
            ChartSetting::Background => self.panel.presentation.background_history ^= true,
            ChartSetting::Pause if self.spec.is_spectrum() => self.panel.toggle_spectrum_freeze(),
            ChartSetting::Pause => self.panel.paused ^= true,
            ChartSetting::Clear => self.panel.clear_history(),
            _ => {}
        }
    }

    pub fn retained_frames(&self) -> (usize, usize) {
        (self.panel.history.len(), self.panel.capacity(self.spec))
    }

    pub fn metadata_rows(&self) -> Vec<(&'static str, String)> {
        self.panel.source_metadata_rows(self.spec)
    }
}
