//! Deterministic deformable-mirror panel fixture.
//!
//! These values exercise presentation and draft reconciliation only. They are
//! not an actuator calibration, a Zernike convention, or a hardware model.

use super::input::{Actuator, ActuatorCorrectionRole, ActuatorHealth, ActuatorMapLayout};
use std::f32::consts::{PI, TAU};

/// Inclusive fixture range for one demanded actuator position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ActuatorRange {
    lower: f32,
    upper: f32,
}

impl ActuatorRange {
    fn symmetric(limit: f32) -> Self {
        debug_assert!(limit.is_finite() && limit > 0.0);
        Self {
            lower: -limit,
            upper: limit,
        }
    }

    pub(super) fn lower(self) -> f32 {
        self.lower
    }

    pub(super) fn upper(self) -> f32 {
        self.upper
    }

    pub(super) fn clipping(self, demanded: f32) -> Option<ClipSide> {
        if demanded < self.lower {
            Some(ClipSide::Lower)
        } else if demanded > self.upper {
            Some(ClipSide::Upper)
        } else {
            None
        }
    }

    fn limit(self, demanded: f32) -> f32 {
        demanded.clamp(self.lower, self.upper)
    }
}

/// Side of the inclusive actuator range exceeded by a demanded position.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ClipSide {
    Lower,
    Upper,
}

impl ClipSide {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Lower => "lower",
            Self::Upper => "upper",
        }
    }
}

/// Current clipping side and the sequence of this actuator's latest clip.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct ActuatorClipping {
    pub(super) side: Option<ClipSide>,
    pub(super) last_sequence: u64,
}

impl ActuatorMapLayout {
    fn deterministic() -> Self {
        let rows = 15;
        let columns = 15;
        let mut actuators = Vec::new();
        for row in 0..rows {
            for column in 0..columns {
                let x = 2.0 * column as f32 / (columns - 1) as f32 - 1.0;
                let y = 2.0 * row as f32 / (rows - 1) as f32 - 1.0;
                if x * x + y * y > 0.92 {
                    continue;
                }
                let index = actuators.len();
                let health = actuator_health_at(row, column);
                actuators.push(Actuator {
                    index,
                    row,
                    column,
                    position: [x, y],
                    correction_role: Some(correction_role_at(row, column, x * x + y * y, health)),
                    health: Some(health),
                });
            }
        }
        let mut layout = Self {
            rows,
            columns,
            actuators,
            display_radius: 1.05,
            boundary: super::input::MapBoundary::IllustrativeFaceSheet,
            cartesian: false,
            clear_aperture_radius: None,
            pupil_center: [0.0; 2],
            map_radii: Vec::new(),
        };
        layout.prepare_map_radii();
        layout
    }
}

fn correction_role_at(
    row: usize,
    column: usize,
    radius_squared: f32,
    health: ActuatorHealth,
) -> ActuatorCorrectionRole {
    const NO_CORRECTION: &[(usize, usize)] = &[(4, 8), (8, 4), (9, 10)];

    if health == ActuatorHealth::Dead || NO_CORRECTION.contains(&(row, column)) {
        ActuatorCorrectionRole::NoCorrection
    } else if radius_squared > 0.68 {
        ActuatorCorrectionRole::Extrapolated
    } else {
        ActuatorCorrectionRole::DirectlyControlled
    }
}

fn actuator_health_at(row: usize, column: usize) -> ActuatorHealth {
    const DEAD: &[(usize, usize)] = &[(5, 5), (7, 9), (10, 7)];
    const DEGRADED: &[(usize, usize)] = &[(6, 6), (8, 9)];
    const UNKNOWN: &[(usize, usize)] = &[(5, 9), (10, 6)];

    if DEAD.contains(&(row, column)) {
        ActuatorHealth::Dead
    } else if DEGRADED.contains(&(row, column)) {
        ActuatorHealth::Degraded
    } else if UNKNOWN.contains(&(row, column)) {
        ActuatorHealth::Unknown
    } else {
        ActuatorHealth::Healthy
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct IllustrativeMode {
    pub(super) label: &'static str,
    pub(super) values: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct IllustrativeModeBasis {
    pub(super) modes: Vec<IllustrativeMode>,
}

struct ModeDefinition {
    label: &'static str,
    evaluate: fn(f32, f32) -> f32,
}

impl IllustrativeModeBasis {
    fn for_layout(layout: &ActuatorMapLayout) -> Self {
        let definitions = [
            ModeDefinition {
                label: "Piston",
                evaluate: |_x, _y| 1.0,
            },
            ModeDefinition {
                label: "Tip",
                evaluate: |x, _y| x,
            },
            ModeDefinition {
                label: "Tilt",
                evaluate: |_x, y| y,
            },
            ModeDefinition {
                label: "Defocus",
                evaluate: |x, y| 2.0 * (x * x + y * y) - 1.0,
            },
            ModeDefinition {
                label: "Astigmatism x/y",
                evaluate: |x, y| 2.0 * x * y,
            },
            ModeDefinition {
                label: "Astigmatism axes",
                evaluate: |x, y| x * x - y * y,
            },
            ModeDefinition {
                label: "Coma x",
                evaluate: |x, y| x * (3.0 * (x * x + y * y) - 2.0),
            },
            ModeDefinition {
                label: "Coma y",
                evaluate: |x, y| y * (3.0 * (x * x + y * y) - 2.0),
            },
            ModeDefinition {
                label: "Spherical",
                evaluate: |x, y| {
                    let radius_squared = x * x + y * y;
                    6.0 * radius_squared * radius_squared - 6.0 * radius_squared + 1.0
                },
            },
        ];
        let modes = definitions
            .into_iter()
            .map(|definition| {
                let mut values = layout
                    .actuators
                    .iter()
                    .map(|actuator| {
                        (definition.evaluate)(actuator.position[0], actuator.position[1])
                    })
                    .collect::<Vec<_>>();
                normalize_mode(&mut values);
                IllustrativeMode {
                    label: definition.label,
                    values,
                }
            })
            .collect();
        Self { modes }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FourierDraft {
    pub(super) x_cycles: f32,
    pub(super) y_cycles: f32,
    pub(super) phase_degrees: f32,
    pub(super) amplitude: f32,
}

impl Default for FourierDraft {
    fn default() -> Self {
        Self {
            x_cycles: 1.0,
            y_cycles: 0.0,
            phase_degrees: 0.0,
            amplitude: 0.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct EngineeringShapeDraft {
    pub(super) mode_coefficients: Vec<f32>,
    pub(super) fourier: FourierDraft,
    pub(super) manual_offsets: Vec<f32>,
}

impl EngineeringShapeDraft {
    fn new(layout: &ActuatorMapLayout, basis: &IllustrativeModeBasis) -> Self {
        Self {
            mode_coefficients: vec![0.0; basis.modes.len()],
            fourier: FourierDraft::default(),
            manual_offsets: vec![0.0; layout.actuators.len()],
        }
    }

    #[cfg(test)]
    pub(super) fn reset(&mut self) {
        self.mode_coefficients.fill(0.0);
        self.fourier = FourierDraft::default();
        self.manual_offsets.fill(0.0);
    }

    pub(super) fn compose(
        &self,
        layout: &ActuatorMapLayout,
        basis: &IllustrativeModeBasis,
    ) -> Vec<f32> {
        let mut values = self.manual_offsets.clone();
        for (coefficient, mode) in self.mode_coefficients.iter().zip(&basis.modes) {
            for (value, mode_value) in values.iter_mut().zip(&mode.values) {
                *value += coefficient * mode_value;
            }
        }
        let phase = self.fourier.phase_degrees * PI / 180.0;
        for (value, actuator) in values.iter_mut().zip(&layout.actuators) {
            let argument = PI
                * (self.fourier.x_cycles * actuator.position[0]
                    + self.fourier.y_cycles * actuator.position[1])
                + phase;
            *value += self.fourier.amplitude * argument.cos();
        }
        values
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Submission {
    None,
    Accepted { sequence: u64 },
    Rejected { reason: String },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct DeformableMirrorFixture {
    pub(super) layout: ActuatorMapLayout,
    pub(super) basis: IllustrativeModeBasis,
    pub(super) draft: EngineeringShapeDraft,
    pub(super) control_loop_contribution: Vec<f32>,
    pub(super) calibration_contribution: Vec<f32>,
    pub(super) engineering_offset: Vec<f32>,
    pub(super) demanded: Vec<f32>,
    pub(super) applied: Vec<f32>,
    pub(super) actuator_ranges: Vec<ActuatorRange>,
    pub(super) clipping: Vec<ActuatorClipping>,
    pub(super) requested_engineering_offset: Option<Vec<f32>>,
    pub(super) submission: Submission,
    pub(super) contribution_limit: f32,
    submission_sequence: u64,
    demand_sequence: u64,
}

impl DeformableMirrorFixture {
    pub(super) fn new() -> Self {
        let layout = ActuatorMapLayout::deterministic();
        let basis = IllustrativeModeBasis::for_layout(&layout);
        let draft = EngineeringShapeDraft::new(&layout, &basis);
        let control_loop_contribution = layout
            .actuators
            .iter()
            .map(|actuator| {
                let [x, y] = actuator.position;
                0.11 * (TAU * x * 0.7).sin() * (TAU * y * 0.55).cos()
            })
            .collect::<Vec<_>>();
        let calibration_contribution = layout
            .actuators
            .iter()
            .map(|actuator| {
                let [x, y] = actuator.position;
                0.035 * (2.0 * x * x + y * y - 0.8)
            })
            .collect::<Vec<_>>();
        let count = layout.actuators.len();
        let mut fixture = Self {
            layout,
            basis,
            draft,
            control_loop_contribution,
            calibration_contribution,
            engineering_offset: vec![0.0; count],
            demanded: vec![0.0; count],
            applied: vec![0.0; count],
            actuator_ranges: vec![ActuatorRange::symmetric(0.20); count],
            clipping: vec![ActuatorClipping::default(); count],
            requested_engineering_offset: None,
            submission: Submission::None,
            contribution_limit: 0.24,
            submission_sequence: 0,
            demand_sequence: 0,
        };
        fixture.derive_demanded_and_applied();
        fixture
    }

    pub(super) fn composed_draft(&self) -> Vec<f32> {
        self.draft.compose(&self.layout, &self.basis)
    }

    pub(super) fn submit_draft(&mut self) {
        let requested = self.composed_draft();
        self.requested_engineering_offset = Some(requested.clone());
        if requested.iter().any(|value| !value.is_finite()) {
            self.submission = Submission::Rejected {
                reason: "the local request contains a non-finite value".to_owned(),
            };
            return;
        }
        if requested
            .iter()
            .any(|value| value.abs() > self.contribution_limit)
        {
            self.submission = Submission::Rejected {
                reason: format!(
                    "the local fixture contribution limit is ±{:.2}",
                    self.contribution_limit
                ),
            };
            return;
        }
        self.submission_sequence += 1;
        self.engineering_offset = requested;
        self.submission = Submission::Accepted {
            sequence: self.submission_sequence,
        };
        self.derive_demanded_and_applied();
    }

    #[cfg(test)]
    pub(super) fn clear_engineering_offset(&mut self) {
        self.requested_engineering_offset = Some(vec![0.0; self.engineering_offset.len()]);
        self.engineering_offset.fill(0.0);
        self.submission_sequence += 1;
        self.submission = Submission::Accepted {
            sequence: self.submission_sequence,
        };
        self.derive_demanded_and_applied();
    }

    pub(super) fn displayed_values(&self, source: super::DeformableMirrorValues) -> &[f32] {
        match source {
            super::DeformableMirrorValues::Demanded => &self.demanded,
            super::DeformableMirrorValues::Applied => &self.applied,
            super::DeformableMirrorValues::EngineeringOffset => &self.engineering_offset,
            super::DeformableMirrorValues::Residual => &[],
        }
    }

    #[cfg(test)]
    pub(super) fn clipped_count(&self) -> usize {
        self.clipping
            .iter()
            .filter(|clipping| clipping.side.is_some())
            .count()
    }

    fn derive_demanded_and_applied(&mut self) {
        self.demand_sequence += 1;
        for index in 0..self.demanded.len() {
            let demanded = self.control_loop_contribution[index]
                + self.calibration_contribution[index]
                + self.engineering_offset[index];
            self.demanded[index] = demanded;
            let range = self.actuator_ranges[index];
            let side = range.clipping(demanded);
            self.clipping[index].side = side;
            if side.is_some() {
                self.clipping[index].last_sequence = self.demand_sequence;
            }
            self.applied[index] = match self.layout.actuators[index].health {
                Some(ActuatorHealth::Healthy | ActuatorHealth::Degraded) => range.limit(demanded),
                Some(ActuatorHealth::Dead | ActuatorHealth::Unknown) | None => f32::NAN,
            };
        }
    }
}

pub(super) fn remove_piston(values: &[f32]) -> Vec<f32> {
    if values.is_empty() {
        return values.to_vec();
    }

    let (finite_count, value_sum) = values
        .iter()
        .copied()
        .filter(|value| value.is_finite())
        .fold((0_u32, 0.0_f32), |(count, sum), value| {
            (count + 1, sum + value)
        });
    if finite_count == 0 {
        return values.to_vec();
    }
    let piston = value_sum / finite_count as f32;
    values
        .iter()
        .map(|value| {
            if value.is_finite() {
                value - piston
            } else {
                *value
            }
        })
        .collect()
}

#[cfg(test)]
pub(super) fn vector_statistics(values: &[f32]) -> Option<VectorStatistics> {
    let mut iterator = values.iter().copied().filter(|value| value.is_finite());
    let first = iterator.next()?;
    let mut count = 1_u64;
    let mut minimum = first;
    let mut maximum = first;
    let mut square_sum = first * first;
    for value in iterator {
        count += 1;
        minimum = minimum.min(value);
        maximum = maximum.max(value);
        square_sum += value * value;
    }
    Some(VectorStatistics {
        minimum,
        maximum,
        rms: (square_sum / count as f32).sqrt(),
    })
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct VectorStatistics {
    pub(super) minimum: f32,
    pub(super) maximum: f32,
    pub(super) rms: f32,
}

fn normalize_mode(values: &mut [f32]) {
    let maximum = values
        .iter()
        .map(|value| value.abs())
        .fold(0.0_f32, f32::max);
    if maximum > f32::EPSILON {
        for value in values {
            *value /= maximum;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_layout_and_basis_are_deterministic() {
        let first = DeformableMirrorFixture::new();
        let second = DeformableMirrorFixture::new();

        assert_eq!(first.layout, second.layout);
        assert_eq!(first.basis, second.basis);
        assert_eq!(first.demanded, second.demanded);
        assert!(first.layout.actuators.len() > 100);
        assert!(first.layout.actuators.len() < first.layout.rows * first.layout.columns);
    }

    #[test]
    fn fixture_layout_contains_each_explicit_correction_role_and_health() {
        let fixture = DeformableMirrorFixture::new();

        for expected in [
            ActuatorCorrectionRole::DirectlyControlled,
            ActuatorCorrectionRole::Extrapolated,
            ActuatorCorrectionRole::NoCorrection,
        ] {
            assert!(
                fixture
                    .layout
                    .actuators
                    .iter()
                    .any(|actuator| actuator.correction_role == Some(expected)),
                "missing {expected:?} correction role"
            );
        }
        for expected in [
            ActuatorHealth::Healthy,
            ActuatorHealth::Degraded,
            ActuatorHealth::Dead,
            ActuatorHealth::Unknown,
        ] {
            assert!(
                fixture
                    .layout
                    .actuators
                    .iter()
                    .any(|actuator| actuator.health == Some(expected)),
                "missing {expected:?} health"
            );
        }
    }

    #[test]
    fn clearing_the_engineering_offset_preserves_other_mixer_contributions() {
        let mut fixture = DeformableMirrorFixture::new();
        fixture.draft.mode_coefficients[3] = 0.1;
        fixture.submit_draft();
        assert!(fixture.engineering_offset.iter().any(|value| *value != 0.0));
        let baseline = fixture
            .control_loop_contribution
            .iter()
            .zip(&fixture.calibration_contribution)
            .map(|(control, calibration)| control + calibration)
            .collect::<Vec<_>>();

        fixture.clear_engineering_offset();

        assert!(fixture.engineering_offset.iter().all(|value| *value == 0.0));
        assert_eq!(fixture.demanded, baseline);
        assert!(
            fixture
                .control_loop_contribution
                .iter()
                .any(|value| *value != 0.0)
        );
    }

    #[test]
    fn reset_changes_only_the_local_draft() {
        let mut fixture = DeformableMirrorFixture::new();
        fixture.draft.mode_coefficients[1] = 0.1;
        fixture.submit_draft();
        let submitted = fixture.engineering_offset.clone();

        fixture.draft.reset();

        assert_eq!(fixture.engineering_offset, submitted);
        assert!(
            fixture
                .composed_draft()
                .iter()
                .all(|value| value.abs() < 1.0e-6)
        );
    }

    #[test]
    fn rejected_request_does_not_replace_the_active_fixture_engineering_offset() {
        let mut fixture = DeformableMirrorFixture::new();
        let original = fixture.engineering_offset.clone();
        fixture.draft.mode_coefficients[0] = fixture.contribution_limit * 2.0;

        fixture.submit_draft();

        assert!(matches!(fixture.submission, Submission::Rejected { .. }));
        assert_eq!(fixture.engineering_offset, original);
        assert_eq!(
            fixture.requested_engineering_offset.as_ref().unwrap()[0],
            fixture.contribution_limit * 2.0
        );
    }

    #[test]
    fn demanded_and_applied_remain_distinct_when_the_fixture_limit_is_reached() {
        let mut fixture = DeformableMirrorFixture::new();
        fixture.draft.mode_coefficients[0] = fixture.contribution_limit;
        fixture.submit_draft();

        assert!(
            fixture
                .demanded
                .iter()
                .zip(&fixture.applied)
                .any(|(demanded, applied)| demanded != applied)
        );
        assert!(fixture.clipped_count() > 0);
        assert!(
            fixture
                .demanded
                .iter()
                .zip(&fixture.actuator_ranges)
                .any(|(demanded, range)| range.clipping(*demanded).is_some())
        );
    }

    #[test]
    fn inclusive_limit_does_not_clip() {
        let range = ActuatorRange::symmetric(0.20);

        assert_eq!(range.clipping(-0.20), None);
        assert_eq!(range.clipping(0.20), None);
        assert_eq!(range.clipping(-0.200_001), Some(ClipSide::Lower));
        assert_eq!(range.clipping(0.200_001), Some(ClipSide::Upper));
    }

    #[test]
    fn clip_event_survives_return_to_range() {
        let mut fixture = DeformableMirrorFixture::new();
        fixture.draft.mode_coefficients[0] = fixture.contribution_limit;
        fixture.submit_draft();
        let events = fixture.clipping.clone();
        assert!(events.iter().any(|clipping| clipping.last_sequence > 0));

        fixture.clear_engineering_offset();

        assert_eq!(fixture.clipped_count(), 0);
        assert!(
            fixture
                .clipping
                .iter()
                .all(|clipping| clipping.side.is_none())
        );
        assert_eq!(
            fixture
                .clipping
                .iter()
                .map(|clipping| clipping.last_sequence)
                .collect::<Vec<_>>(),
            events
                .iter()
                .map(|clipping| clipping.last_sequence)
                .collect::<Vec<_>>(),
        );
    }

    #[test]
    fn unavailable_applied_values_do_not_erase_demanded_slots() {
        let fixture = DeformableMirrorFixture::new();

        for actuator in fixture.layout.actuators.iter().filter(|actuator| {
            matches!(
                actuator.health,
                Some(ActuatorHealth::Dead | ActuatorHealth::Unknown)
            )
        }) {
            assert!(fixture.demanded[actuator.index].is_finite());
            assert!(fixture.applied[actuator.index].is_nan());
        }
    }

    #[test]
    fn removing_piston_subtracts_the_finite_mean() {
        let fixture = DeformableMirrorFixture::new();
        let mut values = fixture
            .layout
            .actuators
            .iter()
            .map(|actuator| 0.3 + 0.7 * actuator.position[0])
            .collect::<Vec<_>>();
        values[0] = f32::NAN;

        let corrected = remove_piston(&values);
        let finite = corrected
            .iter()
            .copied()
            .filter(|value| value.is_finite())
            .collect::<Vec<_>>();

        assert!(finite.iter().sum::<f32>().abs() < 1.0e-5);
        assert!(corrected[0].is_nan());
    }

    #[test]
    fn removing_piston_preserves_tip_and_tilt() {
        let fixture = DeformableMirrorFixture::new();
        let values = fixture
            .layout
            .actuators
            .iter()
            .map(|actuator| 0.3 + 0.7 * actuator.position[0] - 0.4 * actuator.position[1])
            .collect::<Vec<_>>();

        let corrected = remove_piston(&values);

        assert!(
            corrected
                .iter()
                .zip(&fixture.layout.actuators)
                .all(|(value, actuator)| (value - 0.7 * actuator.position[0]
                    + 0.4 * actuator.position[1])
                    .abs()
                    < 1.0e-5)
        );
    }

    #[test]
    fn removing_piston_preserves_unavailable_actuator_values() {
        let fixture = DeformableMirrorFixture::new();

        let corrected = remove_piston(&fixture.applied);

        assert!(
            corrected
                .iter()
                .zip(&fixture.applied)
                .all(|(corrected, applied)| corrected.is_finite() == applied.is_finite())
        );
        assert!(corrected.iter().any(|value| value.is_finite()));
    }

    #[test]
    fn vector_statistics_are_quantitative_and_ignore_non_finite_values() {
        assert_eq!(
            vector_statistics(&[-2.0, 1.0, f32::NAN, 2.0]),
            Some(VectorStatistics {
                minimum: -2.0,
                maximum: 2.0,
                rms: (3.0_f32).sqrt(),
            })
        );
    }
}
