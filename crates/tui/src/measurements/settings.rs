use crossterm::event::KeyCode;
use pipewireao_gui::{
    client::ClientSnapshot, operator_view::TimeSeriesChannel, settings_search::matches,
    view_panel::ChartSettings,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Style, Stylize},
    text::{Line, Text},
    widgets::{Block, Paragraph, Wrap},
};
use tui_tree_widget::{Tree, TreeItem, TreeState};

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Item {
    Section(&'static str),
    Field(Field),
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Field {
    Source,
    Reload,
    AxisChannel(usize),
    AxisIndex(usize),
    AxisLabel(usize),
    AxisUnits(usize),
    Autoscale,
    CenterOnZero,
    EqualScale,
    Bound(usize, usize),
    ChannelVisible(usize),
    ChannelName(usize),
    ChannelIndex(usize),
    ChannelLabel(usize),
    RemoveChannel(usize),
    AddChannel,
    Units,
    TimeWindow,
    Background,
    Pause,
    Clear,
    ReadOnly(&'static str),
}

struct Row {
    field: Field,
    label: String,
    value: String,
}

impl Row {
    fn new(field: Field, label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            field,
            label: label.into(),
            value: value.into(),
        }
    }

    fn read_only(label: &'static str, value: impl Into<String>) -> Self {
        Self::new(Field::ReadOnly(label), label, value)
    }

    fn toggle(field: Field, label: impl Into<String>, value: bool) -> Self {
        Self::new(field, label, if value { "On" } else { "Off" })
    }
}

type Sections = Vec<(&'static str, Vec<Row>)>;

fn sections(settings: &ChartSettings<'_>, view_id: &str, query: &str) -> Sections {
    let presentation = settings.presentation();
    let source = settings.configured_source();
    let mut input = vec![Row::new(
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
                    axes_rows.push(Row::new(
                        Field::AxisChannel(axis),
                        format!("{label} channel"),
                        channel.map_or("Unavailable", |channel| channel.title.as_str()),
                    ));
                }
                if published {
                    axes_rows.push(Row::read_only(
                        if axis == 0 { "X units" } else { "Y units" },
                        units,
                    ));
                } else {
                    axes_rows.extend([
                        Row::new(Field::AxisLabel(axis), format!("{label} label"), title),
                        Row::new(Field::AxisUnits(axis), format!("{label} units"), units),
                    ]);
                }
            }
        } else {
            axes_rows.push(Row::read_only(
                "Channels",
                "Source channel descriptions unavailable",
            ));
        }
        sections.push(("X/Y axes", axes_rows));
        let range = settings.range();
        let mut range_rows = vec![
            Row::toggle(Field::Autoscale, "Autoscale", range.is_none()),
            Row::new(Field::CenterOnZero, "Center on zero", ""),
            Row::toggle(Field::EqualScale, "Equal axis scale", settings.equal_axes()),
        ];
        if let Some(range) = range {
            for (axis, values) in range.into_iter().enumerate() {
                for (bound, value) in values.into_iter().enumerate() {
                    let bound_name = if bound == 0 { "minimum" } else { "maximum" };
                    range_rows.push(Row::new(
                        Field::Bound(axis, bound),
                        format!("{} {bound_name}", axis_name(axis)),
                        value.to_string(),
                    ));
                }
            }
        }
        sections.push(("Plot range", range_rows));
    } else {
        sections.push(("Channels", channel_rows(settings)));
    }
    let (retained, capacity) = settings.retained_frames();
    sections.extend([
        (
            "History",
            vec![
                Row::new(
                    Field::TimeWindow,
                    "Time window (s)",
                    presentation.time_window_seconds.to_string(),
                ),
                Row::toggle(
                    Field::Background,
                    "Keep history in background",
                    presentation.background_history,
                ),
                Row::toggle(Field::Pause, "Pause history", settings.paused()),
                Row::read_only("Retained frames", format!("{retained} / {capacity}")),
                Row::new(Field::Clear, "Clear history", ""),
            ],
        ),
        (
            "Metadata",
            settings
                .metadata_rows()
                .into_iter()
                .map(|(label, value)| Row::read_only(label, value))
                .collect(),
        ),
        (
            "Details",
            vec![
                Row::read_only("View ID", view_id),
                Row::read_only(
                    "View type",
                    if settings.is_xy() {
                        "X–Y"
                    } else {
                        "Time series"
                    },
                ),
                Row::read_only("Node name", source.node_name.as_str()),
                Row::read_only("Media name", source.media_name.as_str()),
            ],
        ),
    ]);
    if !query.is_empty() {
        sections.retain_mut(|(section, rows)| {
            rows.retain(|row| matches(query, &format!("{section} {}", row.label)));
            !rows.is_empty()
        });
    }
    sections
}

fn axis_name(axis: usize) -> &'static str {
    ["X", "Y"][axis]
}

fn channel_rows(settings: &ChartSettings<'_>) -> Vec<Row> {
    let named = settings.presentation().channel_names.is_some();
    if named && settings.source_channels().is_none() {
        return vec![Row::read_only(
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
            rows.push(Row::new(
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
        Row::read_only("Units", settings.units())
    } else {
        Row::new(Field::Units, "Units", settings.units())
    });
    rows
}

enum Input {
    Search,
    Edit {
        field: Field,
        label: String,
        unchanged: bool,
    },
}

pub struct Settings {
    tree: TreeState<Item>,
    query: String,
    input: Option<Input>,
    text: String,
    error: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        let mut tree = TreeState::default();
        for section in ["Source", "X/Y axes", "Plot range", "Channels", "History"] {
            tree.open(vec![Item::Section(section)]);
        }
        Self {
            tree,
            query: String::new(),
            input: None,
            text: String::new(),
            error: None,
        }
    }
}

impl Settings {
    pub fn entering_text(&self) -> bool {
        self.input.is_some()
    }

    pub fn click(&mut self, position: Position) -> bool {
        let Some(path) = self.tree.rendered_at(position).map(<[Item]>::to_vec) else {
            return false;
        };
        if matches!(path.last(), Some(Item::Section(_))) {
            self.tree.toggle(path.clone());
        }
        self.tree.select(path);
        true
    }

    pub fn key(
        &mut self,
        key: KeyCode,
        settings: &mut ChartSettings<'_>,
        snapshot: &ClientSnapshot,
        view_id: &str,
    ) {
        if self.input.is_some() {
            self.input_key(key, settings, view_id);
            return;
        }
        match key {
            KeyCode::Up => {
                self.tree.key_up();
            }
            KeyCode::Down => {
                self.tree.key_down();
            }
            KeyCode::Char('/') => {
                self.text.clone_from(&self.query);
                self.input = Some(Input::Search);
            }
            KeyCode::Enter | KeyCode::Left | KeyCode::Right => {
                let Some(&Item::Field(field)) = self.tree.selected().last() else {
                    match key {
                        KeyCode::Enter => {
                            self.tree.toggle_selected();
                        }
                        KeyCode::Left => {
                            self.tree.key_left();
                        }
                        KeyCode::Right => {
                            self.tree.key_right();
                        }
                        _ => {}
                    }
                    return;
                };
                let Some(row) = sections(settings, view_id, &self.query)
                    .into_iter()
                    .flat_map(|(_, rows)| rows)
                    .find(|row| row.field == field)
                else {
                    return;
                };
                self.error = None;
                match field {
                    Field::Source | Field::AxisChannel(_) | Field::ChannelName(_) => {
                        self.error =
                            change_choice(settings, snapshot, field, key != KeyCode::Left).err();
                    }
                    Field::ReadOnly(_) => {}
                    _ if key != KeyCode::Enter => {}
                    Field::Reload => settings.reload_source(snapshot),
                    Field::Autoscale => settings.set_autoscale(settings.range().is_some()),
                    Field::CenterOnZero => settings.center_on_zero(),
                    Field::EqualScale => settings.set_equal_axes(!settings.equal_axes()),
                    Field::Background => settings.toggle_background_history(),
                    Field::Pause => settings.toggle_paused(),
                    Field::Clear => settings.clear_history(),
                    Field::ChannelVisible(index) => settings.toggle_channel(index),
                    Field::AddChannel | Field::RemoveChannel(_) => {
                        self.error = resize_channels(settings, field).err();
                    }
                    _ => {
                        self.text = row.value;
                        self.input = Some(Input::Edit {
                            field,
                            label: row.label,
                            unchanged: true,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    fn input_key(&mut self, key: KeyCode, settings: &mut ChartSettings<'_>, view_id: &str) {
        match key {
            KeyCode::Esc => {
                self.input = None;
                self.error = None;
            }
            KeyCode::Backspace | KeyCode::Char(_) => {
                if let Some(Input::Edit { unchanged, .. }) = &mut self.input
                    && std::mem::take(unchanged)
                {
                    self.text.clear();
                } else if key == KeyCode::Backspace {
                    self.text.pop();
                }
                if let KeyCode::Char(character) = key
                    && self.text.len() < 160
                {
                    self.text.push(character);
                }
            }
            KeyCode::Enter => match self.input.take().expect("Settings input was active") {
                Input::Search => {
                    self.query = self.text.trim().to_lowercase();
                    self.tree = Self::default().tree;
                    if !self.query.is_empty() {
                        let mut first = None;
                        for (section, rows) in sections(settings, view_id, &self.query) {
                            let item = Item::Section(section);
                            self.tree.open(vec![item]);
                            if let Some(row) = rows.first() {
                                first.get_or_insert(vec![item, Item::Field(row.field)]);
                            }
                        }
                        if let Some(path) = first {
                            self.tree.select(path);
                        }
                    }
                }
                Input::Edit {
                    unchanged: true, ..
                } => {}
                input @ Input::Edit { field, .. } => {
                    self.error = apply(settings, field, self.text.trim()).err();
                    if self.error.is_some() {
                        self.input = Some(input);
                    }
                }
            },
            _ => {}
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
        let block = Block::bordered().title(format!("Settings · {title}"));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [search, list, status] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(if self.error.is_some() { 2 } else { 0 }),
        ])
        .areas(inner);
        let instruction = match &self.input {
            Some(Input::Edit {
                label, unchanged, ..
            }) => Line::from(vec![
                format!("{label}  ").into(),
                if *unchanged {
                    self.text.as_str().reversed()
                } else {
                    self.text.as_str().into()
                },
            ]),
            Some(Input::Search) => Line::raw(format!("Search settings  {}", self.text)),
            None if self.query.is_empty() => Line::raw("/ Search settings"),
            None => Line::raw(format!("/ Search settings  {}", self.query)),
        };
        frame.render_widget(instruction, search);
        if let Some(error) = &self.error {
            frame.render_widget(
                Paragraph::new(error.as_str().light_red()).wrap(Wrap { trim: true }),
                status,
            );
        }
        let width = usize::from(list.width).saturating_sub(4);
        let items: Vec<_> = sections(settings, view_id, &self.query)
            .into_iter()
            .map(|(section, rows)| {
                TreeItem::new(
                    Item::Section(section),
                    section,
                    rows.into_iter()
                        .map(|row| {
                            let read_only = matches!(row.field, Field::ReadOnly(_));
                            let text = crate::view::setting_text(
                                row.label, row.value, width, true, !read_only,
                            );
                            TreeItem::new_leaf(Item::Field(row.field), text)
                        })
                        .collect(),
                )
                .expect("unique chart settings")
            })
            .collect();
        if items.is_empty() {
            frame.render_widget(Text::raw("No matching settings"), list);
        } else {
            frame.render_stateful_widget(
                Tree::new(&items)
                    .expect("unique chart sections")
                    .highlight_style(Style::new().reversed()),
                list,
                &mut self.tree,
            );
        }
        list
    }
}

fn next(current: Option<usize>, count: usize, forward: bool) -> Option<usize> {
    (count > 0).then(|| {
        current.map_or(if forward { 0 } else { count - 1 }, |index| {
            (index + if forward { 1 } else { count - 1 }) % count
        })
    })
}

fn change_choice(
    settings: &mut ChartSettings<'_>,
    snapshot: &ClientSnapshot,
    field: Field,
    forward: bool,
) -> Result<(), String> {
    match field {
        Field::Source => {
            let configured = settings.configured_source();
            let mut sources = vec![None];
            sources.extend(
                snapshot
                    .nodes
                    .iter()
                    .filter(|node| {
                        node.is_ndarray_source()
                            && node.identity.is_some()
                            && (node.name != configured.node_name
                                || node.media_name != configured.media_name)
                    })
                    .map(Some),
            );
            let current = sources.iter().position(|node| {
                match (node, &settings.presentation().selected_source) {
                    (None, None) => true,
                    (Some(node), Some(source)) => {
                        node.name == source.name
                            && node.media_class == source.media_class
                            && node.media_name == source.media_name
                    }
                    _ => false,
                }
            });
            let index = next(current, sources.len(), forward).expect("configured source");
            if Some(index) != current {
                settings.select_source(sources[index], snapshot);
            }
        }
        Field::AxisChannel(axis) if settings.presentation().xy_channels.is_none() => {
            let mut axes = settings.axes().cloned().ok_or("X/Y axes unavailable")?;
            let [current, other] = if axis == 0 {
                [axes.x_index, axes.y_index]
            } else {
                [axes.y_index, axes.x_index]
            };
            let choices: Vec<_> = settings
                .channels()
                .iter()
                .filter(|channel| channel.index != other)
                .collect();
            let selected = choices.iter().position(|channel| channel.index == current);
            let next = next(selected, choices.len(), forward).ok_or("No other channel")?;
            if Some(next) == selected {
                return Ok(());
            }
            let channel = choices[next];
            if axis == 0 {
                axes.x_index = channel.index;
                axes.x_axis_title = channel.title.clone();
            } else {
                axes.y_index = channel.index;
                axes.y_axis_title = channel.title.clone();
            }
            settings.set_axes(axes)?;
        }
        Field::AxisChannel(index) | Field::ChannelName(index) => {
            let xy = settings.is_xy();
            let mut names = if xy {
                settings
                    .presentation()
                    .xy_channels
                    .as_ref()
                    .map(|axes| axes.to_vec())
            } else {
                settings.presentation().channel_names.clone()
            }
            .ok_or("Source channel descriptions unavailable")?;
            let choices: Vec<_> = settings
                .source_channels()
                .unwrap_or_default()
                .iter()
                .filter(|channel| {
                    names
                        .iter()
                        .enumerate()
                        .all(|(i, name)| i == index || name != &channel.name)
                })
                .collect();
            let current = choices
                .iter()
                .position(|channel| channel.name == names[index]);
            let selected = next(current, choices.len(), forward).ok_or("No other channel")?;
            if Some(selected) == current {
                return Ok(());
            }
            names[index].clone_from(&choices[selected].name);
            let axes = xy.then(|| [names[0].clone(), names[1].clone()]);
            settings.set_named_channels(names, axes)?;
        }
        _ => unreachable!("Only choice fields cycle"),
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

fn apply(settings: &mut ChartSettings<'_>, field: Field, value: &str) -> Result<(), String> {
    let number = || value.parse::<f64>().map_err(|_| "Enter a finite number");
    let index = || {
        value
            .parse::<usize>()
            .ok()
            .filter(|index| *index <= 65535)
            .ok_or("Enter a source index between 0 and 65535")
    };
    match field {
        Field::TimeWindow => settings.set_time_window(number()?)?,
        Field::Bound(axis, bound) => {
            let mut range = settings.range().ok_or("Turn off Autoscale to set bounds")?;
            range[axis][bound] = number()?;
            settings.set_range(range)?;
        }
        Field::Units => settings.set_units(value)?,
        Field::AxisIndex(axis) | Field::AxisLabel(axis) | Field::AxisUnits(axis) => {
            let mut axes = settings.axes().cloned().ok_or("X/Y axes unavailable")?;
            match field {
                Field::AxisIndex(_) => *[&mut axes.x_index, &mut axes.y_index][axis] = index()?,
                Field::AxisLabel(_) => {
                    *[&mut axes.x_axis_title, &mut axes.y_axis_title][axis] = value.into()
                }
                Field::AxisUnits(_) => *[&mut axes.x_units, &mut axes.y_units][axis] = value.into(),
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
