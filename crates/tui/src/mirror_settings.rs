use crossterm::event::KeyCode;
use pipewireao_gui::{
    client::NodeIdentity,
    dm_control::{BasisDefinition, BasisEdit, ShapeControl, ShapeEdit},
    rtc::RtcSnapshot,
    settings_search::matches,
    view_panel::{
        DeformableMirrorColourRange as ColourRange, DeformableMirrorPresentation,
        DeformableMirrorValues, OBSERVED_OFFSET_LABEL, ViewPanel,
    },
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Style, Stylize},
    text::{Line, Span, Text},
    widgets::{Block, Paragraph, Wrap},
};

use tui_tree_widget::{Tree, TreeItem, TreeState};

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Item {
    ShapeContributions,
    Basis(usize),
    ManualOffsets,
    Display,
    ColourScale,
    Metadata,
    Details,
    Setting(Field),
}

impl Item {
    fn section_path(self) -> Vec<Self> {
        match self {
            Self::Basis(_) | Self::ManualOffsets => vec![Self::ShapeContributions, self],
            _ => vec![self],
        }
    }
}

const SHAPE_CONTRIBUTIONS: &str = "Shape contributions";

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Field {
    Roles,
    RemovePiston,
    RemoveTipTilt,
    Range,
    DisplayLimit,
    Actuator,
    Offset,
    Mode(usize, usize),
    XCycles(usize),
    YCycles(usize),
    Phase(usize),
    Amplitude(usize),
    ReadOnly(&'static str),
}

struct Row {
    field: Field,
    label: String,
    value: String,
    editable: bool,
}

impl Row {
    fn toggle(field: Field, label: &str, on: bool) -> Self {
        Self {
            field,
            label: label.into(),
            value: if on { "On" } else { "Off" }.into(),
            editable: true,
        }
    }

    fn read_only(label: &'static str, value: String) -> Self {
        Self {
            field: Field::ReadOnly(label),
            label: label.into(),
            value,
            editable: false,
        }
    }

    fn text(self, width: usize) -> Text<'static> {
        if self.value.is_empty() {
            return Text::from(self.label).dim();
        }
        if matches!(self.field, Field::ReadOnly(_))
            && Line::raw(self.label.as_str()).width() + Line::raw(self.value.as_str()).width() + 2
                > width
        {
            let mut lines = Vec::new();
            for text in [&self.label, &self.value] {
                let mut start = 0;
                let mut used = 0;
                for (index, character) in text.char_indices() {
                    let columns = Span::raw(&*character.encode_utf8(&mut [0; 4])).width();
                    if index > start && used + columns > width.max(1) {
                        lines.push(Line::raw(text[start..index].to_owned()));
                        start = index;
                        used = 0;
                    }
                    used += columns;
                }
                lines.push(Line::raw(text[start..].to_owned()));
            }
            return Text::from(lines).dim();
        }
        let label_width = width.saturating_sub(self.value.chars().count() + 2);
        let label: String = self.label.chars().take(label_width).collect();
        let text = Text::raw(format!("{label:<label_width$}  {}", self.value));
        if self.editable { text } else { text.dim() }
    }
}

pub struct MapSettings {
    pub presentation: DeformableMirrorPresentation,
    custom_limit: Option<f32>,
}

impl MapSettings {
    pub fn new(values: DeformableMirrorValues) -> Self {
        Self {
            presentation: DeformableMirrorPresentation {
                values,
                use_mirror_limits: true,
                ..Default::default()
            },
            custom_limit: None,
        }
    }

    fn range(&self, mirror_limit: Option<f32>) -> ColourRange {
        match self.presentation.colour_range() {
            ColourRange::MirrorLimits if mirror_limit.is_none() => ColourRange::Auto,
            range => range,
        }
    }

    fn cycle_range(&mut self, view: &ViewPanel) {
        let mirror_limit = view.dm_mirror_limit(self.presentation.values);
        let range = match self.range(mirror_limit) {
            ColourRange::Auto if mirror_limit.is_some() => ColourRange::MirrorLimits,
            ColourRange::Auto | ColourRange::MirrorLimits => ColourRange::Custom,
            ColourRange::Custom => ColourRange::Auto,
        };
        self.presentation.use_mirror_limits = range == ColourRange::MirrorLimits;
        self.presentation.symmetric_limit = if range == ColourRange::Custom {
            let limit = self.custom_limit.unwrap_or_else(|| {
                let values = view
                    .native_dm_sample(self.presentation.values)
                    .map(|sample| sample.displayed_values(&self.presentation).0);
                DeformableMirrorPresentation::default()
                    .display_limit(None, values.as_deref().unwrap_or_default())
                    .min(*DeformableMirrorPresentation::CUSTOM_LIMIT_RANGE.end())
            });
            self.custom_limit = Some(limit);
            Some(limit)
        } else {
            None
        };
    }
}

enum Input {
    Search,
    Value {
        field: Field,
        label: String,
        source: Option<NodeIdentity>,
        observed: Vec<f32>,
        select_all: bool,
    },
}

#[derive(Default)]
pub struct Settings {
    tree: TreeState<Item>,
    search_tree: TreeState<Item>,
    shape_control: bool,
    initialized_bases: bool,
    query: String,
    input: Option<Input>,
    text: String,
    error: Option<String>,
}

impl Settings {
    pub fn new(shape_control: bool) -> Self {
        let mut settings = Self {
            shape_control,
            ..Self::default()
        };
        settings.tree.open(vec![Item::Display]);
        if shape_control {
            settings.tree.open(vec![Item::ShapeContributions]);
        }
        settings
    }

    pub fn entering_text(&self) -> bool {
        self.input.is_some()
    }

    fn tree(&mut self) -> &mut TreeState<Item> {
        if self.query.is_empty() {
            &mut self.tree
        } else {
            &mut self.search_tree
        }
    }

    pub fn click(&mut self, position: Position) -> bool {
        let tree = self.tree();
        let Some(path) = tree.rendered_at(position).map(<[Item]>::to_vec) else {
            return false;
        };
        if !matches!(path.last(), Some(Item::Setting(_))) {
            tree.toggle(path.clone());
        }
        tree.select(path);
        true
    }

    fn sections<'a>(
        &self,
        view: &'a ViewPanel,
        map: &MapSettings,
    ) -> Vec<(Item, &'a str, Vec<Row>)> {
        let mut sections = Vec::new();
        if let Some(control) = view.dm_control_state().filter(|_| self.shape_control) {
            for (index, basis) in control.binding().bases.iter().enumerate() {
                let (label, _) = basis.display(control.basis_presentation());
                sections.push((Item::Basis(index), label, shape_rows(control, index)));
            }
            let actuator = view.selected_dm_actuator().unwrap_or_default();
            let offset = control.manual().get(actuator);
            let units = control
                .binding()
                .parameter
                .units
                .as_deref()
                .unwrap_or_default();
            sections.push((
                Item::ManualOffsets,
                "Manual actuator offsets",
                vec![
                    Row {
                        field: Field::Actuator,
                        label: "Actuator".into(),
                        value: (actuator + 1).to_string(),
                        editable: true,
                    },
                    Row {
                        field: Field::Offset,
                        label: format!("Offset ({units})"),
                        value: offset.map_or_else(|| "—".into(), |value| value.to_string()),
                        editable: offset.is_some()
                            && view.dm_actuator_range(actuator).is_some()
                            && control.binding().controls_actuator(actuator),
                    },
                ],
            ));
        }
        sections.push((
            Item::Display,
            "Display",
            vec![
                Row::toggle(
                    Field::RemovePiston,
                    "Remove piston",
                    map.presentation.remove_piston,
                ),
                Row::toggle(
                    Field::RemoveTipTilt,
                    "Remove tip/tilt",
                    map.presentation.remove_tip_tilt,
                ),
                Row::toggle(
                    Field::Roles,
                    "Correction roles",
                    map.presentation.show_correction_roles,
                ),
            ],
        ));
        let mirror_limit = view.dm_mirror_limit(map.presentation.values);
        let range = map.range(mirror_limit);
        let mut scale = vec![Row {
            field: Field::Range,
            label: "Range".into(),
            value: range.label().into(),
            editable: true,
        }];
        if let Some(limit) = match range {
            ColourRange::Auto => None,
            ColourRange::MirrorLimits => mirror_limit,
            ColourRange::Custom => map.presentation.symmetric_limit,
        } {
            scale.push(Row {
                field: Field::DisplayLimit,
                label: "Display limit".into(),
                value: limit.to_string(),
                editable: range == ColourRange::Custom,
            });
        }
        sections.push((Item::ColourScale, "Colour scale", scale));

        let product = map.presentation.values;
        let metadata = view.native_dm_sample(product).map_or_else(
            || vec![Row::read_only("Data unavailable", String::new())],
            |sample| {
                sample
                    .metadata_rows()
                    .into_iter()
                    .map(|(label, value)| Row::read_only(label, value))
                    .collect()
            },
        );
        sections.push((Item::Metadata, "Metadata", metadata));

        let mut details = vec![Row::read_only("View ID", view.id().into())];
        if let Some(source) = view.dm_product_source_binding(product) {
            details.extend([
                Row::read_only("Node name", source.node_name.clone()),
                Row::read_only("Media name", source.media_name.clone()),
            ]);
        }
        sections.push((Item::Details, "Details", details));
        let query = self.query.to_lowercase();
        if !query.is_empty() {
            sections.retain_mut(|(group, title, rows)| {
                let parent = match group {
                    Item::Basis(_) | Item::ManualOffsets => SHAPE_CONTRIBUTIONS,
                    Item::Metadata if self.shape_control => OBSERVED_OFFSET_LABEL,
                    _ => "",
                };
                rows.retain(|row| matches(&query, &format!("{parent} {title} {}", row.label)));
                !rows.is_empty()
            });
        }
        sections
    }

    pub fn key(
        &mut self,
        key: KeyCode,
        view: &mut ViewPanel,
        rtc: &RtcSnapshot,
        session_matches: bool,
        map: &mut MapSettings,
    ) {
        if self.input.is_some() {
            self.input_key(key, view, rtc, session_matches, map);
            return;
        }
        match key {
            KeyCode::Up => {
                self.tree().key_up();
            }
            KeyCode::Down => {
                self.tree().key_down();
            }
            KeyCode::Left => {
                self.tree().key_left();
            }
            KeyCode::Right if !matches!(self.tree().selected().last(), Some(Item::Setting(_))) => {
                self.tree().key_right();
            }
            KeyCode::Char('/') => {
                self.text.clone_from(&self.query);
                self.input = Some(Input::Search);
            }
            KeyCode::Enter => {
                let Some(&Item::Setting(field)) = self.tree().selected().last() else {
                    self.tree().toggle_selected();
                    return;
                };
                let Some(row) = self
                    .sections(view, map)
                    .into_iter()
                    .flat_map(|(_, _, rows)| rows)
                    .find(|row| row.field == field && row.editable)
                else {
                    return;
                };
                self.error = None;
                let (source, observed) = match row.field {
                    Field::Roles => {
                        map.presentation.show_correction_roles ^= true;
                        return;
                    }
                    Field::RemovePiston => {
                        map.presentation.remove_piston ^= true;
                        return;
                    }
                    Field::RemoveTipTilt => {
                        map.presentation.remove_tip_tilt ^= true;
                        return;
                    }
                    Field::Range => {
                        map.cycle_range(view);
                        return;
                    }
                    Field::DisplayLimit | Field::Actuator => (None, Vec::new()),
                    _ => {
                        let Some(control) = view
                            .dm_control_state()
                            .filter(|control| control.can_edit(rtc, session_matches))
                        else {
                            self.error = Some("Wait for a verified offset before editing".into());
                            return;
                        };
                        (control.source(), control.observed().to_vec())
                    }
                };
                self.text = row.value;
                self.input = Some(Input::Value {
                    field: row.field,
                    label: row.label,
                    source,
                    observed,
                    select_all: true,
                });
            }
            _ => {}
        }
    }

    fn input_key(
        &mut self,
        key: KeyCode,
        view: &mut ViewPanel,
        rtc: &RtcSnapshot,
        session_matches: bool,
        map: &mut MapSettings,
    ) {
        match key {
            KeyCode::Esc => {
                self.input = None;
                self.error = None;
            }
            KeyCode::Backspace | KeyCode::Char(_) => {
                if let Some(Input::Value { select_all, .. }) = &mut self.input
                    && std::mem::take(select_all)
                {
                    self.text.clear();
                } else if key == KeyCode::Backspace {
                    self.text.pop();
                }
                if let KeyCode::Char(character) = key
                    && self.text.len() < 128
                {
                    self.text.push(character);
                }
            }
            KeyCode::Enter => match self.input.take().expect("Settings input was active") {
                Input::Search => {
                    self.query = self.text.trim().into();
                    self.search_tree = TreeState::default();
                    if !self.query.is_empty() {
                        let query = self.query.to_lowercase();
                        let mut first = None;
                        let mut phrase = None;
                        for (group, _, rows) in self.sections(view, map) {
                            let path = group.section_path();
                            self.search_tree.open(path.clone());
                            if path.len() > 1 {
                                self.search_tree.open(vec![Item::ShapeContributions]);
                            }
                            for row in rows {
                                let mut item = path.clone();
                                item.push(Item::Setting(row.field));
                                if phrase.is_none() && row.label.to_lowercase().contains(&query) {
                                    phrase = Some(item.clone());
                                }
                                first.get_or_insert(item);
                            }
                        }
                        if let Some(path) = phrase.or(first) {
                            self.search_tree.select(path);
                        }
                    }
                }
                Input::Value {
                    select_all: true, ..
                } => {}
                Input::Value {
                    field,
                    label,
                    source,
                    observed,
                    ..
                } => {
                    let result = if matches!(field, Field::DisplayLimit) {
                        self.text
                            .trim()
                            .parse::<f32>()
                            .ok()
                            .filter(|limit| {
                                DeformableMirrorPresentation::CUSTOM_LIMIT_RANGE.contains(limit)
                            })
                            .map(|limit| {
                                map.presentation.symmetric_limit = Some(limit);
                                map.custom_limit = Some(limit);
                            })
                            .ok_or("Enter a positive limit up to 1e6")
                    } else if matches!(field, Field::Actuator) {
                        view.dm_control_state()
                            .and_then(|control| {
                                let value =
                                    self.text.trim().parse::<usize>().ok()?.checked_sub(1)?;
                                (value < control.manual().len()).then_some(value)
                            })
                            .map(|actuator| view.select_dm_actuator(actuator))
                            .ok_or("Enter a valid actuator number")
                    } else if view.dm_control_state().is_some_and(|control| {
                        control.can_edit(rtc, session_matches)
                            && control.source() == source
                            && control
                                .observed()
                                .iter()
                                .map(|value| value.to_bits())
                                .eq(observed.iter().map(|value| value.to_bits()))
                    }) {
                        apply(view, rtc, session_matches, field, &self.text)
                    } else {
                        Err("The observed offset changed. Select the setting again")
                    };
                    self.error = result.err().map(str::to_owned);
                    if self.error.is_some() {
                        self.input = Some(Input::Value {
                            field,
                            label,
                            source,
                            observed,
                            select_all: false,
                        });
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
        view: &ViewPanel,
        rtc: &RtcSnapshot,
        session_matches: bool,
        map: &MapSettings,
    ) -> Rect {
        let block = Block::bordered().title(format!("Settings · {}", view.title()));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let instruction = match &self.input {
            Some(Input::Search) => Line::raw(format!("Search settings  {}", self.text)),
            Some(Input::Value {
                label, select_all, ..
            }) => Line::from(vec![
                format!("{label}  ").into(),
                ratatui::text::Span::raw(self.text.as_str()).style(if *select_all {
                    Style::new().reversed()
                } else {
                    Style::new()
                }),
            ]),
            None if self.query.is_empty() => Line::raw("/ Search settings"),
            None => Line::raw(format!("/ Search settings  {}", self.query)),
        };
        let control = view.dm_control_state();
        if self.shape_control
            && !self.initialized_bases
            && let Some(control) = control
        {
            self.initialized_bases = true;
            for (index, basis) in control.binding().bases.iter().enumerate() {
                if !basis.display(control.basis_presentation()).1 {
                    self.tree.open(Item::Basis(index).section_path());
                }
            }
        }
        let status = self.error.as_deref().unwrap_or_else(|| {
            if self.shape_control {
                control.map_or("Shape control unavailable", |control| {
                    if let Some(error) = control.error() {
                        error
                    } else if control.awaiting_observation() || control.has_queued_edit() {
                        "Waiting for offset readback"
                    } else if control.can_edit(rtc, session_matches) {
                        if control.observed_acknowledged() {
                            "Offset confirmed"
                        } else {
                            ""
                        }
                    } else {
                        "Waiting for verified offset"
                    }
                })
            } else {
                ""
            }
        });
        let status_height = if status.is_empty() {
            0
        } else {
            2.min(inner.height)
        };
        let [search, list, note] = Layout::vertical([
            Constraint::Length(u16::from(!inner.is_empty())),
            Constraint::Fill(1),
            Constraint::Length(status_height),
        ])
        .areas(inner);
        frame.render_widget(instruction, search);
        let mut items = Vec::new();
        let mut shape = Vec::new();
        for (group, title, rows) in self.sections(view, map) {
            // The tree uses two columns per level and two for the disclosure marker.
            let width = usize::from(list.width).saturating_sub(2 + 2 * group.section_path().len());
            let children = rows
                .into_iter()
                .map(|row| TreeItem::new_leaf(Item::Setting(row.field), row.text(width)))
                .collect();
            let title = if group == Item::Metadata && self.shape_control {
                Line::raw(format!("{title} · {OBSERVED_OFFSET_LABEL}"))
            } else {
                Line::raw(title)
            };
            let branch =
                TreeItem::new(group, title, children).expect("unique settings within a section");
            if matches!(group, Item::Basis(_) | Item::ManualOffsets) {
                shape.push(branch);
            } else {
                items.push(branch);
            }
        }
        if !shape.is_empty() {
            items.insert(
                0,
                TreeItem::new(Item::ShapeContributions, SHAPE_CONTRIBUTIONS, shape)
                    .expect("unique shape-control sections"),
            );
        }
        frame.render_widget(Paragraph::new(status).wrap(Wrap { trim: true }), note);
        if let Some(first) = items.first() {
            let tree = self.tree();
            if tree.selected().is_empty() {
                tree.select(vec![*first.identifier()]);
            }
            frame.render_stateful_widget(
                Tree::new(&items)
                    .expect("unique settings sections")
                    .highlight_style(Style::new().reversed()),
                list,
                tree,
            );
        } else {
            frame.render_widget(Line::raw("No matching settings"), list);
        }
        if items.is_empty() {
            Rect::default()
        } else {
            list
        }
    }
}

fn shape_rows(control: &ShapeControl, index: usize) -> Vec<Row> {
    let basis = &control.binding().bases[index];
    if let Some(contribution) = control.fourier_contribution(index) {
        [
            (
                Field::XCycles(index),
                "X cycles".into(),
                contribution.frequency[0].to_string(),
            ),
            (
                Field::YCycles(index),
                "Y cycles".into(),
                contribution.frequency[1].to_string(),
            ),
            (
                Field::Phase(index),
                "Phase (°)".into(),
                contribution.phase_degrees.to_string(),
            ),
            (
                Field::Amplitude(index),
                format!("Amplitude ({})", basis.units),
                contribution.amplitude.to_string(),
            ),
        ]
        .into_iter()
        .map(|(field, label, value)| Row {
            field,
            label,
            value,
            editable: true,
        })
        .collect()
    } else if let Some((modes, values)) = control.mode_values(index) {
        modes
            .iter()
            .zip(values)
            .enumerate()
            .map(|(mode, (shape, value))| Row {
                field: Field::Mode(index, mode),
                label: format!("{} ({})", shape.name, basis.units),
                value: value.to_string(),
                editable: true,
            })
            .collect()
    } else {
        Vec::new()
    }
}

fn apply(
    view: &mut ViewPanel,
    rtc: &RtcSnapshot,
    session_matches: bool,
    field: Field,
    text: &str,
) -> Result<(), &'static str> {
    let control = view.dm_control_state().ok_or("Shape control unavailable")?;
    let number = || {
        text.trim()
            .parse::<f32>()
            .ok()
            .filter(|value| value.is_finite())
            .ok_or("Enter a finite number")
    };
    match field {
        Field::Offset => {
            let index = view.selected_dm_actuator().unwrap_or_default();
            if index >= control.manual().len() {
                return Err("Select an actuator available for manual offsets");
            }
            let value = number()?;
            if !control.binding().controls_actuator(index)
                || !view
                    .dm_actuator_range(index)
                    .is_some_and(|range| range.contains(&value))
            {
                return Err("Offset is outside the actuator limits");
            }
            view.edit_dm_control(rtc, session_matches, |edit| {
                assign(&mut edit.manual[index], value)
            });
        }
        Field::XCycles(index) | Field::YCycles(index) => {
            let invalid = "Enter a supported cycle count";
            let cycles = text.trim().parse().map_err(|_| invalid)?;
            let BasisDefinition::Fourier(basis) = &control.binding().bases[index].definition else {
                return Err(invalid);
            };
            let [x, y] = control
                .fourier_contribution(index)
                .ok_or(invalid)?
                .frequency;
            let frequency = if matches!(field, Field::XCycles(_)) {
                basis.frequency_with_x(cycles, y).ok_or(invalid)?
            } else {
                let frequency = [x, cycles];
                basis
                    .frequencies
                    .contains(&frequency)
                    .then_some(frequency)
                    .ok_or(invalid)?
            };
            view.edit_dm_control(rtc, session_matches, |edit| {
                assign_fourier(edit, index, |fourier| {
                    assign(&mut fourier.frequency, frequency)
                })
            });
        }
        Field::Mode(index, mode) => {
            let value = number()?;
            if value.abs() > control.binding().bases[index].coefficient_limit {
                return Err("Coefficient is outside the basis limits");
            }
            view.edit_dm_control(rtc, session_matches, |mut edit| {
                match edit.bases_mut().nth(index) {
                    Some(BasisEdit::Modes { coefficients, .. }) => {
                        assign(&mut coefficients[mode], value)
                    }
                    _ => false,
                }
            });
        }
        Field::Phase(index) | Field::Amplitude(index) => {
            let value = number()?;
            let phase = matches!(field, Field::Phase(_));
            let range = if phase {
                -180.0..=180.0
            } else {
                let limit = control.binding().bases[index].coefficient_limit;
                -limit..=limit
            };
            if !range.contains(&value) {
                return Err("Value is outside the allowed range");
            }
            view.edit_dm_control(rtc, session_matches, |edit| {
                assign_fourier(edit, index, |contribution| {
                    let target = if phase {
                        &mut contribution.phase_degrees
                    } else {
                        &mut contribution.amplitude
                    };
                    assign(target, value)
                })
            });
        }
        Field::Roles
        | Field::Actuator
        | Field::RemovePiston
        | Field::RemoveTipTilt
        | Field::Range
        | Field::DisplayLimit
        | Field::ReadOnly(_) => unreachable!("Only shape settings enter this editor"),
    }
    Ok(())
}

fn assign_fourier(
    mut edit: ShapeEdit<'_>,
    index: usize,
    update: impl FnOnce(&mut pipewireao_gui::dm_control::FourierContribution) -> bool,
) -> bool {
    match edit.bases_mut().nth(index) {
        Some(BasisEdit::Fourier { contribution, .. }) => update(contribution),
        _ => false,
    }
}

fn assign<T: PartialEq>(target: &mut T, value: T) -> bool {
    if *target == value {
        return false;
    }
    *target = value;
    true
}
