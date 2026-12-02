//! Read-only actuator-map inputs for shared panels; no scientific wire contract.

/// Correction assignment is independent of actuator value and device health.
/// Preview fixtures and validated, frame-associated owner feedback supply these
/// roles. Native assignment comes from its scientific owner, never from actuator
/// value, geometry, or device health.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::view_panel) enum ActuatorCorrectionRole {
    DirectlyControlled,
    Extrapolated,
    NoCorrection,
}

impl ActuatorCorrectionRole {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::DirectlyControlled => "Directly controlled",
            Self::Extrapolated => "Extrapolated",
            Self::NoCorrection => "No correction",
        }
    }
}

/// Fixture device health; absent owner metadata is not `Unknown`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::view_panel) enum ActuatorHealth {
    Healthy,
    Degraded,
    Dead,
    Unknown,
}

impl ActuatorHealth {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Healthy => "Healthy",
            Self::Degraded => "Degraded",
            Self::Dead => "Dead",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Actuator {
    pub(super) index: usize,
    pub(super) row: usize,
    pub(super) column: usize,
    pub(super) position: [f32; 2],
    pub(super) correction_role: Option<ActuatorCorrectionRole>,
    pub(super) health: Option<ActuatorHealth>,
}

/// Display geometry, retaining command indices separately from positions.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::view_panel) struct ActuatorMapLayout {
    pub(super) rows: usize,
    pub(super) columns: usize,
    pub(super) actuators: Vec<Actuator>,
    /// Enclosing viewport extent; never a measured mirror perimeter.
    pub(super) display_radius: f32,
    pub(super) boundary: MapBoundary,
    /// Optical pupil center in display coordinates, independent of mirror origin.
    pub(super) pupil_center: [f32; 2],
    /// Usable circular mirror aperture; distinct from the illuminated pupil.
    pub(super) clear_aperture_radius: Option<f32>,
    /// Positions are displayed with y down; registered Cartesian y is inverted.
    pub(super) cartesian: bool,
    /// Display-only circle radii relative to display_radius, prepared once per layout.
    pub(super) map_radii: Vec<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum MapBoundary {
    IllustrativeFaceSheet,
    /// An unobstructed unit-circle display guide, not owner-published geometry.
    DefaultPupil,
    Pupil {
        outer_radius: f32,
        inner_radius: f32,
    },
}

impl ActuatorMapLayout {
    pub(super) fn prepare_map_radii(&mut self) {
        // Normalization before subtraction keeps admitted large coordinates finite.
        // This bounded cold pass preserves command order; repaint is linear in N.
        let positions: Vec<_> = self
            .actuators
            .iter()
            .map(|actuator| {
                actuator
                    .position
                    .map(|value| f64::from(value) / f64::from(self.display_radius))
            })
            .collect();
        let mut nearest = vec![f64::INFINITY; positions.len()];
        for (index, position) in positions.iter().enumerate() {
            for other in index + 1..positions.len() {
                let distance =
                    (position[0] - positions[other][0]).hypot(position[1] - positions[other][1]);
                nearest[index] = nearest[index].min(distance);
                nearest[other] = nearest[other].min(distance);
            }
        }
        // Keep the complete outer actuator circles inside the display extent.
        // Work in normalized f64 coordinates before converting back to f32.
        let scale = if matches!(self.boundary, MapBoundary::IllustrativeFaceSheet) {
            1.0
        } else {
            positions
                .iter()
                .zip(&nearest)
                .map(|(position, distance)| {
                    position[0].hypot(position[1])
                        + if distance.is_finite() {
                            distance * 0.5
                        } else {
                            0.08
                        }
                })
                .fold(1.0_f64, f64::max)
        };
        self.display_radius = (f64::from(self.display_radius) * scale) as f32;
        self.map_radii = nearest
            .into_iter()
            .map(|distance| {
                if distance.is_finite() {
                    (distance * 0.48 / scale) as f32
                } else {
                    (0.08 / scale) as f32
                }
            })
            .collect();
    }
}

/// Values use the supplied layout's order and must cover every actuator.
/// Neither layout nor values can be replaced through this borrowed input.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::view_panel) struct ActuatorMapInput<'a> {
    layout: &'a ActuatorMapLayout,
    values: &'a [f32],
}

impl<'a> ActuatorMapInput<'a> {
    pub(in crate::view_panel) fn new(
        layout: &'a ActuatorMapLayout,
        values: &'a [f32],
    ) -> Result<Self, String> {
        if values.len() != layout.actuators.len() {
            return Err(format!(
                "Actuator-map values contain {} entries; the layout requires {}",
                values.len(),
                layout.actuators.len()
            ));
        }
        Ok(Self { layout, values })
    }

    pub(in crate::view_panel) fn layout(self) -> &'a ActuatorMapLayout {
        self.layout
    }

    pub(in crate::view_panel) fn value(self, index: usize) -> Option<f32> {
        self.values.get(index).copied()
    }

    pub(in crate::view_panel) fn correction_role(
        self,
        index: usize,
    ) -> Option<ActuatorCorrectionRole> {
        self.layout
            .actuators
            .get(index)
            .and_then(|actuator| actuator.correction_role)
    }

    pub(in crate::view_panel) fn health(self, index: usize) -> Option<ActuatorHealth> {
        self.layout
            .actuators
            .get(index)
            .and_then(|actuator| actuator.health)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn prepared_circle_radii_follow_real_neighbours_without_overlap() {
        use super::*;
        let dense: Vec<_> = (0..48)
            .flat_map(|row| {
                (0..48).map(move |column| [column as f32 / 24.0 - 1.0, row as f32 / 24.0 - 1.0])
            })
            .collect();
        let irregular = vec![
            [0.9, 0.9],
            [0.899, 0.898],
            [0.0, 0.0],
            [-1.0, -1.0],
            [0.0, 0.0],
        ];
        for (positions, scale) in [
            (dense, 1.0),
            (irregular.clone(), 1.0),
            (irregular, f32::MAX / 8.0),
        ] {
            let mut layout = ActuatorMapLayout {
                rows: 4096,
                columns: 4096,
                display_radius: scale,
                actuators: positions
                    .iter()
                    .enumerate()
                    .map(|(index, &position)| Actuator {
                        index,
                        row: index,
                        column: 0,
                        position: position.map(|value| value * scale),
                        correction_role: None,
                        health: None,
                    })
                    .collect(),
                boundary: MapBoundary::DefaultPupil,
                cartesian: true,
                clear_aperture_radius: None,
                pupil_center: [0.0; 2],
                map_radii: Vec::new(),
            };
            let before = layout.actuators.clone();
            layout.prepare_map_radii();
            assert_eq!(layout.actuators, before);
            assert_eq!(layout.map_radii.len(), positions.len());
            for (index, &radius) in layout.map_radii.iter().enumerate() {
                assert!(radius.is_finite() && radius >= 0.0);
                for other in index + 1..positions.len() {
                    let distance = (f64::from(layout.actuators[index].position[0])
                        / f64::from(scale)
                        - f64::from(layout.actuators[other].position[0]) / f64::from(scale))
                    .hypot(
                        f64::from(layout.actuators[index].position[1]) / f64::from(scale)
                            - f64::from(layout.actuators[other].position[1]) / f64::from(scale),
                    );
                    assert!(f64::from(radius) + f64::from(layout.map_radii[other]) <= distance);
                }
            }
            // Source-grid dimensions do not determine registered-circle sizes.
            layout.rows = 1;
            layout.columns = 1;
            let before = layout.map_radii.clone();
            layout.prepare_map_radii();
            assert_eq!(layout.map_radii, before);
        }
    }

    use super::*;
    use crate::view_panel::deformable_mirror::fixture::DeformableMirrorFixture;

    #[test]
    fn inputs_reject_short_and_long_value_vectors() {
        let fixture = DeformableMirrorFixture::new();
        assert!(
            ActuatorMapInput::new(
                &fixture.layout,
                &fixture.demanded[..fixture.demanded.len() - 1]
            )
            .is_err()
        );
        let too_long = vec![0.0; fixture.layout.actuators.len() + 1];
        assert!(ActuatorMapInput::new(&fixture.layout, &too_long).is_err());
    }

    #[test]
    fn input_preserves_declared_values_and_optional_metadata() {
        let mut fixture = DeformableMirrorFixture::new();
        fixture.layout.actuators[0].correction_role = None;
        fixture.layout.actuators[0].health = None;
        let input = ActuatorMapInput::new(&fixture.layout, &fixture.demanded).unwrap();
        assert_eq!(input.layout(), &fixture.layout);
        for (index, actuator) in fixture.layout.actuators.iter().enumerate() {
            assert_eq!(input.value(index), Some(fixture.demanded[index]));
            assert_eq!(input.correction_role(index), actuator.correction_role);
            assert_eq!(input.health(index), actuator.health);
        }
        assert_eq!(input.value(fixture.demanded.len()), None);
        assert_eq!(input.correction_role(fixture.demanded.len()), None);
        assert_eq!(input.health(fixture.demanded.len()), None);
    }
}
