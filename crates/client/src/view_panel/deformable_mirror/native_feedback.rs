//! Bounded owner feedback matched using the configured owner metadata.

use super::{
    fixture::{ActuatorClipping, ClipSide},
    input::ActuatorCorrectionRole,
    live_data::NativeDmData,
};
use crate::{
    client::{
        ClientIntent, ClientSnapshot, ConnectionStatus, NdArrayElementType, NdArrayFrameSnapshot,
        NodeIdentity, ObservationId, ObservationKind, ObservationState, SampleAcquisition,
        ViewBinding,
    },
    operator_view::{
        NativeDeformableMirrorFeedback, NativeDeformableMirrorLimiter, NativeFrameAssociation,
    },
};
use std::{collections::VecDeque, time::Duration};
use web_time::Instant;

const CACHE_LENGTH: usize = 4;
const MATCH_MAX_LAG: Duration = Duration::from_secs(2);
const ROLES: [ViewBinding; 2] = [ViewBinding::CorrectionRole, ViewBinding::ConstraintFeedback];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FrameKey {
    Timestamp(u64, i64),
    Acquisition(u64, SampleAcquisition),
}

pub(super) fn frame_key(
    association: NativeFrameAssociation,
    frame: &NdArrayFrameSnapshot,
) -> Option<FrameKey> {
    let header = frame
        .header
        .filter(|header| !header.corrupted && !header.discontinuity)?;
    match association {
        NativeFrameAssociation::SpaHeaderSequence => Some(FrameKey::Timestamp(
            header.sequence,
            header.timestamp_nanoseconds?,
        )),
        NativeFrameAssociation::SpaHeaderSequenceAndAcquisitionIdentity => {
            Some(FrameKey::Acquisition(header.sequence, frame.acquisition?))
        }
    }
}

pub(super) fn new_epoch(previous: &NdArrayFrameSnapshot, incoming: &NdArrayFrameSnapshot) -> bool {
    match (previous.acquisition, incoming.acquisition) {
        (Some(previous), Some(incoming)) => !previous.same_epoch(incoming),
        _ => previous.acquisition.is_some() != incoming.acquisition.is_some(),
    }
}

#[derive(Default)]
struct Cache {
    source: Option<NodeIdentity>,
    samples: VecDeque<NdArrayFrameSnapshot>,
}

#[derive(Clone)]
struct CompleteAcquisition {
    demanded: NdArrayFrameSnapshot,
    roles: NdArrayFrameSnapshot,
    constraints: NdArrayFrameSnapshot,
    history_generation: u64,
    superseded_at: Option<Instant>,
}

pub(super) struct NativeFeedback {
    binding: NativeDeformableMirrorFeedback,
    caches: [Cache; 2],
    count: usize,
    complete: Option<CompleteAcquisition>,
    considered: Option<(u64, u64)>,
}
impl NativeFeedback {
    pub(super) fn new(binding: NativeDeformableMirrorFeedback, count: usize) -> Self {
        Self {
            binding,
            caches: Default::default(),
            count,
            complete: None,
            considered: None,
        }
    }

    pub(super) fn invalidate(&mut self, source: NodeIdentity) {
        for cache in &mut self.caches {
            if cache.source == Some(source) {
                cache.samples.clear();
                self.complete = None;
            }
        }
    }

    pub(super) fn update(&mut self, snapshot: &ClientSnapshot, view_id: &str) {
        let products = [
            &self.binding.correction_role,
            &self.binding.constraint_feedback,
        ];
        for (index, (product, cache)) in products.into_iter().zip(&mut self.caches).enumerate() {
            let source = (snapshot.connection_status == ConnectionStatus::Connected)
                .then(|| {
                    snapshot
                        .resolve_ndarray_source(&product.source)
                        .and_then(|node| node.identity)
                })
                .flatten();
            if cache.source != source {
                cache.samples.clear();
                cache.source = source;
                self.complete = None;
            }
            let Some(source) = source else {
                continue;
            };
            let active = snapshot
                .observation(
                    &ObservationId::new(view_id, ROLES[index]),
                    ObservationKind::NdArray,
                )
                .is_some_and(|observation| {
                    observation.source == source
                        && observation.state == ObservationState::Established
                });
            let Some(frame) = snapshot.ndarray_frame(source).filter(|_| active) else {
                cache.samples.clear();
                self.complete = None;
                continue;
            };
            let element_type = if index == 0 {
                NdArrayElementType::U8
            } else {
                NdArrayElementType::F32Le
            };
            let element_size = if index == 0 { 1 } else { 4 };
            if !matches!(
                frame.layout,
                crate::client::NdArrayLayout::RowMajor | crate::client::NdArrayLayout::ColumnMajor
            ) || frame.source != source
                || frame.native_rank != 1
                || frame.rows != 1
                || frame.columns as usize != self.count
                || frame.schema != product.expected_schema
                || frame.element_type != element_type
                || frame.bytes.len() != self.count * element_size
                || frame_key(self.binding.frame_association, frame).is_none()
                || if index == 0 {
                    frame.bytes.iter().any(|code| *code > 3)
                } else {
                    frame
                        .bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|bytes| !f32::from_le_bytes(*bytes).is_finite())
                }
            {
                cache.samples.clear();
                self.complete = None;
                continue;
            }
            if cache.samples.back().is_some_and(|sample| {
                sample.sample_revision == frame.sample_revision
                    && sample.header == frame.header
                    && sample.acquisition == frame.acquisition
            }) {
                continue;
            }
            if cache
                .samples
                .back()
                .is_some_and(|previous| new_epoch(previous, frame))
            {
                cache.samples.clear();
                self.complete = None;
            }
            if cache.samples.len() == CACHE_LENGTH {
                cache.samples.pop_front();
            }
            cache.samples.push_back(frame.clone());
        }
    }
    pub(super) fn apply(&mut self, data: &mut NativeDmData) {
        self.apply_at(data, Instant::now());
    }

    fn apply_at(&mut self, data: &mut NativeDmData, now: Instant) {
        data.feedback_declared = true;
        if self.complete.as_ref().is_some_and(|complete| {
            complete.history_generation != data.history_generation()
                || Some(complete.demanded.source) != data.source()
                || self.caches[0].source != Some(complete.roles.source)
                || self.caches[1].source != Some(complete.constraints.source)
        }) {
            self.complete = None;
        }

        if let Some(source) = data.source() {
            let generation = data.history_generation();
            let last = self
                .considered
                .filter(|(history, _)| *history == generation)
                .map(|(_, revision)| revision);
            let association = self.binding.frame_association;
            let candidate = data.samples().rev().find_map(|demanded| {
                if last.is_some_and(|revision| demanded.sample_revision <= revision) {
                    return None;
                }
                let key = frame_key(association, demanded)?;
                let roles = matching_sample(&self.caches[0], source, association, key)?;
                let constraints = matching_sample(&self.caches[1], source, association, key)?;
                Some(CompleteAcquisition {
                    demanded: demanded.clone(),
                    roles: roles.clone(),
                    constraints: constraints.clone(),
                    history_generation: data.history_generation(),
                    superseded_at: None,
                })
            });
            if let Some(candidate) = candidate {
                self.considered = Some((generation, candidate.demanded.sample_revision));
                let NativeDeformableMirrorLimiter::Amplitude { lower, upper } =
                    &self.binding.limiter;
                data.display_sample(&candidate.demanded);
                if amplitude_feedback_consistent(&candidate.constraints, &data.values, lower, upper)
                {
                    self.complete = Some(candidate);
                } else {
                    self.complete = None;
                }
            }
        }

        if let Some(complete) = &mut self.complete
            && data
                .samples()
                .next_back()
                .is_some_and(|newest| newest.sample_revision > complete.demanded.sample_revision)
        {
            let superseded_at = *complete.superseded_at.get_or_insert(now);
            if now.saturating_duration_since(superseded_at) >= MATCH_MAX_LAG {
                self.complete = None;
            }
        }

        let Some(complete) = &self.complete else {
            data.clear_feedback();
            let newest = data.samples().next_back().cloned();
            if let Some(demanded) = newest {
                data.display_sample(&demanded);
            }
            return;
        };
        data.display_sample(&complete.demanded);
        if data.feedback_revision == Some(complete.demanded.sample_revision) {
            return;
        }
        data.feedback_revision = Some(complete.demanded.sample_revision);
        data.correction_roles_matched = true;
        data.constraint_feedback_matched = true;
        for (actuator, code) in data
            .surface_layout
            .actuators
            .iter_mut()
            .zip(complete.roles.bytes.iter())
        {
            actuator.correction_role = match code {
                0 => Some(ActuatorCorrectionRole::NoCorrection),
                1 => Some(ActuatorCorrectionRole::DirectlyControlled),
                2 => Some(ActuatorCorrectionRole::Extrapolated),
                _ => None,
            };
        }
        data.clipping
            .resize(self.count, ActuatorClipping::default());
        for (clipping, bytes) in data
            .clipping
            .iter_mut()
            .zip(complete.constraints.bytes.as_chunks::<4>().0)
        {
            let residual = f32::from_le_bytes(*bytes);
            clipping.side = if residual > 0.0 {
                Some(ClipSide::Upper)
            } else if residual < 0.0 {
                Some(ClipSide::Lower)
            } else {
                None
            };
            if clipping.side.is_some() {
                clipping.last_sequence = complete.constraints.sample_revision;
            }
        }
    }
    pub(super) fn request(&self, view_id: &str, intents: &mut Vec<ClientIntent>) {
        for (role, cache) in ROLES.into_iter().zip(&self.caches) {
            let observation = ObservationId::new(view_id, role);
            intents.push(match cache.source {
                Some(source) => ClientIntent::RequestObservation {
                    observation,
                    kind: ObservationKind::NdArray,
                    source,
                },
                None => ClientIntent::StopObservation {
                    observation,
                    kind: ObservationKind::NdArray,
                },
            });
        }
    }
    pub(super) fn hide(&mut self, view_id: &str, intents: &mut Vec<ClientIntent>) {
        self.complete = None;
        self.considered = None;
        for role in ROLES {
            intents.push(ClientIntent::StopObservation {
                observation: ObservationId::new(view_id, role),
                kind: ObservationKind::NdArray,
            });
        }
        for cache in &mut self.caches {
            cache.samples.clear();
        }
    }
}

fn matching_sample(
    cache: &Cache,
    source: NodeIdentity,
    association: NativeFrameAssociation,
    key: FrameKey,
) -> Option<&NdArrayFrameSnapshot> {
    cache.samples.iter().rev().find(|sample| {
        sample.source.connection_generation == source.connection_generation
            && frame_key(association, sample) == Some(key)
    })
}

fn amplitude_feedback_consistent(
    frame: &NdArrayFrameSnapshot,
    demanded: &[f32],
    lower: &[f32],
    upper: &[f32],
) -> bool {
    frame
        .bytes
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .all(|(index, bytes)| {
            let residual = f64::from(f32::from_le_bytes(*bytes));
            let demanded = f64::from(demanded[index]);
            let requested = demanded + residual;
            let lower = f64::from(lower[index]);
            let upper = f64::from(upper[index]);
            // Compare each bound at its own Float32 scale. Residual magnitude must
            // not make an off-bound demanded value look like amplitude clipping.
            let tolerance = |bound: f64| {
                8.0 * (f64::from(f32::EPSILON) * demanded.abs().max(bound.abs()))
                    .max(f64::from(f32::from_bits(1)))
            };
            let lower_tolerance = tolerance(lower);
            let upper_tolerance = tolerance(upper);
            demanded >= lower - lower_tolerance
                && demanded <= upper + upper_tolerance
                && if residual > 0.0 {
                    (demanded - upper).abs() <= upper_tolerance && requested > upper
                } else if residual < 0.0 {
                    (demanded - lower).abs() <= lower_tolerance && requested < lower
                } else {
                    true
                }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        client::{
            ConnectionGeneration, NdArrayLayout, NodeSnapshot, ObservationSnapshot, SampleBytes,
            SampleHeader,
        },
        operator_view::{
            NativeDeformableMirrorFeedbackProduct, NativeFrameAssociation, SourceBinding,
        },
    };
    use std::sync::Arc;

    fn binding() -> NativeDeformableMirrorFeedback {
        let product = |name: &str| NativeDeformableMirrorFeedbackProduct {
            source: SourceBinding {
                optical_classification: None,
                trigger_state: None,
                node_name: name.into(),
                media_name: name.into(),
            },
            expected_schema: name.into(),
        };
        NativeDeformableMirrorFeedback {
            frame_association: NativeFrameAssociation::SpaHeaderSequence,
            units: "µm OPD".into(),
            correction_role: product("roles"),
            constraint_feedback: product("feedback"),
            limiter: NativeDeformableMirrorLimiter::Amplitude {
                lower: vec![-0.25; 3],
                upper: vec![0.25; 3],
            },
        }
    }
    fn setup() -> (NativeFeedback, NativeDmData, ClientSnapshot) {
        let mut snapshot = super::super::live_data::tests::snapshot();
        let header = SampleHeader {
            sequence: 15,
            timestamp_nanoseconds: Some(42_000),
            flags: 0,
            offset: 0,
            discontinuity: false,
            corrupted: false,
        };
        let demand = snapshot.ndarray_frames.values_mut().next().unwrap();
        demand.header = Some(header);
        demand.bytes = Arc::new(SampleBytes::new(
            [-0.25_f32, 0.1, 0.25]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        ));
        let mut data = NativeDmData::new(super::super::live_data::tests::binding());
        data.update(&snapshot, "dm");
        for (index, role) in ROLES.into_iter().enumerate() {
            let name = if index == 0 { "roles" } else { "feedback" };
            let source = NodeIdentity::new(ConnectionGeneration(1), 50 + index as u64);
            snapshot.nodes.push(NodeSnapshot {
                identity: Some(source),
                name: name.into(),
                media_name: name.into(),
                media_class: "Data/Source".into(),
                ..Default::default()
            });
            snapshot.observations.push(ObservationSnapshot {
                id: ObservationId::new("dm", role),
                kind: ObservationKind::NdArray,
                source,
                state: ObservationState::Established,
            });
            snapshot.ndarray_frames.insert(
                source,
                NdArrayFrameSnapshot {
                    metadata_records: Vec::new(),
                    trigger_classification: None,
                    optical_classification: None,
                    acquisition: None,
                    source,
                    sample_revision: 1,
                    header: Some(header),
                    native_shape: vec![3],
                    native_rank: 1,
                    rows: 1,
                    columns: 3,
                    element_type: if index == 0 {
                        NdArrayElementType::U8
                    } else {
                        NdArrayElementType::F32Le
                    },
                    layout: NdArrayLayout::RowMajor,
                    schema: name.into(),
                    bytes: Arc::new(SampleBytes::new(if index == 0 {
                        vec![1, 2, 3]
                    } else {
                        [-0.05_f32, 0.0, 0.03]
                            .into_iter()
                            .flat_map(f32::to_le_bytes)
                            .collect()
                    })),
                },
            );
        }
        (NativeFeedback::new(binding(), 3), data, snapshot)
    }
    #[test]
    fn shared_publication_matches_full_identity_without_pts() {
        let identity = SampleAcquisition {
            domain: [21; 16],
            generation: u64::MAX - 8,
            sequence: u64::MAX - 2,
        };
        for (role_identity, role_sequence, matched) in [
            (Some(identity), 15, true),
            (None, 15, false),
            (
                Some(SampleAcquisition {
                    domain: [22; 16],
                    ..identity
                }),
                15,
                false,
            ),
            (
                Some(SampleAcquisition {
                    generation: identity.generation - (1 << 32),
                    ..identity
                }),
                15,
                false,
            ),
            (
                Some(SampleAcquisition {
                    sequence: identity.sequence - (1 << 32),
                    ..identity
                }),
                15,
                false,
            ),
            (Some(identity), 16, false),
        ] {
            let (mut feedback, mut data, mut snapshot) = setup();
            for frame in snapshot.ndarray_frames.values_mut() {
                frame.header.as_mut().unwrap().timestamp_nanoseconds = None;
                frame.acquisition = Some(identity);
                frame.sample_revision += 1;
            }
            let roles = snapshot
                .ndarray_frames
                .get_mut(&NodeIdentity::new(ConnectionGeneration(1), 50))
                .unwrap();
            roles.acquisition = role_identity;
            roles.header.as_mut().unwrap().sequence = role_sequence;
            data.update(&snapshot, "dm");
            feedback.update(&snapshot, "dm");
            feedback.apply(&mut data);
            assert!(!data.correction_roles_matched && !data.constraint_feedback_matched);
            feedback.binding.frame_association =
                NativeFrameAssociation::SpaHeaderSequenceAndAcquisitionIdentity;
            data.frame_association = feedback.binding.frame_association;
            data.update(&snapshot, "dm");
            feedback.update(&snapshot, "dm");
            feedback.apply(&mut data);
            assert_eq!(data.correction_roles_matched, matched);
            assert_eq!(data.constraint_feedback_matched, matched);
        }
    }

    #[test]
    fn feedback_eviction_preserves_one_complete_acquisition_until_demand_catches_up() {
        let (mut feedback, mut data, mut snapshot) = setup();
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        let demanded = data.source().unwrap();
        let original_header = data.header;
        // A slow demand subscriber can lag both feedback subscribers by more
        // than their independent four-entry histories. Its last coherent demand
        // is still current; losing only feedback history must not change it.
        for sequence in 16..=20 {
            advance(
                &mut snapshot,
                &[role_source(), constraint_source()],
                sequence,
            );
            data.update(&snapshot, "dm");
            feedback.update(&snapshot, "dm");
            feedback.apply(&mut data);
            assert_eq!(data.header, original_header);
            assert_eq!(data.values, [-0.25, 0.1, 0.25]);
            assert!(data.correction_roles_matched && data.constraint_feedback_matched);
        }
        assert_eq!(data.samples().count(), 1);
        // The newer complete acquisition advances all products together.
        advance(&mut snapshot, &[demanded], 20);
        data.update(&snapshot, "dm");
        feedback.apply(&mut data);
        assert_eq!(data.header.unwrap().sequence, 20);
        assert_eq!(data.header.unwrap().timestamp_nanoseconds, Some(47_000));
        assert_eq!(data.values, [0.0; 3]);
        assert!(data.correction_roles_matched && data.constraint_feedback_matched);
    }

    fn role_source() -> NodeIdentity {
        NodeIdentity::new(ConnectionGeneration(1), 50)
    }

    fn constraint_source() -> NodeIdentity {
        NodeIdentity::new(ConnectionGeneration(1), 51)
    }

    fn feedback_ahead() -> (NativeFeedback, NativeDmData, ClientSnapshot) {
        let (mut feedback, mut data, mut snapshot) = setup();
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        for sequence in 16..=20 {
            advance(
                &mut snapshot,
                &[role_source(), constraint_source()],
                sequence,
            );
            feedback.update(&snapshot, "dm");
        }
        (feedback, data, snapshot)
    }

    #[test]
    fn retained_acquisition_expires_by_time_without_repaints_renewing_it() {
        let (mut feedback, mut data, mut snapshot) = feedback_ahead();
        let source = data.source().unwrap();
        let superseded_at = Instant::now();
        advance(&mut snapshot, &[source], 29);
        data.update(&snapshot, "dm");
        feedback.apply_at(&mut data, superseded_at);
        for sequence in 30..=38 {
            advance(&mut snapshot, &[source], sequence);
            data.update(&snapshot, "dm");
            feedback.apply_at(
                &mut data,
                superseded_at + MATCH_MAX_LAG - Duration::from_millis(1),
            );
            assert_eq!(data.header.unwrap().sequence, 15);
            assert_eq!(data.values, [-0.25, 0.1, 0.25]);
            assert!(data.correction_roles_matched && data.constraint_feedback_matched);
            assert!(data.samples().count() <= CACHE_LENGTH);
        }
        feedback.apply_at(&mut data, superseded_at + MATCH_MAX_LAG);
        assert_eq!(data.header.unwrap().sequence, 38);
        assert_eq!(data.values, [0.0; 3]);
        assert!(!data.correction_roles_matched && !data.constraint_feedback_matched);
        assert!(feedback.complete.is_none());
    }

    #[test]
    fn any_feedback_invalidation_discards_retained_acquisition() {
        for source in [role_source(), constraint_source()] {
            for invalid in 0..9 {
                let (mut feedback, mut data, mut snapshot) = feedback_ahead();
                match invalid {
                    0 => snapshot.nodes.retain(|node| node.identity != Some(source)),
                    1 => {
                        snapshot
                            .observations
                            .iter_mut()
                            .find(|observation| observation.source == source)
                            .unwrap()
                            .state = ObservationState::Stale
                    }
                    2 => {
                        snapshot.ndarray_frames.remove(&source);
                    }
                    3 => {
                        snapshot
                            .ndarray_frames
                            .get_mut(&source)
                            .unwrap()
                            .header
                            .as_mut()
                            .unwrap()
                            .discontinuity = true
                    }
                    4 => {
                        snapshot.ndarray_frames.get_mut(&source).unwrap().schema = "changed".into()
                    }
                    5 => {
                        snapshot
                            .ndarray_frames
                            .get_mut(&source)
                            .unwrap()
                            .element_type = NdArrayElementType::Bool8
                    }
                    6 => {
                        snapshot
                            .ndarray_frames
                            .get_mut(&source)
                            .unwrap()
                            .header
                            .as_mut()
                            .unwrap()
                            .corrupted = true
                    }
                    7 => {
                        snapshot.ndarray_frames.get_mut(&source).unwrap().bytes =
                            Arc::new(SampleBytes::new(vec![255; 3]))
                    }
                    _ => {
                        snapshot
                            .nodes
                            .iter_mut()
                            .find(|node| node.identity == Some(source))
                            .unwrap()
                            .identity = Some(NodeIdentity::new(ConnectionGeneration(1), 60))
                    }
                }
                feedback.update(&snapshot, "dm");
                assert!(feedback.complete.is_none(), "{source:?}, {invalid}");
                feedback.apply(&mut data);
                assert!(
                    !data.correction_roles_matched && !data.constraint_feedback_matched,
                    "{source:?}, {invalid}"
                );
            }
        }
    }

    #[test]
    fn reset_and_reappearance_between_paints_does_not_restore_retained_acquisition() {
        for reset in 0..5 {
            let (mut feedback, mut data, snapshot) = feedback_ahead();
            let mut invalid = snapshot.clone();
            match reset {
                0 => data.clear(),
                1 => {
                    let source = data.source().unwrap();
                    invalid
                        .ndarray_frames
                        .get_mut(&source)
                        .unwrap()
                        .header
                        .as_mut()
                        .unwrap()
                        .discontinuity = true;
                    data.update(&invalid, "dm");
                }
                2 => {
                    invalid
                        .observations
                        .iter_mut()
                        .find(|observation| observation.source == role_source())
                        .unwrap()
                        .state = ObservationState::Stale;
                    feedback.update(&invalid, "dm");
                }
                3 => feedback.hide("dm", &mut Vec::new()),
                _ => {
                    invalid.connection_status = ConnectionStatus::Disconnected;
                    data.update(&invalid, "dm");
                    feedback.update(&invalid, "dm");
                }
            }
            // All sources are valid again, with the original demand Header and
            // feedback20. No paint/apply occurred while they were invalid.
            data.update(&snapshot, "dm");
            feedback.update(&snapshot, "dm");
            feedback.apply(&mut data);
            assert_eq!(data.header.unwrap().sequence, 15);
            assert!(
                !data.correction_roles_matched && !data.constraint_feedback_matched,
                "{reset}"
            );
            assert!(feedback.complete.is_none());
        }
    }

    #[test]
    fn retained_acquisition_never_supplies_values_or_feedback_to_replaced_demand_source() {
        let (mut feedback, mut data, mut snapshot) = feedback_ahead();
        let old = data.source().unwrap();
        let new = NodeIdentity::new(ConnectionGeneration(1), 70);
        snapshot
            .nodes
            .iter_mut()
            .find(|node| node.identity == Some(old))
            .unwrap()
            .identity = Some(new);
        snapshot
            .observations
            .iter_mut()
            .find(|observation| observation.source == old)
            .unwrap()
            .source = new;
        let mut frame = snapshot.ndarray_frames.remove(&old).unwrap();
        frame.source = new;
        snapshot.ndarray_frames.insert(new, frame);
        data.update(&snapshot, "dm");
        feedback.apply(&mut data);
        assert_eq!(data.source(), Some(new));
        assert!(!data.correction_roles_matched && !data.constraint_feedback_matched);
        assert!(feedback.complete.is_none());
    }

    fn advance(snapshot: &mut ClientSnapshot, sources: &[NodeIdentity], sequence: u64) {
        for source in sources {
            let frame = snapshot.ndarray_frames.get_mut(source).unwrap();
            frame.sample_revision += 1;
            let header = frame.header.as_mut().unwrap();
            header.sequence = sequence;
            header.timestamp_nanoseconds = Some(42_000 + (sequence as i64 - 15) * 1_000);
            if frame.element_type == NdArrayElementType::F32Le {
                frame.bytes = Arc::new(SampleBytes::new(vec![0; 12]));
            }
        }
    }

    #[test]
    fn independently_delivered_feedback_keeps_the_latest_complete_acquisition() {
        let (mut feedback, mut data, mut snapshot) = setup();
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        let demand_source = data.source().unwrap();
        let constraint_source = NodeIdentity::new(ConnectionGeneration(1), 51);
        // Demand and constraints advance together, ahead of correction roles.
        // Keep values15 with roles15 rather than alternating roles off on values16.
        for source in [demand_source, constraint_source] {
            let frame = snapshot.ndarray_frames.get_mut(&source).unwrap();
            frame.sample_revision += 1;
            frame.header.as_mut().unwrap().sequence = 16;
            frame.bytes = Arc::new(SampleBytes::new(vec![0; 12]));
        }
        data.update(&snapshot, "dm");
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        assert_eq!(data.header.unwrap().sequence, 15);
        assert_eq!(data.values, [-0.25, 0.1, 0.25]);
        assert!(data.correction_roles_matched && data.constraint_feedback_matched);
        assert_eq!(
            data.surface_layout.actuators[0].correction_role,
            Some(ActuatorCorrectionRole::DirectlyControlled)
        );

        // The role stream completes acquisition16: values and roles advance together.
        let roles = snapshot
            .ndarray_frames
            .get_mut(&NodeIdentity::new(ConnectionGeneration(1), 50))
            .unwrap();
        roles.sample_revision += 1;
        roles.header.as_mut().unwrap().sequence = 16;
        roles.bytes = Arc::new(SampleBytes::new(vec![2, 0, 1]));
        data.update(&snapshot, "dm");
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        assert_eq!(data.header.unwrap().sequence, 16);
        assert_eq!(data.values, [0.0; 3]);
        assert!(data.correction_roles_matched && data.constraint_feedback_matched);
        assert_eq!(
            data.surface_layout.actuators[0].correction_role,
            Some(ActuatorCorrectionRole::Extrapolated)
        );
    }

    #[test]
    fn missing_roles_cannot_renew_a_complete_acquisition() {
        let (mut feedback, mut data, mut snapshot) = setup();
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        let demand_source = data.source().unwrap();
        let superseded_at = Instant::now();
        advance(&mut snapshot, &[demand_source, constraint_source()], 16);
        data.update(&snapshot, "dm");
        feedback.update(&snapshot, "dm");
        feedback.apply_at(&mut data, superseded_at);
        for sequence in 17..=20 {
            advance(
                &mut snapshot,
                &[demand_source, constraint_source()],
                sequence,
            );
            data.update(&snapshot, "dm");
            feedback.update(&snapshot, "dm");
            feedback.apply_at(
                &mut data,
                superseded_at + MATCH_MAX_LAG - Duration::from_millis(1),
            );
            assert_eq!(data.header.unwrap().sequence, 15);
            assert!(data.correction_roles_matched && data.constraint_feedback_matched);
        }
        feedback.apply_at(&mut data, superseded_at + MATCH_MAX_LAG);
        assert_eq!(data.header.unwrap().sequence, 20);
        assert!(!data.correction_roles_matched && !data.constraint_feedback_matched);
    }

    #[test]
    fn unavailable_or_replaced_role_source_immediately_invalidates_cached_roles() {
        for invalid in 0..5 {
            let (mut feedback, mut data, mut snapshot) = setup();
            let role_source = NodeIdentity::new(ConnectionGeneration(1), 50);
            feedback.update(&snapshot, "dm");
            feedback.apply(&mut data);
            assert!(data.correction_roles_matched);
            match invalid {
                0 => snapshot
                    .nodes
                    .retain(|node| node.identity != Some(role_source)),
                1 => {
                    snapshot
                        .observations
                        .iter_mut()
                        .find(|observation| {
                            observation.id == ObservationId::new("dm", ViewBinding::CorrectionRole)
                        })
                        .unwrap()
                        .state = ObservationState::Stale;
                }
                2 => {
                    snapshot.ndarray_frames.remove(&role_source);
                }
                3 => {
                    snapshot
                        .ndarray_frames
                        .get_mut(&role_source)
                        .unwrap()
                        .header
                        .as_mut()
                        .unwrap()
                        .discontinuity = true;
                }
                _ => {
                    snapshot
                        .nodes
                        .iter_mut()
                        .find(|node| node.identity == Some(role_source))
                        .unwrap()
                        .identity = Some(NodeIdentity::new(ConnectionGeneration(1), 60));
                }
            }
            data.update(&snapshot, "dm");
            feedback.update(&snapshot, "dm");
            feedback.apply(&mut data);
            assert!(!data.correction_roles_matched, "{invalid}");
            assert!(
                data.surface_layout
                    .actuators
                    .iter()
                    .all(|actuator| actuator.correction_role.is_none())
            );
            assert!(!data.constraint_feedback_matched);
        }
    }

    #[test]
    fn delayed_feedback_selects_the_exact_observed_demanded_frame() {
        let (mut feedback, mut data, mut snapshot) = setup();
        // First observe demand15 while feedback is still for14.
        for serial in [50, 51] {
            let frame = snapshot
                .ndarray_frames
                .get_mut(&NodeIdentity::new(ConnectionGeneration(1), serial))
                .unwrap();
            frame.header.as_mut().unwrap().sequence = 14;
        }
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        assert!(!data.constraint_feedback_matched);
        // Demand advances to16 before feedback15 arrives in a later GUI snapshot.
        let demand_source = data.source().unwrap();
        let next = snapshot.ndarray_frames.get_mut(&demand_source).unwrap();
        next.sample_revision += 1;
        next.header.as_mut().unwrap().sequence = 16;
        next.bytes = Arc::new(SampleBytes::new(
            [0.0_f32; 3]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        ));
        for serial in [50, 51] {
            let frame = snapshot
                .ndarray_frames
                .get_mut(&NodeIdentity::new(ConnectionGeneration(1), serial))
                .unwrap();
            frame.sample_revision += 1;
            frame.header.as_mut().unwrap().sequence = 15;
        }
        data.update(&snapshot, "dm");
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        assert!(data.constraint_feedback_matched && data.correction_roles_matched);
        assert_eq!(data.header.unwrap().sequence, 15);
        assert_eq!(data.sample_revision(), Some(1));
        assert_eq!(data.values, [-0.25, 0.1, 0.25]);
        assert_eq!(data.clipping[0].side, Some(ClipSide::Lower));
        assert_eq!(data.clipping[2].side, Some(ClipSide::Upper));
        // A repeated paint/update cannot replace the coherent sample with demand16.
        data.update(&snapshot, "dm");
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        assert_eq!(data.header.unwrap().sequence, 15);
        assert!(data.constraint_feedback_matched);
        // Once feedback16 arrives, show the newer demand16 and genuine None.
        for serial in [50, 51] {
            let frame = snapshot
                .ndarray_frames
                .get_mut(&NodeIdentity::new(ConnectionGeneration(1), serial))
                .unwrap();
            frame.sample_revision += 1;
            frame.header.as_mut().unwrap().sequence = 16;
            if serial == 51 {
                frame.bytes = Arc::new(SampleBytes::new(vec![0; 12]));
            }
        }
        data.update(&snapshot, "dm");
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        assert_eq!(data.header.unwrap().sequence, 16);
        assert_eq!(data.values, [0.0; 3]);
        assert!(data.constraint_feedback_matched);
        assert!(data.clipping.iter().all(|clip| clip.side.is_none()));
    }

    #[test]
    fn expired_acquisition_cannot_be_reselected_from_unchanged_samples() {
        let (mut feedback, mut data, mut snapshot) = setup();
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        let demand = data.source().unwrap();
        let quiet_at = Instant::now() + MATCH_MAX_LAG;
        feedback.apply_at(&mut data, quiet_at);
        assert_eq!(data.header.unwrap().sequence, 15);
        assert!(data.correction_roles_matched && data.constraint_feedback_matched);

        advance(&mut snapshot, &[demand], 16);
        data.update(&snapshot, "dm");
        feedback.apply_at(&mut data, quiet_at);
        assert_eq!(data.header.unwrap().sequence, 15);
        assert!(data.correction_roles_matched && data.constraint_feedback_matched);

        for offset in [MATCH_MAX_LAG, MATCH_MAX_LAG + Duration::from_millis(1)] {
            feedback.update(&snapshot, "dm");
            data.update(&snapshot, "dm");
            feedback.apply_at(&mut data, quiet_at + offset);
            assert!(!data.correction_roles_matched && !data.constraint_feedback_matched);
        }
        advance(
            &mut snapshot,
            &[demand, role_source(), constraint_source()],
            17,
        );
        data.update(&snapshot, "dm");
        feedback.update(&snapshot, "dm");
        feedback.apply_at(
            &mut data,
            quiet_at + MATCH_MAX_LAG + Duration::from_millis(2),
        );
        assert_eq!(data.header.unwrap().sequence, 17);
        assert!(data.correction_roles_matched && data.constraint_feedback_matched);
    }

    #[test]
    fn history_does_not_match_same_sequence_with_a_different_acquisition_timestamp() {
        let (mut feedback, mut data, mut snapshot) = setup();
        let demand = snapshot
            .ndarray_frames
            .get_mut(&data.source().unwrap())
            .unwrap();
        demand.sample_revision += 1;
        demand.header.as_mut().unwrap().sequence = 16;
        data.update(&snapshot, "dm");
        let constraint = snapshot
            .ndarray_frames
            .get_mut(&NodeIdentity::new(ConnectionGeneration(1), 51))
            .unwrap();
        constraint.header.as_mut().unwrap().timestamp_nanoseconds = Some(43_000);
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        assert!(!data.constraint_feedback_matched);
        assert_eq!(data.header.unwrap().sequence, 16);
        assert_eq!(data.header.unwrap().timestamp_nanoseconds, Some(42_000));
    }

    #[test]
    fn cached_pairs_never_override_stale_disconnect_or_invalid_current_headers() {
        for invalid in 0..5 {
            let (mut feedback, mut data, mut snapshot) = setup();
            feedback.update(&snapshot, "dm");
            feedback.apply(&mut data);
            assert!(data.constraint_feedback_matched);
            match invalid {
                0 => snapshot.connection_status = ConnectionStatus::Disconnected,
                1 => {
                    snapshot
                        .observations
                        .iter_mut()
                        .find(|observation| {
                            observation.id == ObservationId::new("dm", ViewBinding::Demanded)
                        })
                        .unwrap()
                        .state = ObservationState::Stale
                }
                2 => {
                    snapshot
                        .observations
                        .iter_mut()
                        .find(|observation| {
                            observation.id
                                == ObservationId::new("dm", ViewBinding::ConstraintFeedback)
                        })
                        .unwrap()
                        .state = ObservationState::Stale
                }
                3 => {
                    snapshot
                        .ndarray_frames
                        .get_mut(&data.source().unwrap())
                        .unwrap()
                        .header
                        .as_mut()
                        .unwrap()
                        .discontinuity = true
                }
                _ => {
                    snapshot
                        .ndarray_frames
                        .get_mut(&NodeIdentity::new(ConnectionGeneration(1), 51))
                        .unwrap()
                        .header
                        .as_mut()
                        .unwrap()
                        .corrupted = true
                }
            }
            // Invalidity is checked even when the adapter revision is unchanged.
            data.update(&snapshot, "dm");
            feedback.update(&snapshot, "dm");
            feedback.apply(&mut data);
            assert!(!data.constraint_feedback_matched, "{invalid}");
            assert!(data.clipping.iter().all(|clip| clip.side.is_none()));
            if matches!(invalid, 0 | 1 | 3) {
                assert_eq!(data.samples().count(), 0);
            }
        }
    }

    #[test]
    fn owner_roles_and_signed_amplitude_feedback_require_exact_frame_association() {
        let (mut feedback, mut data, mut snapshot) = setup();
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        assert!(data.correction_roles_matched && data.constraint_feedback_matched);
        assert_eq!(
            data.surface_layout.actuators[0].correction_role,
            Some(ActuatorCorrectionRole::DirectlyControlled)
        );
        assert_eq!(
            data.surface_layout.actuators[1].correction_role,
            Some(ActuatorCorrectionRole::Extrapolated)
        );
        assert_eq!(data.surface_layout.actuators[2].correction_role, None);
        assert!(
            data.surface_layout
                .actuators
                .iter()
                .all(|actuator| actuator.health.is_none())
        );
        assert_eq!(
            data.clipping
                .iter()
                .map(|clip| clip.side)
                .collect::<Vec<_>>(),
            vec![Some(ClipSide::Lower), None, Some(ClipSide::Upper)]
        );
        let sample = data.sample().unwrap();
        let actuator = sample.feedback(2).unwrap();
        assert_eq!(actuator.correction_role, None);
        assert_eq!(actuator.clipping, Some(ClipSide::Upper));
        assert!(sample.feedback(3).is_none());
        for mismatch_timestamp in [false, true] {
            let frame = snapshot
                .ndarray_frames
                .get_mut(&NodeIdentity::new(ConnectionGeneration(1), 51))
                .unwrap();
            frame.sample_revision += 1;
            let header = frame.header.as_mut().unwrap();
            if mismatch_timestamp {
                header.sequence = 15;
                header.timestamp_nanoseconds = Some(43_000);
            } else {
                header.sequence = 16;
            }
            // Begin fresh observations: this test checks exact association,
            // independently of an earlier complete acquisition's retention.
            feedback.hide("dm", &mut Vec::new());
            feedback.update(&snapshot, "dm");
            feedback.apply(&mut data);
            assert!(!data.constraint_feedback_matched);
            assert!(data.clipping.iter().all(|clip| clip.side.is_none()));
            assert!(!data.correction_roles_matched);
            assert!(data.sample().unwrap().feedback(0).is_none());
        }
    }
    #[test]
    fn feedback_rejects_invalid_codes_types_and_nonfinite_values_and_bounds_cache() {
        let (mut feedback, mut data, mut snapshot) = setup();
        let roles = NodeIdentity::new(ConnectionGeneration(1), 50);
        let constraints = NodeIdentity::new(ConnectionGeneration(1), 51);
        snapshot.ndarray_frames.get_mut(&roles).unwrap().bytes =
            Arc::new(SampleBytes::new(vec![1, 2, 4]));
        snapshot.ndarray_frames.get_mut(&constraints).unwrap().bytes = Arc::new(SampleBytes::new(
            [0.0_f32, f32::NAN, 0.0]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        ));
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        assert!(!data.correction_roles_matched && !data.constraint_feedback_matched);
        snapshot.ndarray_frames.get_mut(&roles).unwrap().bytes =
            Arc::new(SampleBytes::new(vec![0, 1, 2]));
        for revision in 2..12 {
            let frame = snapshot.ndarray_frames.get_mut(&roles).unwrap();
            frame.sample_revision = revision;
            frame.header.as_mut().unwrap().sequence = revision;
            feedback.update(&snapshot, "dm");
        }
        assert_eq!(feedback.caches[0].samples.len(), CACHE_LENGTH);
        snapshot
            .ndarray_frames
            .get_mut(&roles)
            .unwrap()
            .element_type = NdArrayElementType::Bool8;
        snapshot
            .ndarray_frames
            .get_mut(&roles)
            .unwrap()
            .sample_revision += 1;
        feedback.update(&snapshot, "dm");
        assert!(feedback.caches[0].samples.is_empty());
        let mut intents = Vec::new();
        feedback.hide("dm", &mut intents);
        assert_eq!(intents.len(), 2);
        assert!(feedback.caches.iter().all(|cache| cache.samples.is_empty()));
        snapshot.connection_status = ConnectionStatus::Disconnected;
        feedback.update(&snapshot, "dm");
        feedback.apply(&mut data);
        assert!(feedback.caches.iter().all(|cache| cache.source.is_none()));
        assert!(
            data.surface_layout
                .actuators
                .iter()
                .all(|actuator| actuator.correction_role.is_none())
        );
    }
    #[test]
    fn amplitude_feedback_is_unit_scaled_and_bounded_by_float32_rounding() {
        let (_, _, snapshot) = setup();
        let source = NodeIdentity::new(ConnectionGeneration(1), 51);
        let mut frame = snapshot.ndarray_frames[&source].clone();
        for scale in [1.0_f32, 1.0e-6] {
            // Equivalent µm OPD and m OPD representations.
            let bound = 0.25 * scale;
            let lower = [-bound; 3];
            let upper = [bound; 3];
            frame.bytes = Arc::new(SampleBytes::new(
                [-0.2 * scale, 0.0, 0.2 * scale]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect(),
            ));
            let mut demanded = [-bound, 0.0, bound];
            assert!(amplitude_feedback_consistent(
                &frame, &demanded, &lower, &upper
            ));
            demanded[2] = f32::from_bits(bound.to_bits() + 1);
            assert!(amplitude_feedback_consistent(
                &frame, &demanded, &lower, &upper
            ));
            demanded[2] = f32::from_bits(bound.to_bits() + 32);
            assert!(!amplitude_feedback_consistent(
                &frame, &demanded, &lower, &upper
            ));
            demanded[2] = 0.1 * scale; // 1e-7 m demanded, nonzero residual, away from upper bound.
            assert!(!amplitude_feedback_consistent(
                &frame, &demanded, &lower, &upper
            ));
            demanded = [-0.1 * scale, 0.0, bound];
            assert!(!amplitude_feedback_consistent(
                &frame, &demanded, &lower, &upper
            ));
            // A huge residual cannot widen the bound-agreement tolerance.
            frame.bytes = Arc::new(SampleBytes::new(
                [0.0, 0.0, 1e20 * scale]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect(),
            ));
            assert!(!amplitude_feedback_consistent(
                &frame, &[0.0; 3], &lower, &upper
            ));
        }
        frame.bytes = Arc::new(SampleBytes::new(vec![0; 12]));
        assert!(amplitude_feedback_consistent(
            &frame, &[0.0; 3], &[0.0; 3], &[0.0; 3]
        ));
        assert!(!amplitude_feedback_consistent(
            &frame,
            &[f32::from_bits(32); 3],
            &[0.0; 3],
            &[0.0; 3]
        ));
    }

    #[test]
    fn amplitude_consistency_tolerates_float32_rounding_and_rejects_other_constraint_semantics() {
        let (mut feedback, mut data, mut snapshot) = setup();
        let demand = data.source().unwrap();
        let source = constraint_source();
        for (sequence, upper, residual, matched) in [
            (16, f32::from_bits(0.25_f32.to_bits() + 1), 0.05, true),
            (17, 0.2, 0.05, false),
            (18, 0.25, 0.0, true),
            (19, 0.3, 0.05, false),
        ] {
            advance(&mut snapshot, &[demand, role_source(), source], sequence);
            for (node, values) in [(demand, [0.0, 0.0, upper]), (source, [0.0, 0.0, residual])] {
                let frame = snapshot.ndarray_frames.get_mut(&node).unwrap();
                frame.bytes = Arc::new(SampleBytes::new(
                    values.into_iter().flat_map(f32::to_le_bytes).collect(),
                ));
            }
            data.update(&snapshot, "dm");
            feedback.update(&snapshot, "dm");
            feedback.apply(&mut data);
            assert_eq!(data.constraint_feedback_matched, matched);
            assert_eq!(data.correction_roles_matched, matched);
            if residual == 0.0 || !matched {
                assert!(data.clipping.iter().all(|clip| clip.side.is_none()));
            }
        }
    }
}
