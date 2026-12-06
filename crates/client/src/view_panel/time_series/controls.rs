//! Chart controls for hosts that draw their own settings widgets.

use super::{TimeSeriesPanel, TimeSeriesPresentation, input};
use crate::{
    client::{ChannelDescription, ClientSnapshot, NodeSnapshot, SourceMatchCriteria},
    operator_view::{SourceBinding, TimeSeriesChannel, TimeSeriesView, XyAxes},
};

pub struct ChartSettings<'a> {
    pub(in crate::view_panel) panel: &'a mut TimeSeriesPanel,
    pub(in crate::view_panel) spec: &'a TimeSeriesView,
}

impl ChartSettings<'_> {
    pub fn presentation(&self) -> &TimeSeriesPresentation {
        &self.panel.presentation
    }

    pub fn configured_source(&self) -> &SourceBinding {
        &self.spec.source
    }

    pub fn select_source(&mut self, node: Option<&NodeSnapshot>, snapshot: &ClientSnapshot) {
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

    pub fn set_equal_axes(&mut self, equal: bool) {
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

    pub fn set_autoscale(&mut self, automatic: bool) {
        self.panel.set_xy_autoscale(self.spec, automatic);
    }

    pub fn center_on_zero(&mut self) {
        self.panel.center_xy_on_zero(self.spec);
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
        if !input::valid_text(units, 160) {
            return Err("Enter units up to 160 bytes");
        }
        self.panel.presentation.units = Some(units.to_owned());
        Ok(())
    }

    pub fn set_time_window(&mut self, seconds: f64) -> Result<(), &'static str> {
        if !super::TIME_WINDOW_RANGE.contains(&seconds) {
            return Err("Enter a time window between 0.001 and 86400 seconds");
        }
        self.panel.presentation.time_window_seconds = seconds;
        self.panel.reset_plot = true;
        Ok(())
    }

    pub fn toggle_background_history(&mut self) {
        self.panel.presentation.background_history ^= true;
    }

    pub fn paused(&self) -> bool {
        self.panel.paused
    }

    pub fn toggle_paused(&mut self) {
        self.panel.paused ^= true;
    }

    pub fn retained_frames(&self) -> (usize, usize) {
        (self.panel.history.len(), self.spec.history_capacity)
    }

    pub fn clear_history(&mut self) {
        self.panel.clear_history();
    }

    pub fn metadata_rows(&self) -> Vec<(&'static str, String)> {
        self.panel.source_metadata_rows(self.spec)
    }
}
