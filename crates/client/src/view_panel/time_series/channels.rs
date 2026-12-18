//! Source-published channel selection; saved names are preferences, not metadata.

use super::*;
use crate::client::{ChannelDescription, NdArrayChannels};
use crate::settings_search::Section;

impl TimeSeriesPanel {
    pub(super) fn reconcile_channels(
        &mut self,
        snapshot: &ClientSnapshot,
        frame: &NdArrayFrameSnapshot,
        spec: &TimeSeriesView,
    ) -> Result<(), String> {
        if self.channels_changed {
            return Err("Source channel description changed; reload source to accept".into());
        }
        let format = Some(InputContract::from(frame));
        if self.channel_graph_revision == Some(snapshot.graph_revision)
            && self.channel_format == format
        {
            return self.channel_result.clone();
        }
        let result = self.resolve_channels(snapshot, frame.source, spec);
        self.channel_graph_revision = Some(snapshot.graph_revision);
        self.channel_format = format;
        self.channel_result = result.clone();
        result
    }

    fn resolve_channels(
        &mut self,
        snapshot: &ClientSnapshot,
        source: NodeIdentity,
        spec: &TimeSeriesView,
    ) -> Result<(), String> {
        self.channel_error = None;
        let current = match snapshot.ndarray_channels(source) {
            Ok(value) => value,
            Err(error) => {
                self.channel_error = Some(error.clone());
                if self.source_channels.take().is_some() {
                    self.channels_changed = true;
                }
                // Explicit raw/index-based views remain usable without a channel
                // discovery route. Saved named preferences require fresh proof.
                if self.presentation.channel_names.is_none() && !self.channels_changed {
                    return Ok(());
                }
                return Err(error);
            }
        };
        if let Some(previous) = &self.source_channels {
            if current.as_ref() != Some(previous) {
                self.source_channels = None;
                self.channels_changed = true;
                return Err(
                    "Source channel description or route changed; reload source to accept".into(),
                );
            }
            return Ok(());
        }
        let Some(current) = current else {
            return if self.presentation.channel_names.is_some() {
                Err("Awaiting source channel descriptions".into())
            } else {
                Ok(())
            };
        };
        // A newly selected exploratory source has no prior scalar selection.
        // Initialize it from the advertised channels, even for a partial catalog.
        // Configured views and already-admitted raw selections retain their indices.
        let initialize = self.presentation.preset_schema.is_none()
            && self.presentation.selected_source.is_some()
            && self.presentation.channel_names.is_none()
            && self.input_contract.is_none();
        let names = self.presentation.channel_names.clone().unwrap_or_else(|| {
            if initialize {
                current
                    .channels
                    .iter()
                    .take(self.channels(spec).len())
                    .map(|channel| channel.name.clone())
                    .collect()
            } else {
                self.channels(spec)
                    .iter()
                    .filter_map(|channel| {
                        current
                            .channels
                            .iter()
                            .find(|value| value.index == channel.index)
                            .map(|value| value.name.clone())
                    })
                    .collect()
            }
        });
        if self.presentation.channel_names.is_none() && names.len() != self.channels(spec).len() {
            return Err("A configured channel is absent from the source description".into());
        }
        let xy = if initialize && spec.is_xy() && names.len() == 2 {
            Some([names[0].clone(), names[1].clone()])
        } else {
            self.presentation.xy_channels.clone()
        };
        self.apply_named_channels(spec, &current, names, xy)?;
        self.source_channels = Some(current);
        Ok(())
    }

    pub(super) fn apply_named_channels(
        &mut self,
        spec: &TimeSeriesView,
        description: &NdArrayChannels,
        names: Vec<String>,
        xy: Option<[String; 2]>,
    ) -> Result<(), String> {
        let resolve = |name: &str| {
            description
                .channels
                .iter()
                .find(|channel| channel.name == name)
                .ok_or_else(|| format!("Source channel is unavailable: {name}"))
        };
        let channels = names
            .iter()
            .map(|name| {
                let channel = resolve(name)?;
                Ok(TimeSeriesChannel {
                    index: channel.index,
                    title: channel.title.clone(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        if channels.is_empty()
            || channels.len() > 64
            || names
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != names.len()
        {
            return Err("Select distinct source channels".into());
        }
        let mut axes = self
            .presentation
            .xy_axes
            .clone()
            .or_else(|| spec.xy_axes.clone());
        if axes.is_none() && spec.is_xy() {
            axes = Some(crate::operator_view::XyAxes {
                x_index: 0,
                y_index: 0,
                x_axis_title: String::new(),
                y_axis_title: String::new(),
                x_units: String::new(),
                y_units: String::new(),
                equal_axes: spec.equal_axes(),
                x_range: None,
                y_range: None,
            });
        }
        let mut xy_names = None;
        if let Some(axes) = &mut axes {
            let names = match xy {
                Some(names) => names,
                None => {
                    let at = |index| {
                        description
                            .channels
                            .iter()
                            .find(|channel| channel.index == index)
                            .map(|channel| channel.name.clone())
                            .ok_or("An X/Y channel is absent from the source description")
                    };
                    [at(axes.x_index)?, at(axes.y_index)?]
                }
            };
            if names[0] == names[1] {
                return Err("Select distinct X and Y channels".into());
            }
            let x = resolve(&names[0])?;
            let y = resolve(&names[1])?;
            axes.x_index = x.index;
            axes.y_index = y.index;
            axes.x_axis_title.clone_from(&x.title);
            axes.y_axis_title.clone_from(&y.title);
            axes.x_units = x
                .units
                .as_deref()
                .map(crate::units::display_units)
                .unwrap_or("units not published")
                .to_owned();
            axes.y_units = y
                .units
                .as_deref()
                .map(crate::units::display_units)
                .unwrap_or("units not published")
                .to_owned();
            xy_names = Some(names);
        }
        if let Some(next) = &axes {
            let changed = if let Some(previous) = &self.presentation.xy_channels {
                Some(previous) != xy_names.as_ref()
            } else {
                self.axes(spec).is_some_and(|previous| {
                    previous.x_index != next.x_index || previous.y_index != next.y_index
                })
            };
            if changed {
                if self.presentation.xy_channels.is_some() || self.presentation.xy_range.is_some() {
                    self.presentation.xy_range = None;
                    self.presentation.xy_auto_scale = Some(true);
                }
            } else if self.presentation.xy_range.is_none()
                && (self.presentation.xy_channels.is_none()
                    || self.presentation.xy_auto_scale.is_none())
            {
                // Bind positional defaults on first resolution or when restoring a
                // layout that inherited them. An explicit range lock waits for data.
                self.presentation.xy_range = self.configured_xy_range_for(spec, next);
            }
        }
        self.resolved_channels = channels;
        self.presentation
            .selected_channels
            .resize(names.len(), true);
        self.presentation.channel_names = Some(names);
        self.resolved_axes = axes;
        self.presentation.xy_channels = xy_names;
        self.presentation.units = None;
        self.clear();
        Ok(())
    }

    pub(super) fn channel_units<'a>(&'a self, index: usize, spec: &'a TimeSeriesView) -> &'a str {
        match &self.source_channels {
            Some(description) => description
                .channels
                .iter()
                .find(|channel| channel.index == index)
                .and_then(|channel| channel.units.as_deref())
                .map(crate::units::display_units)
                .unwrap_or("units not published"),
            None => self.units(spec),
        }
    }

    pub(super) fn named_xy_settings(&mut self, ui: &mut egui::Ui, spec: &TimeSeriesView) {
        if self.axes(spec).is_none() {
            return;
        }
        let Some(description) = self.source_channels.clone() else {
            return;
        };
        let Some(mut names) = self.presentation.xy_channels.clone() else {
            return;
        };
        let before = names.clone();
        Section::new("X/Y axes")
            .keywords(
                "X channel Y channel X source index Y source index X label Y label X units Y units",
            )
            .default_open(true)
            .show(ui, |ui| {
                show_settings_grid(ui, ("xy-source-channels", &spec.id), |ui| {
                    for (axis, name) in ["X", "Y"].into_iter().zip(&mut names) {
                        ui.label(format!("{axis} channel"));
                        channel_choice(ui, (&spec.id, axis), name, &description.channels);
                        ui.end_row();
                        ui.label(format!("{axis} units"));
                        settings_value(
                            ui,
                            description
                                .channels
                                .iter()
                                .find(|channel| channel.name == *name)
                                .and_then(|channel| channel.units.as_deref())
                                .map(crate::units::display_units)
                                .map(crate::units::compact_units)
                                .unwrap_or("Not published"),
                        );
                        ui.end_row();
                    }
                });
            });
        if names != before {
            let selected = names.to_vec();
            if let Err(error) = self.apply_named_channels(spec, &description, selected, Some(names))
            {
                ui.colored_label(ui.visuals().warn_fg_color, error);
            }
        }
    }

    pub(super) fn named_channel_settings(&mut self, ui: &mut egui::Ui, spec: &TimeSeriesView) {
        let Some(description) = self.source_channels.clone() else {
            return;
        };
        let Some(mut names) = self.presentation.channel_names.clone() else {
            return;
        };
        let before = names.clone();
        let mut remove = None;
        show_settings_grid(ui, ("named-series-channels", &spec.id), |ui| {
            for (index, name) in names.iter_mut().enumerate() {
                ui.checkbox(&mut self.presentation.selected_channels[index], "");
                ui.horizontal(|ui| {
                    channel_choice(ui, (&spec.id, index), name, &description.channels);
                    if ui
                        .add_enabled(before.len() > 1, egui::Button::new("Remove").small())
                        .clicked()
                    {
                        remove = Some(index);
                    }
                });
                ui.end_row();
                ui.label("Units");
                settings_value(
                    ui,
                    description
                        .channels
                        .iter()
                        .find(|channel| channel.name == *name)
                        .and_then(|channel| channel.units.as_deref())
                        .map(crate::units::display_units)
                        .map(crate::units::compact_units)
                        .unwrap_or("Not published"),
                );
                ui.end_row();
            }
        });
        if let Some(index) = remove {
            names.remove(index);
            self.presentation.selected_channels.remove(index);
        }
        if names.len() < 64
            && names.len() < description.channels.len()
            && ui.button("Add channel").clicked()
            && let Some(next) = description
                .channels
                .iter()
                .find(|channel| !names.contains(&channel.name))
        {
            names.push(next.name.clone());
        }
        if names != before
            && let Err(error) = self.apply_named_channels(spec, &description, names, None)
        {
            self.presentation
                .selected_channels
                .resize(before.len(), true);
            ui.colored_label(ui.visuals().warn_fg_color, error);
        }
    }
}

fn channel_choice(
    ui: &mut egui::Ui,
    id: impl egui::AsIdSalt,
    name: &mut String,
    channels: &[ChannelDescription],
) {
    let title = channels
        .iter()
        .find(|channel| channel.name == *name)
        .map_or("Unavailable", |channel| channel.title.as_str());
    egui::ComboBox::from_id_salt(id)
        .selected_text(title)
        .truncate()
        .show_ui(ui, |ui| {
            for channel in channels {
                ui.selectable_value(name, channel.name.clone(), &channel.title)
                    .on_hover_text(format!("{} · index {}", channel.name, channel.index));
            }
        });
}

#[cfg(test)]
#[path = "channel_tests.rs"]
mod tests;
