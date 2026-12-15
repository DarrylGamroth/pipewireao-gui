//! SHWFS detector sampling and shared scale editors for the detector and flux map.
use pipewireao_gui::{
    array_display::{
        DisplayLevels, DisplayRange, Normalization, POWER_EXPONENT_RANGE, SCALE_PERCENTILE_RANGE,
        Scale, ScaleSettings,
    },
    client::NodeIdentity,
    operator_view::{ColormapCatalog, ScalarColormap},
    view_panel::WfsDetector,
};

use super::{Field, Section, Setting};

#[derive(Clone)]
pub(super) struct Detector {
    pub colors: ColourScale,
    sample: Option<(NodeIdentity, u64)>,
    pub zoom: u32,
}

#[derive(Clone)]
pub(super) struct ColourScale {
    configured: Option<ScalarColormap>,
    pub settings: ScaleSettings,
    pub automatic: Option<DisplayLevels>,
}

pub(super) struct Raster<'a> {
    pub image: WfsDetector<'a>,
    pub palette: &'a ScalarColormap,
    pub normalization: Option<Normalization>,
    pub zoom: u32,
}

impl Detector {
    pub fn new(configured: ScalarColormap) -> Self {
        Self {
            colors: ColourScale {
                configured: Some(configured),
                settings: ScaleSettings::default(),
                automatic: None,
            },
            sample: None,
            zoom: 1,
        }
    }

    pub fn prepare<'a>(&'a mut self, image: WfsDetector<'a>) -> Raster<'a> {
        let colors = &mut self.colors;
        let settings = &colors.settings;
        let key = (image.source(), image.sample_revision());
        if settings.levels.get().is_none()
            && (colors.automatic.is_none()
                || self.sample.map(|(source, _)| source) != Some(key.0)
                || (colors.range() == DisplayRange::Auto && self.sample != Some(key)))
        {
            colors.automatic = Some(image.levels(settings.scale, settings.percentile));
            self.sample = Some(key);
        }
        let levels = colors
            .levels()
            .expect("manual or initialized detector levels");
        let normalization = settings.normalize(levels);
        // Do not lock the scale to a blank integer startup frame.
        if normalization.is_none() || levels.white - levels.black < 1.0 {
            colors.automatic = None;
        } else {
            settings.effective_levels(colors.automatic);
        }
        Raster {
            image,
            palette: colors.palette().expect("configured detector palette"),
            normalization,
            zoom: self.zoom,
        }
    }
}

impl ColourScale {
    pub fn flux() -> Self {
        Self {
            configured: None,
            settings: ScaleSettings::flux(),
            automatic: None,
        }
    }
    pub fn restore(&mut self, saved: &ScaleSettings, catalog: &ColormapCatalog) {
        self.settings = saved.clone();
        self.settings.resolve(catalog);
        self.automatic = None;
    }
    pub fn palette(&self) -> Option<&ScalarColormap> {
        self.settings.colormap.as_ref().or(self.configured.as_ref())
    }
    pub fn levels(&self) -> Option<DisplayLevels> {
        self.settings.levels.get().or(self.automatic)
    }
    pub fn range(&self) -> DisplayRange {
        self.settings.range(if self.configured.is_some() {
            DisplayRange::Hold
        } else {
            DisplayRange::Auto
        })
    }
    pub fn reset_levels(&mut self) {
        self.automatic = None;
        if self.configured.is_some() && self.range() == DisplayRange::Auto {
            self.settings.set_range(DisplayRange::Auto, None);
        } else {
            self.settings.reset_levels();
        }
    }

    pub fn sections(&self) -> [Section<&'static str, Field>; 2] {
        let s = &self.settings;
        let mut rows = vec![Setting::choice(Field::Stretch, "Scale", s.scale.label())];
        match s.scale {
            Scale::Power => rows.push(Setting::new(
                Field::Exponent,
                "Exponent",
                s.power_exponent.to_string(),
            )),
            Scale::SymmetricLog | Scale::Asinh => rows.push(Setting::new(
                Field::Threshold,
                "Linear threshold",
                s.linear_threshold
                    .map_or_else(|| "Auto".into(), |v| v.to_string()),
            )),
            _ => {}
        }
        rows.push(Setting::new(
            Field::Percentile,
            "Percentile",
            s.percentile.to_string(),
        ));
        if self.configured.is_none() {
            rows.push(Setting::choice(
                Field::Normalization,
                "Normalization",
                s.flux_normalization.label(),
            ));
        }
        let mode = self.range();
        rows.push(Setting::choice(Field::Range, "Range", mode.label()));
        if let Some(levels) = self.levels() {
            let relative = !s.flux_normalization.suffix().is_empty();
            if mode == DisplayRange::Symmetric {
                rows.push(Setting::new(
                    Field::Limit,
                    if relative { "Limit ± (%)" } else { "Limit ±" },
                    levels.white.to_string(),
                ));
            } else {
                rows.extend([
                    Setting::new(
                        Field::Black,
                        if relative { "Black (%)" } else { "Black" },
                        levels.black.to_string(),
                    ),
                    Setting::new(
                        Field::White,
                        if relative { "White (%)" } else { "White" },
                        levels.white.to_string(),
                    ),
                ]);
            }
        }
        rows.push(Setting::new(Field::ResetLevels, "Reset levels", "Enter"));
        [
            Section::new("Colour scale", "Colour scale", rows),
            Section::new(
                "Colormap",
                "Colormap",
                vec![Setting::choice(
                    Field::Colormap,
                    "Colormap",
                    super::FluxScale::palette_name(self.palette()),
                )],
            ),
        ]
    }

    pub fn edit(&mut self, field: Field, text: &str) -> Result<(), &'static str> {
        let text = text.trim();
        if field == Field::Threshold && (text.is_empty() || text.eq_ignore_ascii_case("auto")) {
            self.settings.linear_threshold = None;
            return Ok(());
        }
        let value = text
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .ok_or("Enter a finite number")?;
        match field {
            Field::Percentile => {
                if !SCALE_PERCENTILE_RANGE.contains(&value) {
                    return Err("Enter a percentile from 50.01 to 100");
                }
                self.settings.percentile = value;
                self.reset_levels();
            }
            Field::Exponent if POWER_EXPONENT_RANGE.contains(&value) => {
                self.settings.power_exponent = value
            }
            Field::Exponent => return Err("Enter an exponent from 0.1 to 10"),
            Field::Threshold if value > 0.0 => self.settings.linear_threshold = Some(value),
            Field::Threshold => return Err("Enter a positive threshold or Auto"),
            Field::Limit => self.settings.set_range(
                DisplayRange::Symmetric,
                Some(DisplayLevels::symmetric(value)?),
            ),
            Field::Black | Field::White => {
                let mut levels = self.levels().ok_or("Waiting for display levels")?;
                if field == Field::Black {
                    levels.black = value;
                } else {
                    levels.white = value;
                }
                self.settings.set_levels(levels)?;
            }
            _ => unreachable!("numeric scale field"),
        }
        Ok(())
    }
}
