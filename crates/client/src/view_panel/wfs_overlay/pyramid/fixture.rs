//! Deterministic four-face pyramid wavefront-sensor renderer fixture.

use crate::{array_display::ScalarFrame, view_panel::wfs_overlay::frame::DetectorFrame};
use std::f32::consts::TAU;

pub(in crate::view_panel) const FACE_COUNT: usize = 4;
const DETECTOR_EXTENT: usize = 224;
const PUPIL_EXTENT: usize = 64;
pub(in crate::view_panel) const PARTICIPATION_INNER_RADIUS: f32 = 0.18;
pub(in crate::view_panel) const PARTICIPATION_OUTER_RADIUS: f32 = 0.93;

#[derive(Clone, Debug, PartialEq)]
pub(in crate::view_panel) struct ScalarField {
    pub(in crate::view_panel) dimensions: [usize; 2],
    pub(in crate::view_panel) values: Vec<f32>,
}

impl ScalarField {
    fn new(dimensions: [usize; 2], values: Vec<f32>) -> Self {
        assert_eq!(values.len(), dimensions[0] * dimensions[1]);
        Self { dimensions, values }
    }

    pub(in crate::view_panel) fn value(&self, column: usize, row: usize) -> Option<f32> {
        (column < self.dimensions[0] && row < self.dimensions[1])
            .then(|| self.values[row * self.dimensions[0] + column])
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::view_panel) struct PupilImage {
    pub(in crate::view_panel) label: &'static str,
    pub(in crate::view_panel) field: ScalarField,
    pub(in crate::view_panel) flux: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::view_panel) struct DetectorRegion {
    pub(in crate::view_panel) label: &'static str,
    pub(in crate::view_panel) origin: [usize; 2],
    pub(in crate::view_panel) dimensions: [usize; 2],
}

impl DetectorRegion {
    pub(in crate::view_panel) fn contains(&self, column: usize, row: usize) -> bool {
        (self.origin[0]..self.origin[0] + self.dimensions[0]).contains(&column)
            && (self.origin[1]..self.origin[1] + self.dimensions[1]).contains(&row)
    }

    fn local_coordinate(&self, column: usize, row: usize) -> Option<[usize; 2]> {
        self.contains(column, row)
            .then(|| [column - self.origin[0], row - self.origin[1]])
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::view_panel) struct FourFacePyramidFixture {
    pub(in crate::view_panel) detector: ScalarField,
    pub(in crate::view_panel) pupil_images: [PupilImage; FACE_COUNT],
    pub(in crate::view_panel) detector_regions: [DetectorRegion; FACE_COUNT],
    raw: DetectorFrame,
    calibrated: DetectorFrame,
}

impl FourFacePyramidFixture {
    pub(in crate::view_panel) fn new() -> Self {
        let participation = participation_mask();
        let (x_response, y_response, total_illumination) = response_fields(&participation);
        let pupil_fields = pupil_fields(
            &participation,
            &x_response,
            &y_response,
            &total_illumination,
        );
        let detector_regions = [
            DetectorRegion {
                label: "Pupil image 1",
                origin: [35, 35],
                dimensions: [PUPIL_EXTENT, PUPIL_EXTENT],
            },
            DetectorRegion {
                label: "Pupil image 2",
                origin: [125, 35],
                dimensions: [PUPIL_EXTENT, PUPIL_EXTENT],
            },
            DetectorRegion {
                label: "Pupil image 3",
                origin: [35, 125],
                dimensions: [PUPIL_EXTENT, PUPIL_EXTENT],
            },
            DetectorRegion {
                label: "Pupil image 4",
                origin: [125, 125],
                dimensions: [PUPIL_EXTENT, PUPIL_EXTENT],
            },
        ];
        let detector = detector(&pupil_fields, &detector_regions);
        let pupil_images = extract_pupil_images(&detector, &detector_regions);

        // Illustrative preview encoding and background subtraction only.
        // These are not detector calibration or RTC sample contracts.
        let dimensions = detector.dimensions.map(|value| value as u32);
        let raw_values: Vec<f64> = detector
            .values
            .iter()
            .map(|value| (f64::from(*value) * 255.0).round().clamp(0.0, 255.0))
            .collect();
        let calibrated_values = raw_values
            .iter()
            .map(|value| (value / 255.0 - 0.012).max(0.0))
            .collect();
        Self {
            detector,
            pupil_images,
            detector_regions,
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

fn participation_mask() -> Vec<bool> {
    let mut result = Vec::with_capacity(PUPIL_EXTENT * PUPIL_EXTENT);
    for row in 0..PUPIL_EXTENT {
        for column in 0..PUPIL_EXTENT {
            let [x, y] = pupil_coordinate(column, row);
            let radius_squared = x * x + y * y;
            result.push(
                (PARTICIPATION_INNER_RADIUS.powi(2)..=PARTICIPATION_OUTER_RADIUS.powi(2))
                    .contains(&radius_squared),
            );
        }
    }
    result
}

fn response_fields(participation: &[bool]) -> (ScalarField, ScalarField, ScalarField) {
    let mut x_values = Vec::with_capacity(PUPIL_EXTENT * PUPIL_EXTENT);
    let mut y_values = Vec::with_capacity(PUPIL_EXTENT * PUPIL_EXTENT);
    let mut illumination = Vec::with_capacity(PUPIL_EXTENT * PUPIL_EXTENT);
    for row in 0..PUPIL_EXTENT {
        for column in 0..PUPIL_EXTENT {
            let index = row * PUPIL_EXTENT + column;
            let [x, y] = pupil_coordinate(column, row);
            if participation[index] {
                x_values.push(0.22 * x + 0.055 * (2.0 * TAU * y).sin());
                y_values.push(-0.18 * y + 0.045 * (1.5 * TAU * x).cos());
                illumination.push(
                    0.72 + 0.18 * (1.0 - (x * x + y * y)).max(0.0)
                        + 0.035 * (5.0 * x + 3.0 * y).cos(),
                );
            } else {
                x_values.push(0.0);
                y_values.push(0.0);
                illumination.push(0.0);
            }
        }
    }
    (
        ScalarField::new([PUPIL_EXTENT, PUPIL_EXTENT], x_values),
        ScalarField::new([PUPIL_EXTENT, PUPIL_EXTENT], y_values),
        ScalarField::new([PUPIL_EXTENT, PUPIL_EXTENT], illumination),
    )
}

fn pupil_fields(
    participation: &[bool],
    x_response: &ScalarField,
    y_response: &ScalarField,
    total_illumination: &ScalarField,
) -> [ScalarField; FACE_COUNT] {
    let gains = [1.00_f32, 0.97, 1.04, 0.99];
    let signs = [(1.0_f32, 1.0_f32), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)];
    std::array::from_fn(|index| {
        let gain = gains[index];
        let (x_sign, y_sign) = signs[index];
        let values = total_illumination
            .values
            .iter()
            .enumerate()
            .map(|(index, total)| {
                if participation[index] {
                    let response =
                        1.0 + x_sign * x_response.values[index] + y_sign * y_response.values[index];
                    (0.25 * gain * total * response).max(0.0)
                } else {
                    0.0
                }
            })
            .collect::<Vec<_>>();
        ScalarField::new([PUPIL_EXTENT, PUPIL_EXTENT], values)
    })
}

fn detector(pupil_fields: &[ScalarField], detector_regions: &[DetectorRegion]) -> ScalarField {
    let mut values = Vec::with_capacity(DETECTOR_EXTENT * DETECTOR_EXTENT);
    for row in 0..DETECTOR_EXTENT {
        for column in 0..DETECTOR_EXTENT {
            let x = (column as f32 + 0.5) / DETECTOR_EXTENT as f32;
            let y = (row as f32 + 0.5) / DETECTOR_EXTENT as f32;
            let mut value = 0.012 + 0.004 * (37.0 * x + 19.0 * y).sin().abs();
            for (pupil, region) in pupil_fields.iter().zip(detector_regions) {
                if let Some([pupil_column, pupil_row]) = region.local_coordinate(column, row) {
                    value += pupil.value(pupil_column, pupil_row).unwrap_or(0.0);
                }
            }
            values.push(value);
        }
    }
    ScalarField::new([DETECTOR_EXTENT, DETECTOR_EXTENT], values)
}

fn extract_pupil_images(
    detector: &ScalarField,
    detector_regions: &[DetectorRegion; FACE_COUNT],
) -> [PupilImage; FACE_COUNT] {
    std::array::from_fn(|index| {
        let region = &detector_regions[index];
        let mut values = Vec::with_capacity(region.dimensions[0] * region.dimensions[1]);
        for row in 0..region.dimensions[1] {
            for column in 0..region.dimensions[0] {
                values.push(
                    detector
                        .value(region.origin[0] + column, region.origin[1] + row)
                        .expect("validated detector region must remain inside the fixture image"),
                );
            }
        }
        let flux = values.iter().sum::<f32>();
        PupilImage {
            label: region.label,
            field: ScalarField::new(region.dimensions, values),
            flux,
        }
    })
}

fn pupil_coordinate(column: usize, row: usize) -> [f32; 2] {
    [
        2.0 * (column as f32 + 0.5) / PUPIL_EXTENT as f32 - 1.0,
        2.0 * (row as f32 + 0.5) / PUPIL_EXTENT as f32 - 1.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_is_deterministic_and_explicitly_four_face() {
        let first = FourFacePyramidFixture::new();
        let second = FourFacePyramidFixture::new();

        assert_eq!(first, second);
        assert_eq!(first.pupil_images.len(), 4);
        assert_eq!(first.detector_regions.len(), 4);
    }

    #[test]
    fn regions_are_exact_nonoverlapping_crops() {
        let fixture = FourFacePyramidFixture::new();
        for (index, (region, pupil)) in fixture
            .detector_regions
            .iter()
            .zip(&fixture.pupil_images)
            .enumerate()
        {
            assert_eq!(region.dimensions, [PUPIL_EXTENT, PUPIL_EXTENT]);
            assert!(region.origin[0] + region.dimensions[0] <= DETECTOR_EXTENT);
            assert!(region.origin[1] + region.dimensions[1] <= DETECTOR_EXTENT);
            assert_eq!(pupil.field.dimensions, region.dimensions);
            for row in 0..region.dimensions[1] {
                for column in 0..region.dimensions[0] {
                    assert_eq!(
                        pupil.field.value(column, row),
                        fixture
                            .detector
                            .value(region.origin[0] + column, region.origin[1] + row),
                    );
                }
            }
            assert_eq!(pupil.flux, pupil.field.values.iter().sum::<f32>());
            for other in fixture.detector_regions.iter().skip(index + 1) {
                let columns_overlap = region.origin[0] < other.origin[0] + other.dimensions[0]
                    && other.origin[0] < region.origin[0] + region.dimensions[0];
                let rows_overlap = region.origin[1] < other.origin[1] + other.dimensions[1]
                    && other.origin[1] < region.origin[1] + region.dimensions[1];
                assert!(!(columns_overlap && rows_overlap));
            }
        }
    }

    #[test]
    fn detector_and_pupil_flux_are_finite() {
        let fixture = FourFacePyramidFixture::new();
        assert_eq!(
            fixture.detector.dimensions,
            [DETECTOR_EXTENT, DETECTOR_EXTENT]
        );
        assert!(
            fixture
                .detector
                .values
                .iter()
                .all(|value| value.is_finite())
        );
        assert!(
            fixture
                .pupil_images
                .iter()
                .all(|pupil| pupil.flux.is_finite() && pupil.flux > 0.0)
        );
    }
}
