//! Bounded local engineering observation through the production native adapter.
//! Reads owned snapshots only; no RTC lifecycle or property commands.
#![allow(dead_code, missing_docs)]

#[cfg(test)]
#[path = "../crates/client/src/test_ui.rs"]
mod test_ui;

use pipewireao_gui_native::native_adapter;
#[cfg(test)]
use pipewireao_gui_native::pipewire_worker;

use pipewireao_gui::schemas;

use eframe::egui;
use native_adapter::NativeAdapter;
use pipewireao_gui::client::{
    AdapterEvent, AdapterRequest, ClientAdapter, ClientIntent, ClientModel, ConnectionStatus,
    GraphSnapshot, NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout, NodeIdentity,
    ObservationId, ObservationKind, ObservationState, SampleBytes, SampleHeader, SampleSnapshot,
    ViewBinding,
};
#[cfg(test)]
use pipewireao_gui::operator_view::parse_and_validate;
use pipewireao_gui::{
    operator_view::{
        ConfigLimits, OperatorViewDocument, OperatorViewSpec, OverlaySpec, SourceBinding,
        parse_and_validate_at,
    },
    view_panel::{
        DeformableMirrorValues, PanelContent, ViewPanel, ViewPanelOptions, ViewPresentation,
    },
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    num::NonZeroUsize,
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(30);
const SAMPLE_COUNT: usize = 256;
const MAX_SAMPLE_COUNT: usize = 4096;
const MAX_CAPTURED_OFFSET_ELEMENTS: usize = 4096;
// The adapter's shared tests also run when this example is a test target.
#[cfg(test)]
const MINIMUM_UPDATE_RATE_MILLIS: u64 = 20;
const MATCHED_FRAME_COUNT: usize = 32;
const MAX_VIEW_CONFIG_BYTES: usize = 4 * 1024 * 1024;
const USAGE: &str = "native-observation [--samples COUNT] REMOTE NODE MEDIA NODE MEDIA | native-observation [--samples COUNT] --view-config PATH REMOTE | native-observation --check-view-config PATH; COUNT must be 1..4096 (default 256)";

fn observation_sample_count(args: &[String]) -> Result<(usize, &[String]), String> {
    if args.first().is_none_or(|argument| argument != "--samples") {
        return Ok((SAMPLE_COUNT, args));
    }
    let count = args
        .get(1)
        .and_then(|argument| argument.parse::<usize>().ok())
        .filter(|count| (1..=MAX_SAMPLE_COUNT).contains(count))
        .ok_or("--samples requires an integer in 1..4096")?;
    if args
        .get(2)
        .is_some_and(|argument| argument == "--check-view-config")
    {
        return Err("--samples applies only to live observation".into());
    }
    if args.get(2).is_some_and(|argument| argument == "--samples") {
        return Err("--samples may be specified only once".into());
    }
    Ok((count, &args[2..]))
}

/// Bounded diagnostic samples; these timings are observer CPU costs, not GPU/present latency.
#[derive(Debug, Default)]
struct TimingSamples {
    milliseconds: Vec<f64>,
    count: usize,
    maximum: f64,
}
impl TimingSamples {
    fn record(&mut self, elapsed: Duration) {
        let milliseconds = elapsed.as_secs_f64() * 1000.0;
        self.count += 1;
        self.maximum = self.maximum.max(milliseconds);
        if self.milliseconds.len() < 4096 {
            self.milliseconds.push(milliseconds);
        }
    }
    fn report(&self) -> Value {
        let mut sorted = self.milliseconds.clone();
        sorted.sort_by(f64::total_cmp);
        let percentile = |fraction: f64| {
            sorted
                .get(((sorted.len().saturating_sub(1)) as f64 * fraction).round() as usize)
                .copied()
        };
        json!({"count": self.count, "retained_samples": sorted.len(), "samples_ms": self.milliseconds,
            "p50_ms": percentile(0.5),
            "p95_ms": percentile(0.95), "p99_ms": percentile(0.99), "maximum_ms": self.maximum})
    }
}

#[derive(Clone, Debug)]
struct FeedExpectation {
    schema: String,
    native_shape: Vec<u32>,
    native_rank: u32,
    rows: u32,
    columns: u32,
    element_type: NdArrayElementType,
}

#[derive(Clone, Debug, PartialEq)]
struct FeedFormat {
    native_shape: Vec<u32>,
    native_rank: u32,
    rows: u32,
    columns: u32,
    element_type: NdArrayElementType,
    layout: NdArrayLayout,
    schema: String,
}

struct Feed {
    node: String,
    media: String,
    source_binding: Option<SourceBinding>,
    observation: ObservationId,
    source: Option<NodeIdentity>,
    expectation: Option<FeedExpectation>,
    count: usize,
    last_revision: u64,
    format: Option<FeedFormat>,
    bytes: usize,
    min: f64,
    max: f64,
    nonfinite: usize,
    byte_hash: u64,
    last_header: Option<SampleHeader>,
    metadata_receipts: Vec<Value>,
    rejected_headers: usize,
    header_required: bool,
    last_receipt: Option<Instant>,
    receipt_gaps: TimingSamples,
    last_role_code_counts: Option<[usize; 4]>,
    last_offset_bytes: Option<Arc<SampleBytes>>,
}

impl Feed {
    fn new(index: usize, node: &str, media: &str) -> Self {
        Self {
            node: node.into(),
            media: media.into(),
            source_binding: None,
            observation: ObservationId::new(
                format!("native-observation-{index}"),
                ViewBinding::Source,
            ),
            source: None,
            expectation: None,
            count: 0,
            last_revision: 0,
            format: None,
            bytes: 0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            nonfinite: 0,
            byte_hash: 0,
            last_header: None,
            metadata_receipts: Vec::new(),
            rejected_headers: 0,
            header_required: true,
            last_receipt: None,
            receipt_gaps: TimingSamples::default(),
            last_role_code_counts: None,
            last_offset_bytes: None,
        }
    }

    fn resolve(&self, graph: &GraphSnapshot) -> Result<Option<NodeIdentity>, String> {
        let mut matches = graph.nodes.iter().filter(|node| {
            node.is_ndarray_source() && node.name == self.node && node.media_name == self.media
        });
        let Some(node) = matches.next() else {
            return Ok(None);
        };
        if matches.next().is_some() {
            return Err(format!("{} / {} is ambiguous", self.node, self.media));
        }
        node.identity
            .map(Some)
            .ok_or_else(|| format!("{} has no native node identity", self.node))
    }

    fn accept(&mut self, frame: NdArrayFrameSnapshot) -> Result<(), String> {
        if self.source != Some(frame.source) {
            return Err("Sample source differs from the selected native identity".into());
        }
        if frame.sample_revision <= self.last_revision {
            return Err(format!("{} sample revision did not advance", self.node));
        }
        let element_size: usize = match frame.element_type {
            NdArrayElementType::Bool8 | NdArrayElementType::U8 => 1,
            NdArrayElementType::U16Le => 2,
            NdArrayElementType::F32Le => 4,
            NdArrayElementType::F64Le => 8,
            other => return Err(format!("Unsupported engineering sample type: {other:?}")),
        };
        if frame.native_shape.is_empty()
            || frame.native_shape.len() > pipewireao_gui::client::MAX_NDARRAY_DIMENSIONS
            || frame.native_rank as usize != frame.native_shape.len()
            || frame.native_shape.contains(&0)
        {
            return Err("Invalid native ndarray dimensions".into());
        }
        let expected = frame
            .native_shape
            .iter()
            .try_fold(element_size, |bytes, &extent| {
                bytes.checked_mul(extent as usize)
            })
            .ok_or_else(|| "Native ndarray dimensions overflow".to_owned())?;
        if frame.bytes.len() != expected {
            return Err(format!(
                "{} has {} bytes; expected {expected}",
                self.node,
                frame.bytes.len()
            ));
        }
        let format = FeedFormat {
            native_shape: frame.native_shape.clone(),
            native_rank: frame.native_rank,
            rows: frame.rows,
            columns: frame.columns,
            element_type: frame.element_type,
            layout: frame.layout,
            schema: frame.schema.clone(),
        };
        if self.expectation.as_ref().is_some_and(|expected| {
            frame.schema != expected.schema
                || frame.native_shape != expected.native_shape
                || frame.native_rank != expected.native_rank
                || frame.rows != expected.rows
                || frame.columns != expected.columns
                || frame.element_type != expected.element_type
        }) {
            return Err(format!(
                "{} sample differs from its declared native format",
                self.node
            ));
        }
        if self
            .format
            .as_ref()
            .is_some_and(|previous| previous != &format)
        {
            return Err(format!("{} changed format during observation", self.node));
        }
        if self.expectation.is_some() && (self.header_required || frame.header.is_some()) {
            let header = frame
                .header
                .ok_or_else(|| format!("{} has no copied SPA Header", self.node))?;
            if self.header_required && header.timestamp_nanoseconds.is_none() {
                return Err(format!("{} has no SPA Header PTS", self.node));
            }
            if header.corrupted || header.discontinuity {
                self.rejected_headers += 1;
                self.last_revision = frame.sample_revision;
                return Ok(());
            }
            if self
                .last_header
                .is_some_and(|previous| previous.sequence == header.sequence)
            {
                self.last_revision = frame.sample_revision;
                return Ok(());
            }
            if self
                .last_header
                .is_some_and(|previous| previous.sequence > header.sequence)
            {
                return Err(format!("{} SPA Header sequence regressed", self.node));
            }
        }
        // Traverse packed native element order directly. No transpose, reshape,
        // actuator projection, or conversion of the retained sample bytes.
        let mut role_code_counts = (frame.element_type == NdArrayElementType::U8
            && frame.schema == crate::schemas::PDM_CORRECTION_ROLE_V1)
            .then_some([0_usize; 4]);
        for bytes in frame.bytes.chunks_exact(element_size) {
            if let Some(counts) = &mut role_code_counts {
                let count = counts.get_mut(usize::from(bytes[0])).ok_or_else(|| {
                    format!("{} contains an invalid correction-role code", self.node)
                })?;
                *count += 1;
            }
            let value = match frame.element_type {
                NdArrayElementType::Bool8 if bytes[0] <= 1 => f64::from(bytes[0]),
                NdArrayElementType::U8 => f64::from(bytes[0]),
                NdArrayElementType::Bool8 => {
                    return Err(format!("{} contains an invalid BOOL8 value", self.node));
                }
                NdArrayElementType::U16Le => {
                    f64::from(u16::from_le_bytes(bytes.try_into().unwrap()))
                }
                NdArrayElementType::F32Le => {
                    f64::from(f32::from_le_bytes(bytes.try_into().unwrap()))
                }
                NdArrayElementType::F64Le => f64::from_le_bytes(bytes.try_into().unwrap()),
                _ => unreachable!("validated engineering sample type"),
            };
            if value.is_finite() {
                self.min = self.min.min(value);
                self.max = self.max.max(value);
            } else {
                self.nonfinite += 1;
            }
        }
        if self.nonfinite != 0 {
            return Err(format!(
                "{} contains {} nonfinite values",
                self.node, self.nonfinite
            ));
        }
        // A compact, order-sensitive fingerprint of the final owned bytes,
        // not evidence of RTC frame identity or scientific equivalence.
        self.byte_hash = frame
            .bytes
            .iter()
            .fold(0xcbf29ce484222325u64, |hash, byte| {
                (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
            });
        let received = Instant::now();
        if let Some(previous) = self.last_receipt.replace(received) {
            self.receipt_gaps.record(received.duration_since(previous));
        }
        self.count += 1;
        self.last_revision = frame.sample_revision;
        self.last_header = frame.header;
        if self.metadata_receipts.len() < 64 {
            self.metadata_receipts.push(json!({
                "publication_sequence": frame.header.map(|header| header.sequence),
                "records": frame.metadata_records.iter().map(|record| json!({
                    "type_id": record.type_id, "name": record.name,
                    "validity": record.validity, "fields": record.fields, "bytes": record.bytes,
                })).collect::<Vec<_>>(),
                "acquisition": frame.acquisition.map(|identity| json!({
                    "domain": identity.domain, "generation": identity.generation,
                    "sequence": identity.sequence,
                })),
                "optical_classification": frame.optical_classification.map(|value| format!("{value:?}")),
                "trigger_classification": frame.trigger_classification.map(|value| format!("{value:?}")),
            }));
        }
        self.format = Some(format);
        self.bytes = expected;
        self.last_role_code_counts = role_code_counts;
        // SampleBytes owns a Vec copied by the observer: this retains one
        // bounded latest snapshot, never an RTC/PipeWire lease. Serialization
        // happens only when report() runs after adapter detachment.
        self.last_offset_bytes = (frame.schema == crate::schemas::PDM_ENGINEERING_OFFSET_V1
            && frame.element_type == NdArrayElementType::F32Le
            && frame.native_rank == 1
            && frame.header.is_some_and(|header| {
                header.timestamp_nanoseconds.is_some() && !header.corrupted && !header.discontinuity
            })
            && expected <= MAX_CAPTURED_OFFSET_ELEMENTS * size_of::<f32>())
        .then(|| Arc::clone(&frame.bytes));
        Ok(())
    }

    fn record_optical_selections(&mut self, model: &ClientModel) {
        if self.count > 64 {
            return;
        }
        use pipewireao_gui::operator_view::{OpticalClassification as O, TriggerState as T};
        let Some(source) = self.source else { return };
        let mut selections = Vec::new();
        for optical in [O::Fringed, O::Unfringed] {
            for trigger in [None, Some(T::Low), Some(T::High)] {
                let binding = SourceBinding {
                    node_name: self.node.clone(),
                    media_name: self.media.clone(),
                    optical_classification: Some(optical),
                    trigger_state: trigger,
                };
                let selected = model.snapshot().ndarray_frame_for_binding(source, &binding);
                selections.push(json!({
                    "optical": format!("{optical:?}"),
                    "trigger": trigger.map(|value| format!("{value:?}")),
                    "selected_publication": selected.and_then(|frame| frame.header.map(|header| header.sequence)),
                }));
            }
        }
        if let Some(receipt) = self.metadata_receipts.last_mut() {
            receipt["optical_selections"] = json!(selections);
        }
    }

    fn report(&self) -> Value {
        let FeedFormat {
            native_shape,
            native_rank,
            rows,
            columns,
            element_type,
            layout,
            schema,
        } = self.format.as_ref().unwrap();
        let source = self.source.unwrap();
        json!({
            "node_name": self.node, "media_name": self.media,
            "connection_generation": source.connection_generation.0,
            "object_id": source.object_id, "object_serial": source.object_serial,
            "samples": self.count, "last_sample_revision": self.last_revision,
            "native_shape": native_shape, "native_rank": native_rank,
            "renderer_rows": rows, "renderer_columns": columns,
            "element_type": format!("{element_type:?}"), "schema": schema,
            "layout": format!("{layout:?}"),
            "byte_length": self.bytes, "min": self.min, "max": self.max,
            "nonfinite": self.nonfinite,
            "last_role_code_counts_0_1_2_3": self.last_role_code_counts,
            "last_engineering_offset_f32le_bytes": self.last_offset_bytes.as_ref().map(|bytes| &bytes[..]),
            "sample_metadata_receipts": self.metadata_receipts,
            "sample_metadata_receipts_truncated": self.count > self.metadata_receipts.len(),
            "last_native_bytes_fnv1a64": format!("{:016x}", self.byte_hash)
            ,"last_spa_header": self.last_header.map(|header| json!({
                "sequence": header.sequence, "pts_nanoseconds": header.timestamp_nanoseconds,
                "flags": header.flags, "offset": header.offset,
                "corrupted": header.corrupted, "discontinuity": header.discontinuity,
            })), "rejected_spa_headers": self.rejected_headers,
            "owned_snapshot_receipt_gaps": self.receipt_gaps.report()
        })
    }
}

struct MappedSetup {
    sample_count: usize,
    feeds: Vec<Feed>,
    dm_products: Vec<(DeformableMirrorValues, usize)>,
    shape_control: bool,
    has_shwfs: bool,
    demanded_feed: usize,
    view_ids: [String; 2],
    subaperture_count: usize,
    actuator_count: usize,
}

fn load_view_document(path: &Path) -> Result<OperatorViewDocument, String> {
    let metadata = std::fs::metadata(path).map_err(|error| {
        format!(
            "could not inspect operator-view config {}: {error}",
            path.display()
        )
    })?;
    if metadata.len() > MAX_VIEW_CONFIG_BYTES as u64 {
        return Err(format!(
            "operator-view config exceeds the {} byte limit",
            MAX_VIEW_CONFIG_BYTES
        ));
    }
    let file = File::open(path).map_err(|error| {
        format!(
            "could not read operator-view config {}: {error}",
            path.display()
        )
    })?;
    let mut bytes = Vec::new();
    file.take((MAX_VIEW_CONFIG_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            format!(
                "could not read operator-view config {}: {error}",
                path.display()
            )
        })?;
    if bytes.len() > MAX_VIEW_CONFIG_BYTES {
        return Err(format!(
            "operator-view config exceeds the {} byte limit",
            MAX_VIEW_CONFIG_BYTES
        ));
    }
    let source = std::str::from_utf8(&bytes)
        .map_err(|error| format!("operator-view config is not UTF-8: {error}"))?;
    parse_and_validate_at(
        source,
        path.parent().unwrap_or_else(|| Path::new(".")),
        ConfigLimits {
            max_views: NonZeroUsize::new(64).unwrap(),
            max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
            max_title_bytes: NonZeroUsize::new(160).unwrap(),
        },
    )
    .map_err(|error| format!("invalid operator-view config: {error}"))
}

fn append_feedback_feeds(
    feedback: Option<&pipewireao_gui::operator_view::NativeDeformableMirrorFeedback>,
    dm_id: &str,
    count: usize,
    feeds: &mut Vec<Feed>,
) -> Result<(), String> {
    if let Some(feedback) = feedback {
        let columns = u32::try_from(count)
            .map_err(|_| "DM feedback command count exceeds native format range")?;
        for (role, product, element_type) in [
            (
                ViewBinding::CorrectionRole,
                &feedback.correction_role,
                NdArrayElementType::U8,
            ),
            (
                ViewBinding::ConstraintFeedback,
                &feedback.constraint_feedback,
                NdArrayElementType::F32Le,
            ),
        ] {
            let mut feed = Feed::new(
                feeds.len(),
                &product.source.node_name,
                &product.source.media_name,
            );
            feed.source_binding = Some(product.source.clone());
            feed.observation = ObservationId::new(dm_id, role);
            feed.expectation = Some(FeedExpectation {
                schema: product.expected_schema.clone(),
                native_shape: vec![columns],
                native_rank: 1,
                rows: 1,
                columns,
                element_type,
            });
            feeds.push(feed);
        }
    }
    Ok(())
}

fn mapped_dm_only_setup(document: &OperatorViewDocument) -> Result<MappedSetup, String> {
    let mut views = document.views().iter().filter_map(|view| match view {
        OperatorViewSpec::DeformableMirrorActuatorMap(view) if view.native_demanded.is_some() => {
            Some(view)
        }
        _ => None,
    });
    let view = views
        .next()
        .ok_or("DM-only observation requires a declared native demanded source")?;
    if views.next().is_some() {
        return Err("DM-only observation requires exactly one native DM view".into());
    }
    let mut feeds = Vec::new();
    let mut dm_products = Vec::new();
    let mut actuator_count = 0;
    for (product, binding, required) in [
        (
            DeformableMirrorValues::Demanded,
            view.native_demanded.as_deref(),
            true,
        ),
        (
            DeformableMirrorValues::Applied,
            view.native_applied.as_deref(),
            true,
        ),
        (
            DeformableMirrorValues::EngineeringOffset,
            view.native_engineering_offset.as_deref(),
            true,
        ),
        (
            DeformableMirrorValues::Residual,
            view.native_residual.as_deref(),
            false,
        ),
    ] {
        let Some(binding) = binding else {
            if required {
                return Err("DM-only qualification requires declared demanded, applied and engineering-offset sources".into());
            }
            continue;
        };
        let role = match product {
            DeformableMirrorValues::Demanded => ViewBinding::Demanded,
            DeformableMirrorValues::Applied => ViewBinding::Applied,
            DeformableMirrorValues::EngineeringOffset => ViewBinding::EngineeringOffset,
            DeformableMirrorValues::Residual => ViewBinding::Residual,
        };
        let count = binding.layout.command_positions().len();
        let columns = u32::try_from(count).map_err(|_| {
            if product == DeformableMirrorValues::Residual {
                "DM residual vector length exceeds native format range"
            } else {
                "DM vector length exceeds native format range"
            }
        })?;
        let mut feed = Feed::new(
            feeds.len(),
            &binding.source.node_name,
            &binding.source.media_name,
        );
        feed.source_binding = Some(binding.source.clone());
        feed.observation = ObservationId::new(&view.id, role);
        feed.expectation = Some(FeedExpectation {
            schema: binding.expected_schema.clone(),
            native_shape: vec![columns],
            native_rank: 1,
            rows: 1,
            columns,
            element_type: NdArrayElementType::F32Le,
        });
        feed.header_required = false;
        if feeds
            .iter()
            .any(|prior: &Feed| prior.node == feed.node && prior.media == feed.media)
        {
            return Err("DM selectors must identify distinct owner sources".into());
        }
        feeds.push(feed);
        if product == DeformableMirrorValues::Demanded {
            actuator_count = count;
        } else {
            dm_products.push((product, count));
        }
    }
    append_feedback_feeds(
        view.native_feedback.as_deref(),
        &view.id,
        actuator_count,
        &mut feeds,
    )?;
    Ok(MappedSetup {
        sample_count: SAMPLE_COUNT,
        feeds,
        dm_products,
        shape_control: view.native_shape_control.is_some(),
        has_shwfs: false,
        demanded_feed: 0,
        view_ids: [String::new(), view.id.clone()],
        subaperture_count: 0,
        actuator_count,
    })
}

fn mapped_setup(document: &OperatorViewDocument) -> Result<MappedSetup, String> {
    let has_shwfs = document.overlays().iter().any(|overlay| {
        matches!(overlay,
        OverlaySpec::ShackHartmannWavefrontSensor(spec) if spec.native_layout.is_some())
    });
    if !has_shwfs {
        return mapped_dm_only_setup(document);
    }
    if document.views().len() != 2 || document.overlays().len() != 1 {
        return Err(
            "mapped observation config must contain one native SHWFS view and one native DM view"
                .into(),
        );
    }
    let (overlay_id, native_layout, native_products) = document
        .overlays()
        .iter()
        .find_map(|overlay| match overlay {
            OverlaySpec::ShackHartmannWavefrontSensor(spec) => spec
                .native_layout
                .as_ref()
                .zip(spec.native_products.as_deref())
                .map(|(layout, products)| (spec.id.as_str(), layout.clone(), products.clone())),
            _ => None,
        })
        .ok_or_else(|| {
            "config has no native SHWFS detector layout and associated products".to_owned()
        })?;
    let (wfs_id, wfs_source) = document
        .views()
        .iter()
        .find_map(|view| match view {
            OperatorViewSpec::NdArray(view) if view.overlay.as_deref() == Some(overlay_id) => {
                Some((view.id.clone(), view.source.clone()))
            }
            _ => None,
        })
        .ok_or_else(|| "native SHWFS layout is not attached to an ndarray view".to_owned())?;
    let (dm_id, native_demand, native_applied, native_offset, native_residual, shape_control) =
        document
            .views()
            .iter()
            .find_map(|view| match view {
                OperatorViewSpec::DeformableMirrorActuatorMap(view) => {
                    view.native_demanded.as_ref().map(|demand| {
                        (
                            view.id.clone(),
                            demand.clone(),
                            view.native_applied.clone(),
                            view.native_engineering_offset.clone(),
                            view.native_residual.clone(),
                            view.native_shape_control.is_some(),
                        )
                    })
                }
                _ => None,
            })
            .ok_or_else(|| "config has no native DM demanded vector".to_owned())?;
    if document
        .views()
        .iter()
        .any(|view| view.id() != wfs_id && view.id() != dm_id)
    {
        return Err("mapped observation config contains an unrelated view".into());
    }
    let sources = [
        &wfs_source,
        &native_demand.source,
        &native_products.slopes.source,
        &native_products.flux.source,
        &native_products.validity.source,
    ];
    for (index, source) in sources.iter().enumerate() {
        if sources[..index].contains(source) {
            return Err("All five mapped selectors must identify distinct sources".into());
        }
    }

    let mut wfs_feed = Feed::new(0, &wfs_source.node_name, &wfs_source.media_name);
    wfs_feed.source_binding = Some(wfs_source);
    wfs_feed.observation = ObservationId::new(&wfs_id, ViewBinding::Source);
    wfs_feed.expectation = Some(FeedExpectation {
        schema: native_layout.expected_schema,
        native_shape: vec![
            native_layout.detector_shape[0],
            native_layout.detector_shape[1],
        ],
        native_rank: 2,
        rows: native_layout.detector_shape[0],
        columns: native_layout.detector_shape[1],
        element_type: NdArrayElementType::U16Le,
    });
    let mut dm_feed = Feed::new(
        1,
        &native_demand.source.node_name,
        &native_demand.source.media_name,
    );
    dm_feed.source_binding = Some(native_demand.source.clone());
    dm_feed.observation = ObservationId::new(&dm_id, ViewBinding::Demanded);
    let actuator_count = native_demand.layout.command_positions().len();
    let actuator_count_u32 = u32::try_from(actuator_count)
        .map_err(|_| "configured DM actuator count exceeds the native format range".to_owned())?;
    dm_feed.expectation = Some(FeedExpectation {
        schema: native_demand.expected_schema,
        native_shape: vec![actuator_count_u32],
        native_rank: 1,
        rows: 1,
        columns: actuator_count_u32,
        element_type: NdArrayElementType::F32Le,
    });
    let subaperture_count = native_layout.subaperture_origins.len();
    let count = u32::try_from(subaperture_count)
        .map_err(|_| "configured subaperture count exceeds the native format range".to_owned())?;
    let product_feed = |index,
                        product: &pipewireao_gui::operator_view::NativeShackHartmannProduct,
                        binding,
                        rank,
                        rows,
                        columns,
                        element_type| {
        let mut feed = Feed::new(index, &product.source.node_name, &product.source.media_name);
        feed.source_binding = Some(product.source.clone());
        feed.observation = ObservationId::new(&wfs_id, binding);
        feed.expectation = Some(FeedExpectation {
            schema: product.expected_schema.clone(),
            native_shape: if rank == 1 {
                vec![columns]
            } else {
                vec![rows, columns]
            },
            native_rank: rank,
            rows,
            columns,
            element_type,
        });
        feed
    };
    let slopes = product_feed(
        2,
        &native_products.slopes,
        ViewBinding::Slopes,
        2,
        count,
        2,
        NdArrayElementType::F32Le,
    );
    let flux = product_feed(
        3,
        &native_products.flux,
        ViewBinding::Flux,
        1,
        1,
        count,
        NdArrayElementType::F32Le,
    );
    let validity = product_feed(
        4,
        &native_products.validity,
        ViewBinding::Validity,
        1,
        1,
        count,
        NdArrayElementType::Bool8,
    );
    let mut feeds = vec![wfs_feed, dm_feed, slopes, flux, validity];
    let mut dm_products = Vec::new();
    for (product, binding) in [
        (DeformableMirrorValues::Applied, native_applied),
        (DeformableMirrorValues::EngineeringOffset, native_offset),
        (DeformableMirrorValues::Residual, native_residual),
    ] {
        if let Some(binding) = binding {
            let role = match product {
                DeformableMirrorValues::Applied => ViewBinding::Applied,
                DeformableMirrorValues::EngineeringOffset => ViewBinding::EngineeringOffset,
                DeformableMirrorValues::Residual => ViewBinding::Residual,
                _ => unreachable!(),
            };
            let count = binding.layout.command_positions().len();
            let columns = u32::try_from(count)
                .map_err(|_| "DM product command count exceeds native format range")?;
            let mut feed = Feed::new(
                feeds.len(),
                &binding.source.node_name,
                &binding.source.media_name,
            );
            feed.source_binding = Some(binding.source.clone());
            feed.observation = ObservationId::new(&dm_id, role);
            feed.expectation = Some(FeedExpectation {
                schema: binding.expected_schema.clone(),
                native_shape: vec![columns],
                native_rank: 1,
                rows: 1,
                columns,
                element_type: NdArrayElementType::F32Le,
            });
            // Applied/offset independently adopted products may carry a delayed
            // or absent frame association; never require detector coherence.
            feed.header_required = false;
            feeds.push(feed);
            dm_products.push((product, count));
        }
    }
    let feedback = document.views().iter().find_map(|view| match view {
        OperatorViewSpec::DeformableMirrorActuatorMap(view) => view.native_feedback.as_deref(),
        _ => None,
    });
    append_feedback_feeds(feedback, &dm_id, actuator_count, &mut feeds)?;
    for (index, feed) in feeds.iter().enumerate() {
        if feeds[..index]
            .iter()
            .any(|earlier| earlier.node == feed.node && earlier.media == feed.media)
        {
            return Err("Mapped selectors must identify distinct owner sources".into());
        }
    }
    Ok(MappedSetup {
        sample_count: SAMPLE_COUNT,
        feeds,
        dm_products,
        shape_control,
        has_shwfs: true,
        demanded_feed: 1,
        view_ids: [wfs_id, dm_id],
        subaperture_count,
        actuator_count,
    })
}

fn submit_observation_requests(
    adapter: &mut NativeAdapter,
    model: &mut ClientModel,
    requests: Vec<AdapterRequest>,
) -> Result<(), String> {
    for request in requests {
        if !matches!(
            request,
            AdapterRequest::RequestObservation { .. } | AdapterRequest::StopObservation { .. }
        ) {
            return Err("mapped observation produced a non-observation adapter request".into());
        }
        adapter.submit(request.clone())?;
        model.adapter_submission_succeeded(&request);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
struct RenderedPrimitives {
    subaperture_boxes: usize,
    flux_glyphs: usize,
    slope_segments: usize,
    valid_markers: usize,
    invalid_segments: usize,
    actuator_outlines: usize,
    actuator_fills: usize,
}

impl RenderedPrimitives {
    fn count(&mut self, shape: &egui::Shape, wfs: bool, canvas: Option<egui::Rect>) {
        // Fresh presentation is restored below to opacity 0.85, with all layers
        // visible. These are the existing production painters' exact styles.
        let alpha = (0.85_f32 * 255.0).round() as u8;
        let color = |r, g, b| egui::Color32::from_rgba_unmultiplied(r, g, b, alpha);
        match shape {
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    self.count(shape, wfs, canvas);
                }
            }
            egui::Shape::Rect(rect)
                if wfs && rect.stroke.width == 1.0 && rect.stroke.color == color(100, 220, 255) =>
            {
                self.subaperture_boxes += 1
            }
            egui::Shape::Circle(circle) if wfs => {
                if circle.fill == egui::Color32::from_rgba_unmultiplied(255, 205, 70, alpha / 2) {
                    self.flux_glyphs += 1;
                }
                if circle.stroke.width == 1.0 && circle.stroke.color == color(90, 255, 140) {
                    self.valid_markers += 1;
                }
            }
            egui::Shape::Circle(circle)
                if !wfs && canvas.is_some_and(|canvas| canvas.contains(circle.center)) =>
            {
                if circle.stroke.width == 1.0
                    && circle.stroke.color == egui::Color32::from_gray(150)
                {
                    self.actuator_outlines += 1;
                }
                if circle.fill.a() > 0 {
                    self.actuator_fills += 1;
                }
            }
            egui::Shape::LineSegment { stroke, .. } if wfs => {
                if stroke.width == 1.5 && stroke.color == color(80, 255, 140) {
                    self.slope_segments += 1;
                }
                if stroke.width == 2.0 && stroke.color == color(255, 75, 75) {
                    self.invalid_segments += 1;
                }
            }
            _ => {}
        }
    }

    fn qualifies(self, subapertures: usize, actuators: usize) -> bool {
        self.subaperture_boxes == subapertures
            && self.flux_glyphs == subapertures
            && self.slope_segments > 0
            && self.invalid_segments.is_multiple_of(2)
            && self.valid_markers + self.invalid_segments / 2 == subapertures
            && self.actuator_fills.max(self.actuator_outlines) == actuators
    }
}

#[derive(Debug, Default)]
struct DmHeaderMatches {
    demanded: BTreeMap<(u64, i64), Vec<f32>>,
    applied: BTreeMap<(u64, i64), Vec<f32>>,
    pairs: usize,
    identical_vectors: usize,
    differing_extents: usize,
    maximum_absolute_difference: f64,
}

impl DmHeaderMatches {
    fn observe(&mut self, role: ViewBinding, frame: &NdArrayFrameSnapshot) {
        if !matches!(role, ViewBinding::Demanded | ViewBinding::Applied) {
            return;
        }
        let Some(header) = frame
            .header
            .filter(|header| !header.corrupted && !header.discontinuity)
        else {
            return;
        };
        let Some(pts) = header.timestamp_nanoseconds else {
            return;
        };
        let key = (header.sequence, pts);
        let values = frame
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .collect::<Vec<_>>();
        let (own, other) = if role == ViewBinding::Demanded {
            (&mut self.demanded, &mut self.applied)
        } else {
            (&mut self.applied, &mut self.demanded)
        };
        if let Some(other) = other.remove(&key) {
            self.pairs += 1;
            if values.len() != other.len() {
                self.differing_extents += 1;
            } else {
                if values
                    .iter()
                    .zip(&other)
                    .all(|(value, other)| value.to_bits() == other.to_bits())
                {
                    self.identical_vectors += 1;
                }
                for (value, other) in values.iter().zip(other) {
                    self.maximum_absolute_difference = self
                        .maximum_absolute_difference
                        .max((f64::from(*value) - f64::from(other)).abs());
                }
            }
        } else {
            own.insert(key, values);
            while own.len() > 64 {
                own.pop_first();
            }
        }
    }

    fn report(&self) -> Value {
        json!({"matching_header_sequence_and_pts_pairs": self.pairs,
            "identical_raw_vectors": self.identical_vectors,
            "differing_extents": self.differing_extents,
            "maximum_absolute_difference": (self.pairs > self.differing_extents).then_some(self.maximum_absolute_difference),
            "unmatched_demanded": self.demanded.len(), "unmatched_applied": self.applied.len(),
            "pairing_required_for_completion": false})
    }
}

fn dm_product_label(product: DeformableMirrorValues) -> &'static str {
    match product {
        DeformableMirrorValues::Demanded => "Demanded",
        DeformableMirrorValues::Applied => "Applied",
        DeformableMirrorValues::EngineeringOffset => "Offset",
        DeformableMirrorValues::Residual => "Residual",
    }
}

fn count_native_dm_output(output: &egui::FullOutput) -> usize {
    let canvas = output.shapes.iter().find_map(|shape| match &shape.shape {
        egui::Shape::Rect(rect) if rect.fill == egui::Color32::from_gray(14) => Some(rect.rect),
        _ => None,
    });
    let mut primitives = RenderedPrimitives::default();
    for shape in &output.shapes {
        primitives.count(&shape.shape, false, canvas);
    }
    primitives.actuator_fills.max(primitives.actuator_outlines)
}

#[derive(Debug, Default)]
struct RenderReceipt {
    attempts: usize,
    frames: usize,
    distinct_matched_sequences: usize,
    primitives: RenderedPrimitives,
    matched_header: Option<SampleHeader>,
    product_rendered_frames: BTreeMap<String, usize>,
    dm_pairs: DmHeaderMatches,
    fresh_wfs_render: TimingSamples,
    unchanged_wfs_render: TimingSamples,
    fresh_wfs_tessellation: TimingSamples,
    unchanged_wfs_tessellation: TimingSamples,
    native_correction_role_frames: usize,
    native_constraint_feedback_frames: usize,
    wfs_waiting_after_first_match: usize,
    wfs_waiting_headers: Vec<Value>,
}

fn is_constraint_feedback_status(label: &str) -> bool {
    matches!(label, "Within limits" | "At limit")
        || label
            .strip_prefix("Clipping: ")
            .is_some_and(|count| count.parse::<usize>().is_ok())
}

fn observe_mapped(
    adapter: &mut NativeAdapter,
    setup: &mut MappedSetup,
    panels: &mut [ViewPanel],
    context: &egui::Context,
    model: &mut ClientModel,
    deadline: Instant,
) -> Result<RenderReceipt, String> {
    let mut receipt = RenderReceipt::default();
    let sample_count = setup.sample_count;
    let feeds = &mut setup.feeds;
    let view_ids = &setup.view_ids;
    let required_feeds = if setup.has_shwfs { 5 } else { feeds.len() };
    loop {
        let mut requests = Vec::new();
        for event in adapter.poll() {
            let connected_graph = matches!(
                &event,
                AdapterEvent::Graph { snapshot, .. }
                    if snapshot.connection_status == ConnectionStatus::Connected
            );
            match &event {
                AdapterEvent::Sample {
                    sample: SampleSnapshot::NdArray(frame),
                    ..
                } => {
                    if let Some(feed) = feeds
                        .iter_mut()
                        .find(|feed| feed.source == Some(frame.source))
                    {
                        let before = feed.count;
                        feed.accept(frame.clone())?;
                        if feed.count > before {
                            receipt.dm_pairs.observe(feed.observation.binding, frame);
                        }
                    }
                }
                AdapterEvent::ObservationInvalidated {
                    source, diagnostic, ..
                } if feeds.iter().any(|feed| feed.source == Some(*source)) => {
                    return Err(format!("Observation invalidated: {diagnostic:?}"));
                }
                AdapterEvent::Disconnected { diagnostic, .. } => {
                    return Err(format!("Native adapter disconnected: {diagnostic:?}"));
                }
                _ => {}
            }
            requests.extend(model.reduce_event(event));
            if connected_graph {
                for feed in feeds.iter_mut() {
                    let binding = feed
                        .source_binding
                        .as_ref()
                        .expect("mapped feeds carry their configured source binding");
                    let resolved = model
                        .snapshot()
                        .resolve_ndarray_source(binding)
                        .and_then(|node| node.identity);
                    if let Some(source) = feed.source {
                        if resolved != Some(source) {
                            return Err(format!(
                                "{} disappeared or changed identity; no rebind",
                                feed.node
                            ));
                        }
                    } else if let Some(source) = resolved {
                        feed.source = Some(source);
                    }
                }
            }
        }
        requests.extend(model.reconcile_observations());
        submit_observation_requests(adapter, model, requests)?;

        let snapshot = model.snapshot();
        for panel in panels.iter_mut() {
            panel.update(snapshot);
        }
        let mut primitives = RenderedPrimitives::default();
        let mut intents = Vec::<ClientIntent>::new();
        for panel in panels.iter_mut() {
            let index = view_ids.iter().position(|id| id == panel.id());
            let render_started = Instant::now();
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    panel.show_content(
                        ui,
                        snapshot,
                        ViewPanelOptions {
                            show_tooltips: false,
                            direct_engineering_access: false,
                            content: PanelContent::Display,
                        },
                        &mut intents,
                    );
                },
            );
            // Production panel drawing is presentation-only; request the
            // configured primary products explicitly for this active panel.
            panel.request_primary_observations(&mut intents);
            if index == Some(1) {
                let has_text = |label| {
                    output.shapes.iter().any(|shape| {
                        matches!(&shape.shape,
                    egui::Shape::Text(text) if text.galley.text() == label)
                    })
                };
                if has_text("Roles ✓") {
                    receipt.native_correction_role_frames += 1;
                }
                if output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text)
                        if is_constraint_feedback_status(text.galley.text()))
                }) {
                    receipt.native_constraint_feedback_frames += 1;
                }
            }
            let fresh_texture = !output.textures_delta.set.is_empty();
            if setup.has_shwfs && index == Some(0) && feeds[0].count > 2 {
                let timing = if !fresh_texture {
                    &mut receipt.unchanged_wfs_render
                } else {
                    &mut receipt.fresh_wfs_render
                };
                timing.record(render_started.elapsed());
            }
            if let Some(index) = index {
                // Legend markers use the same stroke as actuator outlines;
                // only primitives inside the DM canvas represent actuators.
                let canvas = output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.fill == egui::Color32::from_gray(14) => {
                        Some(rect.rect)
                    }
                    _ => None,
                });
                for shape in &output.shapes {
                    primitives.count(&shape.shape, index == 0, canvas);
                }
            }
            if setup.has_shwfs
                && index == Some(0)
                && receipt.matched_header.is_some()
                && primitives.flux_glyphs != setup.subaperture_count
            {
                receipt.wfs_waiting_after_first_match += 1;
                if receipt.wfs_waiting_headers.len() < 16 {
                    receipt.wfs_waiting_headers.push(json!(
                        feeds
                            .iter()
                            .filter(|feed| matches!(
                                feed.observation.binding,
                                ViewBinding::Source
                                    | ViewBinding::Slopes
                                    | ViewBinding::Flux
                                    | ViewBinding::Validity
                            ))
                            .map(
                                |feed| json!({"role":format!("{:?}",feed.observation.binding),
                            "sequence":feed.last_header.map(|header|header.sequence),
                            "pts":feed.last_header.and_then(|header|header.timestamp_nanoseconds)})
                            )
                            .collect::<Vec<_>>()
                    ));
                }
            }
            output.textures_delta.clear();
            if setup.has_shwfs && index == Some(0) && feeds[0].count > 2 {
                let started = Instant::now();
                let _ = context.tessellate(output.shapes, output.pixels_per_point);
                let timing = if fresh_texture {
                    &mut receipt.fresh_wfs_tessellation
                } else {
                    &mut receipt.unchanged_wfs_tessellation
                };
                timing.record(started.elapsed());
            }
        }
        if let Some(panel) = panels.iter_mut().find(|panel| panel.id() == view_ids[1]) {
            for &(product, count) in &setup.dm_products {
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1000.0, 800.0),
                        )),
                        ..Default::default()
                    },
                    |ui| panel.show_dm_values_content(ui, product, PanelContent::Display),
                );
                output.textures_delta.clear();
                panel.request_dm_observation(product, &mut intents);
                if count_native_dm_output(&output) == count {
                    *receipt
                        .product_rendered_frames
                        .entry(dm_product_label(product).into())
                        .or_default() += 1;
                }
            }
            if setup.shape_control {
                let rtc = pipewireao_gui::rtc::RtcSnapshot::default();
                let now = context.input(|input| input.time);
                panel.update_dm_control_at(&rtc, now);
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1000.0, 800.0),
                        )),
                        ..Default::default()
                    },
                    |ui| panel.show_live_dm_control_content(ui, PanelContent::Display, &rtc, false),
                );
                output.textures_delta.clear();
                if panel.take_dm_control_action(&rtc, false, now).is_some() {
                    return Err("Read-only observation emitted an RTC action".into());
                }
                if count_native_dm_output(&output) == setup.actuator_count {
                    *receipt
                        .product_rendered_frames
                        .entry("Shape control draft".into())
                        .or_default() += 1;
                }
            }
        }
        receipt.attempts += 1;
        let mut requests = Vec::new();
        for intent in intents {
            requests.extend(model.reduce_intent(intent));
        }
        requests.extend(model.reconcile_observations());
        submit_observation_requests(adapter, model, requests)?;

        let established = feeds[..required_feeds].iter().all(|feed| {
            model
                .snapshot()
                .observation(&feed.observation, ObservationKind::NdArray)
                .is_some_and(|observation| {
                    feed.source
                        .is_some_and(|source| observation.source == source)
                        && observation.state == ObservationState::Established
                })
        });
        if feeds[..required_feeds].iter().all(|feed| feed.count > 0)
            && established
            && if setup.has_shwfs {
                primitives.qualifies(setup.subaperture_count, setup.actuator_count)
            } else {
                primitives.actuator_fills.max(primitives.actuator_outlines) == setup.actuator_count
            }
        {
            receipt.frames += 1;
            receipt.primitives = primitives;
            // Dynamic primitives are emitted only by the production provider
            // after matching all three products to this displayed detector's
            // copied Header sequence AND PTS, in the configured source group.
            let header = setup
                .has_shwfs
                .then(|| panels.iter().find(|panel| panel.id() == view_ids[0]))
                .flatten()
                .and_then(ViewPanel::displayed_ndarray_sample)
                .filter(|(source, _)| Some(*source) == feeds[0].source)
                .map(|(_, header)| header);
            if let Some(header) = header {
                if receipt
                    .matched_header
                    .is_none_or(|previous| header.sequence > previous.sequence)
                {
                    receipt.distinct_matched_sequences += 1;
                }
                receipt.matched_header = Some(header);
            }
        }
        let products_rendered = setup.dm_products.iter().all(|&(product, _)| {
            receipt
                .product_rendered_frames
                .get(dm_product_label(product))
                .is_some_and(|count| *count > 0)
        }) && (!setup.shape_control
            || receipt
                .product_rendered_frames
                .get("Shape control draft")
                .is_some_and(|count| *count > 0));
        if feeds[..required_feeds]
            .iter()
            .all(|feed| feed.count >= sample_count)
            && feeds[required_feeds..].iter().all(|feed| feed.count > 0)
            && receipt.frames > 0
            && products_rendered
            && (!feeds
                .iter()
                .any(|feed| feed.observation.binding == ViewBinding::CorrectionRole)
                || receipt.native_correction_role_frames > 0)
            && (!feeds
                .iter()
                .any(|feed| feed.observation.binding == ViewBinding::ConstraintFeedback)
                || receipt.native_constraint_feedback_frames > 0)
            && (!setup.has_shwfs || receipt.distinct_matched_sequences >= MATCHED_FRAME_COUNT)
        {
            return Ok(receipt);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "30 s observation deadline; sample counts: {:?}; qualified panel renders: {}/{} attempts, {} distinct sequences; last primitives: {:?}; additional DM panel receipts: {:?}",
                feeds.iter().map(|feed| feed.count).collect::<Vec<_>>(),
                receipt.frames,
                receipt.attempts,
                receipt.distinct_matched_sequences,
                primitives,
                receipt.product_rendered_frames,
            ));
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn observe(
    adapter: &mut NativeAdapter,
    feeds: &mut [Feed; 2],
    deadline: Instant,
    sample_count: usize,
) -> Result<(), String> {
    let mut model = ClientModel::default();
    loop {
        for event in adapter.poll() {
            model.reduce_event(event.clone());
            match event {
                AdapterEvent::Graph { snapshot, .. } => {
                    if snapshot.connection_status != ConnectionStatus::Connected {
                        continue;
                    }
                    for feed in feeds.iter_mut() {
                        let resolved = feed.resolve(&snapshot)?;
                        if let Some(source) = feed.source {
                            if resolved != Some(source) {
                                return Err(format!(
                                    "{} disappeared or changed identity; no rebind",
                                    feed.node
                                ));
                            }
                        } else if let Some(source) = resolved {
                            adapter.submit(AdapterRequest::RequestObservation {
                                observation: feed.observation.clone(),
                                kind: ObservationKind::NdArray,
                                source,
                            })?;
                            feed.source = Some(source);
                        }
                    }
                }
                AdapterEvent::Sample {
                    sample: SampleSnapshot::NdArray(frame),
                    ..
                } => {
                    if let Some(feed) = feeds
                        .iter_mut()
                        .find(|feed| feed.source == Some(frame.source))
                    {
                        feed.accept(frame)?;
                        feed.record_optical_selections(&model);
                    }
                }
                AdapterEvent::ObservationInvalidated {
                    source, diagnostic, ..
                } if feeds.iter().any(|feed| {
                    feed.source == Some(source) && (feed.count > 0 || diagnostic.is_some())
                }) =>
                {
                    return Err(format!("Observation invalidated: {diagnostic:?}"));
                }
                AdapterEvent::Disconnected { diagnostic, .. } => {
                    return Err(format!("Native adapter disconnected: {diagnostic:?}"));
                }
                _ => {}
            }
        }
        if feeds.iter().all(|feed| feed.count >= sample_count) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "30 s observation deadline; sample counts: {} and {}",
                feeds[0].count, feeds[1].count
            ));
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let (sample_count, args) = observation_sample_count(args)?;
    if args
        .first()
        .is_some_and(|argument| argument == "--check-view-config")
    {
        if args.len() != 2 || args.iter().any(String::is_empty) {
            return Err(USAGE.into());
        }
        return check_view_config(Path::new(&args[1]));
    }
    if args
        .first()
        .is_some_and(|argument| argument == "--view-config")
    {
        if args.len() != 3 || args.iter().any(String::is_empty) {
            return Err(USAGE.into());
        }
        return run_mapped(Path::new(&args[1]), args[2].clone(), sample_count);
    }
    if args.len() != 5 || args.iter().any(String::is_empty) {
        return Err(USAGE.into());
    }
    if args[1] == args[3] && args[2] == args[4] {
        return Err("Choose two distinct exact node/media selectors".into());
    }
    let deadline = Instant::now() + DEADLINE;
    let mut adapter = NativeAdapter::start(Arc::new(|| {}), args[0].clone())?;
    let mut feeds = [
        Feed::new(0, &args[1], &args[2]),
        Feed::new(1, &args[3], &args[4]),
    ];
    let result = observe(&mut adapter, &mut feeds, deadline, sample_count);
    let mut cleanup_error = None;
    for feed in &feeds {
        if feed.source.is_some()
            && let Err(error) = adapter.submit(AdapterRequest::StopObservation {
                observation: feed.observation.clone(),
                kind: ObservationKind::NdArray,
            })
        {
            cleanup_error = Some(error);
        }
    }
    // Dropping the production worker joins its thread after ordered native
    // stream/link retirement. No lease or adapter survives this report.
    drop(adapter);
    if let Some(error) = cleanup_error {
        return Err(format!(
            "Observation result: {result:?}; cleanup failed: {error}"
        ));
    }
    result?;
    println!(
        "{}",
        json!({"observer_detached": true, "requested_sample_count": sample_count,
            "feeds": feeds.iter().map(Feed::report).collect::<Vec<_>>() })
    );
    Ok(())
}

fn check_view_config(path: &Path) -> Result<(), String> {
    let document = load_view_document(path)?;
    let setup = mapped_setup(&document)?;
    println!(
        "{}",
        json!({
            "valid": true,
            "native_shwfs_source": setup.has_shwfs.then(|| json!({
                "node_name": setup.feeds[0].node,
                "media_name": setup.feeds[0].media,
            })),
            "native_dm_source": {
                "node_name": setup.feeds[setup.demanded_feed].node,
                "media_name": setup.feeds[setup.demanded_feed].media,
            },
            "native_product_sources": setup.feeds.iter().filter(|feed| feed.observation.binding != ViewBinding::Source && feed.observation.binding != ViewBinding::Demanded).map(|feed| json!({
                "node_name": feed.node, "media_name": feed.media, "role": format!("{:?}", feed.observation.binding),
            })).collect::<Vec<_>>(),
            "configured_subaperture_count": setup.subaperture_count,
            "configured_map_actuator_count": setup.actuator_count,
        })
    );
    Ok(())
}

fn run_mapped(path: &Path, remote: String, sample_count: usize) -> Result<(), String> {
    let document = load_view_document(path)?;
    let mut setup = mapped_setup(&document)?;
    setup.sample_count = sample_count;
    let mut panels = ViewPanel::from_document(&document);
    panels.retain(|panel| setup.view_ids.iter().any(|id| id == panel.id()));
    for panel in &mut panels {
        if setup.has_shwfs && panel.id() == setup.view_ids[0] {
            // Saved presentation is a local UI preference; never alter the
            // declared binding, geometry, calibration, or native sample bytes.
            let mut presentation = serde_json::to_value(
                panel
                    .presentation()
                    .ok_or_else(|| "SHWFS view has no presentation".to_owned())?,
            )
            .map_err(|error| error.to_string())?;
            let layers = presentation
                .pointer_mut("/overlay/presentation/layers")
                .and_then(Value::as_object_mut)
                .ok_or_else(|| "SHWFS view has no layer presentation".to_owned())?;
            for field in [
                "show_subapertures",
                "show_slope_vectors",
                "show_flux",
                "show_validity",
            ] {
                layers.insert(field.into(), Value::Bool(true));
            }
            layers.insert("overlay_opacity".into(), json!(0.85));
            layers.insert("slope_scale".into(), json!(1.0));
            let presentation: ViewPresentation =
                serde_json::from_value(presentation).map_err(|error| error.to_string())?;
            if !panel.restore_presentation(&presentation) {
                return Err("SHWFS view rejected its saved layer presentation".into());
            }
        }
    }
    let context = egui::Context::default();
    let mut model = ClientModel::default();
    let mut adapter = NativeAdapter::start(Arc::new(|| {}), remote)?;
    let deadline = Instant::now() + DEADLINE;
    let result = observe_mapped(
        &mut adapter,
        &mut setup,
        &mut panels,
        &context,
        &mut model,
        deadline,
    );

    let mut cleanup_intents = Vec::new();
    for panel in &mut panels {
        panel.hide(&mut cleanup_intents);
    }
    let mut cleanup_requests = Vec::new();
    for intent in cleanup_intents {
        cleanup_requests.extend(model.reduce_intent(intent));
    }
    cleanup_requests.extend(model.reconcile_observations());
    let cleanup = submit_observation_requests(&mut adapter, &mut model, cleanup_requests);
    drop(adapter);
    if let Err(error) = cleanup {
        return Err(format!(
            "Observation result: {result:?}; cleanup failed: {error}"
        ));
    }
    let receipt = result?;
    if setup.has_shwfs && receipt.matched_header.is_none() {
        return Err("Qualified native renderer has no detector Header receipt".into());
    }
    let matched_header = receipt.matched_header;
    println!(
        "{}",
        json!({
            "observer_detached": true,
            "requested_sample_count": sample_count,
            "required_distinct_matched_detector_sequences": if setup.has_shwfs { MATCHED_FRAME_COUNT } else { 0 },
            "feeds": setup.feeds.iter().map(Feed::report).collect::<Vec<_>>(),
            "configured_subaperture_count": setup.subaperture_count,
            "configured_map_actuator_count": setup.actuator_count,
            "rendered_gui_frames": receipt.frames,
            "total_render_attempts": receipt.attempts,
            "wfs_waiting_after_first_match": receipt.wfs_waiting_after_first_match,
            "wfs_waiting_headers": receipt.wfs_waiting_headers,
            "wfs_fresh_texture_cpu_panel_build": receipt.fresh_wfs_render.report(),
            "wfs_unchanged_texture_cpu_panel_build": receipt.unchanged_wfs_render.report(),
            "wfs_fresh_texture_cpu_tessellation": receipt.fresh_wfs_tessellation.report(),
            "wfs_unchanged_texture_cpu_tessellation": receipt.unchanged_wfs_tessellation.report(),
            "timing_scope": "Headless production egui panel construction and separately measured tessellation, 1000×800 logical pixels, all WFS layers enabled; first two detector samples excluded; excludes GPU upload, compositor and displayed repaint latency",
            "distinct_matched_detector_sequences": receipt.distinct_matched_sequences,
            "qualified_render_ratio": receipt.frames as f64 / receipt.attempts as f64,
            "rendered_subaperture_boxes": receipt.primitives.subaperture_boxes,
            "rendered_actuator_cells": receipt.primitives.actuator_fills.max(receipt.primitives.actuator_outlines),
            "rendered_primitives": receipt.primitives,
            "native_dm_product_rendered_frames": receipt.product_rendered_frames,
            "native_correction_role_rendered_frames": receipt.native_correction_role_frames,
            "native_constraint_feedback_rendered_frames": receipt.native_constraint_feedback_frames,
            "demanded_applied_header_diagnostics": receipt.dm_pairs.report(),
            "shape_control_render_is_local_draft": setup.shape_control,
            "matched_shwfs_header": matched_header.map(|header| json!({"sequence": header.sequence,
                "pts_nanoseconds": header.timestamp_nanoseconds})),
            "qualification": if setup.has_shwfs { "native SHWFS plus independent DM products" } else { "independent native DM products" },
        })
    );
    Ok(())
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let Err(error) = run(&args) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod rendering_tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;

    #[test]
    fn constraint_feedback_receipt_requires_a_current_value() {
        for label in ["Within limits", "At limit", "Clipping: 2"] {
            assert!(is_constraint_feedback_status(label));
        }
        for label in [
            "Requested actuator range use",
            "Clipping: —",
            "Clipping: — · earlier clipping fading",
            "Earlier clipping fading",
        ] {
            assert!(!is_constraint_feedback_status(label));
        }
    }

    #[test]
    fn observation_samples_preserve_default_and_accept_bounded_counts() {
        let args = vec!["--view-config".into(), "view.yaml".into(), "remote".into()];
        let (count, remaining) = observation_sample_count(&args).unwrap();
        assert_eq!(count, 256);
        assert_eq!(remaining, args);
        for count in [1, 64, 256, 4096] {
            let configured = [vec!["--samples".into(), count.to_string()], args.clone()].concat();
            let (actual, remaining) = observation_sample_count(&configured).unwrap();
            assert_eq!(actual, count);
            assert_eq!(remaining, args);
        }
    }

    #[test]
    fn observation_samples_reject_invalid_counts_and_non_observation_use() {
        for value in [
            "0",
            "4097",
            "-1",
            "1.5",
            "64ms",
            "",
            "184467440737095516160",
        ] {
            assert!(observation_sample_count(&["--samples".into(), value.into()]).is_err());
        }
        assert!(observation_sample_count(&["--samples".into()]).is_err());
        for following in ["--samples", "--check-view-config"] {
            assert!(
                observation_sample_count(&[
                    "--samples".into(),
                    "64".into(),
                    following.into(),
                    "64".into()
                ])
                .is_err()
            );
        }
    }

    #[test]
    fn engineering_offset_receipt_preserves_latest_owned_bytes_and_copied_header() {
        let source = NodeIdentity {
            connection_generation: pipewireao_gui::client::ConnectionGeneration(1),
            object_id: 9,
            object_serial: Some(99),
        };
        let schema = crate::schemas::PDM_ENGINEERING_OFFSET_V1;
        let mut feed = Feed::new(0, "offset", "dm-offset");
        feed.source = Some(source);
        feed.expectation = Some(FeedExpectation {
            schema: schema.into(),
            native_shape: vec![3],
            native_rank: 1,
            rows: 1,
            columns: 3,
            element_type: NdArrayElementType::F32Le,
        });
        let frame = dm_frame(source, schema, 1, 10, &[-0.0, 1e-20, 0.005]);
        let original = Arc::clone(&frame.bytes);
        feed.accept(frame).unwrap();
        assert!(Arc::ptr_eq(
            feed.last_offset_bytes.as_ref().unwrap(),
            &original
        ));
        assert_eq!(
            feed.report()["last_engineering_offset_f32le_bytes"],
            json!(&original[..])
        );
        let frame = dm_frame(source, schema, 2, 20, &[0.0, 0.81, -0.8]);
        let expected = frame.bytes.to_vec();
        feed.accept(frame).unwrap();
        assert_eq!(
            feed.report()["last_engineering_offset_f32le_bytes"],
            json!(expected)
        );
        assert_eq!(feed.report()["last_spa_header"]["sequence"], 2);
        assert_eq!(feed.report()["last_spa_header"]["pts_nanoseconds"], 20);
        let mut corrupted = dm_frame(source, schema, 3, 30, &[9.0; 3]);
        corrupted.header.as_mut().unwrap().corrupted = true;
        feed.accept(corrupted).unwrap();
        assert_eq!(
            feed.report()["last_engineering_offset_f32le_bytes"],
            json!(expected)
        );
        assert_eq!(feed.report()["last_spa_header"]["sequence"], 2);
    }

    #[test]
    fn raw_offset_receipt_is_bounded_and_does_not_capture_other_products() {
        let source = NodeIdentity {
            connection_generation: pipewireao_gui::client::ConnectionGeneration(1),
            object_id: 9,
            object_serial: Some(99),
        };
        for (schema, count, capture) in [
            (crate::schemas::PDM_ENGINEERING_OFFSET_V1, 4096, true),
            (crate::schemas::PDM_ENGINEERING_OFFSET_V1, 4097, false),
            (crate::schemas::DEMANDED_PDM_COMMAND_V1, 277, false),
        ] {
            let mut feed = Feed::new(0, "source", "product");
            feed.source = Some(source);
            feed.accept(dm_frame(source, schema, 1, 10, &vec![0.0; count]))
                .unwrap();
            assert_eq!(feed.last_offset_bytes.is_some(), capture);
            if let Some(bytes) = &feed.last_offset_bytes {
                assert_eq!(bytes.len(), 4096 * 4);
            }
        }
        let mut feed = Feed::new(0, "source", "dm-offset");
        feed.source = Some(source);
        let mut frame = dm_frame(
            source,
            crate::schemas::PDM_ENGINEERING_OFFSET_V1,
            1,
            10,
            &[0.0],
        );
        frame.header = None;
        feed.accept(frame).unwrap();
        assert!(feed.last_offset_bytes.is_none());
    }

    #[test]
    fn correction_role_receipt_counts_only_the_last_valid_owned_vector() {
        let source = NodeIdentity {
            connection_generation: pipewireao_gui::client::ConnectionGeneration(1),
            object_id: 8,
            object_serial: Some(88),
        };
        let mut feed = Feed::new(0, "roles", "roles");
        feed.source = Some(source);
        let mut frame = dm_frame(
            source,
            crate::schemas::PDM_CORRECTION_ROLE_V1,
            1,
            10,
            &[0.0; 6],
        );
        frame.element_type = NdArrayElementType::U8;
        frame.bytes = std::sync::Arc::new(pipewireao_gui::client::SampleBytes::new(vec![
            0, 1, 1, 2, 3, 3,
        ]));
        feed.accept(frame.clone()).unwrap();
        assert_eq!(feed.last_role_code_counts, Some([1, 2, 1, 2]));
        frame.sample_revision += 1;
        frame.header.as_mut().unwrap().sequence += 1;
        frame.bytes = std::sync::Arc::new(pipewireao_gui::client::SampleBytes::new(vec![
            1, 1, 1, 1, 1, 1,
        ]));
        feed.accept(frame.clone()).unwrap();
        assert_eq!(feed.last_role_code_counts, Some([0, 6, 0, 0]));
        frame.sample_revision += 1;
        frame.header.as_mut().unwrap().sequence += 1;
        frame.bytes = std::sync::Arc::new(pipewireao_gui::client::SampleBytes::new(vec![4; 6]));
        assert!(
            feed.accept(frame)
                .unwrap_err()
                .contains("invalid correction-role code")
        );
        assert_eq!(feed.last_role_code_counts, Some([0, 6, 0, 0]));
        assert_eq!(
            feed.report()["last_role_code_counts_0_1_2_3"],
            json!([0, 6, 0, 0])
        );
    }

    #[test]
    fn actuator_receipt_excludes_legend_markers() {
        let mut primitives = RenderedPrimitives::default();
        let canvas = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(100.0, 100.0),
        ));
        for position in [egui::pos2(50.0, 50.0), egui::pos2(50.0, 120.0)] {
            primitives.count(
                &egui::Shape::circle_stroke(
                    position,
                    6.0,
                    egui::Stroke::new(1.0_f32, egui::Color32::from_gray(150)),
                ),
                false,
                canvas,
            );
        }
        assert_eq!(primitives.actuator_outlines, 1);
    }
    fn dm_frame(
        source: NodeIdentity,
        schema: &str,
        sequence: u64,
        pts: i64,
        values: &[f32],
    ) -> NdArrayFrameSnapshot {
        NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            source,
            sample_revision: sequence + 1,
            header: Some(SampleHeader {
                sequence,
                flags: 0,
                offset: 0,
                timestamp_nanoseconds: Some(pts),
                discontinuity: false,
                corrupted: false,
            }),
            native_shape: vec![values.len() as u32],
            native_rank: 1,
            rows: 1,
            columns: values.len() as u32,
            element_type: NdArrayElementType::F32Le,
            layout: NdArrayLayout::RowMajor,
            schema: schema.into(),
            bytes: std::sync::Arc::new(pipewireao_gui::client::SampleBytes::new(
                values.iter().copied().flat_map(f32::to_le_bytes).collect(),
            )),
        }
    }

    #[test]
    fn higher_rank_receipt_uses_full_shape_and_detects_same_extent_format_changes() {
        let source = NodeIdentity::new(pipewireao_gui::client::ConnectionGeneration(1), 42);
        let values: Vec<f32> = (0..30).map(|value| value as f32).collect();
        let mut frame = dm_frame(source, "owner/planes/1", 1, 100, &values);
        frame.native_shape = vec![2, 3, 5];
        frame.native_rank = 3;
        frame.rows = 3;
        frame.columns = 5;
        let mut feed = Feed::new(0, "owner", "planes");
        feed.source = Some(source);
        feed.accept(frame.clone()).unwrap();
        assert_eq!(feed.report()["native_shape"], json!([2, 3, 5]));
        assert_eq!(feed.report()["byte_length"], 120);
        assert_eq!(feed.report()["max"], 29.0);
        frame.sample_revision += 1;
        frame.native_shape = vec![1, 2, 3, 5];
        frame.native_rank = 4;
        assert!(feed.accept(frame).unwrap_err().contains("changed format"));
    }

    #[test]
    fn demanded_applied_diagnostics_match_delayed_headers_without_gating_or_substitution() {
        let source = NodeIdentity::new(pipewireao_gui::client::ConnectionGeneration(1), 42);
        let mut matches = DmHeaderMatches::default();
        let demand = dm_frame(source, "demand", 1, 100, &[1.0, 2.0]);
        matches.observe(ViewBinding::Demanded, &demand);
        let wrong_pts = dm_frame(source, "applied", 1, 101, &[1.0, 2.0]);
        matches.observe(ViewBinding::Applied, &wrong_pts);
        assert_eq!(matches.pairs, 0);
        let applied = dm_frame(source, "applied", 1, 100, &[1.0, 2.0]);
        matches.observe(ViewBinding::Applied, &applied);
        assert_eq!(matches.pairs, 1);
        assert_eq!(matches.identical_vectors, 1);
        let changed = dm_frame(source, "applied", 2, 200, &[1.0, 2.5]);
        matches.observe(ViewBinding::Applied, &changed);
        matches.observe(
            ViewBinding::Demanded,
            &dm_frame(source, "demand", 2, 200, &[1.0, 2.0]),
        );
        assert_eq!(matches.maximum_absolute_difference, 0.5);
        assert_eq!(matches.identical_vectors, 1);
        for sequence in 3..100 {
            matches.observe(
                ViewBinding::Demanded,
                &dm_frame(source, "demand", sequence, sequence as i64, &[1.0, 2.0]),
            );
        }
        assert_eq!(matches.demanded.len(), 64);
        assert_eq!(matches.report()["pairing_required_for_completion"], false);
    }

    fn mapped_dm_source() -> String {
        let mut input = String::from(
            r#"schema_version: 11
overlay:
- id: "wfs-overlay"
  kind: "shack_hartmann_wavefront_sensor"
  native_layout:
    expected_schema: "pixels"
    detector_shape: [2, 2]
    subaperture_shape: [2, 2]
    subaperture_origins: [[0, 0]]
  native_products:
    source_group: "synthetic"
    frame_association: "spa_header_sequence"
    slope_to_image: [1.0, 1.0]
    slope_units: "pixel"
    flux_display_scale: 1.0
    flux_units: "ADU"
    slopes:
      expected_schema: "slopes"
      source:
        node_name: "slopes-owner"
        media_name: "slopes"
    flux:
      expected_schema: "flux"
      source:
        node_name: "flux-owner"
        media_name: "flux"
    validity:
      expected_schema: "validity"
      source:
        node_name: "validity-owner"
        media_name: "validity"
view:
- id: "wfs"
  kind: "ndarray"
  title: "WFS"
  overlay: "wfs-overlay"
  source:
    node_name: "pixels-owner"
    media_name: "pixels"
- id: "dm"
  kind: "deformable_mirror_actuator_map"
  title: "DM"
"#,
        );
        for (field, schema) in [
            ("native_demanded", crate::schemas::DEMANDED_PDM_COMMAND_V1),
            (
                "native_applied",
                crate::schemas::APPLIED_DM_COMMAND_OPD_UM_V1,
            ),
            ("native_residual", "owner-declared-residual/1"),
            (
                "native_engineering_offset",
                crate::schemas::PDM_ENGINEERING_OFFSET_V1,
            ),
        ] {
            input.push_str(&format!(
                r#"
  {field}:
    expected_schema: "{schema}"
    units: "µm OPD"
    source:
      node_name: "{field}-owner"
      media_name: "{field}"
    layout:
      schema_version: 1
      name: "Owner source map"
      command_order: "Owner order"
      axis_labels: ["column", "row"]
      grid_shape: [3, 1]
      command_positions: [[1, 1], [2, 1], [3, 1]]
"#
            ));
        }
        input.push_str(
            r#"
session:
  label: "synthetic-session"
  graphs: ["graph"]
"#,
        );
        input
    }

    #[test]
    fn observation_config_resolves_its_relative_palette_catalog() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("colors.yaml"),
            include_str!("../config/colormaps.example.yaml"),
        )
        .unwrap();
        let path = dir.path().join("views.yaml");
        std::fs::write(
            &path,
            format!("colormap_files: [colors.yaml]\n{}", mapped_dm_source()),
        )
        .unwrap();
        let document = load_view_document(&path).unwrap();
        assert!(document.colormaps().resolve("blue-white-red").is_some());
    }

    fn mapped_dm_document() -> OperatorViewDocument {
        parse_and_validate(
            &mapped_dm_source(),
            ConfigLimits {
                max_views: NonZeroUsize::new(64).unwrap(),
                max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
                max_title_bytes: NonZeroUsize::new(160).unwrap(),
            },
        )
        .unwrap()
    }

    #[test]
    fn mapped_optional_dm_products_keep_explicit_sources_and_render_independently() {
        use pipewireao_gui::client::{ConnectionGeneration, NodeSnapshot};
        let document = mapped_dm_document();
        let mut setup = mapped_setup(&document).unwrap();
        assert_eq!(setup.feeds.len(), 8);
        assert_eq!(setup.feeds[1].observation.binding, ViewBinding::Demanded);
        assert_eq!(setup.feeds[5].observation.binding, ViewBinding::Applied);
        assert_eq!(
            setup.feeds[6].observation.binding,
            ViewBinding::EngineeringOffset
        );
        assert_eq!(setup.feeds[7].observation.binding, ViewBinding::Residual);
        assert_eq!(
            setup.feeds[7].expectation.as_ref().unwrap().schema,
            "owner-declared-residual/1"
        );
        assert!(!setup.shape_control);
        assert!(setup.feeds[1].header_required);
        let mut graph = GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            ..Default::default()
        };
        let mut frames = Vec::new();
        for (index, feed) in setup
            .feeds
            .iter_mut()
            .enumerate()
            .filter(|(index, _)| [1, 5, 6, 7].contains(index))
        {
            let source = NodeIdentity::new(ConnectionGeneration(1), index as u64 + 42);
            feed.source = Some(source);
            let mut frame = dm_frame(
                source,
                &feed.expectation.as_ref().unwrap().schema,
                1,
                100,
                &[index as f32; 3],
            );
            if index != 1 {
                frame.header = None;
                assert!(!feed.header_required);
            }
            feed.accept(frame.clone()).unwrap();
            graph.nodes.push(NodeSnapshot {
                identity: Some(source),
                name: feed.node.clone(),
                media_name: feed.media.clone(),
                media_class: "Data/Source".into(),
                ..Default::default()
            });
            frames.push((feed.observation.clone(), frame));
        }
        let mut model = ClientModel::default();
        model.reduce_event(AdapterEvent::Graph {
            generation: ConnectionGeneration(1),
            revision: 1,
            snapshot: graph,
        });
        for (observation, frame) in frames {
            model.reduce_intent(ClientIntent::RequestObservation {
                observation,
                source: frame.source,
                kind: ObservationKind::NdArray,
            });
            model.reduce_event(AdapterEvent::Sample {
                generation: ConnectionGeneration(1),
                sample: SampleSnapshot::NdArray(frame),
            });
        }
        let snapshot = model.snapshot();
        let mut panels = ViewPanel::from_document(&document);
        let panel = panels.iter_mut().find(|panel| panel.id() == "dm").unwrap();
        panel.update(snapshot);
        let context = egui::Context::default();
        for product in [
            DeformableMirrorValues::Applied,
            DeformableMirrorValues::EngineeringOffset,
            DeformableMirrorValues::Residual,
        ] {
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| panel.show_dm_values_content(ui, product, PanelContent::Display),
            );
            assert_eq!(count_native_dm_output(&output), 3);
            let mut intents = Vec::new();
            panel.request_dm_observation(product, &mut intents);
            assert!(
                matches!(&intents[..], [ClientIntent::RequestObservation { observation, .. }] if observation.binding == match product {
                    DeformableMirrorValues::Applied => ViewBinding::Applied,
                    DeformableMirrorValues::EngineeringOffset => ViewBinding::EngineeringOffset,
                    DeformableMirrorValues::Residual => ViewBinding::Residual,
                    DeformableMirrorValues::Demanded => unreachable!(),
                })
            );
        }
        let rtc = pipewireao_gui::rtc::RtcSnapshot::default();
        let now = context.input(|input| input.time);
        panel.update_dm_control_at(&rtc, now);
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| panel.show_live_dm_control_content(ui, PanelContent::Display, &rtc, false),
        );
        // Observation-only YAML has no instrument-owned modal definition.
        assert_eq!(count_native_dm_output(&output), 0);
        assert!(panel.dm_shape_control_binding().is_none());
        assert!(panel.take_dm_control_action(&rtc, false, now).is_none());
        assert_eq!(
            &snapshot
                .ndarray_frame(setup.feeds[5].source.unwrap())
                .unwrap()
                .bytes[..],
            [5.0_f32; 3]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>()
                .as_slice()
        );
    }
    #[test]
    fn dm_only_setup_qualifies_declared_native_products_without_inventing_wfs_samples() {
        let source = mapped_dm_source();
        let start = source.find("- id: \"dm\"").unwrap();
        let source = format!("schema_version: 11\nview:\n{}", &source[start..]);
        let document = parse_and_validate(
            &source,
            ConfigLimits {
                max_views: NonZeroUsize::new(64).unwrap(),
                max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
                max_title_bytes: NonZeroUsize::new(160).unwrap(),
            },
        )
        .unwrap();
        let setup = mapped_setup(&document).unwrap();
        assert!(!setup.has_shwfs);
        assert_eq!(setup.demanded_feed, 0);
        assert_eq!(setup.feeds.len(), 4);
        assert_eq!(
            setup
                .feeds
                .iter()
                .map(|feed| feed.observation.binding)
                .collect::<Vec<_>>(),
            [
                ViewBinding::Demanded,
                ViewBinding::Applied,
                ViewBinding::EngineeringOffset,
                ViewBinding::Residual
            ]
        );
        assert!(setup.feeds.iter().all(|feed| !feed.header_required));
        assert_eq!(setup.subaperture_count, 0);
        assert_eq!(setup.actuator_count, 3);
        assert_eq!(setup.dm_products.len(), 3);
        assert!(!setup.shape_control);
        let fixture = mapped_setup(&mapped_dm_document()).unwrap();
        assert!(fixture.has_shwfs);
        assert_eq!(fixture.demanded_feed, 1);
        assert_eq!(fixture.feeds.len(), 8);
        assert!(fixture.feeds[..5].iter().all(|feed| feed.header_required));
    }
}
