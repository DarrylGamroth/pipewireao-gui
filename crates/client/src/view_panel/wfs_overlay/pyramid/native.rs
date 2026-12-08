//! Owned Source/Flux pairs supplied by the observation-group owner.
use crate::{
    array_display::ScalarFrame,
    client::{
        ClientIntent, ClientSnapshot, ConnectionStatus, NdArrayElementType, NdArrayFrameSnapshot,
        NdArrayLayout, NdArrayObservationGroup, NodeIdentity, ObservationId, ObservationKind,
        ObservationState, SampleHeader, ViewBinding,
    },
    operator_view::{NativePyramidFlux, NativePyramidLayout},
};
use std::{sync::Arc, time::Duration};
use web_time::Instant;

const MAX_AGE: Duration = Duration::from_millis(66);
type PairIdentity = (NodeIdentity, u64, NodeIdentity, u64);
struct PupilFlux {
    pixels: Arc<NdArrayFrameSnapshot>,
    flux_revision: u64,
    values: [f64; 4],
    unmatched_since: Option<Instant>,
}

pub(in crate::view_panel::wfs_overlay) struct NativePyramidData {
    layout: NativePyramidLayout,
    binding: NativePyramidFlux,
    detector: Option<NodeIdentity>,
    source: Option<NodeIdentity>,
    last_pair: Option<PairIdentity>,
    pair: Option<PupilFlux>,
    latest_flux: Option<[f64; 4]>,
}

impl NativePyramidData {
    pub(in crate::view_panel::wfs_overlay) fn new(
        layout: NativePyramidLayout,
        binding: NativePyramidFlux,
    ) -> Self {
        Self {
            layout,
            binding,
            detector: None,
            source: None,
            last_pair: None,
            pair: None,
            latest_flux: None,
        }
    }
    pub(in crate::view_panel::wfs_overlay) fn update(
        &mut self,
        snapshot: &ClientSnapshot,
        view_id: &str,
        detector: Option<NodeIdentity>,
    ) {
        self.update_at(snapshot, view_id, detector, Instant::now());
    }
    fn update_at(
        &mut self,
        snapshot: &ClientSnapshot,
        view_id: &str,
        detector: Option<NodeIdentity>,
        now: Instant,
    ) {
        self.detector = detector;
        self.source = snapshot
            .resolve_ndarray_source(&self.binding.source)
            .and_then(|node| node.identity);
        self.latest_flux = None;
        let decoded = (|| {
            if snapshot.connection_status != ConnectionStatus::Connected
                || !snapshot.uses_ndarray_observation_group(view_id)
            {
                return None;
            }
            let detector = self.detector?;
            if snapshot.connection_generation != Some(detector.connection_generation) {
                return None;
            }
            let source = self.source?;
            if source == detector || source.connection_generation != detector.connection_generation
            {
                return None;
            }
            for (role, identity) in [(ViewBinding::Source, detector), (ViewBinding::Flux, source)] {
                if !snapshot
                    .nodes
                    .iter()
                    .any(|node| node.identity == Some(identity))
                    || !snapshot
                        .observation(&ObservationId::new(view_id, role), ObservationKind::NdArray)
                        .is_some_and(|observation| {
                            observation.source == identity
                                && observation.state == ObservationState::Established
                        })
                {
                    return None;
                }
            }
            // The summary reports the latest owner measurement. Pixel hover
            // still requires the detector and flux to share a Header.
            self.latest_flux = snapshot
                .ndarray_frame(source)
                .filter(|frame| frame.source == source)
                .and_then(|frame| decode_flux(frame, &self.binding.expected_schema));
            let group = snapshot.ndarray_observation_group(view_id)?;
            let [pixels, flux] = group.frames.as_slice() else {
                return None;
            };
            if pixels.source != detector
                || flux.source != source
                || pixels.layout != NdArrayLayout::RowMajor
                || !self.compatible(pixels)
            {
                return None;
            }
            let header = pixels.header.filter(usable)?;
            if !flux
                .header
                .is_some_and(|other| usable(&other) && same_frame(header, other))
            {
                return None;
            }
            let values = decode_flux(flux, &self.binding.expected_schema)?;
            // A newly corrupt, reconfigured or reset standalone sample is a
            // boundary even if the snapshot still contains an older group.
            for (identity, member) in [(detector, pixels), (source, flux)] {
                if let Some(latest) = snapshot.ndarray_frame(identity) {
                    let latest_header = latest.header.filter(usable)?;
                    if identity == source {
                        decode_flux(latest, &self.binding.expected_schema)?;
                    } else if !self.compatible(latest) {
                        return None;
                    }
                    if latest.sample_revision < member.sample_revision
                        || latest_header.sequence < header.sequence
                        || latest.schema != member.schema
                        || latest.native_rank != member.native_rank
                        || latest.rows != member.rows
                        || latest.columns != member.columns
                        || latest.element_type != member.element_type
                        || latest.layout != member.layout
                    {
                        return None;
                    }
                }
            }
            Some((pixels, flux, values))
        })();
        let Some((pixels, flux, values)) = decoded else {
            self.pair = None;
            return;
        };
        let detector_advanced = snapshot
            .ndarray_frame(pixels.source)
            .and_then(|latest| latest.header)
            .is_some_and(|header| header.sequence > pixels.header.unwrap().sequence);
        let identity = (
            pixels.source,
            pixels.sample_revision,
            flux.source,
            flux.sample_revision,
        );
        if self.last_pair.is_some_and(|previous| {
            previous.0 == identity.0
                && previous.2 == identity.2
                && (identity.1 < previous.1 || identity.3 < previous.3)
        }) {
            self.pair = None;
            return;
        }
        if self.last_pair == Some(identity) {
            if let Some(pair) = &mut self.pair {
                // A slow or paused acquisition keeps its exact owned pair.
                // Bound retention once newer pixels lack matching flux; more
                // unmatched frames and repaints never extend that grace.
                if detector_advanced {
                    pair.unmatched_since.get_or_insert(now);
                }
                if pair
                    .unmatched_since
                    .is_some_and(|at| now.saturating_duration_since(at) > MAX_AGE)
                {
                    self.pair = None;
                }
            }
            return;
        }
        self.last_pair = Some(identity);
        self.pair = Some(PupilFlux {
            pixels: Arc::new(pixels.clone()),
            flux_revision: flux.sample_revision,
            values,
            unmatched_since: detector_advanced.then_some(now),
        });
    }
    fn compatible(&self, frame: &dyn ScalarFrame) -> bool {
        frame.validate().is_ok()
            && frame.ndarray_schema() == Some(self.layout.expected_schema.as_str())
            && frame.ndarray_element_type() == Some(NdArrayElementType::U16Le)
            && frame.ndarray_rank() == Some(2)
            && [frame.rows(), frame.columns()] == self.layout.detector_shape
    }
    pub(in crate::view_panel::wfs_overlay) fn values(
        &self,
        frame: &dyn ScalarFrame,
    ) -> Option<[f64; 4]> {
        self.values_at(frame, Instant::now())
    }
    pub(in crate::view_panel::wfs_overlay) fn summary_values(
        &self,
        frame: &dyn ScalarFrame,
    ) -> Option<[f64; 4]> {
        if frame.node_identity() != self.detector || !self.compatible(frame) {
            return None;
        }
        self.latest_flux.or_else(|| self.values(frame))
    }
    fn values_at(&self, frame: &dyn ScalarFrame, now: Instant) -> Option<[f64; 4]> {
        let pair = self.pair.as_ref()?;
        (pair
            .unmatched_since
            .is_none_or(|at| now.saturating_duration_since(at) <= MAX_AGE)
            && self.compatible(frame)
            && frame.node_identity() == Some(pair.pixels.source)
            && frame.sample_revision() == pair.pixels.sample_revision
            && frame.sample_header() == pair.pixels.header)
            .then_some(pair.values)
    }
    pub(in crate::view_panel::wfs_overlay) fn admitted_group_frame(
        &self,
        group: &NdArrayObservationGroup,
    ) -> Option<Arc<NdArrayFrameSnapshot>> {
        let [pixels, flux] = group.frames.as_slice() else {
            return None;
        };
        let pair = self.pair.as_ref()?;
        (self.values(pixels).is_some()
            && Some(flux.source) == self.source
            && flux.sample_revision == pair.flux_revision)
            .then(|| Arc::clone(&pair.pixels))
    }
    pub(in crate::view_panel::wfs_overlay) fn retained_frame(
        &self,
        latest: &NdArrayFrameSnapshot,
        now: Instant,
    ) -> Option<Arc<NdArrayFrameSnapshot>> {
        let pair = self.pair.as_ref()?;
        (Some(latest.source) == self.detector
            && self.compatible(latest)
            && latest.header.is_some_and(|header| {
                usable(&header) && header.sequence >= pair.pixels.header.unwrap().sequence
            })
            && latest.sample_revision >= pair.pixels.sample_revision
            && self.values_at(pair.pixels.as_ref(), now).is_some())
        .then(|| Arc::clone(&pair.pixels))
    }
    pub(in crate::view_panel::wfs_overlay) fn request_observations(
        &self,
        view_id: &str,
        intents: &mut Vec<ClientIntent>,
    ) {
        let observation = ObservationId::new(view_id, ViewBinding::Flux);
        intents.push(match self.source {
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
    pub(in crate::view_panel::wfs_overlay) fn hide(
        &mut self,
        view_id: &str,
        intents: &mut Vec<ClientIntent>,
    ) {
        intents.push(ClientIntent::StopObservation {
            observation: ObservationId::new(view_id, ViewBinding::Flux),
            kind: ObservationKind::NdArray,
        });
        self.pair = None;
        self.latest_flux = None;
        self.source = None;
        self.detector = None;
    }
    pub(in crate::view_panel::wfs_overlay) fn units(&self) -> &str {
        crate::units::ADU_PER_EXPOSURE
    }
}
fn usable(header: &SampleHeader) -> bool {
    !header.corrupted && header.timestamp_nanoseconds.is_some()
}
fn same_frame(a: SampleHeader, b: SampleHeader) -> bool {
    a.sequence == b.sequence && a.timestamp_nanoseconds == b.timestamp_nanoseconds
}

pub(in crate::view_panel::wfs_overlay) fn decode_flux(
    frame: &NdArrayFrameSnapshot,
    expected_schema: &str,
) -> Option<[f64; 4]> {
    frame.header.filter(usable)?;
    if frame.schema != expected_schema
        || frame.native_rank != 1
        || [frame.rows, frame.columns] != [1, 4]
        || frame.element_type != NdArrayElementType::F64Le
        || frame.layout != NdArrayLayout::RowMajor
        || frame.bytes.len() != 32
    {
        return None;
    }
    let values = std::array::from_fn(|index| {
        f64::from_le_bytes(frame.bytes[index * 8..index * 8 + 8].try_into().unwrap())
    });
    values
        .iter()
        .all(|value| value.is_finite() && *value >= 0.0 && value.fract() == 0.0)
        .then_some(values)
}

#[cfg(test)]
mod tests;
