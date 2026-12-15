//! Range selection is independent of the colour transform and the source units.
use serde::{Deserialize, Serialize};
use std::num::NonZeroU16;

use super::{DisplayLevels, Scale};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayRange {
    Auto,
    #[default]
    Hold,
    Custom,
    Symmetric,
    Detector(NonZeroU16),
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
            Self::Detector(_) => "Detector limits",
        }
    }

    pub fn description(self) -> String {
        match self {
            Self::Detector(max) => {
                let codes = u32::from(max.get()) + 1;
                if codes.is_power_of_two() {
                    format!("Detector {}-bit (0–{max} ADU)", codes.ilog2())
                } else {
                    format!("Detector 0–{max} ADU")
                }
            }
            _ => self.label().into(),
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
            Self::Detector(max) => Some(DisplayLevels {
                black: 0.,
                white: f64::from(max.get()),
            }),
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

/// The digitizer ceiling belongs to the source. Undeclared raw detectors
/// can use an explicit operator preset. Never infer it from the sample type.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DetectorScale {
    #[default]
    None,
    Presets,
    Declared(NonZeroU16),
    Published(NonZeroU16),
}

impl DetectorScale {
    pub fn from_view(view: &crate::operator_view::NdArrayView) -> Self {
        if let Some(max) = view.detector_max_adu {
            Self::Declared(max)
        } else if view.overlay.is_some()
            || view.expected_schema.as_deref() == Some(crate::schemas::RAW_DETECTOR_PIXELS_V1)
        {
            Self::Presets
        } else {
            Self::None
        }
    }

    /// Live metadata takes precedence over older operator-view declarations.
    pub fn with_source(self, maximum: Option<NonZeroU16>) -> Self {
        maximum.map_or(self, Self::Published)
    }

    /// A vanished source must not silently turn into a manual bit-depth preset.
    pub fn rebind(self, previous: Self, mode: DisplayRange, scale: Scale) -> DisplayRange {
        if matches!(previous, Self::Published(_))
            && matches!(self, Self::Presets | Self::None)
            && matches!(mode, DisplayRange::Detector(_))
        {
            return DisplayRange::Hold;
        }
        self.resolve(mode, scale)
    }

    pub fn choices(self, scale: Scale) -> impl Iterator<Item = DisplayRange> {
        let presets = [255, 1023, 4095, 16383, 65535]
            .into_iter()
            .filter(move |_| self == Self::Presets)
            .filter_map(NonZeroU16::new);
        let declared = self.limit(DisplayRange::Hold);
        DisplayRange::choices(scale).chain(
            declared
                .into_iter()
                .chain(presets)
                .filter(move |_| scale != Scale::Log)
                .map(DisplayRange::Detector),
        )
    }

    pub fn resolve(self, mode: DisplayRange, scale: Scale) -> DisplayRange {
        match mode {
            DisplayRange::Detector(_) if scale == Scale::Log => DisplayRange::Hold,
            DisplayRange::Detector(_) => match self {
                Self::Declared(max) | Self::Published(max) => DisplayRange::Detector(max),
                Self::Presets if self.choices(scale).any(|choice| choice == mode) => mode,
                _ => DisplayRange::Hold,
            },
            _ => mode,
        }
    }

    pub fn limit(self, mode: DisplayRange) -> Option<NonZeroU16> {
        match (self, mode) {
            (Self::Declared(max) | Self::Published(max), _)
            | (Self::Presets, DisplayRange::Detector(max)) => Some(max),
            _ => None,
        }
    }
}

/// Count digital saturation on the whole image, even with a zoomed viewport.
/// Cache against the immutable sample without retaining the frame.
#[derive(Clone, Debug, Default)]
pub struct DetectorMonitor {
    sample: std::sync::Weak<crate::client::SampleBytes>,
    limit: Option<NonZeroU16>,
    saturated: usize,
}

impl DetectorMonitor {
    pub(crate) fn warning(
        &mut self,
        frame: &dyn super::ScalarFrame,
        limit: Option<NonZeroU16>,
    ) -> Option<String> {
        let limit = limit?;
        let (bytes, plane) = frame.shared_sample()?;
        if plane.is_some() {
            return None;
        }
        let key = std::sync::Arc::downgrade(bytes);
        if !self.sample.ptr_eq(&key) || self.limit != Some(limit) {
            use crate::client::NdArrayElementType::*;
            frame.validate().ok()?;
            let max = limit.get();
            self.saturated = match frame.ndarray_element_type()? {
                U16Le => bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .filter(|&&b| u16::from_le_bytes(b) >= max)
                    .count(),
                U8 => bytes.iter().filter(|&&v| u16::from(v) >= max).count(),
                _ => return None,
            };
            self.sample = key;
            self.limit = Some(limit);
        }
        (self.saturated > 0).then(|| format!("{} saturated ≥ {limit} ADU", self.saturated))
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
    detector: DetectorScale,
) -> Option<(DisplayRange, Option<DisplayLevels>)> {
    let mut selected = mode;
    let label = ui.label("Range");
    egui::ComboBox::from_id_salt("colour-range")
        .selected_text(mode.description())
        .show_ui(ui, |ui| {
            for choice in detector.choices(scale) {
                ui.selectable_value(&mut selected, choice, choice.description());
            }
        })
        .response
        .labelled_by(label.id);
    ui.end_row();
    if selected != mode {
        return Some((selected, selected.initial(current, scale)));
    }
    if matches!(mode, DisplayRange::Detector(_)) {
        return None;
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
