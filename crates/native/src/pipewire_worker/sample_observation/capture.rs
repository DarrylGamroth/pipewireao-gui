use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering},
    },
    time::Duration,
};

use crossbeam_queue::ArrayQueue;
use pipewire::spa;
use pipewireao_gui::client::{
    NdArraySelection, ObservationHistory, ObservationId, ObservationKind,
};

pub(super) use super::pool::*;

pub(super) const OBSERVATION_RETRY_DELAY: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoPixelFormat {
    Gray8,
    Gray16Le,
}

#[derive(Clone, Debug)]
pub struct VideoFrameSnapshot {
    pub metadata_records: Vec<pipewireao_gui::client::SampleMetadataRecord>,
    pub trigger_classification: Option<pipewireao_gui::operator_view::TriggerClassification>,
    pub optical_classification: Option<pipewireao_gui::operator_view::OpticalClassification>,
    pub acquisition: Option<pipewireao_gui::client::SampleAcquisition>,
    #[cfg(any(test, feature = "test-support"))]
    pub node_id: u32,
    pub sample_revision: u64,
    pub header: Option<pipewireao_gui::client::SampleHeader>,
    pub width: u32,
    pub height: u32,
    pub format: VideoPixelFormat,
    pub pixels: Arc<ReusableBytes>,
}

#[derive(Clone, Debug)]
pub struct NdArrayFrameSnapshot {
    pub metadata_records: Vec<pipewireao_gui::client::SampleMetadataRecord>,
    pub trigger_classification: Option<pipewireao_gui::operator_view::TriggerClassification>,
    pub optical_classification: Option<pipewireao_gui::operator_view::OpticalClassification>,
    pub acquisition: Option<pipewireao_gui::client::SampleAcquisition>,
    #[cfg(any(test, feature = "test-support"))]
    pub node_id: u32,
    pub sample_revision: u64,
    pub header: Option<pipewireao_gui::client::SampleHeader>,
    pub native_shape: Vec<u32>,
    pub native_rank: u32,
    pub rows: u32,
    pub columns: u32,
    pub element_type: spa::param::format::ElementType,
    pub layout: spa::param::format::NdArrayLayout,
    pub schema: String,
    pub bytes: Arc<ReusableBytes>,
}

impl NdArrayFrameSnapshot {
    pub(super) fn telemetry(&self) -> bool {
        ObservationHistory::eligible_header(self.header)
            && ObservationHistory::eligible_layout(
                self.native_rank,
                self.rows,
                self.columns,
                self.bytes.len(),
                &self.schema,
            )
    }

    fn follows(&self, prior: &Self) -> bool {
        self.schema == prior.schema
            && self.native_shape == prior.native_shape
            && self.element_type == prior.element_type
            && self.layout == prior.layout
            && self.bytes.len() == prior.bytes.len()
            && self.header.zip(prior.header).is_some_and(|(h, p)| {
                h.sequence > p.sequence && h.timestamp_nanoseconds > p.timestamp_nanoseconds
            })
            && match (self.acquisition, prior.acquisition) {
                (Some(a), Some(b)) => a.same_epoch(b),
                (None, None) => true,
                _ => false,
            }
    }

    pub fn trigger_state(&self) -> Option<pipewireao_gui::operator_view::TriggerState> {
        self.trigger_classification
            .and_then(|fact| fact.trigger_state())
    }
}

pub(in crate::pipewire_worker) struct LatestSamples {
    sample_byte_limit: usize,
    ndarray_interests: HashMap<u32, u16>,
    video_frames: HashMap<u32, VideoFrameSnapshot>,
    ndarray_frames: HashMap<u32, NdArrayFrameSnapshot>,
    // An entry marks an unpolled live sample. Only superseded samples
    // need copying and these never retain a callback buffer.
    pending_history: HashMap<u32, Vec<u8>>,
    ndarray_pair_frames: HashMap<
        (
            u32,
            Option<pipewireao_gui::operator_view::OpticalClassification>,
            Option<pipewireao_gui::operator_view::TriggerState>,
        ),
        NdArrayFrameSnapshot,
    >,
    ndarray_optical_frames:
        HashMap<(u32, pipewireao_gui::operator_view::OpticalClassification), NdArrayFrameSnapshot>,
    ndarray_trigger_frames:
        HashMap<(u32, pipewireao_gui::operator_view::TriggerState), NdArrayFrameSnapshot>,
    revisions: HashMap<SampleKey, u64>,
    invalidations: HashMap<SampleKey, SampleInvalidation>,
    pub(super) groups: super::groups::ObservationGroups,
}

impl Default for LatestSamples {
    fn default() -> Self {
        Self {
            sample_byte_limit: MAX_SAMPLE_BYTE_COUNT,
            ndarray_interests: HashMap::new(),
            video_frames: HashMap::new(),
            ndarray_frames: HashMap::new(),
            pending_history: HashMap::new(),
            ndarray_pair_frames: HashMap::new(),
            ndarray_optical_frames: HashMap::new(),
            ndarray_trigger_frames: HashMap::new(),
            revisions: HashMap::new(),
            invalidations: HashMap::new(),
            groups: Default::default(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SampleInvalidation {
    AcquisitionBoundary,
    Retired(Option<String>),
}

#[derive(Clone)]
pub struct SamplePollSnapshot {
    pub video_frames: HashMap<u32, VideoFrameSnapshot>,
    pub ndarray_frames: HashMap<u32, NdArrayFrameSnapshot>,
    pub ndarray_history: HashMap<u32, Arc<Vec<u8>>>,
    pub ndarray_pair_frames: HashMap<
        (
            u32,
            Option<pipewireao_gui::operator_view::OpticalClassification>,
            Option<pipewireao_gui::operator_view::TriggerState>,
        ),
        NdArrayFrameSnapshot,
    >,
    pub ndarray_optical_frames:
        HashMap<(u32, pipewireao_gui::operator_view::OpticalClassification), NdArrayFrameSnapshot>,
    pub ndarray_trigger_frames:
        HashMap<(u32, pipewireao_gui::operator_view::TriggerState), NdArrayFrameSnapshot>,
    pub invalidations: Vec<(SampleKey, SampleInvalidation)>,
    pub ndarray_groups: HashMap<String, super::groups::NdArrayObservationGroup>,
    pub invalidated_groups: Vec<String>,
}

impl SamplePollSnapshot {
    pub fn ndarray_frame_selected(
        &self,
        node_id: u32,
        selection: NdArraySelection,
    ) -> Option<&NdArrayFrameSnapshot> {
        if selection.mask_bit() == 0 {
            return None;
        }
        match (selection.optical_classification, selection.trigger_state) {
            (None, None) => self.ndarray_frames.get(&node_id),
            (None, Some(trigger)) => self.ndarray_trigger_frames.get(&(node_id, trigger)),
            (Some(optical), None) => self.ndarray_optical_frames.get(&(node_id, optical)),
            (Some(optical), Some(trigger)) => {
                self.ndarray_pair_frames
                    .get(&(node_id, Some(optical), Some(trigger)))
            }
        }
    }
}

impl LatestSamples {
    pub(super) fn ndarray_interest(&self, node_id: u32) -> u16 {
        self.ndarray_interests.get(&node_id).copied().unwrap_or(0)
    }

    pub(super) fn set_ndarray_interests(&mut self, interests: HashMap<u32, u16>) {
        self.ndarray_interests = interests;
        let requested = |source, selection: NdArraySelection| {
            self.ndarray_interests.get(&source).copied().unwrap_or(0) & selection.mask_bit() != 0
        };
        self.ndarray_frames
            .retain(|source, _| requested(*source, NdArraySelection::default()));
        self.pending_history
            .retain(|source, _| self.ndarray_frames.contains_key(source));
        self.ndarray_trigger_frames.retain(|(source, trigger), _| {
            requested(
                *source,
                NdArraySelection {
                    optical_classification: None,
                    trigger_state: Some(*trigger),
                },
            )
        });
        self.ndarray_optical_frames.retain(|(source, optical), _| {
            requested(
                *source,
                NdArraySelection {
                    optical_classification: Some(*optical),
                    trigger_state: None,
                },
            )
        });
        self.ndarray_pair_frames
            .retain(|(source, optical, trigger), _| {
                requested(
                    *source,
                    NdArraySelection {
                        optical_classification: *optical,
                        trigger_state: *trigger,
                    },
                )
            });
    }

    pub(in crate::pipewire_worker) fn with_sample_byte_limit(
        byte_limit: usize,
    ) -> Result<Self, String> {
        validate_sample_byte_limit(byte_limit)?;
        Ok(Self {
            sample_byte_limit: byte_limit,
            ..Self::default()
        })
    }

    pub(super) fn sample_byte_limit(&self) -> usize {
        self.sample_byte_limit
    }

    pub(super) fn publish_groups(&mut self, now: std::time::Instant) -> bool {
        let mut changed = self.groups.publish(now);
        // Captures arrive between display ticks. Publish their latest owned
        // samples for generic consumers even without a callback on this tick.
        let latest = self.groups.latest().collect::<Vec<_>>();
        for (source, frame) in latest {
            changed |=
                self.last_revision(ObservationKind::NdArray, source) != frame.sample_revision;
            self.replace_ndarray_frame(source, frame);
        }
        changed
    }

    #[cfg(test)]
    pub(in crate::pipewire_worker) fn video_frame(
        &self,
        node_id: u32,
    ) -> Option<VideoFrameSnapshot> {
        self.video_frames.get(&node_id).cloned()
    }

    pub(super) fn replace_video_frame(&mut self, node_id: u32, frame: VideoFrameSnapshot) {
        self.revisions
            .insert((ObservationKind::Video, node_id), frame.sample_revision);
        self.video_frames.insert(node_id, frame);
    }

    #[cfg(test)]
    pub(in crate::pipewire_worker) fn ndarray_frame(
        &self,
        node_id: u32,
    ) -> Option<NdArrayFrameSnapshot> {
        self.ndarray_frames.get(&node_id).cloned()
    }

    pub(super) fn replace_ndarray_frame(&mut self, node_id: u32, frame: NdArrayFrameSnapshot) {
        self.revisions
            .insert((ObservationKind::NdArray, node_id), frame.sample_revision);
        let requested = self.ndarray_interest(node_id);
        let matching =
            NdArraySelection::matching_mask(frame.optical_classification, frame.trigger_state())
                & requested;
        if matching & 1 != 0 {
            let prior = self.ndarray_frames.insert(node_id, frame.clone());
            if !frame.telemetry() {
                self.pending_history.remove(&node_id);
            } else if prior
                .as_ref()
                .is_none_or(|p| p.sample_revision != frame.sample_revision)
            {
                use std::collections::hash_map::Entry;
                match self.pending_history.entry(node_id) {
                    Entry::Vacant(slot) => {
                        slot.insert(Vec::new());
                    }
                    Entry::Occupied(mut slot) => {
                        if let Some(prior) = prior
                            && frame.follows(&prior)
                        {
                            ObservationHistory::append_acquired(
                                slot.get_mut(),
                                prior.header.unwrap(),
                                prior.acquisition,
                                &prior.bytes,
                            );
                        } else {
                            slot.get_mut().clear();
                        }
                    }
                }
            }
        }
        if let Some(trigger) = frame.trigger_state()
            && matching
                & (NdArraySelection {
                    optical_classification: None,
                    trigger_state: Some(trigger),
                })
                .mask_bit()
                != 0
        {
            self.ndarray_trigger_frames
                .insert((node_id, trigger), frame.clone());
        }
        if let Some(optical) = frame.optical_classification {
            if matching
                & (NdArraySelection {
                    optical_classification: Some(optical),
                    trigger_state: None,
                })
                .mask_bit()
                != 0
            {
                self.ndarray_optical_frames
                    .insert((node_id, optical), frame.clone());
            }
            if let Some(trigger) = frame.trigger_state()
                && matching
                    & (NdArraySelection {
                        optical_classification: Some(optical),
                        trigger_state: Some(trigger),
                    })
                    .mask_bit()
                    != 0
            {
                self.ndarray_pair_frames
                    .insert((node_id, Some(optical), Some(trigger)), frame);
            }
        }
    }

    pub(super) fn last_revision(&self, kind: ObservationKind, node_id: u32) -> u64 {
        self.revisions.get(&(kind, node_id)).copied().unwrap_or(0)
    }

    pub(in crate::pipewire_worker) fn poll_snapshot(&mut self) -> SamplePollSnapshot {
        SamplePollSnapshot {
            video_frames: self.video_frames.clone(),
            ndarray_frames: self.ndarray_frames.clone(),
            ndarray_history: self
                .pending_history
                .drain()
                .filter(|(_, bytes)| !bytes.is_empty())
                .map(|(id, bytes)| (id, Arc::new(bytes)))
                .collect(),
            ndarray_pair_frames: self.ndarray_pair_frames.clone(),
            ndarray_optical_frames: self.ndarray_optical_frames.clone(),
            ndarray_trigger_frames: self.ndarray_trigger_frames.clone(),
            invalidations: self.invalidations.drain().collect(),
            ndarray_groups: self.groups.published.clone(),
            invalidated_groups: self.groups.invalidated.drain().collect(),
        }
    }

    pub(super) fn has_invalidations(&self) -> bool {
        !self.invalidations.is_empty() || !self.groups.invalidated.is_empty()
    }

    pub(super) fn retire_frame(
        &mut self,
        kind: ObservationKind,
        node_id: u32,
        diagnostic: Option<String>,
    ) {
        self.remove_frame(kind, node_id);
        self.invalidations
            .insert((kind, node_id), SampleInvalidation::Retired(diagnostic));
    }

    pub(super) fn retire_acquisition_boundary(&mut self, node_id: u32) {
        self.remove_frame(ObservationKind::NdArray, node_id);
        // A negotiation boundary must never erase a pending stream retirement
        // or failure, even when both arrive before the consumer's next poll.
        self.invalidations
            .entry((ObservationKind::NdArray, node_id))
            .or_insert(SampleInvalidation::AcquisitionBoundary);
    }

    pub(super) fn remove_frame(&mut self, kind: ObservationKind, node_id: u32) {
        if kind == ObservationKind::NdArray {
            self.groups.invalidate_source(node_id);
        }
        match kind {
            ObservationKind::Video => {
                self.video_frames.remove(&node_id);
            }
            ObservationKind::NdArray => {
                self.ndarray_frames.remove(&node_id);
                self.pending_history.remove(&node_id);
                self.ndarray_pair_frames
                    .retain(|(id, _, _), _| *id != node_id);
                self.ndarray_optical_frames
                    .retain(|(id, _), _| *id != node_id);
                self.ndarray_trigger_frames
                    .retain(|(id, _), _| *id != node_id);
            }
        }
    }

    pub(super) fn remove_source_frames(&mut self, node_id: u32) {
        self.groups.invalidate_source(node_id);
        self.video_frames.remove(&node_id);
        self.ndarray_frames.remove(&node_id);
        self.pending_history.remove(&node_id);
        self.ndarray_pair_frames
            .retain(|(id, _, _), _| *id != node_id);
        self.ndarray_optical_frames
            .retain(|(id, _), _| *id != node_id);
        self.ndarray_trigger_frames
            .retain(|(id, _), _| *id != node_id);
        self.ndarray_interests.remove(&node_id);
        self.revisions.retain(|(_, id), _| *id != node_id);
        self.invalidations.retain(|(_, id), _| *id != node_id);
    }

    pub(in crate::pipewire_worker) fn clear(&mut self) {
        self.ndarray_interests.clear();
        self.video_frames.clear();
        self.ndarray_frames.clear();
        self.pending_history.clear();
        self.ndarray_pair_frames.clear();
        self.ndarray_optical_frames.clear();
        self.ndarray_trigger_frames.clear();
        self.revisions.clear();
        self.invalidations.clear();
        self.groups = Default::default();
    }
}

pub(super) struct CapturedVideoFrame {
    pub(crate) metadata_records: super::metadata::CapturedMetadata,
    pub(super) trigger_classification: Option<pipewireao_gui::operator_view::TriggerClassification>,
    pub(super) optical_classification: Option<pipewireao_gui::operator_view::OpticalClassification>,
    pub(super) acquisition: Option<pipewireao_gui::client::SampleAcquisition>,
    pub(super) sample_revision: u64,
    pub(super) header: Option<pipewireao_gui::client::SampleHeader>,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) format: VideoPixelFormat,
    pub(super) pixels: SampleBytes,
    pub(super) pool: Arc<SampleBufferPool>,
}

pub(super) struct CapturedNdArrayFrame {
    pub(crate) metadata_records: super::metadata::CapturedMetadata,
    pub(super) trigger_classification: Option<pipewireao_gui::operator_view::TriggerClassification>,
    pub(super) optical_classification: Option<pipewireao_gui::operator_view::OpticalClassification>,
    pub(crate) acquisition: Option<pipewireao_gui::client::SampleAcquisition>,
    pub(super) sample_revision: u64,
    pub(super) header: Option<pipewireao_gui::client::SampleHeader>,
    pub(super) format: Arc<NdArrayCaptureFormat>,
    pub(super) bytes: SampleBytes,
    pub(super) pool: Arc<SampleBufferPool>,
}

pub(super) struct NdArrayCaptureFormat {
    pub(super) native: spa::param::format::NdArrayFormat<Vec<u32>>,
    // Last two native dimensions form the display matrix; vectors use one row.
    // The complete shape remains authoritative in the owned snapshot and wire.
    pub(super) display_shape: [u32; 2],
    pub(super) schema: String,
}

pub(super) enum CapturedSample {
    AcquisitionBoundary,
    Video(CapturedVideoFrame),
    NdArray(CapturedNdArrayFrame),
}

impl CapturedSample {
    pub(super) fn recycle(self) {
        match self {
            Self::AcquisitionBoundary => {}
            Self::Video(frame) => frame.pool.recycle(frame.pixels),
            Self::NdArray(frame) => frame.pool.recycle(frame.bytes),
        }
    }
}

pub(super) type SampleKey = (ObservationKind, u32);
pub(super) type DesiredSampleObservations = HashMap<SampleKey, HashSet<ObservationId>>;

pub(super) enum SampleFormat {
    None,
    Video(spa::param::video::VideoInfoRaw),
    NdArray(Arc<NdArrayCaptureFormat>),
}

pub(super) struct SampleCapture {
    pub(super) accepted_classes: u16,
    pub(super) selection_mask: Arc<AtomicU16>,
    pub(super) acquisition: Option<pipewireao_gui::client::SampleAcquisition>,
    pub(super) kind: ObservationKind,
    pub(super) sample_revision: u64,
    pub(super) format: SampleFormat,
    pub(super) diagnostic: Arc<Mutex<Option<String>>>,
    pub(super) stream_node_id: Arc<AtomicU32>,
    pub(super) streaming: Arc<AtomicBool>,
    pub(super) failed: Arc<AtomicBool>,
    pub(super) pool: Option<Arc<SampleBufferPool>>,
    pub(super) captured: Arc<ArrayQueue<CapturedSample>>,
    pub(super) accept_frame: Arc<AtomicBool>,
    pub(super) collect_group: Arc<AtomicBool>,
    pub(super) last_header: Option<pipewireao_gui::client::SampleHeader>,
}

pub(super) fn copy_chunk_rows(
    source: &[u8],
    offset: usize,
    chunk_size: usize,
    stride: usize,
    row_bytes: usize,
    rows: usize,
    destination: &mut [u8],
) -> Result<(), ()> {
    if source.is_empty() || stride < row_bytes {
        return Err(());
    }
    let required = stride
        .checked_mul(rows.saturating_sub(1))
        .and_then(|prefix| prefix.checked_add(row_bytes))
        .ok_or(())?;
    let packed = row_bytes.checked_mul(rows).ok_or(())?;
    if required > chunk_size || destination.len() != packed {
        return Err(());
    }
    let base = offset % source.len();
    for row in 0..rows {
        let logical = row.checked_mul(stride).ok_or(())?;
        let start = (base + logical % source.len()) % source.len();
        let destination = &mut destination[row * row_bytes..(row + 1) * row_bytes];
        let first = row_bytes.min(source.len() - start);
        destination[..first].copy_from_slice(&source[start..start + first]);
        if first < row_bytes {
            let remainder = row_bytes - first;
            if remainder > source.len() {
                return Err(());
            }
            destination[first..].copy_from_slice(&source[..remainder]);
        }
    }
    Ok(())
}

pub(super) fn video_stride(chunk_stride: i64, row_bytes: usize) -> Option<usize> {
    match chunk_stride {
        0 => Some(row_bytes),
        stride if stride > 0 => usize::try_from(stride).ok(),
        _ => None,
    }
}

pub(super) fn sample_format_matches(current: &SampleFormat, replacement: &SampleFormat) -> bool {
    match (current, replacement) {
        (SampleFormat::None, SampleFormat::None) => true,
        (SampleFormat::Video(current), SampleFormat::Video(replacement)) => {
            current.format() == replacement.format() && current.size() == replacement.size()
        }
        (SampleFormat::NdArray(current), SampleFormat::NdArray(replacement)) => {
            current.native == replacement.native && current.schema == replacement.schema
        }
        _ => false,
    }
}

pub(super) fn next_sample_revision(sample_revision: &mut u64) -> u64 {
    *sample_revision = sample_revision.wrapping_add(1);
    *sample_revision
}

pub(super) fn copy_chunk_bytes(
    source: &[u8],
    offset: usize,
    chunk_size: usize,
    destination: &mut [u8],
) -> Result<(), ()> {
    if source.is_empty() || destination.len() > chunk_size || destination.len() > source.len() {
        return Err(());
    }
    let start = offset % source.len();
    let first = destination.len().min(source.len() - start);
    destination[..first].copy_from_slice(&source[start..start + first]);
    if first < destination.len() {
        let remainder = destination.len() - first;
        destination[first..].copy_from_slice(&source[..remainder]);
    }
    Ok(())
}

pub(super) fn clear_sample_queues(capture: &mut SampleCapture) {
    capture.acquisition = None;
    capture.last_header = None;
    if let Some(pool) = capture.pool.take() {
        pool.retire();
    }
    while let Some(frame) = capture.captured.pop() {
        frame.recycle();
    }
}

pub(super) fn reject_sample_format(capture: &mut SampleCapture, error: String) {
    // A rejected non-null Format need not be preceded by a null Format event.
    // Stop interpreting buffers with the prior shape and retire the observation
    // through its existing failure path, including the published latest sample.
    capture.format = SampleFormat::None;
    clear_sample_queues(capture);
    capture.accept_frame.store(false, Ordering::Release);
    *capture
        .diagnostic
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error);
    capture.failed.store(true, Ordering::Release);
}

/// Update the source epoch even when display pacing declines a pixel copy.
pub(super) fn observe_acquisition(
    capture: &mut SampleCapture,
    acquisition: Option<pipewireao_gui::client::SampleAcquisition>,
) {
    let same_epoch = match (capture.acquisition, acquisition) {
        (Some(previous), Some(current)) => previous.same_epoch(current),
        (None, None) => true,
        _ => false,
    };
    if !same_epoch && capture.kind == ObservationKind::NdArray {
        capture.accepted_classes = 0;
        capture.last_header = None;
        while let Some(frame) = capture.captured.pop() {
            frame.recycle();
        }
        let _ = capture.captured.push(CapturedSample::AcquisitionBoundary);
    }
    capture.acquisition = acquisition;
}

/// Per-callback classes preserve optical content independently of electrical polarity.
pub(super) fn sample_class(
    trigger: Option<pipewireao_gui::operator_view::TriggerState>,
    optical: Option<pipewireao_gui::operator_view::OpticalClassification>,
) -> usize {
    use pipewireao_gui::operator_view::{OpticalClassification as O, TriggerState as T};
    let optical = match optical {
        Some(O::Fringed) => 1,
        Some(O::Unfringed) => 2,
        Some(O::Mixed | O::Absent) => 3,
        None => 0,
    };
    let trigger = match trigger {
        Some(T::Low) => 1,
        Some(T::High) => 2,
        None => 0,
    };
    optical * 3 + trigger
}

pub(super) fn keep_class_frame<T>(
    frames: &mut [Option<(u64, T)>; 12],
    order: u64,
    class: usize,
    frame: T,
) {
    frames[class] = Some((order, frame));
}

pub(super) fn take_class_frame<T>(frames: &mut [Option<(u64, T)>; 12]) -> Option<T> {
    let index = (0..frames.len())
        .filter(|i| frames[*i].is_some())
        .min_by_key(|i| frames[*i].as_ref().unwrap().0)?;
    frames[index].take().map(|(_, frame)| frame)
}

fn class_matching_mask(class: usize) -> u16 {
    use pipewireao_gui::operator_view::{OpticalClassification as O, TriggerState as T};
    let optical = match class / 3 {
        1 => Some(O::Fringed),
        2 => Some(O::Unfringed),
        _ => None,
    };
    let trigger = match class % 3 {
        1 => Some(T::Low),
        2 => Some(T::High),
        _ => None,
    };
    NdArraySelection::matching_mask(optical, trigger)
}

#[cfg(test)]
pub(super) fn admit_class_frame(capture: &mut SampleCapture, class: usize) -> bool {
    let requested = capture.selection_mask.load(Ordering::Acquire)
        | u16::from(capture.collect_group.load(Ordering::Acquire));
    admit_selected_frame(capture, requested & class_matching_mask(class))
}

pub(super) fn admit_selected_frame(capture: &mut SampleCapture, selectors: u16) -> bool {
    if capture.accept_frame.swap(false, Ordering::AcqRel) {
        capture.accepted_classes = 0;
    }
    if selectors & !capture.accepted_classes == 0 {
        return false;
    }
    capture.accepted_classes |= selectors;
    true
}

/// Assign each selector to its latest source image before admission pacing.
pub(super) fn class_request_masks<T>(frames: &[Option<(u64, T)>; 12], requested: u16) -> [u16; 12] {
    let mut masks = [0; 12];
    for selector in 0..9 {
        let bit = 1 << selector;
        if requested & bit == 0 {
            continue;
        }
        if let Some(class) = frames
            .iter()
            .enumerate()
            .filter(|(class, frame)| frame.is_some() && class_matching_mask(*class) & bit != 0)
            .max_by_key(|(_, frame)| frame.as_ref().unwrap().0)
            .map(|(class, _)| class)
        {
            masks[class] |= bit;
        }
    }
    masks
}

/// Keep the newest source image for each requested independent selector.
pub(super) fn retain_class_frames<T>(frames: &mut [Option<(u64, T)>; 12], requested: u16) {
    let masks = class_request_masks(frames, requested);
    for (frame, mask) in frames.iter_mut().zip(masks) {
        if mask == 0 {
            *frame = None;
        }
    }
}
