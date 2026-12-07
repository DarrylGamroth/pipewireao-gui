//! Deterministic Shack-Hartmann presentation fixture.

use std::f32::consts::TAU;

use egui::Color32;

use super::input::{SensorStatistics, ShackHartmannData, SubapertureGeometry};
use crate::array_display::ScalarFrame;
use crate::view_panel::wfs_overlay::frame::DetectorFrame;

#[derive(Clone)]
pub(in crate::view_panel) struct ShackHartmannFixture {
    pub(in crate::view_panel) subapertures: Vec<Subaperture>,
    raw: DetectorFrame,
    calibrated: DetectorFrame,
}

impl ShackHartmannFixture {
    pub(in crate::view_panel) fn new() -> Self {
        let subapertures = fixture_subapertures();
        let detector_image = fixture_detector_image(&subapertures);
        let raw_values: Vec<f64> = detector_image
            .pixels()
            .iter()
            .map(|pixel| f64::from(pixel.r()))
            .collect();
        // Illustrative background subtraction for the disconnected preview.
        // This is neither device calibration nor a scientific owner model.
        let calibrated_values = raw_values
            .iter()
            .map(|value| ((value / 255.0 - 0.026) / (1.0 - 0.026)).max(0.0))
            .collect();
        let dimensions = detector_image.resolution().map(|value| value as u32);
        Self {
            subapertures,
            raw: DetectorFrame::new(dimensions, raw_values, false),
            calibrated: DetectorFrame::new(dimensions, calibrated_values, true),
        }
    }

    pub(in crate::view_panel) fn frame(&self, calibrated: bool) -> &dyn ScalarFrame {
        if calibrated {
            &self.calibrated
        } else {
            &self.raw
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::view_panel) struct Subaperture {
    pub(in crate::view_panel) center: [f32; 2],
    pub(in crate::view_panel) half_extent: [f32; 2],
    pub(in crate::view_panel) slope: [f32; 2],
    pub(in crate::view_panel) flux: f32,
    pub(in crate::view_panel) valid: bool,
}

impl From<&Subaperture> for SubapertureGeometry {
    fn from(value: &Subaperture) -> Self {
        Self {
            center: value.center,
            half_extent: value.half_extent,
        }
    }
}

impl ShackHartmannData for ShackHartmannFixture {
    fn statistics(&self) -> Option<SensorStatistics> {
        // Explicit illustrative values: these are not a reduction of native measurements.
        Some(SensorStatistics {
            total: 69,
            valid: 63,
            mean_flux: 0.7,
            slope_rms_x: 0.01,
            slope_rms_y: 0.012,
            slope_rms: 0.016,
        })
    }
    fn len(&self) -> usize {
        self.subapertures.len()
    }
    fn geometry(&self, index: usize) -> Option<SubapertureGeometry> {
        self.subapertures
            .get(index)
            .map(|value| SubapertureGeometry {
                center: value.center,
                half_extent: value.half_extent,
            })
    }
    fn slope(&self, index: usize) -> Option<[f32; 2]> {
        self.subapertures.get(index).map(|value| value.slope)
    }
    fn flux(&self, index: usize) -> Option<f32> {
        self.subapertures.get(index).map(|value| value.flux)
    }
    fn validity(&self, index: usize) -> Option<bool> {
        self.subapertures.get(index).map(|value| value.valid)
    }
}

fn fixture_subapertures() -> Vec<Subaperture> {
    let mut subapertures = Vec::new();
    let count = 9;
    for row in 0..count {
        for column in 0..count {
            let x = 0.1 + column as f32 * 0.1;
            let y = 0.1 + row as f32 * 0.1;
            let dx = x - 0.5;
            let dy = y - 0.5;
            let within_pupil = dx * dx + dy * dy <= 0.205;
            if !within_pupil {
                continue;
            }
            let valid = (row * count + column) % 13 != 0;
            let slope = [
                0.012 * (TAU * y).sin() + 0.018 * dx,
                0.012 * (TAU * x).cos() - 0.018 * dy,
            ];
            let flux =
                (0.45 + 0.5 * (1.0 - (dx * dx + dy * dy) / 0.205)) * if valid { 1.0 } else { 0.18 };
            subapertures.push(Subaperture {
                center: [x, y],
                half_extent: [0.046, 0.046],
                slope,
                flux: flux.clamp(0.0, 1.0),
                valid,
            });
        }
    }
    subapertures
}

fn fixture_detector_image(subapertures: &[Subaperture]) -> egui::ColorImage {
    let dimensions = [192, 192];
    let mut pixels = Vec::with_capacity(dimensions[0] * dimensions[1]);
    for row in 0..dimensions[1] {
        for column in 0..dimensions[0] {
            let x = (column as f32 + 0.5) / dimensions[0] as f32;
            let y = (row as f32 + 0.5) / dimensions[1] as f32;
            let mut value = 0.018 + 0.008 * (31.0 * x + 17.0 * y).sin().abs();
            for subaperture in subapertures {
                let spot_x = subaperture.center[0] + subaperture.slope[0];
                let spot_y = subaperture.center[1] + subaperture.slope[1];
                let dx = x - spot_x;
                let dy = y - spot_y;
                let gaussian = (-(dx * dx + dy * dy) / 0.00016).exp();
                value += subaperture.flux * gaussian;
            }
            let intensity = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
            pixels.push(Color32::from_gray(intensity));
        }
    }
    egui::ColorImage::new(dimensions, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_is_deterministic_and_contains_invalid_subapertures() {
        let first = ShackHartmannFixture::new();
        let second = ShackHartmannFixture::new();

        assert_eq!(first.subapertures, second.subapertures);
        assert_eq!(first.raw, second.raw);
        assert!(
            first
                .subapertures
                .iter()
                .any(|subaperture| !subaperture.valid)
        );
        assert!(
            first
                .subapertures
                .iter()
                .any(|subaperture| subaperture.valid)
        );
    }

    #[test]
    fn pixel_products_preserve_raw_pixels_and_mark_illustrative_scalars() {
        let fixture = ShackHartmannFixture::new();
        let raw = fixture.frame(false);
        let calibrated = fixture.frame(true);
        assert_eq!(raw.validate(), Ok(192 * 192));
        assert_eq!(calibrated.validate(), Ok(192 * 192));
        assert!(raw.integer_values());
        assert!(!calibrated.integer_values());
        assert_eq!(raw.node_identity(), None);
        assert_eq!(calibrated.node_identity(), None);
        assert_ne!(raw.sample_revision(), calibrated.sample_revision());
        let detector_image = fixture_detector_image(&fixture.subapertures);
        for (index, pixel) in detector_image.pixels().iter().enumerate() {
            assert_eq!(raw.value(index), f64::from(pixel.r()));
            assert!((0.0..=1.0).contains(&calibrated.value(index)));
            assert!(calibrated.value(index) <= raw.value(index) / 255.0);
        }
        assert!(calibrated.format_label().contains("illustrative"));
    }

    #[test]
    fn preview_summary_is_an_explicit_fixture() {
        let mut fixture = ShackHartmannFixture::new();
        let summary = fixture.statistics();
        fixture.subapertures.clear();
        assert_eq!(fixture.statistics(), summary);
        assert_eq!(summary.unwrap().mean_flux, 0.7);
    }
}
