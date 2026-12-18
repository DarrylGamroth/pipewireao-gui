use crossterm::event::KeyCode;
use pipewireao_gui::{
    client::{ClientSnapshot, NodeIdentity, SourceMatchCriteria},
    operator_view::TimeSeriesChannel,
    units::compact_units,
    view_panel::{AnalysisGraph, ChartSetting, ChartSettings, Operation, SpectrumSettings},
};
use ratatui::{
    Frame,
    layout::{Position, Rect},
};

use crate::settings::{Action, Section};

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Field {
    SpectrumToggle(usize),
    SpectrumLimit(usize),
    ResetDisplay,
    ExportCsv,
    Name,
    LinkCursor,
    Cursor,
    Stage(usize),
    Preset,
    Window,
    Source,
    Reload,
    AxisChannel(usize),
    AxisIndex(usize),
    AxisLabel(usize),
    AxisUnits(usize),
    Chart(ChartSetting),
    ChannelVisible(usize),
    ChannelName(usize),
    ChannelIndex(usize),
    ChannelLabel(usize),
    RemoveChannel(usize),
    AddChannel,
    Units,
    ReadOnly(&'static str),
}

type Row = crate::settings::Row<Field>;
type Sections = Vec<Section<&'static str, Field>>;

fn read_only(label: &'static str, value: impl Into<String>) -> Row {
    Row::read_only(Field::ReadOnly(label), label, value)
}

fn sections(settings: &ChartSettings<'_>, view_id: &str) -> Sections {
    let presentation = settings.presentation();
    let name = Row::new(Field::Name, "Chart name", presentation.name.clone());
    let source = settings.configured_source();
    if let Some(mut options) = presentation.spectrum {
        let mut rows = SpectrumSettings::LIMITS
            .into_iter()
            .zip([options.minimum_hz, options.maximum_hz])
            .enumerate()
            .map(|(i, (label, value))| Row::new(Field::SpectrumLimit(i), label, value.to_string()))
            .collect::<Vec<_>>();
        rows.extend(SpectrumSettings::TOGGLES.into_iter().enumerate().map(
            |(i, (label, toggle))| {
                Row::toggle(Field::SpectrumToggle(i), label, *toggle(&mut options))
            },
        ));
        rows.push(Row::toggle(
            Field::Chart(ChartSetting::Pause),
            "Freeze spectrum",
            settings.toggle_state(ChartSetting::Pause).unwrap_or(false),
        ));
        rows.push(Row::new(Field::ResetDisplay, "Reset display", ""));
        let channels = settings
            .channels()
            .iter()
            .zip(&presentation.selected_channels)
            .enumerate()
            .map(|(i, (channel, &show))| {
                Row::toggle(
                    Field::ChannelVisible(i),
                    format!("Show {}", channel.title),
                    show,
                )
            })
            .collect();
        return vec![
            Section::new("Spectrum", "Spectrum", {
                rows.push(name);
                rows
            }),
            Section::new("Channels", "Channels", channels),
            Section::new(
                "Estimator",
                "Estimator",
                vec![
                    read_only("Window", "Hann · 50% overlap"),
                    read_only(
                        "Graph",
                        settings
                            .spectrum_estimator()
                            .unwrap_or_else(|| "Unavailable".into()),
                    ),
                ],
            ),
            Section::new(
                "Export",
                "Export",
                vec![Row::new(Field::ExportCsv, "CSV path", "")],
            ),
            Section::new(
                "Details",
                "Details",
                vec![
                    read_only("View ID", view_id),
                    read_only("Node name", &source.node_name),
                    read_only("Media name", &source.media_name),
                ],
            ),
        ];
    }
    let mut input = vec![Row::choice(
        Field::Source,
        "Ndarray source",
        presentation
            .selected_source
            .as_ref()
            .map_or(source.node_name.as_str(), |source| &source.name),
    )];
    if settings.can_reload_source() {
        input.push(Row::new(Field::Reload, "Reload source", ""));
    }
    input.push(name);
    let mut sections = vec![("Source", input)];
    if settings.is_xy() {
        let mut axes_rows = Vec::new();
        if let Some(axes) = settings.axes() {
            let published = presentation.xy_channels.is_some();
            for (axis, (index, title, units)) in [
                (axes.x_index, &axes.x_axis_title, &axes.x_units),
                (axes.y_index, &axes.y_axis_title, &axes.y_units),
            ]
            .into_iter()
            .enumerate()
            {
                let label = axis_name(axis);
                if !published && presentation.selected_source.is_some() {
                    axes_rows.push(Row::new(
                        Field::AxisIndex(axis),
                        format!("{label} source index"),
                        index.to_string(),
                    ));
                } else {
                    let channel = settings
                        .channels()
                        .iter()
                        .find(|channel| channel.index == index);
                    axes_rows.push(Row::choice(
                        Field::AxisChannel(axis),
                        format!("{label} channel"),
                        channel.map_or("Unavailable", |channel| channel.title.as_str()),
                    ));
                }
                if published {
                    axes_rows.push(read_only(
                        if axis == 0 { "X units" } else { "Y units" },
                        compact_units(units),
                    ));
                } else {
                    axes_rows.extend([
                        Row::new(Field::AxisLabel(axis), format!("{label} label"), title),
                        Row::new(
                            Field::AxisUnits(axis),
                            format!("{label} units"),
                            compact_units(units),
                        ),
                    ]);
                }
            }
        } else {
            axes_rows.push(read_only(
                "Channels",
                "Source channel descriptions unavailable",
            ));
        }
        sections.push(("X/Y axes", axes_rows));
        let mut range_rows: Vec<_> = ChartSetting::PLOT_RANGE
            .into_iter()
            .map(|field| chart_row(settings, field))
            .collect();
        if let Some(range) = settings.range() {
            let units = settings.range_display_units(range);
            range_rows.extend(ChartSetting::bounds(range).map(|(field, value)| {
                let ChartSetting::Bound { axis, .. } = field else {
                    unreachable!()
                };
                let unit = units[axis];
                let name = field.label();
                let label = if unit.label().is_empty() {
                    name.to_owned()
                } else {
                    format!("{name} ({})", unit.label())
                };
                Row::new(
                    Field::Chart(field),
                    label,
                    unit.to_display(value).to_string(),
                )
            }));
        }
        sections.push(("Plot range", range_rows));
    } else {
        sections.push(("Channels", channel_rows(settings)));
    }
    let analysis = vec![
        Row::toggle(
            Field::LinkCursor,
            "Link cursor by source timestamp",
            presentation.link_cursor,
        ),
        Row::new(
            Field::Cursor,
            "Seconds before latest",
            settings
                .cursor_age()
                .map(|v| v.to_string())
                .unwrap_or_default(),
        ),
        Row::new(Field::ExportCsv, "CSV path", ""),
    ];
    let graph = presentation.graph;
    sections.push((
        "Signal processing",
        vec![
            Row::new(Field::Preset, "Preset", graph.description()),
            Row::new(Field::Stage(0), "Stage 1", graph.stages[0].label()),
            Row::new(Field::Stage(1), "Stage 2", graph.stages[1].label()),
            Row::new(Field::Window, "Window (samples)", graph.window.to_string()),
        ],
    ));
    sections.extend([
        ("Inspect", analysis),
        (
            "History",
            ChartSetting::history(settings.is_xy())
                .map(|field| chart_row(settings, field))
                .collect(),
        ),
        (
            "Metadata",
            settings
                .metadata_rows()
                .into_iter()
                .map(|(label, value)| read_only(label, value))
                .collect(),
        ),
        (
            "Details",
            vec![
                read_only("View ID", view_id),
                read_only(
                    "View type",
                    if settings.is_xy() {
                        "X–Y"
                    } else {
                        "Time series"
                    },
                ),
                read_only("Node name", source.node_name.as_str()),
                read_only("Media name", source.media_name.as_str()),
            ],
        ),
    ]);
    sections
        .into_iter()
        .map(|(title, rows)| Section::new(title, title, rows))
        .collect()
}

fn chart_row(settings: &ChartSettings<'_>, setting: ChartSetting) -> Row {
    let field = Field::Chart(setting);
    let label = setting.label();
    if let Some(enabled) = settings.toggle_state(setting) {
        return Row::toggle(field, label, enabled);
    }
    match setting {
        ChartSetting::Persistence => Row::new(
            field,
            label,
            settings.presentation().persistence.to_string(),
        ),
        ChartSetting::TimeWindow => Row::new(
            field,
            label,
            settings.presentation().time_window_seconds.to_string(),
        ),
        ChartSetting::RetainedFrames => {
            let (retained, capacity) = settings.retained_frames();
            Row::read_only(
                field,
                label,
                format!("{retained} / {capacity} · {}", settings.coverage()),
            )
        }
        ChartSetting::Clear | ChartSetting::CenterOnZero => Row::new(field, label, ""),
        _ => unreachable!("Only text and action settings reach this match"),
    }
}

fn axis_name(axis: usize) -> &'static str {
    ["X", "Y"][axis]
}

fn channel_rows(settings: &ChartSettings<'_>) -> Vec<Row> {
    let named = settings.presentation().channel_names.is_some();
    if named && settings.source_channels().is_none() {
        return vec![read_only(
            "Channels",
            "Source channel descriptions unavailable",
        )];
    }
    let channels = settings.channels();
    let mut rows = Vec::new();
    for (index, (channel, &visible)) in channels
        .iter()
        .zip(&settings.presentation().selected_channels)
        .enumerate()
    {
        let number = index + 1;
        rows.push(Row::toggle(
            Field::ChannelVisible(index),
            format!("Show {}", channel.title),
            visible,
        ));
        if named {
            rows.push(Row::choice(
                Field::ChannelName(index),
                format!("Channel {number}"),
                &channel.title,
            ));
        } else {
            rows.extend([
                Row::new(
                    Field::ChannelIndex(index),
                    format!("Channel {number} index"),
                    channel.index.to_string(),
                ),
                Row::new(
                    Field::ChannelLabel(index),
                    format!("Channel {number} label"),
                    &channel.title,
                ),
            ]);
        }
        if channels.len() > 1 {
            rows.push(Row::new(
                Field::RemoveChannel(index),
                format!("Remove channel {number}"),
                "",
            ));
        }
    }
    if channels.len() < 64 {
        rows.push(Row::new(Field::AddChannel, "Add channel", ""));
    }
    rows.push(if named {
        read_only("Units", compact_units(settings.units()))
    } else {
        Row::new(Field::Units, "Units", compact_units(settings.units()))
    });
    rows
}

enum Choice {
    Stage(Operation),
    Preset([Operation; 2]),
    Source(Option<(NodeIdentity, SourceMatchCriteria)>),
    Axis(usize),
    Named(String),
}

pub struct Settings(
    crate::settings::Settings<&'static str, Field, f64, Choice>,
    String,
);

impl Default for Settings {
    fn default() -> Self {
        let mut renderer = crate::settings::Settings::default();
        for section in [
            "Source",
            "X/Y axes",
            "Plot range",
            "Channels",
            "History",
            "Spectrum",
            "Estimator",
        ] {
            renderer.open([section]);
        }
        Self(renderer, String::new())
    }
}

impl Settings {
    pub fn rename(name: String) -> Self {
        let mut settings = Self::default();
        settings
            .0
            .begin_edit(Row::new(Field::Name, "Chart name", name), 1.);
        settings
    }
    pub fn entering_text(&self) -> bool {
        self.0.entering_text()
    }

    pub fn input_mode(&self) -> Option<crate::settings::InputMode> {
        self.0.input_mode()
    }

    pub fn handles(&self, key: KeyCode) -> bool {
        self.0.handles(key)
    }

    pub fn click(&mut self, position: Position) -> bool {
        self.0.click(position)
    }

    pub fn key(
        &mut self,
        key: KeyCode,
        settings: &mut ChartSettings<'_>,
        snapshot: &ClientSnapshot,
        view_id: &str,
    ) {
        match self.0.key(key, || sections(settings, view_id)) {
            Some(Action::Choose(field, choice)) => {
                if let Err(error) = apply_choice(settings, snapshot, field, choice) {
                    self.0.show_error(error);
                }
            }
            Some(Action::Activate(row)) => match row.field {
                Field::Stage(_)
                | Field::Preset
                | Field::Source
                | Field::AxisChannel(_)
                | Field::ChannelName(_) => {
                    let entries = choices(settings, snapshot, row.field);
                    self.0.begin_choices(row, entries);
                }
                Field::SpectrumToggle(index) => {
                    if let Some(options) = settings.spectrum_settings() {
                        let value = SpectrumSettings::TOGGLES[index].1(options);
                        *value = !*value;
                    }
                }
                Field::ResetDisplay => settings.reset_spectrum_display(),
                Field::LinkCursor => settings.link_cursor(!settings.presentation().link_cursor),
                Field::ExportCsv => self.0.begin_text_edit(row, 1., 4096),
                Field::Reload => settings.reload_source(snapshot),
                Field::Chart(field)
                    if settings.toggle_state(field).is_some()
                        || matches!(field, ChartSetting::Clear | ChartSetting::CenterOnZero) =>
                {
                    settings.activate(field);
                }
                Field::ChannelVisible(index) => settings.toggle_channel(index),
                Field::AddChannel | Field::RemoveChannel(_) => {
                    if let Err(error) = resize_channels(settings, row.field) {
                        self.0.show_error(error);
                    }
                }
                _ => {
                    let factor = match (row.field, settings.range()) {
                        (Field::Chart(ChartSetting::Bound { axis, .. }), Some(range)) => {
                            settings.range_display_units(range)[axis].factor()
                        }
                        _ => 1.0,
                    };
                    self.0.begin_edit(row, factor);
                }
            },
            Some(Action::Apply(edit)) => {
                if edit.field == Field::ExportCsv {
                    let path = edit.text.text().trim();
                    match save_csv(settings, path) {
                        Ok(()) => self.1 = format!("Saved {path}"),
                        Err(error) => self.0.reject(edit, error),
                    }
                    return;
                }
                if let Err(error) = apply(settings, edit.field, edit.text.text().trim(), edit.token)
                {
                    self.0.reject(edit, error);
                }
            }
            None => {}
        }
    }

    pub fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        title: &str,
        view_id: &str,
        settings: &ChartSettings<'_>,
    ) -> Rect {
        self.0
            .draw(frame, area, title, sections(settings, view_id), &self.1)
    }
}

fn choices(
    settings: &ChartSettings<'_>,
    snapshot: &ClientSnapshot,
    field: Field,
) -> Vec<(Choice, String, bool)> {
    let presentation = settings.presentation();
    match field {
        Field::Preset => AnalysisGraph::PRESETS
            .into_iter()
            .map(|(label, steps)| {
                (
                    Choice::Preset(steps),
                    label.to_owned(),
                    steps == presentation.graph.stages,
                )
            })
            .collect(),
        Field::Stage(i) => Operation::ALL
            .into_iter()
            .map(|op| {
                (
                    Choice::Stage(op),
                    op.label().to_owned(),
                    op == presentation.graph.stages[i],
                )
            })
            .collect(),
        Field::Source => settings
            .selectable_sources(snapshot)
            .map(|(node, label)| {
                let selected = match (node, &presentation.selected_source) {
                    (None, None) => true,
                    (Some(node), Some(source)) => source.matches(node),
                    _ => false,
                };
                (
                    Choice::Source(
                        node.and_then(|n| Some((n.identity?, SourceMatchCriteria::from_node(n)))),
                    ),
                    label,
                    selected,
                )
            })
            .collect(),
        Field::AxisChannel(axis) if presentation.xy_channels.is_none() => {
            let Some(axes) = settings.axes() else {
                return Vec::new();
            };
            let indices = [axes.x_index, axes.y_index];
            settings
                .channels()
                .iter()
                .filter(|c| c.index != indices[1 - axis])
                .map(|c| {
                    (
                        Choice::Axis(c.index),
                        c.title.clone(),
                        c.index == indices[axis],
                    )
                })
                .collect()
        }
        Field::AxisChannel(index) | Field::ChannelName(index) => {
            let Some(names) = presentation
                .xy_channels
                .as_ref()
                .map(|a| a.as_slice())
                .or(presentation.channel_names.as_deref())
            else {
                return Vec::new();
            };
            settings
                .source_channels()
                .unwrap_or_default()
                .iter()
                .filter(|c| {
                    names
                        .iter()
                        .enumerate()
                        .all(|(i, name)| i == index || name != &c.name)
                })
                .map(|c| {
                    (
                        Choice::Named(c.name.clone()),
                        c.title.clone(),
                        names.get(index) == Some(&c.name),
                    )
                })
                .collect()
        }
        _ => unreachable!(),
    }
}

fn apply_choice(
    settings: &mut ChartSettings<'_>,
    snapshot: &ClientSnapshot,
    field: Field,
    choice: Choice,
) -> Result<(), String> {
    match (field, choice) {
        (Field::Stage(i), Choice::Stage(op)) => {
            let mut g = settings.presentation().graph;
            g.stages[i] = op;
            settings.set_graph(g)?;
        }
        (Field::Preset, Choice::Preset(stages)) => settings.set_graph(AnalysisGraph {
            stages,
            ..settings.presentation().graph
        })?,
        (Field::Source, Choice::Source(source)) => {
            let node = source
                .map(|(id, binding)| {
                    snapshot
                        .nodes
                        .iter()
                        .find(|node| node.identity == Some(id) && binding.matches(node))
                        .ok_or("Source unavailable. Reopen the list.")
                })
                .transpose()?;
            settings.select_source(node, snapshot);
        }
        (Field::AxisChannel(axis), Choice::Axis(index)) => {
            let mut axes = settings.axes().cloned().ok_or("X/Y axes unavailable")?;
            let channel = settings
                .channels()
                .iter()
                .find(|c| c.index == index)
                .ok_or("Channel unavailable")?;
            if axis == 0 {
                axes.x_index = index;
                axes.x_axis_title.clone_from(&channel.title);
            } else {
                axes.y_index = index;
                axes.y_axis_title.clone_from(&channel.title);
            }
            settings.set_axes(axes)?;
        }
        (Field::AxisChannel(index) | Field::ChannelName(index), Choice::Named(name)) => {
            let presentation = settings.presentation();
            if let Some(mut axes) = presentation.xy_channels.clone() {
                axes[index] = name;
                settings.set_named_channels(axes.to_vec(), Some(axes))?;
            } else {
                let mut names = presentation
                    .channel_names
                    .clone()
                    .ok_or("Source channel descriptions unavailable")?;
                *names.get_mut(index).ok_or("Channel unavailable")? = name;
                settings.set_named_channels(names, None)?;
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn resize_channels(settings: &mut ChartSettings<'_>, field: Field) -> Result<(), String> {
    if let Some(mut names) = settings.presentation().channel_names.clone() {
        if let Field::RemoveChannel(index) = field {
            names.remove(index);
        } else {
            let first = settings
                .source_channels()
                .unwrap_or_default()
                .iter()
                .find(|channel| !names.contains(&channel.name))
                .ok_or("No unused source channel")?;
            names.push(first.name.clone());
        }
        settings.set_named_channels(names, None)?;
    } else {
        let mut channels = settings.channels().to_vec();
        let mut visible = settings.presentation().selected_channels.clone();
        if let Field::RemoveChannel(index) = field {
            channels.remove(index);
            visible.remove(index);
        } else {
            let index = (0..=65535)
                .find(|index| channels.iter().all(|channel| channel.index != *index))
                .ok_or("No unused channel index")?;
            channels.push(TimeSeriesChannel {
                index,
                title: format!("Element {index}"),
            });
            visible.push(true);
        }
        settings.set_channels(channels, visible)?;
    }
    Ok(())
}

fn save_csv(settings: &ChartSettings<'_>, path: &str) -> Result<(), String> {
    use std::io::Write;
    let csv = settings
        .spectrum_csv()
        .or_else(|| settings.history_csv())
        .ok_or("No complete measurements to export")?;
    std::fs::File::create_new(path)
        .and_then(|mut file| file.write_all(csv.as_bytes()))
        .map_err(|error| error.to_string())
}

fn apply(
    settings: &mut ChartSettings<'_>,
    field: Field,
    value: &str,
    factor: f64,
) -> Result<(), String> {
    let number = || value.parse::<f64>().map_err(|_| "Enter a finite number");
    let index = || {
        value
            .parse::<usize>()
            .ok()
            .filter(|index| *index <= 65535)
            .ok_or("Enter a source index between 0 and 65535")
    };
    match field {
        Field::Window => settings.set_graph(AnalysisGraph {
            window: index()?,
            ..settings.presentation().graph
        })?,
        Field::Name => settings.rename(value)?,
        Field::Cursor => settings.set_cursor(if value.is_empty() {
            None
        } else {
            Some(number()?)
        })?,
        Field::SpectrumLimit(index) => {
            if !settings
                .spectrum_settings()
                .ok_or("Spectrum unavailable")?
                .set_limit(index, number()?)
            {
                return Err(
                    "Enter an ordered, nonnegative Hz range or use 0 for automatic maximum".into(),
                );
            }
        }
        Field::Chart(ChartSetting::Persistence) => settings.set_persistence(
            value
                .parse()
                .map_err(|_| "Enter a percentage from 0 to 100")?,
        )?,
        Field::Chart(ChartSetting::TimeWindow) => settings.set_time_window(number()?)?,
        Field::Chart(ChartSetting::Bound { axis, upper }) => {
            let mut range = settings.range().ok_or("Turn off Autoscale to set bounds")?;
            range[axis][usize::from(upper)] = number()? / factor;
            settings.set_range(range)?;
        }
        Field::Units => {
            if value != compact_units(settings.units()) {
                settings.set_units(value)?;
            }
        }
        Field::AxisIndex(axis) | Field::AxisLabel(axis) | Field::AxisUnits(axis) => {
            let mut axes = settings.axes().cloned().ok_or("X/Y axes unavailable")?;
            match field {
                Field::AxisIndex(_) => *[&mut axes.x_index, &mut axes.y_index][axis] = index()?,
                Field::AxisLabel(_) => {
                    *[&mut axes.x_axis_title, &mut axes.y_axis_title][axis] = value.into()
                }
                Field::AxisUnits(_) => {
                    let units = [&axes.x_units, &axes.y_units][axis];
                    if value == compact_units(units) {
                        return Ok(());
                    }
                    *[&mut axes.x_units, &mut axes.y_units][axis] = value.into();
                }
                _ => unreachable!(),
            }
            settings.set_axes(axes)?;
        }
        Field::ChannelIndex(channel) | Field::ChannelLabel(channel) => {
            let mut channels = settings.channels().to_vec();
            if matches!(field, Field::ChannelIndex(_)) {
                channels[channel].index = index()?;
            } else {
                channels[channel].title = value.into();
            }
            settings.set_channels(channels, settings.presentation().selected_channels.clone())?;
        }
        _ => unreachable!("Only value fields accept text"),
    }
    Ok(())
}
