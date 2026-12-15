//! Display-only SHWFS image controls. Pixel values stay in detector units.
use pipewireao_gui::{
    array_display::{
        DisplayLevels, Normalization, POWER_EXPONENT_RANGE, SCALE_PERCENTILE_RANGE, Scale,
    },
    client::NodeIdentity,
    operator_view::{ColormapCatalog, ScalarColormap},
    view_panel::WfsDetector,
    workspace::arrange::DetectorSettings,
};

use super::{Field, Section, Setting};

#[derive(Clone)]
pub(super) struct Detector {
    configured: ScalarColormap,
    pub settings: DetectorSettings,
    automatic: Option<(NodeIdentity, DisplayLevels)>,
    pub zoom: u32,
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
            configured,
            settings: DetectorSettings::default(),
            automatic: None,
            zoom: 1,
        }
    }

    pub fn restore(&mut self, saved: &DetectorSettings, catalog: &ColormapCatalog) {
        self.settings = saved.clone();
        self.settings.colormap = saved
            .colormap
            .as_ref()
            .and_then(|map| catalog.resolve(map.id()));
        self.automatic = None;
    }

    pub fn palette(&self) -> &ScalarColormap {
        self.settings.colormap.as_ref().unwrap_or(&self.configured)
    }

    fn levels(&self) -> Option<DisplayLevels> {
        self.settings
            .levels
            .or_else(|| self.automatic.map(|(_, levels)| levels))
    }

    fn normalize(&self, levels: DisplayLevels) -> Option<Normalization> {
        let s = &self.settings;
        Normalization::new(
            s.scale,
            levels.black,
            levels.white,
            s.linear_threshold,
            s.power_exponent,
        )
    }

    pub fn prepare<'a>(&'a mut self, image: WfsDetector<'a>) -> Raster<'a> {
        // Hold the initial scale across frames and zoom changes. Do not lock
        // onto a blank startup frame or inherit a replaced producer's range.
        if self.settings.levels.is_none()
            && self
                .automatic
                .is_none_or(|(source, _)| source != image.source())
        {
            let levels = image.levels(self.settings.scale, self.settings.percentile);
            self.automatic = Some((image.source(), levels));
        }
        let levels = self
            .levels()
            .expect("manual or initialized detector levels");
        let normalization = self.normalize(levels);
        // Admitted SHWFS detectors contain integer pixels.
        if normalization.is_none() || levels.white - levels.black < 1.0 {
            self.automatic = None;
        }
        Raster {
            image,
            palette: self.palette(),
            normalization,
            zoom: self.zoom,
        }
    }

    pub fn reset_levels(&mut self) {
        self.automatic = None;
        self.settings.levels = None;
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
        if let Some(levels) = self.levels() {
            rows.extend([
                Setting::new(Field::Black, "Black", levels.black.to_string()),
                Setting::new(Field::White, "White", levels.white.to_string()),
            ]);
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
                    self.palette().name(),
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
            Field::Black | Field::White => {
                let mut levels = self.levels().ok_or("Waiting for detector levels")?;
                if field == Field::Black {
                    levels.black = value;
                } else {
                    levels.white = value;
                }
                if self.normalize(levels).is_none() {
                    return Err(if self.settings.scale == Scale::Log {
                        "Log requires 0 < Black < White"
                    } else {
                        "Black must be below White"
                    });
                }
                self.settings.levels = Some(levels);
            }
            _ => unreachable!("numeric detector field"),
        }
        Ok(())
    }
}
