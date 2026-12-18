//! Read-only exploratory source selection and its per-connection input contract.

use super::*;
use crate::settings_search::Section;
use crate::{
    client::{NdArrayElementType, SourceMatchCriteria},
    operator_view::TimeSeriesChannel,
};

#[derive(Debug, PartialEq)]
pub(super) struct InputContract {
    pub(super) schema: String,
    element_type: NdArrayElementType,
    layout: NdArrayLayout,
    rank: u32,
    rows: u32,
    columns: u32,
}

impl From<&NdArrayFrameSnapshot> for InputContract {
    fn from(frame: &NdArrayFrameSnapshot) -> Self {
        Self {
            schema: frame.schema.clone(),
            element_type: frame.element_type,
            layout: frame.layout,
            rank: frame.native_rank,
            rows: frame.rows,
            columns: frame.columns,
        }
    }
}

pub(super) fn raw_axes(equal_axes: bool) -> crate::operator_view::XyAxes {
    crate::operator_view::XyAxes {
        x_index: 0,
        y_index: 1,
        x_axis_title: "Element 0".into(),
        y_axis_title: "Element 1".into(),
        x_units: "raw value".into(),
        y_units: "raw value".into(),
        equal_axes,
        x_range: None,
        y_range: None,
    }
}

impl TimeSeriesPanel {
    pub(super) fn channels<'a>(&'a self, spec: &'a TimeSeriesView) -> &'a [TimeSeriesChannel] {
        if self.source_channels.is_some() {
            return &self.resolved_channels;
        }
        self.presentation
            .channels
            .as_deref()
            .unwrap_or(&spec.channels)
    }

    pub(super) fn axes<'a>(
        &'a self,
        spec: &'a TimeSeriesView,
    ) -> Option<&'a crate::operator_view::XyAxes> {
        if self.source_channels.is_some() {
            self.resolved_axes.as_ref()
        } else {
            self.presentation.xy_axes.as_ref().or(spec.xy_axes.as_ref())
        }
    }

    pub(super) fn units<'a>(&'a self, spec: &'a TimeSeriesView) -> &'a str {
        self.units_for_channels(spec, |_| true)
    }

    pub(super) fn units_for_channels<'a>(
        &'a self,
        spec: &'a TimeSeriesView,
        visible: impl Fn(usize) -> bool,
    ) -> &'a str {
        if let Some(description) = &self.source_channels {
            let mut values = self
                .channels(spec)
                .iter()
                .enumerate()
                .filter(|(index, _)| visible(*index))
                .filter_map(|(_, channel)| {
                    description
                        .channels
                        .iter()
                        .find(|value| value.index == channel.index)
                });
            let units = |channel: &'a crate::client::ChannelDescription| {
                channel.units.as_deref().map(crate::units::display_units)
            };
            let first = values.next().and_then(units);
            return if values.all(|channel| units(channel) == first) {
                first.unwrap_or("units not published")
            } else {
                "mixed units"
            };
        }
        let units = self.presentation.units.as_deref().unwrap_or_else(|| {
            if self.presentation.selected_source.is_some() {
                "raw value"
            } else {
                &spec.units
            }
        });
        if self.presentation.selected_source.is_none()
            && spec.expected_schema == crate::schemas::PYRAMID_PUPIL_FLUX_ADU_F64_V1
            && units == "ADC counts"
        {
            crate::units::ADU_PER_EXPOSURE
        } else {
            crate::units::display_units(units)
        }
    }

    pub(super) fn reset_input(&mut self) {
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
    }

    pub(in crate::view_panel) fn select_source(
        &mut self,
        selection: Option<SourceMatchCriteria>,
        spec: &TimeSeriesView,
        snapshot: &ClientSnapshot,
    ) {
        if let (Some(kind), Some(source)) = (self.presentation.runtime, &selection) {
            self.runtime_title = Some(super::runtime::chart_title(&spec.id, kind, source));
        }
        self.presentation.preset_schema = None;
        self.presentation.period = None;
        self.presentation.selected_source = selection;
        // A different source can publish different units. Never carry a fixed
        // display range onto it, or overwrite the configured source's defaults.
        self.presentation.xy_range = None;
        self.presentation.xy_auto_scale =
            (spec.is_xy() && self.presentation.selected_source.is_some()).then_some(true);
        self.presentation.channel_names = self
            .presentation
            .selected_source
            .is_none()
            .then(|| spec.named_channels().map(<[String]>::to_vec))
            .flatten();
        self.presentation.xy_channels = self
            .presentation
            .selected_source
            .is_none()
            .then(|| spec.xy_channels.clone())
            .flatten();
        self.presentation.units = None;
        self.presentation.xy_axes = (self.presentation.selected_source.is_some() && spec.is_xy())
            .then(|| raw_axes(spec.equal_axes()));
        self.presentation.channels = self.presentation.selected_source.as_ref().map(|_| {
            let count = if spec.is_xy() { 2 } else { 1 };
            (0..count)
                .map(|index| TimeSeriesChannel {
                    index,
                    title: format!("Element {index}"),
                })
                .collect()
        });
        self.presentation.selected_channels = vec![
            true;
            self.presentation.channels.as_ref().map_or_else(
                || spec.channel_count(),
                Vec::len
            )
        ];
        self.source = None;
        self.reset_input();
        self.update(snapshot, spec);
    }

    pub(super) fn source_settings(
        &mut self,
        ui: &mut egui::Ui,
        spec: &TimeSeriesView,
        snapshot: &ClientSnapshot,
    ) {
        let mut selection = self.presentation.selected_source.clone();
        let mut restore_configured = false;
        Section::new("Source").keywords("Ndarray source Observation Reload source").default_open(true).show(ui, |ui| {
            show_settings_grid(ui, ("series-source-grid", &spec.id), |ui| {
                let source_label = ui.label("Ndarray source");
                egui::ComboBox::from_id_salt(("series-source", &spec.id))
                    .selected_text(selection.as_ref().map_or(spec.source.node_name.as_str(), |source| &source.name))
                    .truncate().show_ui(ui, |ui| {
                        for (node, label) in ChartSettings::source_choices(self.presentation.runtime.is_none().then_some(&spec.source), snapshot) {
                            let value = node.map(SourceMatchCriteria::from_node);
                            if ui.selectable_value(&mut selection, value, label).clicked() {
                                restore_configured = node.is_none();
                            }
                        }
                    }).response.labelled_by(source_label.id);
                ui.end_row();
                if self.presentation.selected_source.is_some() || self.channels_changed {
                    ui.label("Observation");
                    if ui.button("Reload source")
                        .on_hover_text("Accept the current source schema and scalar format/shape; clear previous history. This only changes GUI observation.")
                        .clicked() {
                        self.reset_input();
                        self.update(snapshot, spec);
                    }
                    ui.end_row();
                }
            });
        });
        if restore_configured || selection != self.presentation.selected_source {
            self.select_source(selection, spec, snapshot);
        }
    }

    pub(super) fn source_metadata_rows(
        &self,
        spec: &TimeSeriesView,
    ) -> Vec<(&'static str, String)> {
        let schema = self.input_contract.as_ref().map_or_else(
            || {
                if self.presentation.selected_source.is_some() {
                    "Awaiting first valid frame"
                } else {
                    spec.expected_schema.as_str()
                }
            },
            |contract| contract.schema.as_str(),
        );
        let mut rows = vec![("Schema", schema.to_owned())];
        if let Some(contract) = &self.input_contract {
            rows.extend([
                (
                    "Format",
                    format!("{:?} · {:?}", contract.element_type, contract.layout),
                ),
                (
                    "Shape",
                    format!(
                        "rank {} · {} × {}",
                        contract.rank, contract.rows, contract.columns
                    ),
                ),
            ]);
        }
        if let Some(error) = &self.channel_error {
            rows.push(("Channel description", error.clone()));
        }
        rows.extend([
            (
                "Channels",
                if self.source_channels.is_some() {
                    "Published by source"
                } else {
                    "Names not published or unavailable"
                }
                .into(),
            ),
            (
                "Clock",
                if self.presentation.selected_source.is_none()
                    && spec.sample_period_seconds.is_some()
                {
                    "Configured model period"
                } else {
                    "Elapsed SPA Header PTS"
                }
                .into(),
            ),
        ]);
        rows
    }

    pub(super) fn source_metadata(&self, ui: &mut egui::Ui, spec: &TimeSeriesView) {
        Section::new("Metadata")
            .keywords("Schema Format Shape Channel description Channels Clock")
            .show(ui, |ui| {
                show_settings_grid(ui, ("series-metadata", &spec.id), |ui| {
                    for (label, value) in self.source_metadata_rows(spec) {
                        ui.label(label);
                        settings_value(ui, &value);
                        ui.end_row();
                    }
                });
            });
    }

    pub(super) fn xy_settings(&mut self, ui: &mut egui::Ui, spec: &TimeSeriesView) {
        if self.source_channels.is_some() {
            self.named_xy_settings(ui, spec);
            return;
        }
        if self.presentation.xy_channels.is_some() {
            if self.source.is_some() {
                ui.weak("Source channel descriptions unavailable");
            }
            return;
        }
        let Some(mut axes) = self
            .presentation
            .xy_axes
            .as_ref()
            .or(spec.xy_axes.as_ref())
            .cloned()
        else {
            return;
        };
        let before = axes.clone();
        let channels = self.channels(spec).to_vec();
        let configured_names = self.presentation.selected_source.is_none();
        Section::new("X/Y axes")
            .keywords(
                "X channel Y channel X source index Y source index X label Y label X units Y units",
            )
            .default_open(true)
            .show(ui, |ui| {
                show_settings_grid(ui, ("xy-axes", &spec.id), |ui| {
                    for (label, index, title, units) in [
                        (
                            "X",
                            &mut axes.x_index,
                            &mut axes.x_axis_title,
                            &mut axes.x_units,
                        ),
                        (
                            "Y",
                            &mut axes.y_index,
                            &mut axes.y_axis_title,
                            &mut axes.y_units,
                        ),
                    ] {
                        if configured_names {
                            ui.label(format!("{label} channel"));
                            let previous = *index;
                            egui::ComboBox::from_id_salt((&spec.id, label, "configured-channel"))
                                .selected_text(
                                    channels
                                        .iter()
                                        .find(|channel| channel.index == *index)
                                        .map_or("Unavailable", |channel| channel.title.as_str()),
                                )
                                .truncate()
                                .show_ui(ui, |ui| {
                                    for channel in &channels {
                                        ui.selectable_value(index, channel.index, &channel.title)
                                            .on_hover_text(format!(
                                                "Source index {}",
                                                channel.index
                                            ));
                                    }
                                });
                            if *index != previous
                                && let Some(channel) =
                                    channels.iter().find(|channel| channel.index == *index)
                            {
                                title.clone_from(&channel.title);
                            }
                        } else {
                            ui.label(format!("{label} source index"));
                            ui.add(egui::DragValue::new(index).range(0..=65535));
                        }
                        ui.end_row();
                        ui.label(format!("{label} label"));
                        ui.add(egui::TextEdit::singleline(title).char_limit(160));
                        ui.end_row();
                        ui.label(format!("{label} units"));
                        let mut text = crate::units::compact_units(units).to_owned();
                        if ui
                            .add(egui::TextEdit::singleline(&mut text).char_limit(160))
                            .changed()
                        {
                            *units = text;
                        }
                        ui.end_row();
                    }
                });
            });
        if axes != before {
            self.set_xy_axes(spec, axes);
        }
    }

    pub(super) fn set_xy_axes(
        &mut self,
        spec: &TimeSeriesView,
        axes: crate::operator_view::XyAxes,
    ) -> bool {
        if axes.x_index == axes.y_index
            || [
                &axes.x_axis_title,
                &axes.y_axis_title,
                &axes.x_units,
                &axes.y_units,
            ]
            .iter()
            .any(|text| !valid_text(text, 160))
        {
            return false;
        }
        let mut channels = self.channels(spec).to_vec();
        for index in [axes.x_index, axes.y_index] {
            if !channels.iter().any(|channel| channel.index == index) {
                channels.push(TimeSeriesChannel {
                    index,
                    title: format!("Element {index}"),
                });
            }
        }
        if !valid_channels(&channels) {
            return false;
        }
        let previous = self.axes(spec);
        let changed_indices = previous
            .is_none_or(|before| before.x_index != axes.x_index || before.y_index != axes.y_index);
        self.reset_plot |= previous.and_then(|before| self.equal_axes_aspect(before))
            != self.equal_axes_aspect(&axes);
        self.presentation
            .selected_channels
            .resize(channels.len(), true);
        self.presentation.channels = Some(channels);
        self.presentation.xy_axes = Some(axes);
        if changed_indices {
            self.presentation.xy_range = None;
            self.presentation.xy_auto_scale = Some(true);
            self.channel_graph_revision = None;
            self.clear();
        }
        true
    }

    pub(super) fn configured_xy_range_for(
        &self,
        spec: &TimeSeriesView,
        axes: &crate::operator_view::XyAxes,
    ) -> Option<[[f64; 2]; 2]> {
        let configured = spec.xy_axes.as_ref()?;
        if self.presentation.selected_source.is_some()
            || configured.x_index != axes.x_index
            || configured.y_index != axes.y_index
        {
            return None;
        }
        Some([configured.x_range?, configured.y_range?])
    }

    fn fixed_xy_range(&self, spec: &TimeSeriesView) -> Option<[[f64; 2]; 2]> {
        self.presentation.xy_range.or_else(|| {
            if self.presentation.xy_channels.is_some() {
                return None;
            }
            self.configured_xy_range_for(spec, self.axes(spec)?)
        })
    }

    pub(in crate::view_panel) fn xy_range(&self, spec: &TimeSeriesView) -> Option<[[f64; 2]; 2]> {
        if self.presentation.xy_auto_scale == Some(true) {
            return None;
        }
        self.fixed_xy_range(spec).or_else(|| {
            // Allow manual edits while a range lock is waiting for its first sample.
            (self.presentation.xy_auto_scale == Some(false)).then_some([[-1., 1.]; 2])
        })
    }

    pub(super) fn capture_xy_range(&mut self, spec: &TimeSeriesView) {
        if self.presentation.xy_auto_scale != Some(false)
            || self.history.is_empty()
            || self.fixed_xy_range(spec).is_some()
        {
            return;
        }
        let Some(indices) = self.axes(spec).and_then(|axes| self.xy_indices(spec, axes)) else {
            return;
        };
        let [start, _] = self.time_bounds();
        self.presentation.xy_range = Some(indices.map(|index| {
            let radius = self
                .visible_history(start)
                .map(|point| point.values[index].abs())
                .fold(0., f64::max);
            let radius = if radius > 0. && (2. * radius).is_finite() {
                radius
            } else {
                1.
            };
            [-radius, radius]
        }));
    }

    fn lock_xy_range(&mut self, spec: &TimeSeriesView) {
        self.presentation.xy_auto_scale = Some(false);
        self.capture_xy_range(spec);
        self.reset_plot = true;
    }

    pub(super) fn set_xy_autoscale(&mut self, spec: &TimeSeriesView, automatic: bool) {
        if automatic {
            self.presentation.xy_auto_scale = Some(true);
            self.reset_plot = true;
        } else {
            self.lock_xy_range(spec);
        }
    }

    pub(super) fn center_xy_on_zero(&mut self, spec: &TimeSeriesView) {
        self.lock_xy_range(spec);
        if let Some(ranges) = self.fixed_xy_range(spec) {
            self.set_xy_range(ranges.map(|range| {
                let radius = range[0].abs().max(range[1].abs());
                [-radius, radius]
            }));
        }
    }

    pub(super) fn set_xy_range(&mut self, ranges: [[f64; 2]; 2]) -> bool {
        if !valid_xy_range(ranges) {
            return false;
        }
        self.presentation.xy_range = Some(ranges);
        self.reset_plot = true;
        true
    }

    pub(super) fn xy_plot_settings(&mut self, ui: &mut egui::Ui, spec: &TimeSeriesView) {
        if !spec.is_xy() {
            return;
        }
        Section::new("Plot range")
            .keywords("Auto range Autoscale Center on zero X min X max Y min Y max Scale Equal axis scale")
            .default_open(true)
            .show(ui, |ui| {
                use super::{ChartSetting, ChartSettings};
                let mut settings = ChartSettings { panel: self, spec };
                ui.horizontal_wrapped(|ui| {
                    for field in ChartSetting::PLOT_RANGE {
                        let changed = match settings.toggle_state(field) {
                            Some(mut enabled) => ui.checkbox(&mut enabled, field.label()).changed(),
                            None => ui.button(field.label()).clicked(),
                        };
                        if changed {
                            settings.activate(field);
                        }
                    }
                });
                if let Some(mut ranges) = settings.range() {
                    let before = ranges;
                    show_settings_grid(ui, ("xy-range", &spec.id), |ui| {
                        for (field, _) in ChartSetting::bounds(before) {
                            let ChartSetting::Bound { axis, upper } = field else { unreachable!() };
                            let range = &mut ranges[axis];
                            let label = ui.label(field.label());
                            let edit_id = ui.next_auto_id().with("range before edit");
                            // A change of prefix during a drag or while committing text would
                            // reinterpret a value entered in the previous prefix.
                            let display_range = ui.data(|data| data.get_temp(edit_id)).unwrap_or(before);
                            let unit = settings.range_display_units(display_range)[axis];
                            let speed = (unit.to_display(range[1] - range[0]) * 0.01).max(f64::MIN_POSITIVE);
                            let value = &mut range[usize::from(upper)];
                            let mut display = unit.to_display(*value);
                            let mut editor = egui::DragValue::new(&mut display)
                                .speed(speed)
                                .update_while_editing(false);
                            if !unit.label().is_empty() {
                                editor = editor.suffix(format!(" {}", unit.label()));
                            }
                            let response = ui.add(editor).labelled_by(label.id);
                            if response.changed() {
                                *value = unit.to_native(display);
                            }
                            let editing = response.has_focus() || response.dragged();
                            ui.data_mut(|data| {
                                if editing {
                                    data.insert_temp(edit_id, display_range);
                                } else {
                                    data.remove::<[[f64; 2]; 2]>(edit_id);
                                }
                            });
                            ui.end_row();
                        }
                    });
                    if ranges != before {
                        let _ = settings.set_range(ranges);
                    }
                    ui.weak("Fixed bounds; equal axis scale may add space on one axis.");
                }
            });
    }

    pub(super) fn channel_settings(&mut self, ui: &mut egui::Ui, spec: &TimeSeriesView) {
        if self.source_channels.is_some() {
            self.named_channel_settings(ui, spec);
            return;
        }
        if self.presentation.channel_names.is_some() {
            if self.source.is_some() {
                ui.weak("Source channel descriptions unavailable");
            }
            return;
        }

        let mut channels = self.channels(spec).to_vec();
        let before = channels.clone();
        let mut remove = None;
        let width = ui.available_width();
        let show_visibility = !spec.is_xy();
        let widths = if show_visibility {
            vec![36., 62., (width - 156.).max(30.), 58.]
        } else {
            vec![62., (width - 120.).max(30.), 58.]
        };
        ui.allocate_ui(
            egui::vec2(width, (28. * (channels.len() + 1) as f32 + 8.).min(260.)),
            |ui| {
                egui_table::Table::new()
                    .id_salt(("series-channel-table", &spec.id))
                    .num_rows(channels.len() as u64)
                    .columns(
                        widths
                            .into_iter()
                            .map(|width| egui_table::Column::new(width).range(width..=width))
                            .collect::<Vec<_>>(),
                    )
                    .headers([egui_table::HeaderRow::new(28.)])
                    .show(
                        ui,
                        &mut ChannelTable {
                            channels: &mut channels,
                            selected: &mut self.presentation.selected_channels,
                            remove: &mut remove,
                            show_visibility,
                        },
                    );
            },
        );
        if let Some(index) = remove.filter(|_| channels.len() > 1) {
            channels.remove(index);
            self.presentation.selected_channels.remove(index);
        }
        if channels.len() < 64
            && ui.button("Add channel").clicked()
            && let Some(index) =
                (0..=65535).find(|index| channels.iter().all(|channel| channel.index != *index))
        {
            channels.push(TimeSeriesChannel {
                index,
                title: format!("Element {index}"),
            });
            self.presentation.selected_channels.push(true);
        }
        if channels != before {
            if valid_channels(&channels)
                && self
                    .presentation
                    .xy_axes
                    .as_ref()
                    .or(spec.xy_axes.as_ref())
                    .is_none_or(|axes| {
                        [axes.x_index, axes.y_index]
                            .iter()
                            .all(|index| channels.iter().any(|channel| channel.index == *index))
                    })
            {
                self.presentation.channels = Some(channels);
                self.channel_graph_revision = None;
                self.clear();
            } else {
                // Invalid duplicate indices or empty labels never enter execution ownership.
                self.presentation
                    .selected_channels
                    .resize(before.len(), true);
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Keep both X/Y axes, distinct indices and nonempty labels",
                );
            }
        }
        let mut units = crate::units::compact_units(self.units(spec)).to_owned();
        show_settings_grid(ui, ("series-units", &spec.id), |ui| {
            ui.label("Units");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut units)
                        .char_limit(160)
                        .desired_width(ui.available_width()),
                )
                .changed()
                && valid_text(&units, 160)
            {
                self.presentation.units = Some(units);
            }
            ui.end_row();
        });
    }
}

struct ChannelTable<'a> {
    channels: &'a mut [TimeSeriesChannel],
    selected: &'a mut [bool],
    remove: &'a mut Option<usize>,
    show_visibility: bool,
}

impl egui_table::TableDelegate for ChannelTable<'_> {
    fn header_cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::HeaderCellInfo) {
        ui.add(
            egui::Label::new(
                ["Show", "Index", "Label", ""]
                    [cell.group_index + usize::from(!self.show_visibility)],
            )
            .truncate(),
        );
    }

    fn cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::CellInfo) {
        let index = cell.row_nr as usize;
        egui::Frame::new().inner_margin(2).show(ui, |ui| {
            let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
            match cell.col_nr + usize::from(!self.show_visibility) {
                0 => {
                    ui.checkbox(&mut self.selected[index], "");
                }
                1 => {
                    ui.add_sized(
                        size,
                        egui::DragValue::new(&mut self.channels[index].index).range(0..=65535),
                    );
                }
                2 => {
                    ui.add_sized(
                        size,
                        egui::TextEdit::singleline(&mut self.channels[index].title).char_limit(160),
                    );
                }
                3 => {
                    if ui
                        .add_enabled(self.channels.len() > 1, egui::Button::new("Remove").small())
                        .clicked()
                    {
                        *self.remove = Some(index);
                    }
                }
                _ => unreachable!(),
            }
        });
    }
}

pub(super) fn valid_text(value: &str, maximum: usize) -> bool {
    !value.trim().is_empty() && value.len() <= maximum && !value.chars().any(char::is_control)
}

pub(super) fn valid_channels(channels: &[TimeSeriesChannel]) -> bool {
    (1..=64).contains(&channels.len())
        && channels.iter().enumerate().all(|(index, channel)| {
            channel.index <= 65535
                && valid_text(&channel.title, 160)
                && channels[..index]
                    .iter()
                    .all(|prior| prior.index != channel.index)
        })
}

pub(super) fn valid_source(source: &SourceMatchCriteria) -> bool {
    source.is_ndarray_source()
        && valid_text(&source.name, 4096)
        && source.media_name.len() <= 4096
        && !source.media_name.chars().any(char::is_control)
}
