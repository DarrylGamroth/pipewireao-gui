//! Exact, bounded observation sets assembled on the GUI's native control thread.

#[cfg(test)]
use super::capture::ReusableBytes;
use super::capture::{DesiredSampleObservations, NdArrayFrameSnapshot};
use pipewireao_gui::client::{
    ObservationKind, SampleHeader, ViewBinding, ndarray_observation_group_roles,
};
#[cfg(test)]
use std::sync::Arc;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::{Duration, Instant},
};

const HISTORY: usize = 4;
const MAX_AGE: Duration = Duration::from_millis(66);
pub(super) const COLLECTION_PERIOD: Duration = Duration::from_millis(1);
// Five members × four historical samples fit within the existing 128 MiB
// observation payload budget. Larger coherent members are not captured.
pub(super) const MAX_MEMBER_BYTES: usize = super::capture::MAX_SAMPLE_BYTE_COUNT / (5 * HISTORY);
const ROLES: [ViewBinding; 5] = [
    ViewBinding::Source,
    ViewBinding::Slopes,
    ViewBinding::Flux,
    ViewBinding::Validity,
    ViewBinding::Summary,
];

#[derive(Clone)]
pub struct NdArrayObservationGroup {
    pub sources: Vec<u32>,
    pub frames: Vec<NdArrayFrameSnapshot>,
}

struct Received {
    frame: NdArrayFrameSnapshot,
    at: Instant,
}

#[derive(Default)]
pub(super) struct ObservationGroups {
    members: HashMap<String, Vec<u32>>,
    history: HashMap<u32, VecDeque<Received>>,
    pub(super) published: HashMap<String, NdArrayObservationGroup>,
    pub(super) invalidated: HashSet<String>,
}

impl ObservationGroups {
    pub(super) fn configure(&mut self, desired: &DesiredSampleObservations) {
        let mut views: HashMap<&str, [Option<u32>; 5]> = HashMap::new();
        let mut malformed = HashSet::new();
        for ((kind, source), subscribers) in desired {
            if *kind != ObservationKind::NdArray {
                continue;
            }
            for subscriber in subscribers {
                let slots = views.entry(&subscriber.view_id).or_default();
                if let Some(index) = ROLES.iter().position(|role| *role == subscriber.binding) {
                    if slots[index].replace(*source).is_some() {
                        malformed.insert(subscriber.view_id.as_str());
                    }
                } else {
                    malformed.insert(subscriber.view_id.as_str());
                }
            }
        }
        let members: HashMap<_, _> = views
            .into_iter()
            .filter_map(|(view, slots)| {
                if malformed.contains(view) {
                    return None;
                }
                let roles = ndarray_observation_group_roles(
                    ROLES
                        .iter()
                        .copied()
                        .zip(slots)
                        .filter_map(|(role, source)| source.map(|_| role)),
                )?;
                let sources = roles
                    .iter()
                    .map(|role| {
                        slots[ROLES
                            .iter()
                            .position(|candidate| candidate == role)
                            .unwrap()]
                        .unwrap()
                    })
                    .collect::<Vec<_>>();
                (sources.iter().collect::<HashSet<_>>().len() == sources.len())
                    .then(|| (view.to_owned(), sources))
            })
            .collect();
        if members == self.members {
            return;
        }
        // Preserve independent views when another view is opened or rebound.
        // Only unchanged groups may carry their historical samples forward.
        let unchanged: HashSet<_> = members
            .iter()
            .filter(|(view, sources)| self.members.get(*view) == Some(*sources))
            .map(|(view, _)| view.clone())
            .collect();
        let retained_sources: HashSet<_> = unchanged
            .iter()
            .flat_map(|view| members[view].iter().copied())
            .collect();
        self.history
            .retain(|source, _| retained_sources.contains(source));
        self.published.retain(|view, _| unchanged.contains(view));
        self.invalidated.extend(
            self.members
                .keys()
                .chain(members.keys())
                .filter(|view| !unchanged.contains(*view))
                .cloned(),
        );
        self.members = members;
    }

    pub(super) fn contains(&self, source: u32) -> bool {
        self.members
            .values()
            .any(|members| members.contains(&source))
    }
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    pub(super) fn has_ready_group(&self, ready: impl Fn(u32) -> bool) -> bool {
        self.members
            .values()
            .any(|members| members.iter().all(|source| ready(*source)))
    }

    pub(super) fn latest(&self) -> impl Iterator<Item = (u32, NdArrayFrameSnapshot)> + '_ {
        self.history.iter().filter_map(|(source, history)| {
            history.back().map(|sample| (*source, sample.frame.clone()))
        })
    }

    pub(super) fn invalidate_source(&mut self, source: u32) {
        for (view, members) in &self.members {
            if members.contains(&source) {
                for member in members {
                    self.history.remove(member);
                }
                self.published.remove(view);
                self.invalidated.insert(view.clone());
            }
        }
    }

    pub(super) fn receive(&mut self, source: u32, frame: &NdArrayFrameSnapshot, now: Instant) {
        if !self.contains(source) {
            return;
        }
        if frame.bytes.len() > MAX_MEMBER_BYTES {
            self.invalidate_source(source);
            return;
        }
        let Some(header) = frame.header.filter(usable) else {
            self.invalidate_source(source);
            return;
        };
        if let Some(previous) = self.history.get(&source).and_then(|history| history.back()) {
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
                self.invalidate_source(source);
            } else if same_frame(old.header.unwrap(), header) {
                return;
            }
        }
        // Retain the budgeted immutable payload; history and consumers share it.
        let owned = frame.clone();
        let history = self
            .history
            .entry(source)
            .or_insert_with(|| VecDeque::with_capacity(HISTORY));
        if history.len() == HISTORY {
            history.pop_front();
        }
        history.push_back(Received {
            frame: owned,
            at: now,
        });
    }

    pub(super) fn publish(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for (view, members) in &self.members {
            let Some(pixels) = self.history.get(&members[0]) else {
                continue;
            };
            let candidate = pixels.iter().rev().find_map(|pixel| {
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
            let Some(frames) = candidate else {
                continue;
            };
            if self
                .published
                .get(view)
                .is_some_and(|previous| previous.frames[0].header == frames[0].header)
            {
                continue;
            }
            self.published.insert(
                view.clone(),
                NdArrayObservationGroup {
                    sources: members.clone(),
                    frames,
                },
            );
            changed = true;
        }
        changed
    }
}

// DISCONT reports a gap before this complete frame, not corrupt contents.
// Frame association still requires an exact sequence and timestamp match.
fn usable(header: &SampleHeader) -> bool {
    !header.corrupted && header.timestamp_nanoseconds.is_some()
}
fn same_frame(a: SampleHeader, b: SampleHeader) -> bool {
    a.sequence == b.sequence && a.timestamp_nanoseconds == b.timestamp_nanoseconds
}

#[cfg(test)]
mod tests {
    use super::super::capture::SampleBufferPool;
    use super::*;
    use pipewire::spa::param::format::{ElementType, NdArrayLayout};
    use pipewireao_gui::client::ObservationId;

    fn desired(count: usize) -> DesiredSampleObservations {
        let roles = match count {
            2 => &[ViewBinding::Source, ViewBinding::Flux][..],
            3 => &pipewireao_gui::client::SHACK_HARTMANN_PRODUCT_ROLES,
            _ => &ROLES[..count],
        };
        roles
            .iter()
            .copied()
            .enumerate()
            .map(|(index, role)| {
                (
                    (ObservationKind::NdArray, index as u32),
                    HashSet::from([ObservationId::new("wfs", role)]),
                )
            })
            .collect()
    }
    fn configured_members(count: usize) -> ObservationGroups {
        let mut groups = ObservationGroups::default();
        groups.configure(&desired(count));
        groups.invalidated.clear();
        groups
    }
    fn configured() -> ObservationGroups {
        configured_members(4)
    }
    fn frame(source: u32, sequence: u64) -> NdArrayFrameSnapshot {
        NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            node_id: source,
            sample_revision: sequence,
            header: Some(SampleHeader {
                sequence,
                timestamp_nanoseconds: Some(sequence as i64 * 100),
                flags: 0,
                offset: 0,
                corrupted: false,
                discontinuity: false,
            }),
            rows: 1,
            columns: 1,
            native_shape: vec![1],
            native_rank: 1,
            element_type: ElementType::U16Le,
            layout: NdArrayLayout::RowMajor,
            schema: "test/sample/1".into(),
            bytes: Arc::new(ReusableBytes {
                bytes: vec![sequence as u8, source as u8].into(),
                pool: None,
            }),
        }
    }
    #[test]
    fn generic_publication_does_not_require_a_capture_on_the_display_tick() {
        let now = Instant::now();
        let mut samples = super::super::capture::LatestSamples::default();
        samples.groups = configured();
        samples.set_ndarray_interests([(0, 1), (1, 1), (2, 1), (3, 1)].into());
        // Deliberately incomplete group: generic pixels must still advance.
        samples.groups.receive(0, &frame(0, 7), now);
        assert!(samples.publish_groups(now + Duration::from_millis(3)));
        assert_eq!(samples.ndarray_frame(0).unwrap().sample_revision, 7);
        assert!(samples.groups.published.is_empty());
        assert!(!samples.publish_groups(now + Duration::from_millis(33)));
        samples.groups.receive(0, &frame(0, 8), now);
        assert!(samples.publish_groups(now + Duration::from_millis(35)));
        assert_eq!(samples.ndarray_frame(0).unwrap().sample_revision, 8);
    }

    #[test]
    fn collection_requires_a_complete_ready_group_and_stops_on_member_removal() {
        let mut groups = configured();
        assert!(groups.has_ready_group(|_| true));
        for missing in 0..4 {
            assert!(!groups.has_ready_group(|source| source != missing));
        }
        let desired = HashMap::from([(
            (ObservationKind::NdArray, 0),
            HashSet::from([ObservationId::new("wfs", ViewBinding::Source)]),
        )]);
        groups.configure(&desired);
        assert!(groups.is_empty());
        assert!(!groups.has_ready_group(|_| true));
        assert!(!groups.contains(0));
    }

    #[test]
    fn changing_another_view_preserves_the_existing_group_and_shared_history() {
        let now = Instant::now();
        let mut groups = configured();
        for source in 0..4 {
            groups.receive(source, &frame(source, 7), now);
        }
        assert!(groups.publish(now));
        let mut desired: DesiredSampleObservations = ROLES[..4]
            .iter()
            .copied()
            .enumerate()
            .map(|(i, role)| {
                (
                    (ObservationKind::NdArray, i as u32),
                    HashSet::from([ObservationId::new("wfs", role)]),
                )
            })
            .collect();
        for (source, role) in ROLES[..4].iter().copied().enumerate() {
            desired
                .get_mut(&(ObservationKind::NdArray, source as u32))
                .unwrap()
                .insert(ObservationId::new("other", role));
        }
        groups.configure(&desired);
        assert_eq!(
            groups.published["wfs"].frames[0].header.unwrap().sequence,
            7
        );
        assert!(!groups.invalidated.contains("wfs"));
        assert!(groups.invalidated.contains("other"));
        assert!(groups.publish(now));
        assert_eq!(
            groups.published["other"].frames[0].header.unwrap().sequence,
            7
        );
        groups.invalidated.clear();
        for subscribers in desired.values_mut() {
            subscribers.retain(|id| id.view_id != "other");
        }
        groups.configure(&desired);
        assert!(groups.published.contains_key("wfs"));
        assert!(!groups.published.contains_key("other"));
        assert_eq!(groups.history.len(), 4);
        assert_eq!(groups.invalidated, HashSet::from(["other".to_owned()]));
    }

    #[test]
    fn independent_decimation_cannot_match_but_collection_between_display_ticks_can() {
        let now = Instant::now();
        let mut sparse = configured();
        for round in 1..=20 {
            sparse.receive(0, &frame(0, 8 * round + 1), now);
            for member in 1..4 {
                sparse.receive(member, &frame(member, 8 * round), now);
            }
            assert!(!sparse.publish(now));
        }
        let mut collected = configured();
        for sequence in 1..=250 {
            collected.receive(0, &frame(0, sequence), now);
            if sequence > 1 {
                for member in 1..4 {
                    collected.receive(member, &frame(member, sequence - 1), now);
                }
            }
            if sequence.is_multiple_of(8) {
                assert!(collected.publish(now));
                let group = &collected.published["wfs"];
                assert!(group.frames.iter().all(|sample| sample.header == Some(frame(0, sequence-1).header.unwrap())));
                assert_eq!(group.frames[0].bytes[0], (sequence - 1) as u8);
            }
        }
        assert!(
            collected
                .history
                .values()
                .all(|history| history.len() <= HISTORY)
        );
    }
    #[test]
    fn publication_requires_all_members_and_exact_timestamp_with_shared_owned_payloads() {
        let now = Instant::now();
        let mut groups = configured();
        for source in 0..4 {
            let pool = SampleBufferPool::new(2).unwrap();
            let mut sample = frame(source, 7);
            sample.bytes = Arc::new(ReusableBytes {
                bytes: pool.acquire().unwrap(),
                pool: Some(Arc::clone(&pool)),
            });
            groups.receive(source, &sample, now);
            assert!(Arc::ptr_eq(
                &groups.history[&source].back().unwrap().frame.bytes,
                &sample.bytes
            ));
            drop(sample);
            assert_eq!(
                pool.available.len(),
                super::super::capture::SAMPLE_BUFFER_COUNT - 1
            );
            assert_eq!(groups.publish(now), source == 3);
        }
        for source in 0..4 {
            groups.receive(source, &frame(source, 8), now);
        }
        let mut wrong = frame(3, 9);
        wrong.header.as_mut().unwrap().timestamp_nanoseconds = Some(901);
        for source in 0..3 {
            groups.receive(source, &frame(source, 9), now);
        }
        groups.receive(3, &wrong, now);
        assert!(groups.publish(now));
        assert_eq!(
            groups.published["wfs"].frames[0].header.unwrap().sequence,
            8
        );
        groups.receive(3, &frame(3, 9), now);
        assert!(groups.publish(now));
        assert_eq!(
            groups.published["wfs"].frames[0].header.unwrap().sequence,
            9
        );
    }
    #[test]
    fn reset_corruption_expiry_and_membership_changes_do_not_fuse_epochs() {
        let now = Instant::now();
        let mut groups = configured();
        for source in 0..4 {
            groups.receive(source, &frame(source, 7), now);
        }
        assert!(groups.publish(now));
        groups.receive(0, &frame(0, 1), now);
        assert!(groups.published.is_empty());
        assert!(!groups.publish(now));
        for source in 1..4 {
            groups.receive(source, &frame(source, 1), now);
        }
        assert!(!groups.publish(now + MAX_AGE + Duration::from_nanos(1)));
        assert!(groups.publish(now + MAX_AGE));
        let mut sample = frame(1, 2);
        sample.header.as_mut().unwrap().corrupted = true;
        groups.receive(1, &sample, now);
        assert!(groups.published.is_empty());
        assert!(groups.history.is_empty());
        groups.configure(&HashMap::new());
        assert!(groups.is_empty());
        assert!(!groups.contains(0));
        assert!(groups.published.is_empty());
    }
    #[test]
    fn discontinuous_frames_keep_exact_cohorts_including_a_lagging_summary() {
        let now = Instant::now();
        for count in 2..=5 {
            for member in 0..count {
                let mut groups = configured_members(count);
                for sequence in [7, 9] {
                    for source in 0..count as u32 {
                        let mut sample = frame(source, sequence);
                        if source == member as u32 {
                            sample.header.as_mut().unwrap().discontinuity = true;
                        }
                        groups.receive(source, &sample, now);
                        assert_eq!(groups.publish(now), source == count as u32 - 1);
                    }
                    assert_eq!(
                        groups.published["wfs"].frames[0].header.unwrap().sequence,
                        sequence
                    );
                }
            }
        }
        let mut groups = configured_members(5);
        for source in 0..4 {
            groups.receive(source, &frame(source, 7), now);
            groups.receive(source, &frame(source, 9), now);
        }
        let mut summary = frame(4, 7);
        summary.header.as_mut().unwrap().discontinuity = true;
        summary.header.as_mut().unwrap().timestamp_nanoseconds = Some(-1);
        groups.receive(4, &summary, now);
        assert!(!groups.publish(now));
        summary.header.as_mut().unwrap().timestamp_nanoseconds =
            frame(4, 7).header.unwrap().timestamp_nanoseconds;
        groups.receive(4, &summary, now);
        assert!(groups.publish(now));
        assert!(
            groups.published["wfs"]
                .frames
                .iter()
                .all(|sample| sample.header.unwrap().sequence == 7)
        );
    }

    #[test]
    fn optional_summary_requires_five_exact_members_with_shared_owned_payloads() {
        let now = Instant::now();
        let mut groups = configured_members(5);
        for source in 0..5 {
            let pool = SampleBufferPool::new(2).unwrap();
            assert!(!groups.has_ready_group(|member| member != source));
            let mut sample = frame(source, 7);
            sample.bytes = Arc::new(ReusableBytes {
                bytes: pool.acquire().unwrap(),
                pool: Some(Arc::clone(&pool)),
            });
            groups.receive(source, &sample, now);
            assert!(Arc::ptr_eq(
                &groups.history[&source].back().unwrap().frame.bytes,
                &sample.bytes
            ));
            drop(sample);
            assert_eq!(
                pool.available.len(),
                super::super::capture::SAMPLE_BUFFER_COUNT - 1
            );
            assert_eq!(groups.publish(now), source == 4);
        }
        assert_eq!(groups.published["wfs"].frames.len(), 5);
        assert_eq!(groups.published["wfs"].sources, vec![0, 1, 2, 3, 4]);
        groups.configure(&desired(4));
        assert!(groups.published.is_empty());
        assert!(groups.history.is_empty());
        assert!(!groups.contains(4));
        assert!(groups.invalidated.contains("wfs"));
    }

    #[test]
    fn malformed_roles_or_duplicate_sources_cannot_configure_a_cohort() {
        for count in 2..=5 {
            for failure in 0..4 {
                let mut desired = desired(count);
                match failure {
                    0 => {
                        desired.remove(&(ObservationKind::NdArray, if count == 2 { 1 } else { 2 }));
                    }
                    1 => {
                        desired
                            .get_mut(&(ObservationKind::NdArray, 0))
                            .unwrap()
                            .insert(ObservationId::new("wfs", ViewBinding::Flux));
                    }
                    2 => {
                        desired.insert(
                            (ObservationKind::NdArray, 8),
                            HashSet::from([ObservationId::new("wfs", ViewBinding::Layout)]),
                        );
                    }
                    _ => {
                        desired.remove(&(ObservationKind::NdArray, if count == 2 { 1 } else { 2 }));
                        desired
                            .get_mut(&(ObservationKind::NdArray, 0))
                            .unwrap()
                            .insert(ObservationId::new("wfs", ViewBinding::Flux));
                    }
                }
                let mut groups = ObservationGroups::default();
                groups.configure(&desired);
                assert!(groups.is_empty(), "count {count}, failure {failure}");
            }
        }
    }

    #[test]
    fn supported_member_history_never_crosses_schema_reset_or_source_boundaries() {
        let now = Instant::now();
        for count in 2..=5 {
            for member in 0..count {
                for failure in 0..6 {
                    let mut groups = configured_members(count);
                    for source in 0..count as u32 {
                        groups.receive(source, &frame(source, 7), now);
                    }
                    assert!(groups.publish(now));
                    let mut boundary = frame(member as u32, 8);
                    match failure {
                        0 => {
                            boundary.schema = "replacement/schema".into();
                            groups.receive(member as u32, &boundary, now);
                        }
                        1 => {
                            boundary.header.as_mut().unwrap().sequence = 1;
                            groups.receive(member as u32, &boundary, now);
                        }
                        2 => {
                            boundary.header.as_mut().unwrap().corrupted = true;
                            groups.receive(member as u32, &boundary, now);
                        }
                        3 => {
                            groups.invalidate_source(member as u32);
                        }
                        4 => {
                            boundary.native_shape = vec![2, 1, 1];
                            groups.receive(member as u32, &boundary, now);
                        }
                        _ => {
                            let mut desired = desired(count);
                            let roles = desired
                                .remove(&(ObservationKind::NdArray, member as u32))
                                .unwrap();
                            desired.insert((ObservationKind::NdArray, 99), roles);
                            groups.configure(&desired);
                        }
                    }
                    assert!(
                        groups.published.is_empty(),
                        "count {count}, member {member}, failure {failure}"
                    );
                    assert!(!groups.publish(now));
                }
            }
        }
    }

    #[test]
    fn summary_header_timestamp_mismatch_and_stale_history_cannot_publish() {
        let now = Instant::now();
        let mut groups = configured_members(5);
        for source in 0..4 {
            groups.receive(source, &frame(source, 7), now);
        }
        let mut summary = frame(4, 7);
        summary.header.as_mut().unwrap().timestamp_nanoseconds = Some(701);
        groups.receive(4, &summary, now);
        assert!(!groups.publish(now));
        groups.receive(4, &frame(4, 7), now);
        assert!(!groups.publish(now + MAX_AGE + Duration::from_nanos(1)));
        assert!(groups.publish(now + MAX_AGE));
    }
}
