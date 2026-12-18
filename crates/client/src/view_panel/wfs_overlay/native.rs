//! Bounded, identity-scoped native SHWFS products; no sensing or native leases.

use crate::{
    array_display::ScalarFrame,
    client::{
        ClientIntent, ClientSnapshot, ConnectionStatus, NdArrayElementType, NdArrayFrameSnapshot,
        NdArrayLayout, NodeIdentity, ObservationId, ObservationKind, ObservationState,
        SampleHeader, ViewBinding,
    },
    operator_view::{NativeShackHartmannLayout, NativeShackHartmannProducts},
    view_panel::shack_hartmann::input::{SensorStatistics, ShackHartmannData, SubapertureGeometry},
};
use std::{collections::VecDeque, sync::Arc, time::Duration};
use web_time::Instant;

const CACHE_LENGTH: usize = 4;
const MAX_FRAME_AGE: Duration = crate::client::DEFAULT_OBSERVATION_UPDATE_RATE.saturating_mul(2);
const ROLES: [ViewBinding; 4] = [
    ViewBinding::Slopes,
    ViewBinding::Flux,
    ViewBinding::Validity,
    ViewBinding::Summary,
];

enum ProductValues {
    Floats(Vec<f32>),
    Validity(Vec<bool>),
}
pub(super) struct ProductSample {
    header: SampleHeader,
    revision: u64,
    values: ProductValues,
}
impl ProductSample {
    pub(super) fn statistics(&self) -> Option<SensorStatistics> {
        let ProductValues::Floats(values) = &self.values else {
            return None;
        };
        let &[
            total,
            valid,
            mean_flux,
            slope_rms_x,
            slope_rms_y,
            slope_rms,
            _,
            _,
        ] = values.as_slice()
        else {
            return None;
        };
        Some(SensorStatistics {
            total: total as usize,
            valid: valid as usize,
            mean_flux,
            slope_rms_x,
            slope_rms_y,
            slope_rms,
        })
    }
    pub(super) fn slope(&self, index: usize) -> Option<[f32; 2]> {
        let ProductValues::Floats(values) = &self.values else {
            return None;
        };
        let first = index.checked_mul(2)?;
        let slope = [*values.get(first)?, *values.get(first + 1)?];
        slope.iter().all(|v| v.is_finite()).then_some(slope)
    }

    pub(super) fn flux(&self, index: usize) -> Option<f32> {
        let ProductValues::Floats(values) = &self.values else {
            return None;
        };
        values
            .get(index)
            .copied()
            .filter(|v| v.is_finite() && *v >= 0.)
    }

    pub(super) fn validity(&self, index: usize) -> Option<bool> {
        let ProductValues::Validity(values) = &self.values else {
            return None;
        };
        values.get(index).copied()
    }
}
#[derive(Default)]
struct ProductCache {
    source: Option<NodeIdentity>,
    samples: VecDeque<ProductSample>,
}

struct DetectorSample {
    frame: Arc<NdArrayFrameSnapshot>,
    received: Instant,
}

pub(super) struct NativeShackHartmannData {
    layout: NativeShackHartmannLayout,
    products: Option<NativeShackHartmannProducts>,
    pub(super) geometry: Vec<SubapertureGeometry>,
    detector: Option<NodeIdentity>,
    detector_samples: VecDeque<DetectorSample>,
    caches: [ProductCache; 4],
    explicit_group: bool,
}

pub(super) fn compatible_detector(
    layout: &NativeShackHartmannLayout,
    frame: &dyn ScalarFrame,
) -> bool {
    frame.validate().is_ok()
        && frame.ndarray_schema() == Some(layout.expected_schema.as_str())
        && frame.ndarray_element_type() == Some(NdArrayElementType::U16Le)
        && frame.ndarray_rank() == Some(2)
        && [frame.rows(), frame.columns()] == layout.detector_shape
}

impl NativeShackHartmannData {
    pub(super) fn new(
        layout: NativeShackHartmannLayout,
        products: Option<NativeShackHartmannProducts>,
    ) -> Self {
        let [rows, columns] = layout.detector_shape.map(|v| v as f32);
        let [height, width] = layout.subaperture_shape.map(|v| v as f32);
        let geometry = layout
            .subaperture_origins
            .iter()
            .map(|&[row, column]| SubapertureGeometry {
                center: [
                    (column as f32 + width / 2.0) / columns,
                    (row as f32 + height / 2.0) / rows,
                ],
                half_extent: [width / (2.0 * columns), height / (2.0 * rows)],
            })
            .collect();
        Self {
            layout,
            products,
            geometry,
            detector: None,
            detector_samples: VecDeque::new(),
            caches: Default::default(),
            explicit_group: false,
        }
    }
    pub(super) fn clear(&mut self) {
        self.detector = None;
        self.detector_samples.clear();
        self.explicit_group = false;
        for cache in &mut self.caches {
            *cache = ProductCache::default();
        }
    }
    pub(super) fn update(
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
        if snapshot.connection_status != ConnectionStatus::Connected {
            self.clear();
            return;
        }
        let sources = self.products.as_ref().map_or([None; 4], |products| {
            [
                Some(&products.slopes),
                Some(&products.flux),
                Some(&products.validity),
                products.summary.as_ref(),
            ]
            .map(|binding| {
                let binding = binding?;
                snapshot
                    .resolve_ndarray_source(&binding.source)
                    .and_then(|node| node.identity)
            })
        });
        if self.detector != detector
            || self
                .caches
                .iter()
                .zip(sources)
                .any(|(cache, source)| cache.source != source)
        {
            self.clear();
            self.detector = detector;
            for (cache, source) in self.caches.iter_mut().zip(sources) {
                cache.source = source;
            }
        }
        self.explicit_group = snapshot.uses_ndarray_observation_group(view_id);
        if self.explicit_group {
            self.update_group(snapshot, view_id, now);
            return;
        }
        let detector_frame = detector
            .and_then(|source| snapshot.ndarray_frame(source))
            .filter(|frame| self.compatible(*frame))
            .filter(|frame| frame.header.is_some_and(|header| usable(&header)));
        // A reset may preserve native node identity. A backwards acquisition
        // sequence is a cache boundary, not a reason to fuse different epochs.
        if detector_frame.is_some_and(|frame| {
            self.detector_samples.back().is_some_and(|latest| {
                frame.header.unwrap().sequence < latest.frame.header.unwrap().sequence
            })
        }) {
            self.detector_samples.clear();
            for cache in &mut self.caches {
                cache.samples.clear();
            }
        }
        if let Some(frame) = detector_frame.filter(|_| self.products.is_some()) {
            if !self
                .detector_samples
                .iter()
                .any(|sample| sample.frame.sample_revision == frame.sample_revision)
            {
                if self.detector_samples.len() == CACHE_LENGTH {
                    self.detector_samples.pop_front();
                }
                self.detector_samples.push_back(DetectorSample {
                    frame: Arc::new(frame.clone()),
                    received: now,
                });
            }
        } else {
            self.detector_samples.clear();
            for cache in &mut self.caches {
                cache.samples.clear();
            }
            return;
        }
        let Some(products) = &self.products else {
            return;
        };
        let bindings = [
            Some(&products.slopes),
            Some(&products.flux),
            Some(&products.validity),
            products.summary.as_ref(),
        ];
        let count = self.geometry.len();
        let mut invalid = false;
        for (index, (binding, cache)) in bindings.into_iter().zip(&mut self.caches).enumerate() {
            let Some(binding) = binding else {
                continue;
            };
            let source = snapshot
                .resolve_ndarray_source(&binding.source)
                .and_then(|node| node.identity);
            if cache.source != source {
                cache.samples.clear();
                cache.source = source;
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
            let frame = snapshot.ndarray_frame(source).filter(|_| active);
            let Some(frame) = frame else {
                cache.samples.clear();
                continue;
            };
            if cache
                .samples
                .back()
                .is_some_and(|cached| cached.revision == frame.sample_revision)
            {
                continue;
            }
            if frame.schema != binding.expected_schema
                || detector.is_some_and(|detector| {
                    detector.connection_generation != source.connection_generation
                })
            {
                invalid = true;
                break;
            }
            let Some(sample) = decode(frame, index, count) else {
                invalid = true;
                break;
            };
            if cache
                .samples
                .back()
                .is_some_and(|latest| sample.header.sequence < latest.header.sequence)
            {
                invalid = true;
                break;
            }
            if cache.samples.len() == CACHE_LENGTH {
                cache.samples.pop_front();
            }
            cache.samples.push_back(sample);
        }
        if invalid {
            self.detector_samples.clear();
            for cache in &mut self.caches {
                cache.samples.clear();
            }
        }
    }

    fn update_group(&mut self, snapshot: &ClientSnapshot, view_id: &str, now: Instant) {
        if snapshot
            .ndarray_observation_group(view_id)
            .is_some_and(|group| {
                self.detector_samples.back().is_some_and(|sample| {
                    sample.frame.sample_revision == group.frames[0].sample_revision
                }) && self
                    .caches
                    .iter()
                    .zip(&group.frames[1..])
                    .all(|(cache, frame)| {
                        cache
                            .samples
                            .back()
                            .is_some_and(|cached| cached.revision == frame.sample_revision)
                    })
            })
        {
            return;
        }
        let decoded = (|| {
            let group = snapshot.ndarray_observation_group(view_id)?;
            let products = self.products.as_ref()?;
            let pixels = &group.frames[0];
            if Some(pixels.source) != self.detector || !self.compatible(pixels) {
                return None;
            }
            let header = pixels.header.filter(usable)?;
            if !group.frames.iter().all(|frame| {
                frame.header.is_some_and(|other| {
                    usable(&other)
                        && other.sequence == header.sequence
                        && other.timestamp_nanoseconds == header.timestamp_nanoseconds
                })
            }) {
                return None;
            }
            let bindings = [
                Some(&products.slopes),
                Some(&products.flux),
                Some(&products.validity),
                products.summary.as_ref(),
            ];
            if group.frames.len() != 4 + usize::from(products.summary.is_some()) {
                return None;
            }
            let mut samples = Vec::with_capacity(4);
            for (index, (frame, binding)) in group.frames[1..].iter().zip(bindings).enumerate() {
                let binding = binding?;
                if Some(frame.source) != self.caches[index].source
                    || frame.schema != binding.expected_schema
                {
                    return None;
                }
                samples.push(decode(frame, index, self.geometry.len())?);
            }
            Some((pixels, samples))
        })();
        let Some((pixels, samples)) = decoded else {
            self.detector_samples.clear();
            for cache in &mut self.caches {
                cache.samples.clear();
            }
            return;
        };
        self.detector_samples.clear();
        self.detector_samples.push_back(DetectorSample {
            frame: Arc::new(pixels.clone()),
            received: now,
        });
        for (cache, sample) in self.caches.iter_mut().zip(samples) {
            cache.samples.clear();
            cache.samples.push_back(sample);
        }
    }

    /// Pixels are admitted only with the decoded products from this exact group.
    pub(super) fn admitted_group_frame(
        &self,
        group: &crate::client::NdArrayObservationGroup,
    ) -> Option<Arc<NdArrayFrameSnapshot>> {
        if !self.explicit_group
            || !self
                .caches
                .iter()
                .zip(&group.frames[1..])
                .all(|(cache, frame)| {
                    cache.source == Some(frame.source)
                        && cache
                            .samples
                            .back()
                            .is_some_and(|sample| sample.revision == frame.sample_revision)
                })
        {
            return None;
        }
        let frame = &self.detector_samples.back()?.frame;
        (frame.source == group.frames[0].source
            && frame.sample_revision == group.frames[0].sample_revision)
            .then(|| Arc::clone(frame))
    }
    fn compatible(&self, frame: &dyn ScalarFrame) -> bool {
        compatible_detector(&self.layout, frame)
    }
    pub(super) fn input(&self, frame: &dyn ScalarFrame) -> Option<NativeInput<'_>> {
        if !self.compatible(frame) || frame.node_identity() != self.detector {
            return None;
        }
        Some(self.for_header(frame.sample_header().filter(usable)))
    }
    /// A bounded fallback owns the pixels whose exact products are displayed.
    /// Returning None keeps the latest standalone pixel frame unchanged.
    pub(super) fn retained_frame(
        &self,
        latest: &NdArrayFrameSnapshot,
        now: Instant,
    ) -> Option<Arc<NdArrayFrameSnapshot>> {
        if latest.source != self.detector?
            || !self.compatible(latest)
            || !latest.header.is_some_and(|header| usable(&header))
        {
            return None;
        }
        if self.for_header(latest.header).samples.is_some() {
            return None;
        }
        self.detector_samples
            .iter()
            .rev()
            .find(|sample| {
                now.saturating_duration_since(sample.received) <= MAX_FRAME_AGE
                    && self.for_header(sample.frame.header).samples.is_some()
            })
            .map(|sample| Arc::clone(&sample.frame))
    }
    fn for_header(&self, header: Option<SampleHeader>) -> NativeInput<'_> {
        let header = header.filter(usable);
        let matched: [Option<&ProductSample>; 3] = std::array::from_fn(|index| {
            let header = header?;
            self.caches[index].samples.iter().rev().find(|sample| {
                sample.header.sequence == header.sequence
                    && sample.header.timestamp_nanoseconds == header.timestamp_nanoseconds
            })
        });
        // Dynamic layers are one coherent measurement set; a missing member
        // cannot lend validity or flux to another frame's slopes.
        NativeInput {
            data: self,
            samples: matched.iter().all(Option::is_some).then_some(matched),
            summary: header.and_then(|header| {
                self.caches[3].samples.iter().rev().find(|sample| {
                    sample.header.sequence == header.sequence
                        && sample.header.timestamp_nanoseconds == header.timestamp_nanoseconds
                })
            }),
        }
    }
    pub(super) fn request_observations(&self, view_id: &str, intents: &mut Vec<ClientIntent>) {
        if self.products.is_none() {
            return;
        }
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
        if self.products.is_some() {
            for role in ROLES {
                intents.push(ClientIntent::StopObservation {
                    observation: ObservationId::new(view_id, role),
                    kind: ObservationKind::NdArray,
                });
            }
        }
        self.clear();
    }
    pub(super) fn units(&self) -> Option<(&str, &str)> {
        self.products.as_ref().map(|products| {
            (
                crate::units::compact_units(&products.slope_units),
                crate::units::compact_units(crate::units::display_units(&products.flux_units)),
            )
        })
    }
}

pub(super) struct NativeInput<'a> {
    data: &'a NativeShackHartmannData,
    samples: Option<[Option<&'a ProductSample>; 3]>,
    summary: Option<&'a ProductSample>,
}
impl ShackHartmannData for NativeInput<'_> {
    fn statistics(&self) -> Option<SensorStatistics> {
        self.samples?;
        self.summary?.statistics()
    }
    fn len(&self) -> usize {
        self.data.geometry.len()
    }
    fn geometry(&self, index: usize) -> Option<SubapertureGeometry> {
        self.data.geometry.get(index).copied()
    }
    fn slope(&self, index: usize) -> Option<[f32; 2]> {
        self.samples?[0]?.slope(index)
    }
    fn flux(&self, index: usize) -> Option<f32> {
        self.samples?[1]?.flux(index)
    }
    fn validity(&self, index: usize) -> Option<bool> {
        self.samples?[2]?.validity(index)
    }
    fn slope_display(&self, index: usize) -> Option<[f32; 2]> {
        scale_slope(
            self.slope(index)?,
            self.data.products.as_ref()?.slope_to_image,
        )
    }
}

pub(super) fn scale_slope(slope: [f32; 2], scale: [f32; 2]) -> Option<[f32; 2]> {
    let displayed = [slope[0] * scale[0], slope[1] * scale[1]];
    displayed
        .into_iter()
        .all(f32::is_finite)
        .then_some(displayed)
}

// DISCONT reports a gap before this complete frame, not corrupt contents.
// Frame association still requires an exact sequence and timestamp match.
fn usable(header: &SampleHeader) -> bool {
    !header.corrupted && header.timestamp_nanoseconds.is_some()
}
pub(super) fn decode(
    frame: &NdArrayFrameSnapshot,
    index: usize,
    count: usize,
) -> Option<ProductSample> {
    let header = frame.header.filter(usable)?;
    if index == 3 {
        if frame.schema != crate::schemas::SHACK_HARTMANN_SUMMARY_V1
            || frame.native_rank != 1
            || [frame.rows, frame.columns] != [1, 8]
            || frame.element_type != NdArrayElementType::F32Le
            || frame.layout != NdArrayLayout::RowMajor
            || frame.bytes.len() != 32
        {
            return None;
        }
        let values: Vec<f32> = frame
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .collect();
        if values[0] != count as f32
            || !values[1].is_finite()
            || values[1] < 0.
            || values[1] > values[0]
            || values[1].fract() != 0.
        {
            return None;
        }
        let unavailable = values[2..].iter().all(|v| v.is_nan());
        let available = values[1] > 0.
            && values[2..].iter().all(|v| v.is_finite())
            && values[2..6].iter().all(|v| *v >= 0.);
        if !unavailable && !available {
            return None;
        }
        return Some(ProductSample {
            header,
            revision: frame.sample_revision,
            values: ProductValues::Floats(values),
        });
    }
    let floats = index != 2;
    let expected_shape = if index == 0 {
        [count as u32, 2]
    } else {
        [1, count as u32]
    };
    if frame.native_rank != if index == 0 { 2 } else { 1 }
        || [frame.rows, frame.columns] != expected_shape
        || frame.element_type
            != if floats {
                NdArrayElementType::F32Le
            } else {
                NdArrayElementType::Bool8
            }
        || frame.layout != NdArrayLayout::RowMajor
        || frame.bytes.len()
            != count
                * if index == 0 {
                    8
                } else if floats {
                    4
                } else {
                    1
                }
    {
        return None;
    }
    let values = if floats {
        let values: Vec<f32> = frame
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .collect();
        if index == 1 && values.iter().any(|value| value.is_finite() && *value < 0.) {
            return None;
        }
        ProductValues::Floats(values)
    } else {
        if frame.bytes.iter().any(|value| *value > 1) {
            return None;
        }
        ProductValues::Validity(frame.bytes.iter().map(|value| *value == 1).collect())
    };
    Some(ProductSample {
        header,
        revision: frame.sample_revision,
        values,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{ConnectionGeneration, SampleBytes};
    use crate::operator_view::{NativeFrameAssociation, NativeShackHartmannProduct, SourceBinding};
    use crate::test_ui::HeadlessContext as _;
    use std::sync::Arc;

    fn source(id: u32) -> NodeIdentity {
        NodeIdentity::with_object_serial(ConnectionGeneration(1), id as u64, Some(id as u64))
    }
    fn header(sequence: u64) -> SampleHeader {
        SampleHeader {
            sequence,
            flags: 0,
            offset: 0,
            timestamp_nanoseconds: Some(sequence as i64 * 100),
            discontinuity: false,
            corrupted: false,
        }
    }
    fn frame(index: usize, sequence: u64) -> NdArrayFrameSnapshot {
        let (rank, shape, element_type, bytes) = match index {
            0 => (
                2,
                [1, 2],
                NdArrayElementType::F32Le,
                [2.0_f32, -3.0]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect(),
            ),
            1 => (
                1,
                [1, 1],
                NdArrayElementType::F32Le,
                2000.0_f32.to_le_bytes().to_vec(),
            ),
            2 => (1, [1, 1], NdArrayElementType::Bool8, vec![1]),
            _ => (
                1,
                [1, 8],
                NdArrayElementType::F32Le,
                [1., 1., 2000., 2., 3., 42., 2., -3.]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect(),
            ),
        };
        NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            source: source(index as u32 + 2),
            sample_revision: sequence,
            header: Some(header(sequence)),
            native_shape: if rank == 1 {
                vec![shape[1]]
            } else {
                vec![shape[0], shape[1]]
            },
            native_rank: rank,
            rows: shape[0],
            columns: shape[1],
            element_type,
            layout: NdArrayLayout::RowMajor,
            schema: if index == 3 {
                crate::schemas::SHACK_HARTMANN_SUMMARY_V1
            } else {
                "schema"
            }
            .into(),
            bytes: Arc::new(SampleBytes::new(bytes)),
        }
    }
    fn data() -> NativeShackHartmannData {
        let product = |name: &str| NativeShackHartmannProduct {
            source: SourceBinding {
                optical_classification: None,
                trigger_state: None,
                node_name: name.into(),
                media_name: name.into(),
            },
            expected_schema: "schema".into(),
        };
        NativeShackHartmannData::new(
            NativeShackHartmannLayout {
                expected_schema: "pixels".into(),
                detector_shape: [352, 352],
                subaperture_shape: [22, 22],
                subaperture_origins: vec![[0, 0]],
            },
            Some(NativeShackHartmannProducts {
                source_group: "sensor".into(),
                frame_association: NativeFrameAssociation::SpaHeaderSequence,
                slope_to_image: [1.0 / 352.0, 1.0 / 352.0],
                slope_units: "detector pixel".into(),
                flux_display_scale: 0.001,
                flux_units: "ADU per exposure".into(),
                slopes: product("slopes"),
                flux: product("flux"),
                validity: product("validity"),
                summary: Some(NativeShackHartmannProduct {
                    expected_schema: crate::schemas::SHACK_HARTMANN_SUMMARY_V1.into(),
                    ..product("summary")
                }),
            }),
        )
    }
    fn fill(data: &mut NativeShackHartmannData, sequences: [u64; 3]) {
        for (index, sequence) in sequences.into_iter().chain([sequences[0]]).enumerate() {
            data.caches[index].source = Some(source(index as u32 + 2));
            data.caches[index]
                .samples
                .push_back(decode(&frame(index, sequence), index, 1).unwrap());
        }
    }
    #[test]
    fn summary_is_required_and_preserves_owner_rms_without_reducing_vectors() {
        let mut data = data();
        fill(&mut data, [7, 7, 7]);
        assert_eq!(
            data.for_header(Some(header(7)))
                .statistics()
                .unwrap()
                .slope_rms,
            42.
        );
        data.caches[3].samples.clear();
        let input = data.for_header(Some(header(7)));
        assert!(input.statistics().is_none());
        assert_eq!(input.slope(0), Some([2., -3.]));
        data.caches[3]
            .samples
            .push_back(decode(&frame(3, 8), 3, 1).unwrap());
        assert!(data.for_header(Some(header(7))).statistics().is_none());
    }

    #[test]
    fn missing_summary_readouts_are_all_unavailable_including_counts() {
        use crate::operator_view::{OverlaySpec, ShackHartmannWavefrontSensorOverlay};
        let mut native = data();
        let snapshot = snapshot(7);
        native.update(&snapshot, "wfs", Some(source(1)));
        native.caches[3].samples.clear();
        let spec = OverlaySpec::ShackHartmannWavefrontSensor(ShackHartmannWavefrontSensorOverlay {
            instrument: None,
            id: "wfs".into(),
            native_layout: Some(native.layout.clone()),
            native_products: native.products.clone().map(Box::new),
            layout: None,
            slopes: None,
            flux: None,
            validity: None,
            egui: None,
        });
        let mut overlay = super::super::WfsOverlay::new(spec, Default::default());
        overlay.native = Some(native);
        let context = egui::Context::default();
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            overlay.show_summary(ui, snapshot.ndarray_frame(source(1)).unwrap(), None)
        });
        let values: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        assert_eq!(values.iter().filter(|value| **value == "—").count(), 6);
        assert!(!values.contains(&"1"));
    }

    #[test]
    fn summary_contract_accepts_nan_aggregates_and_rejects_invalid_counts_shape_and_values() {
        for valid in [0., 1.] {
            let mut sample = frame(3, 7);
            sample.bytes = Arc::new(SampleBytes::new(
                [
                    1.,
                    valid,
                    f32::NAN,
                    f32::NAN,
                    f32::NAN,
                    f32::NAN,
                    f32::NAN,
                    f32::NAN,
                ]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
            ));
            let mut data = data();
            fill(&mut data, [7, 7, 7]);
            data.caches[3].samples.clear();
            data.caches[3]
                .samples
                .push_back(decode(&sample, 3, 1).unwrap());
            let summary = data.for_header(Some(header(7))).statistics().unwrap();
            assert_eq!(summary.valid, valid as usize);
            assert!(summary.mean_flux.is_nan());
        }
        for failure in 0..9 {
            let mut sample = frame(3, 7);
            match failure {
                0 => sample.schema = "wrong".into(),
                1 => sample.native_rank = 2,
                2 => sample.columns = 7,
                3 => sample.element_type = NdArrayElementType::F64Le,
                4 => sample.header.as_mut().unwrap().corrupted = true,
                _ => {
                    let mut values = [1., 1., 2000., 2., 3., 42., 2., -3.];
                    match failure {
                        5 => values[0] = f32::NAN,
                        6 => values[1] = 0.5,
                        7 => values[2] = f32::NAN,
                        _ => values[3] = -1.,
                    };
                    sample.bytes = Arc::new(SampleBytes::new(
                        values.into_iter().flat_map(f32::to_le_bytes).collect(),
                    ));
                }
            }
            assert!(decode(&sample, 3, 1).is_none(), "failure {failure}");
        }
    }

    #[test]
    fn matched_products_preserve_raw_units_and_only_convert_glyphs() {
        let mut data = data();
        fill(&mut data, [7, 7, 7]);
        let input = data.for_header(Some(header(7)));
        assert_eq!(input.slope(0), Some([2.0, -3.0]));
        assert_eq!(input.flux(0), Some(2000.0));
        assert_eq!(input.validity(0), Some(true));
        assert_eq!(input.slope_display(0), Some([2.0 / 352.0, -3.0 / 352.0]));
        assert_eq!(input.statistics().unwrap().mean_flux, 2000.0);
        assert_eq!(data.units(), Some(("px", "ADU per exposure")));
    }
    #[test]
    fn mismatched_or_missing_products_never_supply_dynamic_layers() {
        for sequences in [[7, 7, 8], [8, 7, 7]] {
            let mut data = data();
            fill(&mut data, sequences);
            let input = data.for_header(Some(header(7)));
            assert!(input.slope(0).is_none());
            assert!(input.flux(0).is_none());
            assert!(input.validity(0).is_none());
            assert!(input.statistics().is_none());
        }
        let mut data = data();
        fill(&mut data, [7, 7, 7]);
        let mut wrong_time = header(7);
        wrong_time.timestamp_nanoseconds = Some(701);
        assert!(data.for_header(Some(wrong_time)).statistics().is_none());
        assert!(data.for_header(None).statistics().is_none());
        data.caches[1].samples.clear();
        assert!(data.for_header(Some(header(7))).statistics().is_none());
    }
    #[test]
    fn latest_detector_advance_hides_dynamic_layers_until_exact_products_arrive() {
        use crate::view_panel::shack_hartmann::{
            ShackHartmannFluxScale, ShackHartmannPresentation, render::paint_overlays,
        };
        let mut data = data();
        fill(&mut data, [7, 7, 7]);
        let mut layers = ShackHartmannPresentation::new(true);
        layers.show_flux = true;
        let context = egui::Context::default();
        let counts = |data: &NativeShackHartmannData, sequence| {
            let input = data.for_header(Some(header(sequence)));
            let output = context.run_test_ui(egui::RawInput::default(), |ui| {
                let (canvas, _) =
                    ui.allocate_exact_size(egui::vec2(352.0, 352.0), egui::Sense::hover());
                paint_overlays(
                    ui.painter(),
                    canvas,
                    crate::array_display::Viewport::FULL,
                    &input,
                    &layers,
                );
            });
            let alpha = (layers.overlay_opacity * 255.0).round() as u8;
            let colors = [
                egui::Color32::from_rgba_unmultiplied(100, 220, 255, alpha),
                egui::Color32::from_rgba_unmultiplied(80, 255, 140, alpha),
                {
                    let [r, g, b] = ShackHartmannFluxScale::gradient(0.5);
                    egui::Color32::from_rgba_unmultiplied(r, g, b, alpha)
                },
                egui::Color32::from_rgba_unmultiplied(90, 255, 140, alpha),
            ];
            colors.map(|color| {
                output
                    .shapes
                    .iter()
                    .filter(|shape| match &shape.shape {
                        egui::Shape::Rect(value) => {
                            value.stroke.color == color || value.fill == color
                        }
                        egui::Shape::Circle(value) => {
                            value.fill == color || value.stroke.color == color
                        }
                        egui::Shape::LineSegment { stroke, .. } => stroke.color == color,
                        _ => false,
                    })
                    .count()
            })
        };
        let complete = counts(&data, 7);
        assert!(complete.iter().all(|count| *count > 0));
        // The latest pixel Header advances independently. Complete products for
        // the preceding pixels remain cached, but cannot describe the new pixels.
        let waiting = counts(&data, 8);
        assert_eq!(waiting[0], complete[0]);
        assert_eq!(&waiting[1..], &[0, 0, 0]);
        assert_eq!(counts(&data, 7), complete);
        // One new product is insufficient; all three dynamic layers disappear
        // together until an exact sequence and PTS tuple is complete.
        fill(&mut data, [8, 7, 7]);
        assert_eq!(counts(&data, 8), waiting);
        fill(&mut data, [8, 8, 8]);
        assert_eq!(counts(&data, 8), complete);
    }

    #[test]
    fn malformed_or_corrupted_native_products_are_rejected() {
        let mut sample = frame(0, 7);
        sample.header.as_mut().unwrap().corrupted = true;
        assert!(decode(&sample, 0, 1).is_none());
        sample.header = None;
        assert!(decode(&sample, 0, 1).is_none());
        sample = frame(0, 7);
        sample.native_rank = 1;
        assert!(decode(&sample, 0, 1).is_none());
        let mut validity = frame(2, 7);
        validity.bytes = Arc::new(SampleBytes::new(vec![2]));
        assert!(decode(&validity, 2, 1).is_none());
        let mut flux = frame(1, 7);
        flux.bytes = Arc::new(SampleBytes::new((-1.0_f32).to_le_bytes().to_vec()));
        assert!(decode(&flux, 1, 1).is_none());
    }
    #[test]
    fn native_layer_toggles_control_the_shared_renderer() {
        use crate::view_panel::shack_hartmann::{
            ShackHartmannFluxScale, ShackHartmannPresentation, render::paint_overlays,
        };
        let mut data = data();
        fill(&mut data, [7, 7, 7]);
        let input = data.for_header(Some(header(7)));
        let context = egui::Context::default();
        let output = |layers: &ShackHartmannPresentation| {
            context.run_test_ui(egui::RawInput::default(), |ui| {
                let (canvas, _) =
                    ui.allocate_exact_size(egui::vec2(352.0, 352.0), egui::Sense::hover());
                paint_overlays(
                    ui.painter(),
                    canvas,
                    crate::array_display::Viewport::FULL,
                    &input,
                    layers,
                );
            })
        };
        let alpha = (0.85_f32 * 255.0).round() as u8;
        let mut layers = ShackHartmannPresentation::new(true);
        layers.show_flux = true;
        let full = output(&layers);
        let count = |output: &egui::FullOutput, color: egui::Color32| {
            output
                .shapes
                .iter()
                .filter(|shape| match &shape.shape {
                    egui::Shape::Rect(value) => value.stroke.color == color || value.fill == color,
                    egui::Shape::Circle(value) => {
                        value.fill == color || value.stroke.color == color
                    }
                    egui::Shape::LineSegment { stroke, .. } => stroke.color == color,
                    _ => false,
                })
                .count()
        };
        for (field, color) in [
            (
                0,
                egui::Color32::from_rgba_unmultiplied(100, 220, 255, alpha),
            ),
            (
                1,
                egui::Color32::from_rgba_unmultiplied(80, 255, 140, alpha),
            ),
            (2, {
                let [r, g, b] = ShackHartmannFluxScale::gradient(0.5);
                egui::Color32::from_rgba_unmultiplied(r, g, b, alpha)
            }),
            (
                3,
                egui::Color32::from_rgba_unmultiplied(90, 255, 140, alpha),
            ),
        ] {
            assert!(count(&full, color) > 0);
            let mut hidden = layers.clone();
            match field {
                0 => hidden.show_subapertures = false,
                1 => hidden.show_slope_vectors = false,
                2 => hidden.show_flux = false,
                _ => hidden.show_validity = false,
            }
            assert_eq!(count(&output(&hidden), color), 0);
        }
        let slope_color = egui::Color32::from_rgba_unmultiplied(80, 255, 140, alpha);
        let arrow_length = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .find_map(|shape| {
                    if let egui::Shape::LineSegment { points, stroke } = &shape.shape
                        && stroke.color == slope_color
                    {
                        Some((points[1] - points[0]).length())
                    } else {
                        None
                    }
                })
                .unwrap()
        };
        let mut scaled = layers.clone();
        scaled.slope_scale = 2.0;
        assert!((arrow_length(&output(&scaled)) / arrow_length(&full) - 2.0).abs() < 0.0001);
        let mut transparent = layers.clone();
        transparent.overlay_opacity = 0.4;
        let changed = output(&transparent);
        assert_eq!(count(&changed, slope_color), 0);
        assert!(
            count(
                &changed,
                egui::Color32::from_rgba_unmultiplied(80, 255, 140, 102)
            ) > 0
        );
    }
    fn snapshot(sequence: u64) -> ClientSnapshot {
        use crate::client::{NodeSnapshot, ObservationSnapshot};
        let mut snapshot = ClientSnapshot {
            connection_generation: Some(ConnectionGeneration(1)),
            connection_status: ConnectionStatus::Connected,
            ..Default::default()
        };
        for (index, name) in ["slopes", "flux", "validity", "summary"]
            .into_iter()
            .enumerate()
        {
            let source = source(index as u32 + 2);
            snapshot.nodes.push(NodeSnapshot {
                identity: Some(source),
                name: name.into(),
                media_name: name.into(),
                media_class: "Data/Source".into(),
                ..Default::default()
            });
            snapshot.observations.push(ObservationSnapshot {
                id: ObservationId::new("wfs", ROLES[index]),
                kind: ObservationKind::NdArray,
                source,
                state: ObservationState::Established,
            });
            snapshot
                .ndarray_frames
                .insert(source, frame(index, sequence));
        }
        snapshot.ndarray_frames.insert(
            source(1),
            NdArrayFrameSnapshot {
                metadata_records: Vec::new(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                source: source(1),
                sample_revision: sequence,
                header: Some(header(sequence)),
                native_shape: vec![352, 352],
                native_rank: 2,
                rows: 352,
                columns: 352,
                element_type: NdArrayElementType::U16Le,
                layout: NdArrayLayout::RowMajor,
                schema: "pixels".into(),
                bytes: Arc::new(SampleBytes::new(vec![0; 352 * 352 * 2])),
            },
        );
        snapshot
    }

    #[test]
    fn discontinuous_complete_groups_preserve_overlays_and_owner_measurements() {
        for member in 0..5 {
            let mut data = data();
            let mut current = snapshot(9);
            let mut frames: Vec<_> = (1..=5)
                .map(|id| current.ndarray_frame(source(id)).unwrap().clone())
                .collect();
            frames[member].header.as_mut().unwrap().discontinuity = true;
            current.ndarray_observation_group_views.insert("wfs".into());
            current.ndarray_observation_groups.insert(
                "wfs".into(),
                crate::client::NdArrayObservationGroup { frames },
            );
            data.update(&current, "wfs", Some(source(1)));
            let pixels = &current.ndarray_observation_group("wfs").unwrap().frames[0];
            assert!(
                data.admitted_group_frame(current.ndarray_observation_group("wfs").unwrap())
                    .is_some()
            );
            let input = data.input(pixels).unwrap();
            assert_eq!(input.slope(0), Some([2., -3.]));
            assert_eq!(input.flux(0), Some(2000.));
            assert_eq!(input.validity(0), Some(true));
            assert_eq!(input.statistics().unwrap().slope_rms, 42.);
        }
    }

    #[test]
    fn explicit_groups_keep_owned_pixels_and_products_together_when_individuals_advance() {
        let now = Instant::now();
        let mut data = data();
        let complete = snapshot(7);
        let group = crate::client::NdArrayObservationGroup {
            frames: (0..5)
                .map(|index| {
                    complete
                        .ndarray_frame(source(index as u32 + 1))
                        .unwrap()
                        .clone()
                })
                .collect(),
        };
        let mut current = snapshot(9);
        current.ndarray_observation_group_views.insert("wfs".into());
        current
            .ndarray_observation_groups
            .insert("wfs".into(), group);
        data.update_at(&current, "wfs", Some(source(1)), now);
        let pixels = current.ndarray_observation_group("wfs").unwrap().frames[0].clone();
        assert_eq!(data.input(&pixels).unwrap().slope(0), Some([2.0, -3.0]));
        assert_eq!(data.input(&pixels).unwrap().flux(0), Some(2000.0));
        assert_eq!(data.input(&pixels).unwrap().validity(0), Some(true));
        assert!(
            data.input(current.ndarray_frame(source(1)).unwrap())
                .unwrap()
                .slope(0)
                .is_none()
        );
        for sequence in 10..20 {
            current.ndarray_frames = snapshot(sequence).ndarray_frames;
            data.update_at(
                &current,
                "wfs",
                Some(source(1)),
                now + Duration::from_millis(sequence),
            );
        }
        assert_eq!(data.input(&pixels).unwrap().slope(0), Some([2.0, -3.0]));
        assert_eq!(data.detector_samples.len(), 1);
        assert!(data.caches.iter().all(|cache| cache.samples.len() == 1));
        current.ndarray_observation_groups.clear();
        data.update_at(
            &current,
            "wfs",
            Some(source(1)),
            now + Duration::from_millis(21),
        );
        assert!(data.detector_samples.is_empty());
        assert!(data.caches.iter().all(|cache| cache.samples.is_empty()));
        // An explicit awaiting marker prevents the legacy globals from refilling caches.
        data.update_at(
            &current,
            "wfs",
            Some(source(1)),
            now + Duration::from_millis(22),
        );
        assert!(data.detector_samples.is_empty());
    }
    #[test]
    fn missing_frame_products_keep_the_summary_geometry_and_show_no_stale_numbers() {
        use crate::operator_view::{OverlaySpec, ShackHartmannWavefrontSensorOverlay};
        let now = Instant::now();
        let mut native = data();
        let snapshot = snapshot(7);
        native.update_at(&snapshot, "wfs", Some(source(1)), now);
        let spec = OverlaySpec::ShackHartmannWavefrontSensor(ShackHartmannWavefrontSensorOverlay {
            instrument: None,
            id: "wfs".into(),
            native_layout: Some(native.layout.clone()),
            native_products: native.products.clone().map(Box::new),
            layout: None,
            slopes: None,
            flux: None,
            validity: None,
            egui: None,
        });
        let mut overlay = super::super::WfsOverlay::new(spec, Default::default());
        overlay.native = Some(native);
        let context = egui::Context::default();
        use crate::view_panel::shack_hartmann::ShackHartmannMeasurement;
        for measurements in [
            ShackHartmannMeasurement::OPTIONS
                .map(|(measurement, _, _)| measurement)
                .to_vec(),
            vec![ShackHartmannMeasurement::MeanFlux],
            vec![],
        ] {
            let super::super::WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) =
                &mut overlay.presentation
            else {
                unreachable!()
            };
            layers.measurements = measurements.clone();
            let mut heights = Vec::new();
            for sequence in [7, 8, 7] {
                let mut frame = snapshot.ndarray_frame(source(1)).unwrap().clone();
                frame.header = Some(header(sequence));
                frame.sample_revision = sequence;
                let mut height = 0.0;
                let output = context.run_test_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(900.0, 200.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        overlay.show_summary(ui, &frame, None);
                        height = ui.min_rect().height();
                    },
                );
                let texts: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) => Some(text.galley.text()),
                        _ => None,
                    })
                    .collect();
                for (measurement, label, _) in ShackHartmannMeasurement::OPTIONS {
                    assert_eq!(
                        texts.iter().filter(|&&text| text == label).count(),
                        usize::from(measurements.contains(&measurement))
                            + usize::from(sequence == 7 && label == "Valid"),
                        "{label}"
                    );
                }
                assert!(texts.iter().all(|text| !text.contains("Waiting for")));
                // The selected subaperture has its own compact readout even
                // with all optional whole-sensor measurements turned off.
                assert!(texts.contains(&"Subaperture"));
                assert_eq!(texts.contains(&"—"), sequence == 8);
                assert_eq!(
                    texts.iter().filter(|&&text| text == "2000.000").count(),
                    if sequence == 7 {
                        usize::from(measurements.contains(&ShackHartmannMeasurement::MeanFlux))
                    } else {
                        0
                    }
                );
                heights.push(height);
            }
            assert_eq!(heights[0], heights[1]);
            assert_eq!(heights[1], heights[2]);
            if measurements.is_empty() {
                assert!(heights[0] > 0.0);
            }
        }
    }
    #[test]
    fn retained_tuple_uses_its_own_pixels_and_expires_from_first_gui_receipt() {
        let now = Instant::now();
        let mut data = data();
        let mut complete = snapshot(7);
        complete.ndarray_frames.get_mut(&source(1)).unwrap().bytes =
            Arc::new(SampleBytes::new(vec![7; 352 * 352 * 2]));
        data.update_at(&complete, "wfs", Some(source(1)), now);
        let mut ahead = complete.clone();
        let latest = ahead.ndarray_frames.get_mut(&source(1)).unwrap();
        latest.sample_revision = 8;
        latest.header = Some(header(8));
        latest.bytes = Arc::new(SampleBytes::new(vec![8; 352 * 352 * 2]));
        data.update_at(
            &ahead,
            "wfs",
            Some(source(1)),
            now + Duration::from_millis(33),
        );
        let latest = ahead.ndarray_frame(source(1)).unwrap();
        let retained = data.retained_frame(latest, now + MAX_FRAME_AGE).unwrap();
        assert_eq!(retained.sample_revision, 7);
        assert_eq!(retained.header, Some(header(7)));
        assert!(Arc::ptr_eq(
            &retained.bytes,
            &complete.ndarray_frame(source(1)).unwrap().bytes
        ));
        assert_eq!(retained.bytes[0], 7);
        assert_eq!(latest.bytes[0], 8);
        assert!(data.input(&*retained).unwrap().statistics().is_some());
        assert!(data.input(latest).unwrap().statistics().is_none());
        assert!(
            data.retained_frame(latest, now + MAX_FRAME_AGE + Duration::from_nanos(1))
                .is_none()
        );
        // Repeated presentation of the same source revision must not reset age.
        data.update_at(
            &ahead,
            "wfs",
            Some(source(1)),
            now + Duration::from_millis(60),
        );
        assert!(
            data.retained_frame(latest, now + Duration::from_millis(67))
                .is_none()
        );
        data.update_at(
            &snapshot(8),
            "wfs",
            Some(source(1)),
            now + Duration::from_millis(61),
        );
        assert!(
            data.retained_frame(latest, now + Duration::from_millis(62))
                .is_none()
        );
        assert!(data.input(latest).unwrap().statistics().is_some());
    }
    #[test]
    fn newest_complete_tuple_is_selected_without_sequence_or_timestamp_fusion() {
        let now = Instant::now();
        let mut data = data();
        data.update_at(&snapshot(7), "wfs", Some(source(1)), now);
        data.update_at(
            &snapshot(8),
            "wfs",
            Some(source(1)),
            now + Duration::from_millis(10),
        );
        let mut ahead = snapshot(8);
        let latest = ahead.ndarray_frames.get_mut(&source(1)).unwrap();
        latest.sample_revision = 9;
        latest.header = Some(header(9));
        data.update_at(
            &ahead,
            "wfs",
            Some(source(1)),
            now + Duration::from_millis(20),
        );
        let latest = ahead.ndarray_frame(source(1)).unwrap();
        let retained = data
            .retained_frame(latest, now + Duration::from_millis(21))
            .unwrap();
        assert_eq!(retained.header, Some(header(8)));
        let mut wrong_time = snapshot(9);
        wrong_time
            .ndarray_frames
            .get_mut(&source(4))
            .unwrap()
            .header
            .as_mut()
            .unwrap()
            .timestamp_nanoseconds = Some(901);
        data.update_at(
            &wrong_time,
            "wfs",
            Some(source(1)),
            now + Duration::from_millis(22),
        );
        assert_eq!(
            data.retained_frame(latest, now + Duration::from_millis(23))
                .unwrap()
                .header,
            Some(header(8))
        );
    }
    #[test]
    fn corruption_missing_timestamp_and_visibility_clear_complete_tuples() {
        let now = Instant::now();
        for invalid_product in [false, true] {
            let mut data = data();
            data.update_at(&snapshot(7), "wfs", Some(source(1)), now);
            let mut invalid = snapshot(8);
            invalid
                .ndarray_frames
                .get_mut(&source(if invalid_product { 2 } else { 1 }))
                .unwrap()
                .header
                .as_mut()
                .unwrap()
                .corrupted = true;
            data.update_at(
                &invalid,
                "wfs",
                Some(source(1)),
                now + Duration::from_millis(1),
            );
            assert!(data.detector_samples.is_empty());
            assert!(data.caches.iter().all(|cache| cache.samples.is_empty()));
        }
        let mut data = data();
        let mut no_timestamp = snapshot(7);
        no_timestamp
            .ndarray_frames
            .get_mut(&source(1))
            .unwrap()
            .header
            .as_mut()
            .unwrap()
            .timestamp_nanoseconds = None;
        data.update_at(&no_timestamp, "wfs", Some(source(1)), now);
        assert!(data.detector_samples.is_empty());
        data.update_at(&snapshot(7), "wfs", Some(source(1)), now);
        let mut intents = Vec::new();
        data.hide("wfs", &mut intents);
        assert!(data.detector_samples.is_empty());
        assert!(data.caches.iter().all(|cache| cache.samples.is_empty()));
        assert_eq!(intents.len(), 4);
    }
    #[test]
    fn same_identity_reset_cannot_resurrect_a_pre_reset_tuple() {
        let now = Instant::now();
        for product_first in [false, true] {
            let mut data = data();
            data.update_at(&snapshot(7), "wfs", Some(source(1)), now);
            let mut reset = snapshot(7);
            let frame = reset
                .ndarray_frames
                .get_mut(&source(if product_first { 2 } else { 1 }))
                .unwrap();
            frame.sample_revision = 8;
            frame.header = Some(header(0));
            frame.header.as_mut().unwrap().timestamp_nanoseconds = Some(999);
            data.update_at(
                &reset,
                "wfs",
                Some(source(1)),
                now + Duration::from_millis(1),
            );
            let latest = reset.ndarray_frame(source(1)).unwrap();
            assert!(
                data.retained_frame(latest, now + Duration::from_millis(2))
                    .is_none()
            );
            assert!(data.input(latest).unwrap().statistics().is_none());
            assert!(
                data.detector_samples
                    .iter()
                    .all(|sample| sample.frame.header != Some(header(7)))
            );
        }
    }
    #[test]
    fn caches_are_bounded_and_stale_or_replaced_sources_clear_values() {
        let mut data = data();
        for sequence in 1..=9 {
            data.update(&snapshot(sequence), "wfs", Some(source(1)));
        }
        assert!(
            data.caches
                .iter()
                .all(|cache| cache.samples.len() == CACHE_LENGTH)
        );
        assert_eq!(data.detector_samples.len(), CACHE_LENGTH);
        assert!(data.for_header(Some(header(9))).statistics().is_some());
        let mut stale = snapshot(10);
        stale.observations[0].state = ObservationState::Stale;
        data.update(&stale, "wfs", Some(source(1)));
        assert!(data.caches[0].samples.is_empty());
        assert!(data.for_header(Some(header(10))).statistics().is_none());
        let mut replaced = snapshot(11);
        replaced.nodes[0].identity = Some(NodeIdentity::with_object_serial(
            ConnectionGeneration(1),
            2,
            Some(99),
        ));
        data.update(&replaced, "wfs", Some(source(1)));
        assert!(data.caches[0].samples.is_empty());
        assert!(data.for_header(Some(header(11))).statistics().is_none());
        let mut disconnected = snapshot(12);
        disconnected.connection_status = ConnectionStatus::Disconnected;
        data.update(&disconnected, "wfs", Some(source(1)));
        assert!(data.caches.iter().all(|cache| cache.samples.is_empty()));
        assert!(data.detector_samples.is_empty());
        assert!(data.detector.is_none());
    }
}
