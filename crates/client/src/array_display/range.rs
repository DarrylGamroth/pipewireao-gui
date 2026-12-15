//! Range selection is independent of the colour transform and the source units.
use serde::{Deserialize, Serialize};

use super::{DisplayLevels, Scale};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayRange {
    Auto,
    #[default]
    Hold,
    Custom,
    Symmetric,
}

impl DisplayRange {
    pub fn choices(scale: Scale) -> impl Iterator<Item = Self> {
        [Self::Auto, Self::Hold, Self::Custom, Self::Symmetric]
            .into_iter()
            .filter(move |mode| *mode != Self::Symmetric || scale != Scale::Log)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Hold => "Hold",
            Self::Custom => "Custom",
            Self::Symmetric => "Symmetric",
        }
    }

    /// Hold captures the current bounds. Without data it waits for a frame.
    /// Manual modes also work before a source has connected.
    pub fn initial(self, current: Option<DisplayLevels>, scale: Scale) -> Option<DisplayLevels> {
        // A uniform flux map has a midpoint colour but no span. Preserve
        // that centre when freezing it, without changing its Auto readout.
        let valid = current
            .map(|v| {
                if v.black != v.white {
                    return v;
                }
                let mut delta = super::minimum_level_span(v.black);
                if scale == Scale::Log {
                    delta = delta.min(v.black * 0.5);
                }
                DisplayLevels {
                    black: v.black - delta,
                    white: v.white + delta,
                }
            })
            .filter(|v| v.validate(scale).is_ok());
        match self {
            Self::Auto => None,
            Self::Hold => valid,
            Self::Custom => Some(valid.unwrap_or(DisplayLevels {
                black: if scale == Scale::Log { 0.1 } else { 0.0 },
                white: 1.0,
            })),
            Self::Symmetric => {
                let limit = current.map_or(1., |v| v.black.abs().max(v.white.abs()));
                let limit = if limit.is_finite() && limit > 0. {
                    limit
                } else {
                    1.
                };
                Some(DisplayLevels {
                    black: -limit,
                    white: limit,
                })
            }
        }
    }
}

impl DisplayLevels {
    pub fn symmetric(limit: f64) -> Result<Self, &'static str> {
        if limit <= 0.0 || !limit.is_finite() {
            return Err("Enter a positive limit");
        }
        Ok(Self {
            black: -limit,
            white: limit,
        })
    }

    pub fn validate(self, scale: Scale) -> Result<(), &'static str> {
        if super::Normalization::new(scale, self.black, self.white, None, 1.).is_some() {
            Ok(())
        } else if scale == Scale::Log {
            Err("Log requires 0 < Black < White")
        } else {
            Err("Black must be below White")
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FluxNormalization {
    #[default]
    None,
    RelativeToMedian,
}

impl FluxNormalization {
    pub const ALL: [Self; 2] = [Self::None, Self::RelativeToMedian];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::RelativeToMedian => "Relative to median",
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::None => "",
            Self::RelativeToMedian => "%",
        }
    }
}

pub(crate) fn range_controls(
    ui: &mut egui::Ui,
    mode: DisplayRange,
    scale: Scale,
    current: Option<DisplayLevels>,
    suffix: &str,
) -> Option<(DisplayRange, Option<DisplayLevels>)> {
    let mut selected = mode;
    let label = ui.label("Range");
    egui::ComboBox::from_id_salt("colour-range")
        .selected_text(mode.label())
        .show_ui(ui, |ui| {
            for choice in DisplayRange::choices(scale) {
                ui.selectable_value(&mut selected, choice, choice.label());
            }
        })
        .response
        .labelled_by(label.id);
    ui.end_row();
    if selected != mode {
        return Some((selected, selected.initial(current, scale)));
    }
    let mut bounds = current?;
    let span = bounds.white - bounds.black;
    let speed = if span > 0.0 { span / 200. } else { 0.01 };
    let mut edit = |name, value: &mut f64| {
        let label = ui.label(name);
        let changed = ui
            .add(
                egui::DragValue::new(value)
                    .speed(speed)
                    .suffix(suffix)
                    .update_while_editing(false),
            )
            .labelled_by(label.id)
            .changed();
        ui.end_row();
        changed
    };
    let result = if mode == DisplayRange::Symmetric {
        if !edit("Limit ±", &mut bounds.white) {
            return None;
        }
        DisplayLevels::symmetric(bounds.white).map(|v| (mode, Some(v)))
    } else {
        let black = edit("Black", &mut bounds.black);
        let white = edit("White", &mut bounds.white);
        if !black && !white {
            return None;
        }
        bounds
            .validate(scale)
            .map(|()| (DisplayRange::Custom, Some(bounds)))
    };
    match result {
        Ok(change) => Some(change),
        Err(message) => {
            ui.colored_label(ui.visuals().error_fg_color, message);
            ui.end_row();
            None
        }
    }
}
