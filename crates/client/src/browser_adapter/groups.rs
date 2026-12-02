//! Owned, bounded Header association using the native observation-group rules.
//!
//! Independent sockets can miss a tuple. Arrival order and local revisions never
//! establish coherence: every member must have the exact native sequence and PTS.

use super::admission::{ActiveStream, MAX_SOURCE_LIMIT};
use crate::client::*;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    time::Duration,
};
use web_time::Instant;

const HISTORY: usize = 4;
const MAX_AGE: Duration = Duration::from_millis(66);
// At most 16 source histories × four 2 MiB owned frames = 128 MiB.
// Oversized members remain available as independent samples.
pub(super) const MAX_MEMBER_BYTES: usize = 128 * 1024 * 1024 / (MAX_SOURCE_LIMIT * HISTORY);

struct Received {
    frame: NdArrayFrameSnapshot,
    at: Instant,
}
#[derive(Default)]
pub(super) struct ObservationGroups {
    members: BTreeMap<String, Vec<NodeIdentity>>,
    history: BTreeMap<NodeIdentity, VecDeque<Received>>,
    published: BTreeMap<String, SampleHeader>,
}

impl ObservationGroups {
    pub(super) fn configure(
        &mut self,
        active: &[ActiveStream<'_>],
        generation: ConnectionGeneration,
        events: &mut Vec<AdapterEvent>,
    ) {
        let mut views: BTreeMap<&str, BTreeMap<ViewBinding, NodeIdentity>> = BTreeMap::new();
        for (source, kind, observations) in active {
            if *kind == ObservationKind::NdArray {
                for observation in *observations {
                    views
                        .entry(&observation.view_id)
                        .or_default()
                        .insert(observation.binding, *source);
                }
            }
        }
        let members = views
            .into_iter()
            .filter_map(|(view, bindings)| {
                let roles = ndarray_observation_group_roles(bindings.keys().copied())?;
                let sources = roles
                    .iter()
                    .map(|role| bindings.get(role).copied())
                    .collect::<Option<Vec<_>>>()?;
                (sources.iter().collect::<BTreeSet<_>>().len() == sources.len())
                    .then(|| (view.to_owned(), sources))
            })
            .collect::<BTreeMap<_, _>>();
        if members == self.members {
            return;
        }
        let unchanged = members
            .iter()
            .filter(|(view, sources)| self.members.get(*view) == Some(*sources))
            .map(|(view, _)| view.clone())
            .collect::<BTreeSet<_>>();
        let retained_sources = unchanged
            .iter()
            .flat_map(|view| members[view].iter().copied())
            .collect::<BTreeSet<_>>();
        self.history
            .retain(|source, _| retained_sources.contains(source));
        self.published.retain(|view, _| unchanged.contains(view));
        for view in self
            .members
            .keys()
            .chain(members.keys())
            .collect::<BTreeSet<_>>()
        {
            if !unchanged.contains(view) {
                invalidate_event(events, generation, view);
            }
        }
        self.members = members;
    }

    pub(super) fn invalidate_source(
        &mut self,
        source: NodeIdentity,
        generation: ConnectionGeneration,
        events: &mut Vec<AdapterEvent>,
    ) {
        for (view, members) in &self.members {
            if members.contains(&source) {
                for member in members {
                    self.history.remove(member);
                }
                self.published.remove(view);
                invalidate_event(events, generation, view);
            }
        }
    }

    pub(super) fn receive(
        &mut self,
        frame: &NdArrayFrameSnapshot,
        now: Instant,
        generation: ConnectionGeneration,
        events: &mut Vec<AdapterEvent>,
    ) {
        if !self
            .members
            .values()
            .any(|members| members.contains(&frame.source))
        {
            return;
        }
        let Some(header) = frame.header.filter(usable) else {
            self.invalidate_source(frame.source, generation, events);
            return;
        };
        if frame.bytes.len() > MAX_MEMBER_BYTES {
            self.invalidate_source(frame.source, generation, events);
            return;
        }
        if let Some(previous) = self
            .history
            .get(&frame.source)
            .and_then(|history| history.back())
        {
            let old = &previous.frame;
            if old.schema != frame.schema
                || old.native_shape != frame.native_shape
                || old.rows != frame.rows
                || old.columns != frame.columns
                || old.native_rank != frame.native_rank
                || old.element_type != frame.element_type
                || old.layout != frame.layout
                || old.header.unwrap().sequence > header.sequence
            {
                self.invalidate_source(frame.source, generation, events);
            } else if same_frame(old.header.unwrap(), header) {
                return;
            }
        }
        let history = self.history.entry(frame.source).or_default();
        if history.len() == HISTORY {
            history.pop_front();
        }
        history.push_back(Received {
            frame: frame.clone(),
            at: now,
        });
    }

    pub(super) fn publish(
        &mut self,
        now: Instant,
        generation: ConnectionGeneration,
        events: &mut Vec<AdapterEvent>,
    ) {
        for (view, members) in &self.members {
            let Some(pixels) = self.history.get(&members[0]) else {
                continue;
            };
            let frames = pixels.iter().rev().find_map(|pixel| {
                let header = pixel.frame.header?;
                members
                    .iter()
                    .map(|source| {
                        self.history
                            .get(source)?
                            .iter()
                            .rev()
                            .find(|sample| {
                                now.saturating_duration_since(sample.at) <= MAX_AGE
                                    && sample
                                        .frame
                                        .header
                                        .is_some_and(|other| same_frame(header, other))
                            })
                            .map(|sample| sample.frame.clone())
                    })
                    .collect::<Option<Vec<_>>>()
            });
            let Some(frames) = frames else { continue };
            let header = frames[0].header.expect("validated group Header");
            if self.published.get(view) == Some(&header) {
                continue;
            }
            self.published.insert(view.clone(), header);
            // A poll emits only the newest complete owned tuple for a view.
            events.retain(|event| !matches!(event, AdapterEvent::NdArrayObservationGroup { view_id, .. } if view_id == view));
            events.push(AdapterEvent::NdArrayObservationGroup {
                generation,
                view_id: view.clone(),
                frames,
            });
        }
    }
}

fn invalidate_event(events: &mut Vec<AdapterEvent>, generation: ConnectionGeneration, view: &str) {
    events.retain(|event| !matches!(event, AdapterEvent::NdArrayObservationGroup { view_id, .. } | AdapterEvent::NdArrayObservationGroupInvalidated { view_id, .. } if view_id == view));
    events.push(AdapterEvent::NdArrayObservationGroupInvalidated {
        generation,
        view_id: view.into(),
    });
}
fn usable(header: &SampleHeader) -> bool {
    !header.corrupted && header.timestamp_nanoseconds.is_some()
}
fn same_frame(a: SampleHeader, b: SampleHeader) -> bool {
    a.sequence == b.sequence && a.timestamp_nanoseconds == b.timestamp_nanoseconds
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const GENERATION: ConnectionGeneration = ConnectionGeneration(7);
    fn source(index: usize) -> NodeIdentity {
        NodeIdentity::with_object_serial(GENERATION, index as u64, Some(100 + index as u64))
    }
    fn active(count: usize) -> Vec<(NodeIdentity, ObservationKind, BTreeSet<ObservationId>)> {
        let mut roles = NDARRAY_OBSERVATION_GROUP_ROLES.to_vec();
        roles.push(ViewBinding::Summary);
        if count == 2 {
            roles = vec![ViewBinding::Source, ViewBinding::Flux];
        }
        roles
            .into_iter()
            .take(count)
            .enumerate()
            .map(|(index, role)| {
                (
                    source(index),
                    ObservationKind::NdArray,
                    BTreeSet::from([ObservationId::new("sensor", role)]),
                )
            })
            .collect()
    }
    fn configure(
        groups: &mut ObservationGroups,
        active: &[(NodeIdentity, ObservationKind, BTreeSet<ObservationId>)],
        events: &mut Vec<AdapterEvent>,
    ) {
        groups.configure(
            &active
                .iter()
                .map(|(source, kind, ids)| (*source, *kind, ids))
                .collect::<Vec<_>>(),
            GENERATION,
            events,
        );
    }
    fn frame(index: usize, sequence: u64) -> NdArrayFrameSnapshot {
        NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            source: source(index),
            sample_revision: sequence * 5 + index as u64,
            header: Some(SampleHeader {
                sequence,
                timestamp_nanoseconds: Some(sequence as i64 * 1000),
                flags: 0,
                offset: 0,
                discontinuity: false,
                corrupted: false,
            }),
            native_shape: vec![1],
            native_rank: 1,
            rows: 1,
            columns: 1,
            element_type: NdArrayElementType::U8,
            layout: NdArrayLayout::RowMajor,
            schema: "owner/schema/1".into(),
            bytes: Arc::new(SampleBytes::new(vec![sequence as u8])),
        }
    }
    fn receive(
        groups: &mut ObservationGroups,
        frame: &NdArrayFrameSnapshot,
        now: Instant,
        events: &mut Vec<AdapterEvent>,
    ) {
        groups.receive(frame, now, GENERATION, events);
    }
    fn complete(
        groups: &mut ObservationGroups,
        count: usize,
        sequence: u64,
        now: Instant,
        events: &mut Vec<AdapterEvent>,
    ) {
        for index in 0..count {
            receive(groups, &frame(index, sequence), now, events);
        }
        groups.publish(now, GENERATION, events);
    }
    fn tuples(events: &[AdapterEvent]) -> Vec<&Vec<NdArrayFrameSnapshot>> {
        events
            .iter()
            .filter_map(|event| match event {
                AdapterEvent::NdArrayObservationGroup { frames, .. } => Some(frames),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn exact_header_history_matches_four_and_five_members_in_role_order() {
        for count in [2, 4, 5] {
            let mut groups = ObservationGroups::default();
            let mut events = Vec::new();
            configure(&mut groups, &active(count), &mut events);
            assert!(
                matches!(&events[..], [AdapterEvent::NdArrayObservationGroupInvalidated { view_id, .. }] if view_id == "sensor")
            );
            events.clear();
            let now = Instant::now();
            for index in 0..count - 1 {
                receive(&mut groups, &frame(index, 7), now, &mut events);
                receive(&mut groups, &frame(index, 8), now, &mut events);
            }
            // Independent latest members are 8. Only the exact common frame 7
            // can be published when the lagging final member arrives.
            receive(&mut groups, &frame(count - 1, 7), now, &mut events);
            groups.publish(now, GENERATION, &mut events);
            let frames = tuples(&events)[0];
            assert_eq!(frames.len(), count);
            for (index, frame) in frames.iter().enumerate() {
                assert_eq!(frame.source, source(index));
                assert_eq!(frame.header.unwrap().sequence, 7);
                assert_eq!(frame.bytes[0], 7);
            }
            events.clear();
            groups.publish(now, GENERATION, &mut events);
            assert!(events.is_empty());
        }
    }

    #[test]
    fn matching_sequence_with_different_timestamp_never_forms_a_tuple() {
        let mut groups = ObservationGroups::default();
        let mut events = Vec::new();
        configure(&mut groups, &active(4), &mut events);
        let now = Instant::now();
        for index in 0..4 {
            let mut sample = frame(index, 7);
            if index == 3 {
                sample.header.as_mut().unwrap().timestamp_nanoseconds = Some(999);
            }
            receive(&mut groups, &sample, now, &mut events);
        }
        groups.publish(now, GENERATION, &mut events);
        assert!(tuples(&events).is_empty());
        // A corrected native Header can complete the tuple; local revisions
        // and arrival times are irrelevant to the association.
        receive(&mut groups, &frame(3, 7), now, &mut events);
        groups.publish(now, GENERATION, &mut events);
        assert_eq!(tuples(&events).len(), 1);
    }

    #[test]
    fn incomplete_or_malformed_observations_do_not_enter_group_mode() {
        for failure in 0..4 {
            let mut requested = active(4);
            match failure {
                0 => {
                    requested.pop();
                }
                1 => {
                    requested[3].0 = requested[2].0;
                }
                2 => {
                    requested[0]
                        .2
                        .insert(ObservationId::new("sensor", ViewBinding::Layout));
                }
                _ => {
                    requested[3].1 = ObservationKind::Video;
                }
            }
            let mut groups = ObservationGroups::default();
            let mut events = Vec::new();
            configure(&mut groups, &requested, &mut events);
            assert!(groups.members.is_empty());
            assert!(events.is_empty());
        }
    }

    #[test]
    fn history_is_bounded_and_old_or_expired_matches_are_not_published() {
        let now = Instant::now();
        let mut groups = ObservationGroups::default();
        let mut events = Vec::new();
        configure(&mut groups, &active(4), &mut events);
        for sequence in 1..=6 {
            receive(&mut groups, &frame(0, sequence), now, &mut events);
        }
        assert_eq!(groups.history[&source(0)].len(), HISTORY);
        for index in 1..4 {
            receive(&mut groups, &frame(index, 1), now, &mut events);
        }
        groups.publish(now, GENERATION, &mut events);
        assert!(tuples(&events).is_empty());
        complete(&mut groups, 4, 7, now, &mut events);
        events.clear();
        groups.published.clear();
        groups.publish(
            now + MAX_AGE + Duration::from_nanos(1),
            GENERATION,
            &mut events,
        );
        assert!(events.is_empty());
        groups.publish(now + MAX_AGE, GENERATION, &mut events);
        assert_eq!(tuples(&events).len(), 1);
    }

    #[test]
    fn every_member_boundary_discards_cached_and_queued_tuples() {
        for count in [2, 4, 5] {
            for index in 0..count {
                for boundary in 0..11 {
                    let now = Instant::now();
                    let mut groups = ObservationGroups::default();
                    let mut events = Vec::new();
                    configure(&mut groups, &active(count), &mut events);
                    complete(&mut groups, count, 7, now, &mut events);
                    assert_eq!(tuples(&events).len(), 1);
                    let mut sample = frame(index, 8);
                    match boundary {
                        0 => sample.header = None,
                        1 => sample.header.as_mut().unwrap().corrupted = true,
                        2 => sample.header.as_mut().unwrap().timestamp_nanoseconds = None,
                        3 => sample.header.as_mut().unwrap().sequence = 1,
                        4 => sample.schema = "owner/schema/2".into(),
                        5 => sample.columns = 2,
                        6 => sample.native_rank = 2,
                        7 => sample.element_type = NdArrayElementType::F32Le,
                        8 => sample.layout = NdArrayLayout::ColumnMajor,
                        9 => sample.native_shape = vec![2, 1, 1],
                        _ => {
                            sample.bytes = Arc::new(SampleBytes::new(vec![0; MAX_MEMBER_BYTES + 1]))
                        }
                    }
                    receive(&mut groups, &sample, now, &mut events);
                    groups.publish(now, GENERATION, &mut events);
                    assert!(
                        tuples(&events).is_empty(),
                        "member {index}, boundary {boundary}"
                    );
                    assert!(groups.published.is_empty());
                    assert!(events.iter().any(|event| matches!(
                        event,
                        AdapterEvent::NdArrayObservationGroupInvalidated { .. }
                    )));
                }
            }
        }
    }

    #[test]
    fn discontinuity_does_not_corrupt_complete_frames_and_source_loss_retires_them() {
        let mut groups = ObservationGroups::default();
        let mut events = Vec::new();
        configure(&mut groups, &active(4), &mut events);
        let now = Instant::now();
        for index in 0..4 {
            let mut sample = frame(index, 7);
            sample.header.as_mut().unwrap().discontinuity = true;
            receive(&mut groups, &sample, now, &mut events);
        }
        groups.publish(now, GENERATION, &mut events);
        assert_eq!(tuples(&events).len(), 1);
        groups.invalidate_source(source(2), GENERATION, &mut events);
        assert!(groups.history.is_empty());
        assert!(tuples(&events).is_empty());
        configure(&mut groups, &active(3), &mut events);
        assert!(groups.members.is_empty());
    }

    #[test]
    fn group_mode_keeps_independent_samples_from_becoming_a_fallback_tuple() {
        let mut model = ClientModel::default();
        model.reduce_event(AdapterEvent::Graph {
            generation: GENERATION,
            revision: 1,
            snapshot: GraphSnapshot {
                connection_status: ConnectionStatus::Connected,
                nodes: (0..4)
                    .map(|index| NodeSnapshot {
                        identity: Some(source(index)),
                        name: format!("member-{index}"),
                        media_class: "Data/Source".into(),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            },
        });
        for (source, kind, observations) in active(4) {
            for observation in observations {
                model.reduce_intent(ClientIntent::RequestObservation {
                    observation,
                    kind,
                    source,
                });
            }
        }
        let mut groups = ObservationGroups::default();
        let mut events = Vec::new();
        configure(&mut groups, &active(4), &mut events);
        for event in events.drain(..) {
            model.reduce_event(event);
        }
        let now = Instant::now();
        for index in 0..4 {
            let sample = frame(index, index as u64 + 1);
            receive(&mut groups, &sample, now, &mut events);
            model.reduce_event(AdapterEvent::Sample {
                generation: GENERATION,
                sample: SampleSnapshot::NdArray(sample),
            });
        }
        groups.publish(now, GENERATION, &mut events);
        for event in events.drain(..) {
            model.reduce_event(event);
        }
        assert!(model.snapshot().uses_ndarray_observation_group("sensor"));
        assert!(
            model
                .snapshot()
                .ndarray_observation_group("sensor")
                .is_none()
        );
        assert!((0..4).all(|index| model.snapshot().ndarray_frame(source(index)).is_some()));
        complete(&mut groups, 4, 7, now, &mut events);
        for event in events.drain(..) {
            model.reduce_event(event);
        }
        assert!(
            model
                .snapshot()
                .ndarray_observation_group("sensor")
                .unwrap()
                .frames
                .iter()
                .all(|frame| frame.header.unwrap().sequence == 7)
        );
        groups.invalidate_source(source(0), GENERATION, &mut events);
        for event in events {
            model.reduce_event(event);
        }
        assert!(model.snapshot().uses_ndarray_observation_group("sensor"));
        assert!(
            model
                .snapshot()
                .ndarray_observation_group("sensor")
                .is_none()
        );
    }

    #[test]
    fn adding_summary_or_replacing_identity_resets_all_member_history() {
        for replacement in [false, true] {
            let mut groups = ObservationGroups::default();
            let mut events = Vec::new();
            let now = Instant::now();
            configure(&mut groups, &active(4), &mut events);
            complete(&mut groups, 4, 7, now, &mut events);
            let mut requested = active(if replacement { 4 } else { 5 });
            if replacement {
                requested[1].0.object_serial = Some(999);
            }
            configure(&mut groups, &requested, &mut events);
            assert!(groups.history.is_empty());
            assert!(groups.published.is_empty());
            assert!(tuples(&events).is_empty());
        }
    }
}
