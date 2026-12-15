use crossterm::event::KeyCode;
use pipewireao_gui::{
    client::NodeIdentity,
    dm_control::{
        Basis, BasisDefinition, BasisEdit, FourierControlBinding, ShapeControl, ShapeEdit,
    },
    rtc::RtcSnapshot,
    units::DisplayUnit,
    view_panel::{
        DeformableMirrorColourRange as ColourRange, DeformableMirrorPresentation,
        DeformableMirrorValues, OBSERVED_OFFSET_LABEL, ViewPanel,
    },
};
use ratatui::{
    Frame,
    layout::{Position, Rect},
};

use crate::{
    mirrors::mirror_sample,
    settings::{Action, Section},
    view::MapScale,
};

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Group {
    ShapeContributions,
    Basis(usize),
    ManualOffsets,
    Display,
    ColourScale,
    Metadata,
    Details,
}

const SHAPE_CONTRIBUTIONS: &str = "Shape contributions";

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Field {
    Roles,
    RemovePiston,
    RemoveTipTilt,
    MapScale,
    Range,
    DisplayLimit,
    Actuator,
    Offset(usize),
    Mode(usize, usize),
    XCycles(usize),
    YCycles(usize),
    Phase(usize),
    Amplitude(usize),
    ReadOnly(&'static str),
}

type Row = crate::settings::Row<Field>;

fn read_only(label: &'static str, value: String) -> Row {
    Row::read_only(Field::ReadOnly(label), label, value)
}

#[derive(Clone)]
pub struct MapSettings {
    pub presentation: DeformableMirrorPresentation,
    pub scale: MapScale,
    pub meter: std::cell::RefCell<pipewireao_gui::view_panel::MirrorMeters>,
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
            scale: MapScale::default(),
            meter: Default::default(),
            custom_limit: None,
        }
    }

    fn range(&self, mirror_limit: Option<f32>) -> ColourRange {
        match self.presentation.colour_range() {
            ColourRange::MirrorLimits if mirror_limit.is_none() => ColourRange::Auto,
            range => range,
        }
    }

    fn range_display_unit<'a>(&self, view: &'a ViewPanel) -> DisplayUnit<'a> {
        let product = self.presentation.values;
        let units = view.native_dm_units(product).unwrap_or_default();
        self.presentation
            .display_unit(units, view.dm_mirror_limit(product), &[])
    }

    fn set_display_limit(&mut self, text: &str, factor: f64) -> Result<(), &'static str> {
        let limit = text
            .parse::<f64>()
            .ok()
            .map(|limit| (limit / factor) as f32)
            .filter(|limit| DeformableMirrorPresentation::CUSTOM_LIMIT_RANGE.contains(limit))
            .ok_or("Enter a positive limit within the supported range")?;
        self.presentation.symmetric_limit = Some(limit);
        self.custom_limit = Some(limit);
        Ok(())
    }

    fn set_range(&mut self, view: &ViewPanel, shape_control: bool, range: ColourRange) {
        self.presentation.use_mirror_limits = range == ColourRange::MirrorLimits;
        self.presentation.symmetric_limit = if range == ColourRange::Custom {
            let limit = self.custom_limit.unwrap_or_else(|| {
                let values = mirror_sample(view, self.presentation.values, shape_control)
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

enum EditToken {
    Actuator,
    DisplayFactor(f64),
    OffsetReadback {
        source: Option<NodeIdentity>,
        observed: Vec<f32>,
        factor: f64,
    },
}

enum Choice {
    Scale(MapScale),
    Range(ColourRange),
}

pub struct Settings {
    renderer: crate::settings::Settings<Group, Field, EditToken, Choice>,
    shape_control: bool,
    initialized_bases: bool,
}

impl Settings {
    pub fn new(shape_control: bool) -> Self {
        let mut renderer = crate::settings::Settings::default();
        renderer.open([Group::Display]);
        if shape_control {
            renderer.open([Group::ShapeContributions]);
        }
        Self {
            renderer,
            shape_control,
            initialized_bases: false,
        }
    }

    pub fn input_mode(&self) -> Option<crate::settings::InputMode> {
        self.renderer.input_mode()
    }

    pub fn handles(&self, key: KeyCode) -> bool {
        self.renderer.handles(key)
    }

    pub fn click(&mut self, position: Position) -> bool {
        self.renderer.click(position)
    }

    fn sections(
        shape_control: bool,
        view: &ViewPanel,
        map: &MapSettings,
    ) -> Vec<Section<Group, Field>> {
        let mut sections = Vec::new();
        if let Some(control) = view.dm_control_state().filter(|_| shape_control) {
            for (index, basis) in control.binding().bases.iter().enumerate() {
                let label = basis.settings_title(control.basis_presentation());
                sections.push((Group::Basis(index), label, shape_rows(control, index)));
            }
            let actuator = view.selected_dm_actuator().unwrap_or_default();
            let offset = control.manual().get(actuator);
            let range = view.dm_actuator_range(actuator);
            let unit = offset_display_unit(control, range.as_ref());
            sections.push((
                Group::ManualOffsets,
                "Manual actuator offsets".into(),
                vec![
                    Row::new(Field::Actuator, "Actuator", (actuator + 1).to_string()),
                    Row::new(
                        Field::Offset(actuator),
                        format!("Offset ({})", unit.label()),
                        offset.map_or_else(|| "—".into(), |&value| unit.format_f32(value)),
                    )
                    .editable(
                        offset.is_some()
                            && range.is_some()
                            && control.binding().controls_actuator(actuator),
                    ),
                ],
            ));
        }
        sections.push((
            Group::Display,
            "Display".into(),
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
                Row::choice(Field::MapScale, "Map scale", map.scale.label()),
            ],
        ));
        let mirror_limit = view.dm_mirror_limit(map.presentation.values);
        let range = map.range(mirror_limit);
        let mut scale = vec![Row::choice(Field::Range, "Range", range.label())];
        if let Some(limit) = match range {
            ColourRange::Auto => None,
            ColourRange::MirrorLimits => mirror_limit,
            ColourRange::Custom => map.presentation.symmetric_limit,
        } {
            let unit = map.range_display_unit(view);
            let label = if unit.label().is_empty() {
                "Display limit".to_owned()
            } else {
                format!("Display limit ({})", unit.label())
            };
            scale.push(
                Row::new(Field::DisplayLimit, label, unit.format_f32(limit))
                    .editable(range == ColourRange::Custom),
            );
        }
        sections.push((Group::ColourScale, "Colour scale".into(), scale));

        let product = map.presentation.values;
        let metadata = view.native_dm_sample(product).map_or_else(
            || vec![read_only("Data unavailable", String::new())],
            |sample| {
                sample
                    .metadata_rows()
                    .into_iter()
                    .map(|(label, value)| read_only(label, value))
                    .collect()
            },
        );
        sections.push((Group::Metadata, "Metadata".into(), metadata));

        let mut details = vec![read_only("View ID", view.id().into())];
        if let Some(source) = view.dm_product_source_binding(product) {
            details.extend([
                read_only("Node name", source.node_name.clone()),
                read_only("Media name", source.media_name.clone()),
            ]);
        }
        if let Some(h) = view.product_health(product) {
            details.extend(h.fields().iter().map(|(k, v)| read_only(k, v.clone())));
        }
        sections.push((Group::Details, "Details".into(), details));
        let mut result = Vec::new();
        let mut shape = Section::new(Group::ShapeContributions, SHAPE_CONTRIBUTIONS, Vec::new());
        for (group, title, rows) in sections {
            let title = if group == Group::Metadata && shape_control {
                format!("{title} · {OBSERVED_OFFSET_LABEL}")
            } else {
                title
            };
            let branch = Section::new(group, title, rows);
            if matches!(group, Group::Basis(_) | Group::ManualOffsets) {
                shape.children.push(branch);
            } else {
                result.push(branch);
            }
        }
        if !shape.children.is_empty() {
            result.insert(0, shape);
        }
        result
    }

    pub fn key(
        &mut self,
        key: KeyCode,
        view: &mut ViewPanel,
        rtc: &RtcSnapshot,
        session_matches: bool,
        map: &mut MapSettings,
    ) {
        let shape_control = self.shape_control;
        match self
            .renderer
            .key(key, || Self::sections(shape_control, view, map))
        {
            Some(Action::Choose(_, Choice::Scale(scale))) => map.scale = scale,
            Some(Action::Choose(_, Choice::Range(range))) => {
                map.set_range(view, shape_control, range)
            }
            Some(Action::Activate(row)) if row.field == Field::MapScale => {
                self.renderer.begin_choices(
                    row,
                    map.scale
                        .choices()
                        .map(|(scale, label, current)| (Choice::Scale(scale), label, current)),
                );
            }
            Some(Action::Activate(row)) if row.field == Field::Range => {
                let limit = view.dm_mirror_limit(map.presentation.values);
                let current = map.range(limit);
                let ranges = [
                    ColourRange::Auto,
                    ColourRange::MirrorLimits,
                    ColourRange::Custom,
                ];
                self.renderer.begin_choices(
                    row,
                    ranges
                        .into_iter()
                        .filter(|r| *r != ColourRange::MirrorLimits || limit.is_some())
                        .map(|r| (Choice::Range(r), r.label().into(), r == current)),
                );
            }
            Some(Action::Activate(mut row)) => {
                let token = match row.field {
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
                    Field::DisplayLimit => {
                        EditToken::DisplayFactor(map.range_display_unit(view).factor())
                    }
                    Field::Actuator => EditToken::Actuator,
                    _ => {
                        let Some(control) = view
                            .dm_control_state()
                            .filter(|control| control.can_edit(rtc, session_matches))
                        else {
                            self.renderer
                                .show_error("Wait for a verified offset before editing");
                            return;
                        };
                        let factor = match row.field {
                            Field::Offset(actuator) => offset_display_unit(
                                control,
                                view.dm_actuator_range(actuator).as_ref(),
                            )
                            .factor(),
                            Field::Mode(index, _) | Field::Amplitude(index) => {
                                let basis = &control.binding().bases[index];
                                if matches!(row.field, Field::Mode(..)) {
                                    row.label = basis.coefficient_label(&row.label);
                                }
                                basis.coefficient_unit().factor()
                            }
                            _ => 1.0,
                        };
                        EditToken::OffsetReadback {
                            source: control.source(),
                            observed: control.observed().to_vec(),
                            factor,
                        }
                    }
                };
                self.renderer.begin_edit(row, token);
            }
            Some(Action::Apply(edit)) => {
                let text = edit.text.text().trim();
                let result = match &edit.token {
                    EditToken::DisplayFactor(factor) => {
                        map.set_display_limit(text, *factor).map_err(String::from)
                    }
                    EditToken::Actuator => view
                        .dm_control_state()
                        .and_then(|control| {
                            let index = text.parse::<usize>().ok()?.checked_sub(1)?;
                            (index < control.manual().len()).then_some(index)
                        })
                        .map(|index| view.select_dm_actuator(index))
                        .ok_or_else(|| "Enter a valid actuator number".into()),
                    EditToken::OffsetReadback {
                        source,
                        observed,
                        factor,
                    } if view.dm_control_state().is_some_and(|control| {
                        control.can_edit(rtc, session_matches)
                            && control.source() == *source
                            && control
                                .observed()
                                .iter()
                                .map(|value| value.to_bits())
                                .eq(observed.iter().map(|value| value.to_bits()))
                    }) =>
                    {
                        apply(view, rtc, session_matches, edit.field, text, *factor)
                    }
                    EditToken::OffsetReadback { .. } => {
                        Err("The observed offset changed. Select the setting again".into())
                    }
                };
                if let Err(error) = result {
                    self.renderer.reject(edit, error);
                }
            }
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
        let control = view.dm_control_state();
        if self.shape_control
            && !self.initialized_bases
            && let Some(control) = control
        {
            self.initialized_bases = true;
            for (index, basis) in control.binding().bases.iter().enumerate() {
                if !basis.display(control.basis_presentation()).1 {
                    self.renderer
                        .open([Group::ShapeContributions, Group::Basis(index)]);
                }
            }
        }
        let status = if self.shape_control {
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
        };
        self.renderer.draw(
            frame,
            area,
            view.title(),
            Self::sections(self.shape_control, view, map),
            status,
        )
    }
}

fn offset_display_unit<'a>(
    control: &'a ShapeControl,
    range: Option<&std::ops::RangeInclusive<f32>>,
) -> DisplayUnit<'a> {
    let units = control
        .binding()
        .parameter
        .units
        .as_deref()
        .unwrap_or_default();
    let magnitude = range.map_or(0.0, |range| range.start().abs().max(range.end().abs()));
    DisplayUnit::for_range(units, magnitude.into())
}

fn shape_rows(control: &ShapeControl, index: usize) -> Vec<Row> {
    let basis = &control.binding().bases[index];
    let unit = basis.coefficient_unit();
    if let Some(contribution) = control.fourier_contribution(index) {
        [
            (
                Field::XCycles(index),
                FourierControlBinding::X_LABEL.into(),
                contribution.frequency[0].to_string(),
            ),
            (
                Field::YCycles(index),
                FourierControlBinding::Y_LABEL.into(),
                contribution.frequency[1].to_string(),
            ),
            (
                Field::Phase(index),
                FourierControlBinding::PHASE_LABEL.into(),
                contribution.phase_degrees.to_string(),
            ),
            (
                Field::Amplitude(index),
                basis.coefficient_label(FourierControlBinding::AMPLITUDE_LABEL),
                unit.format_f32(contribution.amplitude),
            ),
        ]
        .into_iter()
        .map(|(field, label, value)| Row::new(field, label, value))
        .collect()
    } else if let Some((modes, values)) = control.mode_values(index) {
        modes
            .iter()
            .zip(values)
            .enumerate()
            .map(|(mode, (shape, value))| {
                Row::new(
                    Field::Mode(index, mode),
                    shape.name.as_str(),
                    unit.format_f32(*value),
                )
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
    factor: f64,
) -> Result<(), String> {
    let control = view.dm_control_state().ok_or("Shape control unavailable")?;
    let number = || {
        let value = if factor == 1.0 {
            text.parse::<f32>().ok()
        } else {
            text.parse::<f64>()
                .ok()
                .map(|displayed| (displayed / factor) as f32)
        };
        value
            .filter(|value| value.is_finite())
            .ok_or("Enter a finite number")
    };
    match field {
        Field::Offset(index) => {
            if index != view.selected_dm_actuator().unwrap_or_default()
                || index >= control.manual().len()
            {
                return Err("Select an actuator available for manual offsets".into());
            }
            let value = number()?;
            if !control.binding().controls_actuator(index)
                || !view
                    .dm_actuator_range(index)
                    .is_some_and(|range| range.contains(&value))
            {
                return Err("Offset is outside the actuator limits".into());
            }
            view.edit_dm_control(rtc, session_matches, |edit| {
                assign(&mut edit.manual[index], value)
            });
        }
        Field::XCycles(index) | Field::YCycles(index) => {
            let invalid = "Enter a supported cycle count";
            let cycles = text.trim().parse().map_err(|_| invalid)?;
            let BasisDefinition::Fourier(basis) = &control.binding().bases[index].definition else {
                return Err(invalid.into());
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
            let value = coefficient(number()?, &control.binding().bases[index])?;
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
            let phase = matches!(field, Field::Phase(_));
            let value = if phase {
                let value = number()?;
                if !(-180.0..=180.0).contains(&value) {
                    return Err("Value is outside the allowed range".into());
                }
                value
            } else {
                coefficient(number()?, &control.binding().bases[index])?
            };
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
        | Field::MapScale
        | Field::Actuator
        | Field::RemovePiston
        | Field::RemoveTipTilt
        | Field::Range
        | Field::DisplayLimit
        | Field::ReadOnly(_) => unreachable!("Only shape settings enter this editor"),
    }
    Ok(())
}

fn coefficient(value: f32, basis: &Basis) -> Result<f32, String> {
    let limit = basis.coefficient_limit;
    if value.abs() <= limit {
        return Ok(value);
    }
    let unit = basis.coefficient_unit();
    let lower = unit.format_f32(-limit);
    let upper = unit.format_f32(limit);
    Err(
        format!("Enter a value from {lower} to {upper} {}", unit.label())
            .trim_end()
            .to_owned(),
    )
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
