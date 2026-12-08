//! Validated owned live DM vector samples for the existing surface renderer.

use std::collections::VecDeque;

const CACHE_LENGTH: usize = 4;

use crate::{
    client::{
        ClientSnapshot, ConnectionStatus, NdArrayElementType, NdArrayFrameSnapshot, NodeIdentity,
        ObservationId, ObservationKind, ObservationState, SampleHeader,
    },
    operator_view::{NativeDeformableMirrorDemand, NativeFrameAssociation},
};

pub(in crate::view_panel) struct NativeDmData {
    pub(super) binding: NativeDeformableMirrorDemand,
    pub(super) surface_layout: super::input::ActuatorMapLayout,
    source: Option<NodeIdentity>,
    revision: Option<u64>,
    pub(super) current_sample: Option<NdArrayFrameSnapshot>,
    // Only demanded frames participate in exact feedback association. Buffers
    // are owned Arc snapshots; no native lease or invented sample is retained.
    samples: VecDeque<NdArrayFrameSnapshot>,
    history_generation: u64,
    pub(super) frame_association: NativeFrameAssociation,
    pub(super) values: Vec<f32>,
    error: Option<String>,
    product: super::DeformableMirrorValues,
    pub(super) header: Option<SampleHeader>,
    pub(super) metadata_records: Vec<crate::client::SampleMetadataRecord>,
    pub(super) feedback_declared: bool,
    pub(super) feedback_revision: Option<u64>,
    pub(super) correction_roles_matched: bool,
    pub(super) constraint_feedback_matched: bool,
    pub(super) clipping: Vec<super::fixture::ActuatorClipping>,
}

impl NativeDmData {
    pub(in crate::view_panel) fn new(binding: NativeDeformableMirrorDemand) -> Self {
        Self::for_product(binding, super::DeformableMirrorValues::Demanded)
    }

    pub(in crate::view_panel) fn for_product(
        binding: NativeDeformableMirrorDemand,
        product: super::DeformableMirrorValues,
    ) -> Self {
        Self {
            product,
            header: None,
            metadata_records: Vec::new(),
            feedback_declared: false,
            feedback_revision: None,
            correction_roles_matched: false,
            constraint_feedback_matched: false,
            clipping: Vec::new(),
            surface_layout: surface_layout(&binding),
            binding,
            source: None,
            revision: None,
            current_sample: None,
            samples: VecDeque::new(),
            history_generation: 0,
            frame_association: NativeFrameAssociation::SpaHeaderSequence,
            values: Vec::new(),
            error: None,
        }
    }

    pub(in crate::view_panel) fn source(&self) -> Option<NodeIdentity> {
        self.source
    }

    pub(in crate::view_panel) fn clear(&mut self) {
        self.current_sample = None;
        self.values.clear();
        self.samples.clear();
        self.history_generation = self.history_generation.wrapping_add(1);
        self.header = None;
        self.metadata_records.clear();
        self.clear_feedback();
        self.revision = None;
        self.error = None;
    }

    pub(super) fn clear_feedback(&mut self) {
        self.feedback_revision = None;
        self.correction_roles_matched = false;
        self.constraint_feedback_matched = false;
        for actuator in &mut self.surface_layout.actuators {
            actuator.correction_role = None;
        }
        for clipping in &mut self.clipping {
            clipping.side = None;
        }
    }

    pub(in crate::view_panel) fn status(&self) -> &'static str {
        use crate::view_panel::layout::{
            AWAITING_DATA, DATA_AVAILABLE, DATA_INCOMPATIBLE, DATA_UNAVAILABLE,
        };
        if self.error.is_some() {
            DATA_INCOMPATIBLE
        } else if self.revision.is_some() {
            DATA_AVAILABLE
        } else if self.source.is_some() {
            AWAITING_DATA
        } else {
            DATA_UNAVAILABLE
        }
    }

    /// Missing or unmatched feedback is unknown, never a zero count.
    pub(super) fn clipped_count(&self) -> Option<usize> {
        (self.has_sample() && self.constraint_feedback_matched).then(|| {
            self.clipping
                .iter()
                .filter(|clip| clip.side.is_some())
                .count()
        })
    }

    pub(super) fn has_sample(&self) -> bool {
        self.revision.is_some()
    }

    pub(super) fn metadata<'a>(
        &'a self,
        dimensions: &'a str,
    ) -> crate::view_panel::metadata::SampleMetadata<'a> {
        // Admission validates the rank, element type, schema and vector length.
        crate::view_panel::metadata::SampleMetadata {
            dimensions,
            format: "F32Le",
            schema: Some(&self.binding.expected_schema),
            source: self.source(),
            header: self.header,
            records: &self.metadata_records,
        }
    }

    pub(super) fn sample(&self) -> Option<super::DeformableMirrorSample<'_>> {
        self.has_sample().then_some(super::DeformableMirrorSample {
            layout: &self.binding.layout,
            values: &self.values,
            units: &self.binding.units,
            data: self,
            clipping_levels: &[],
        })
    }

    pub(super) fn mirror_limit(&self) -> Option<f32> {
        let crate::operator_view::NativeDeformableMirrorLimiter::Amplitude { lower, upper } =
            self.binding.limiter.as_ref()?;
        let extent = lower
            .iter()
            .chain(upper)
            .copied()
            .map(f32::abs)
            .fold(0.0, f32::max);
        (extent.is_finite() && extent > 0.0).then_some(extent)
    }

    pub(super) fn sample_revision(&self) -> Option<u64> {
        self.revision
    }

    pub(super) fn samples(&self) -> impl DoubleEndedIterator<Item = &NdArrayFrameSnapshot> {
        self.samples.iter()
    }

    pub(super) fn history_generation(&self) -> u64 {
        self.history_generation
    }

    pub(super) fn display_sample(&mut self, frame: &NdArrayFrameSnapshot) {
        if self.current_sample.as_ref().is_some_and(|current| {
            current.sample_revision == frame.sample_revision
                && current.header == frame.header
                && current.acquisition == frame.acquisition
        }) {
            return;
        }
        self.current_sample = Some(frame.clone());
        self.values.clear();
        self.values.extend(
            frame
                .bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|bytes| f32::from_le_bytes(*bytes)),
        );
        self.header = frame.header;
        self.metadata_records.clone_from(&frame.metadata_records);
        self.revision = Some(frame.sample_revision);
        self.error = None;
    }

    pub(super) fn update(&mut self, snapshot: &ClientSnapshot, view_id: &str) {
        let source = if snapshot.connection_status == ConnectionStatus::Connected {
            snapshot
                .resolve_ndarray_source(&self.binding.source)
                .and_then(|node| node.identity)
        } else {
            None
        };
        if source != self.source {
            self.clipping.clear();
            self.clear();
            self.source = source;
        }
        let Some(source) = self.source else {
            self.clear();
            return;
        };
        let active = snapshot
            .observation(
                &ObservationId::new(view_id, self.product.binding()),
                ObservationKind::NdArray,
            )
            .is_some_and(|observation| {
                observation.source == source && observation.state == ObservationState::Established
            });
        let Some(frame) = snapshot.ndarray_frame(source).filter(|_| active) else {
            self.clear();
            return;
        };
        if frame.header.is_some_and(|header| header.corrupted) {
            self.clear();
            self.error = Some(format!(
                "{} sample is marked corrupted",
                self.product.label()
            ));
            return;
        }
        let count = self.binding.layout.command_positions().len();
        if frame.source != source
            || frame.native_rank != 1
            || frame.rows != 1
            || frame.columns as usize != count
            || frame.element_type != NdArrayElementType::F32Le
            || frame.schema != self.binding.expected_schema
            || frame.bytes.len() != count * 4
        {
            self.clear();
            self.error = Some(format!(
                "Expected a rank-one F32 {} vector in the declared schema and source order",
                self.product.label()
            ));
            return;
        }
        if frame
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .any(|bytes| !f32::from_le_bytes(*bytes).is_finite())
        {
            self.clear();
            self.error = Some(format!(
                "{} vector contains nonfinite values",
                self.product.label()
            ));
            return;
        }
        let coherent_frame =
            super::native_feedback::frame_key(self.frame_association, frame).is_some();
        if !coherent_frame
            || self
                .samples
                .back()
                .is_some_and(|previous| super::native_feedback::new_epoch(previous, frame))
        {
            self.samples.clear();
            self.history_generation = self.history_generation.wrapping_add(1);
        }
        if self.product == super::DeformableMirrorValues::Demanded && coherent_frame {
            if self.samples.back().is_some_and(|previous| {
                previous.sample_revision == frame.sample_revision
                    && previous.header == frame.header
                    && previous.acquisition == frame.acquisition
            }) {
                return;
            }
            if self.samples.len() == CACHE_LENGTH {
                self.samples.pop_front();
            }
            self.samples.push_back(frame.clone());
            if self.feedback_declared {
                return;
            }
        } else if self.revision == Some(frame.sample_revision) && self.header == frame.header {
            return;
        }
        self.display_sample(frame);
    }
}

fn surface_layout(binding: &NativeDeformableMirrorDemand) -> super::input::ActuatorMapLayout {
    use super::input::{Actuator, ActuatorMapLayout, MapBoundary};
    let [columns, rows] = binding.layout.grid_shape();
    let span = columns.max(rows).saturating_sub(1).max(1) as f32;
    let actuators = binding
        .layout
        .command_positions()
        .iter()
        .enumerate()
        .map(|(index, &[column, row])| Actuator {
            index,
            row,
            column,
            position: binding.pupil_coordinates.as_ref().map_or_else(
                || {
                    [
                        (2.0 * column as f32 - (columns + 1) as f32) / span,
                        (2.0 * row as f32 - (rows + 1) as f32) / span,
                    ]
                },
                |coordinates| {
                    let position = binding
                        .pupil_registration
                        .map_or(coordinates[index], |registration| {
                            registration.native_position(coordinates[index])
                        });
                    [position[0] as f32, -position[1] as f32]
                },
            ),
            correction_role: None,
            health: None,
        })
        .collect::<Vec<_>>();
    let boundary = binding
        .pupil
        .map_or(MapBoundary::DefaultPupil, |pupil| MapBoundary::Pupil {
            outer_radius: pupil.outer_radius as f32,
            inner_radius: pupil.inner_radius as f32,
        });
    let pupil_center = binding.pupil_registration.map_or([0.0; 2], |registration| {
        let [x, y] = registration.pupil_center();
        [x as f32, -y as f32]
    });
    let pupil_extent = binding.pupil.map_or(1.0, |p| p.outer_radius as f32)
        + pupil_center[0].abs().max(pupil_center[1].abs());
    let display_radius = actuators
        .iter()
        .flat_map(|actuator| actuator.position)
        .map(f32::abs)
        .fold(
            pupil_extent.max(binding.clear_aperture.map_or(0.0, |a| a.radius as f32)),
            f32::max,
        );
    let display_radius = if display_radius > 0.0 {
        display_radius
    } else {
        1.0
    };
    let mut layout = ActuatorMapLayout {
        rows,
        columns,
        actuators,
        display_radius,
        boundary,
        pupil_center,
        clear_aperture_radius: binding.clear_aperture.map(|a| a.radius as f32),
        cartesian: binding.pupil_coordinates.is_some(),
        map_radii: Vec::new(),
    };
    layout.prepare_map_radii();
    layout
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::client::{
        ConnectionGeneration, NdArrayFrameSnapshot, NdArrayLayout, NodeSnapshot,
        ObservationSnapshot, SampleBytes, ViewBinding,
    };
    use std::sync::Arc;

    pub(in crate::view_panel::deformable_mirror) fn binding() -> NativeDeformableMirrorDemand {
        NativeDeformableMirrorDemand {
            source: crate::operator_view::SourceBinding {
                optical_classification: None,
                trigger_state: None,
                node_name: "dm-output".into(),
                media_name: "dm-command".into(),
            },
            expected_schema: crate::schemas::DEMANDED_PDM_COMMAND_V1.into(),
            units: "µm OPD".into(),
            layout: crate::actuator_layout::ActuatorLayout::parse(
                r#"schema_version: 1
name: "Asymmetric source map"
command_order: "Declared ordinal order"
axis_labels: ["column", "row"]
grid_shape: [5, 3]
command_positions: [[5, 1], [1, 3], [2, 1]]
"#,
            )
            .unwrap(),
            pupil_coordinates: None,
            pupil_registration: None,
            pupil: None,
            clear_aperture: None,
            limiter: None,
        }
    }

    pub(in crate::view_panel::deformable_mirror) fn snapshot() -> ClientSnapshot {
        let source = NodeIdentity::new(ConnectionGeneration(1), 42);
        let binding = binding();
        let mut snapshot = ClientSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                identity: Some(source),
                name: binding.source.node_name,
                media_name: binding.source.media_name,
                media_class: "Data/Source".into(),
                ..Default::default()
            }],
            observations: vec![ObservationSnapshot {
                id: ObservationId::new("dm", ViewBinding::Demanded),
                kind: ObservationKind::NdArray,
                source,
                state: ObservationState::Established,
            }],
            ..Default::default()
        };
        snapshot.ndarray_frames.insert(
            source,
            NdArrayFrameSnapshot {
                metadata_records: Vec::new(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                source,
                sample_revision: 1,
                header: None,
                native_shape: vec![3],
                native_rank: 1,
                rows: 1,
                columns: 3,
                element_type: NdArrayElementType::F32Le,
                layout: NdArrayLayout::RowMajor,
                schema: binding.expected_schema,
                bytes: Arc::new(SampleBytes::new(
                    [1.0_f32, 2.0, 3.0]
                        .into_iter()
                        .flat_map(f32::to_le_bytes)
                        .collect(),
                )),
            },
        );
        snapshot
    }

    pub(in crate::view_panel::deformable_mirror) fn product_binding(
        product: super::super::DeformableMirrorValues,
    ) -> NativeDeformableMirrorDemand {
        let mut binding = binding();
        let (node_name, media_name, schema) = match product {
            super::super::DeformableMirrorValues::Demanded => (
                "dm-output",
                "dm-command",
                crate::schemas::DEMANDED_PDM_COMMAND_V1,
            ),
            super::super::DeformableMirrorValues::Applied => (
                "sim-adopted-output",
                "sim-adopted-command",
                crate::schemas::APPLIED_DM_COMMAND_OPD_UM_V1,
            ),
            super::super::DeformableMirrorValues::EngineeringOffset => (
                "graph-offset-output",
                "graph-adopted-offset",
                crate::schemas::PDM_ENGINEERING_OFFSET_V1,
            ),
            super::super::DeformableMirrorValues::Residual => (
                "residual-output",
                "owner-residual",
                "synthetic.owner.residual/1",
            ),
        };
        binding.source.node_name = node_name.into();
        binding.source.media_name = media_name.into();
        binding.expected_schema = schema.into();
        binding
    }

    pub(in crate::view_panel::deformable_mirror) fn product_snapshot(
        product: super::super::DeformableMirrorValues,
    ) -> ClientSnapshot {
        let mut snapshot = snapshot();
        let binding = product_binding(product);
        snapshot.nodes[0].name = binding.source.node_name;
        snapshot.nodes[0].media_name = binding.source.media_name;
        snapshot.observations[0].id = ObservationId::new("dm", product.binding());
        let frame = snapshot.ndarray_frames.values_mut().next().unwrap();
        frame.schema = binding.expected_schema;
        snapshot
    }

    #[test]
    fn registered_coordinates_keep_command_identity_and_cartesian_y_points_up() {
        let mut binding = binding();
        binding.pupil_coordinates = Some(vec![[0.5, 0.7], [-0.2, -0.3], [1.25, 0.1]]);
        binding.pupil = Some(crate::operator_view::NativeDeformableMirrorPupil {
            outer_radius: 1.0,
            inner_radius: 0.3,
        });
        let mut data = NativeDmData::new(binding);
        data.update(&snapshot(), "dm");
        assert_eq!(data.values, [1.0, 2.0, 3.0]);
        let positions: Vec<_> = data
            .surface_layout
            .actuators
            .iter()
            .map(|a| (a.index, a.row, a.column, a.position))
            .collect();
        assert_eq!(
            positions,
            [
                (0, 1, 5, [0.5, -0.7]),
                (1, 3, 1, [-0.2, 0.3]),
                (2, 1, 2, [1.25, -0.1])
            ]
        );
        assert!(data.surface_layout.cartesian);
        assert!(
            data.surface_layout.display_radius > 1.25,
            "viewport includes the complete outer actuator circles"
        );
        assert!(
            data.surface_layout
                .actuators
                .iter()
                .all(|a| a.correction_role.is_none() && a.health.is_none())
        );
        data.clear();
        assert_eq!(data.surface_layout.actuators[0].position, [0.5, -0.7]);
    }

    #[test]
    fn missing_pupil_uses_an_explicit_unit_circle_default_without_changing_coordinates() {
        let mut binding = binding();
        binding.pupil_coordinates = Some(vec![[0.2, 0.3], [-0.4, -0.2], [0.5, 0.1]]);
        let layout = surface_layout(&binding);
        assert_eq!(
            layout.boundary,
            super::super::input::MapBoundary::DefaultPupil
        );
        assert_eq!(layout.display_radius, 1.0);
        assert_eq!(layout.actuators[0].position, [0.2, -0.3]);
        assert_eq!(layout.actuators[2].position, [0.5, -0.1]);
        assert!(
            binding.pupil.is_none(),
            "display defaults must not become owner metadata"
        );

        binding.pupil = Some(crate::operator_view::NativeDeformableMirrorPupil {
            outer_radius: 0.8,
            inner_radius: 0.25,
        });
        let declared = surface_layout(&binding);
        assert_eq!(
            declared.boundary,
            super::super::input::MapBoundary::Pupil {
                outer_radius: 0.8,
                inner_radius: 0.25,
            }
        );
        assert!(
            declared.display_radius > 0.8,
            "the pupil does not crop the outer actuator circles"
        );
        assert_eq!(declared.actuators, layout.actuators);
    }

    #[test]
    fn pupil_registration_restores_native_axes_and_shifted_annulus_without_reordering() {
        use crate::operator_view::{
            NativeDeformableMirrorPupil, NativeDeformableMirrorPupilRegistration,
        };
        let mut binding = binding();
        binding.layout = crate::actuator_layout::ActuatorLayout::parse(
            r#"
schema_version: 1
name: Native mirror
command_order: Explicit command IDs
axis_labels: [x, y]
grid_shape: [2, 2]
command_positions: [[1, 1], [1, 2], [2, 1]]
"#,
        )
        .unwrap();
        let registration = NativeDeformableMirrorPupilRegistration {
            actuator_pitch_pupil_radius: 0.5,
            rotation_deg: 31.2,
            flip_y: true,
            offset_actuators: [0.73, 0.37],
        };
        let native = [[-0.25, -0.25], [-0.25, 0.25], [0.25, -0.25]];
        let center = registration.pupil_center();
        let (sin, cos) = 31.2_f64.to_radians().sin_cos();
        let optical: Vec<_> = native
            .iter()
            .map(|[x, y]| {
                let x = x - center[0];
                let y = -(y - center[1]);
                [cos * x - sin * y, sin * x + cos * y]
            })
            .collect();
        binding.pupil_coordinates = Some(optical.clone());
        binding.pupil_registration = Some(registration);
        binding.pupil = Some(NativeDeformableMirrorPupil {
            outer_radius: 0.7,
            inner_radius: 0.5,
        });
        let layout = surface_layout(&binding);
        assert_eq!(binding.pupil_coordinates.as_ref().unwrap(), &optical);
        assert_eq!(layout.pupil_center, [0.365, -0.185]);
        let mut annulus = Vec::new();
        for (index, actuator) in layout.actuators.iter().enumerate() {
            assert_eq!(actuator.index, index);
            assert!((f64::from(actuator.position[0]) - native[index][0]).abs() < 1e-7);
            assert!((f64::from(actuator.position[1]) + native[index][1]).abs() < 1e-7);
            let radius = (actuator.position[0] - layout.pupil_center[0])
                .hypot(actuator.position[1] - layout.pupil_center[1]);
            assert!((f64::from(radius) - optical[index][0].hypot(optical[index][1])).abs() < 1e-7);
            annulus.push(radius > 0.5 && radius < 0.7);
        }
        assert_eq!(annulus, [false, true, false]);
        assert_eq!(
            layout.actuators[0].position[0],
            layout.actuators[1].position[0]
        );
        assert!(
            layout.actuators[0].position[1] > layout.actuators[1].position[1],
            "command 1 is below command 2 in its native column"
        );
        assert!(layout.actuators[0].position[0] < layout.actuators[2].position[0]);
        assert!(layout.cartesian);
        let mut data = NativeDmData::new(binding.clone());
        assert_eq!(data.surface_layout, layout);
        data.clear();
        assert_eq!(data.surface_layout, layout);
        let mut whole_turn = registration;
        whole_turn.rotation_deg = 360.0;
        whole_turn.flip_y = false;
        assert_eq!(whole_turn.native_position([0.0, 0.0]), center);
    }

    #[test]
    fn clear_aperture_scales_the_viewport_without_changing_pupil_or_command_positions() {
        let mut binding = binding();
        binding.pupil_coordinates = Some(vec![[0.2, 0.3], [-0.4, -0.2], [0.5, 0.1]]);
        binding.pupil = Some(crate::operator_view::NativeDeformableMirrorPupil {
            outer_radius: 1.0,
            inner_radius: 0.2,
        });
        let before = surface_layout(&binding);
        binding.clear_aperture =
            Some(crate::operator_view::NativeDeformableMirrorClearAperture { radius: 1.5 });
        let after = surface_layout(&binding);
        assert_eq!(after.display_radius, 1.5);
        assert_eq!(after.clear_aperture_radius, Some(1.5));
        assert_eq!(before.boundary, after.boundary);
        assert_eq!(before.actuators, after.actuators);
    }

    #[test]
    fn live_demand_preserves_source_order_geometry_and_absent_device_metadata() {
        let mut data = NativeDmData::new(binding());
        data.update(&snapshot(), "dm");
        assert!(data.has_sample());
        assert_eq!(data.values, [1.0, 2.0, 3.0]);
        assert_eq!(
            data.surface_layout.boundary,
            super::super::input::MapBoundary::DefaultPupil
        );
        assert!(!data.surface_layout.cartesian);
        let actuators = &data.surface_layout.actuators;
        assert_eq!(actuators[0].position, [1.0, -0.5]);
        assert_eq!(actuators[1].position, [-1.0, 0.5]);
        assert_eq!(actuators[2].position, [-0.5, -0.5]);
        assert!(
            actuators
                .iter()
                .all(|actuator| actuator.health.is_none() && actuator.correction_role.is_none())
        );
    }

    #[test]
    fn native_products_reject_incompatible_and_stale_samples_and_clear_old_values() {
        for product in [
            super::super::DeformableMirrorValues::Demanded,
            super::super::DeformableMirrorValues::Applied,
            super::super::DeformableMirrorValues::EngineeringOffset,
            super::super::DeformableMirrorValues::Residual,
        ] {
            for case in 0..13 {
                let mut data = NativeDmData::for_product(product_binding(product), product);
                let mut snapshot = product_snapshot(product);
                data.update(&snapshot, "dm");
                assert!(data.has_sample());
                let source = data.source().unwrap();
                let frame = snapshot.ndarray_frames.get_mut(&source).unwrap();
                frame.sample_revision += 1;
                match case {
                    0 => frame.native_rank = 2,
                    1 => frame.element_type = NdArrayElementType::F64Le,
                    2 => frame.schema = "other-schema".into(),
                    3 => frame.columns = 2,
                    4 => frame.bytes = Arc::new(SampleBytes::new(vec![0; 8])),
                    5 => {
                        frame.bytes = Arc::new(SampleBytes::new(
                            [f32::NAN, 2.0, 3.0]
                                .into_iter()
                                .flat_map(f32::to_le_bytes)
                                .collect(),
                        ))
                    }
                    6 => frame.source = NodeIdentity::new(ConnectionGeneration(2), 42),
                    7 => snapshot.observations[0].state = ObservationState::Stale,
                    8 => {
                        frame.sample_revision -= 1; // A cached payload must not mask a corrupt header.
                        frame.header = Some(SampleHeader {
                            sequence: 1,
                            flags: 0,
                            offset: 0,
                            timestamp_nanoseconds: None,
                            discontinuity: false,
                            corrupted: true,
                        })
                    }
                    9 => snapshot.connection_status = ConnectionStatus::Disconnected,
                    10 => frame.rows = 2,
                    11 => {
                        frame.bytes = Arc::new(SampleBytes::new(
                            [f32::INFINITY, 2.0, 3.0]
                                .into_iter()
                                .flat_map(f32::to_le_bytes)
                                .collect(),
                        ));
                    }
                    _ => {
                        snapshot.observations[0].id =
                            ObservationId::new("other-panel", product.binding())
                    }
                }
                data.update(&snapshot, "dm");
                assert!(!data.has_sample(), "case {case}");
                assert!(data.values.is_empty(), "case {case}");
            }
        }
    }
    #[test]
    fn native_products_reject_other_roles_and_drop_values_on_identity_replacement() {
        use super::super::DeformableMirrorValues::{
            Applied, Demanded, EngineeringOffset, Residual,
        };
        for product in [Demanded, Applied, EngineeringOffset, Residual] {
            let mut data = NativeDmData::for_product(product_binding(product), product);
            let mut snapshot = product_snapshot(product);
            data.update(&snapshot, "dm");
            assert!(data.has_sample());
            snapshot.observations[0].id = ObservationId::new(
                "dm",
                if product == Demanded {
                    ViewBinding::Applied
                } else {
                    ViewBinding::Demanded
                },
            );
            data.update(&snapshot, "dm");
            assert!(!data.has_sample());
            snapshot.observations[0].id = ObservationId::new("dm", product.binding());
            data.update(&snapshot, "dm");
            assert!(data.has_sample());
            let replacement = NodeIdentity::new(ConnectionGeneration(2), 42);
            snapshot.nodes[0].identity = Some(replacement);
            data.update(&snapshot, "dm");
            assert_eq!(data.source(), Some(replacement));
            assert!(!data.has_sample());
            assert!(data.values.is_empty());
            snapshot.connection_status = ConnectionStatus::Disconnected;
            data.update(&snapshot, "dm");
            assert_eq!(data.source(), None);
        }
    }

    #[test]
    fn separate_owner_sources_remain_independent() {
        use super::super::DeformableMirrorValues::{
            Applied, Demanded, EngineeringOffset, Residual,
        };
        let mut snapshot = ClientSnapshot {
            connection_status: ConnectionStatus::Connected,
            ..Default::default()
        };
        for (index, product) in [Demanded, Applied, EngineeringOffset, Residual]
            .into_iter()
            .enumerate()
        {
            let mut part = product_snapshot(product);
            let source = NodeIdentity::new(ConnectionGeneration(1), 42 + index as u64);
            part.nodes[0].identity = Some(source);
            part.observations[0].source = source;
            let mut frame = part.ndarray_frames.into_values().next().unwrap();
            frame.source = source;
            frame.bytes = Arc::new(SampleBytes::new(
                [index as f32 + 1.0; 3]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect(),
            ));
            snapshot.nodes.extend(part.nodes);
            snapshot.observations.extend(part.observations);
            snapshot.ndarray_frames.insert(source, frame);
        }
        let mut demanded = NativeDmData::for_product(product_binding(Demanded), Demanded);
        let mut applied = NativeDmData::for_product(product_binding(Applied), Applied);
        let mut offset =
            NativeDmData::for_product(product_binding(EngineeringOffset), EngineeringOffset);
        let mut residual = NativeDmData::for_product(product_binding(Residual), Residual);
        demanded.update(&snapshot, "dm");
        applied.update(&snapshot, "dm");
        offset.update(&snapshot, "dm");
        residual.update(&snapshot, "dm");
        assert_eq!(demanded.values, [1.0; 3]);
        assert_eq!(applied.values, [2.0; 3]);
        assert_eq!(offset.values, [3.0; 3]);
        assert_eq!(residual.values, [4.0; 3]);
        snapshot
            .observations
            .retain(|observation| observation.id != ObservationId::new("dm", ViewBinding::Applied));
        demanded.update(&snapshot, "dm");
        applied.update(&snapshot, "dm");
        offset.update(&snapshot, "dm");
        assert!(demanded.has_sample());
        assert!(!applied.has_sample());
        assert!(offset.has_sample());
        assert!(residual.has_sample());
        applied.update(&snapshot, "another-panel");
        assert!(!applied.has_sample());
    }
}
