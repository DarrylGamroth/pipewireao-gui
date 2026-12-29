use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering},
    },
};

use crossbeam_queue::ArrayQueue;
use pipewire::{self as pw, spa};
use pipewireao_gui::client::ObservationKind;
use spa::{
    pod::Pod,
    utils::{Direction, result::AsyncSeq},
};

use super::{capture::*, parameters::*};
use crate::pipewire_worker::PortSnapshot;

pub(super) struct SampleLink {
    listener: Option<pw::link::LinkListener>,
    proxy: Option<pw::link::Link>,
}

impl SampleLink {
    fn disconnect(&mut self) {
        // The listener hook belongs to the proxy, so unregister it before the
        // proxy can be destroyed.
        drop(self.listener.take());
        // Dropping a non-lingering PipeWire proxy schedules its remote object
        // for destruction. Calling Core::destroy_object() and then consuming
        // the proxy would schedule the same destroy a second time.
        drop(self.proxy.take());
    }
}

pub(super) struct SampleObservation {
    pub(super) kind: ObservationKind,
    pub(super) metadata: Vec<MetadataLayout>,
    pub(super) metadata_port: super::SourceMetadataPort,
    pub(super) node_id: u32,
    pub(super) loop_name: Option<String>,
    pub(super) captured: Arc<ArrayQueue<CapturedSample>>,
    pub(super) diagnostic: Arc<Mutex<Option<String>>>,
    pub(super) stream_node_id: Arc<AtomicU32>,
    pub(super) streaming: Arc<AtomicBool>,
    pub(super) link_active: Arc<AtomicBool>,
    pub(super) failed: Arc<AtomicBool>,
    pub(super) accept_frame: Arc<AtomicBool>,
    pub(super) collect_group: Arc<AtomicBool>,
    pub(super) selection_mask: Arc<AtomicU16>,
    prepared_pool: Arc<Mutex<Option<Arc<SampleBufferPool>>>>,
    pub(super) link: RefCell<Option<SampleLink>>,
    pub(super) managed: Option<super::ManagedObservation>,
    _listener: pw::stream::StreamListener<SampleCapture>,
    pub(super) stream: pw::stream::StreamRc,
}

impl SampleObservation {
    pub(super) fn replenish_buffers(&self) {
        if let Some(pool) = self
            .prepared_pool
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            pool.maintain(
                self.selection_mask.load(Ordering::Acquire),
                self.collect_group.load(Ordering::Acquire),
            );
        }
    }

    pub(super) fn key(&self) -> SampleKey {
        (self.kind, self.node_id)
    }

    fn disconnect_link(&mut self) {
        if let Some(pool) = self
            .prepared_pool
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            pool.retire();
        }
        self.streaming.store(false, Ordering::Release);
        self.link_active.store(false, Ordering::Release);
        self.accept_frame.store(false, Ordering::Release);
        if let Some(link) = self.link.get_mut().as_mut() {
            link.disconnect();
        }
    }

    fn disconnect_stream(&mut self) {
        let _ = self.stream.disconnect();
    }
}

enum DisconnectPhase {
    Link(AsyncSeq),
    Stream(AsyncSeq),
}

pub(super) struct RetiringSampleObservation {
    observation: SampleObservation,
    phase: DisconnectPhase,
}

impl RetiringSampleObservation {
    pub(super) fn key(&self) -> SampleKey {
        self.observation.key()
    }

    pub(super) fn begin(
        core: &pw::core::CoreRc,
        mut observation: SampleObservation,
    ) -> Result<Self, String> {
        observation.disconnect_link();
        let sequence = core
            .sync(0)
            .map_err(|error| format!("could not synchronize sample-link removal: {error}"))?;
        Ok(Self {
            observation,
            phase: DisconnectPhase::Link(sequence),
        })
    }

    pub(super) fn advance(
        &mut self,
        core: &pw::core::CoreRc,
        sequence: AsyncSeq,
    ) -> Result<bool, String> {
        match self.phase {
            DisconnectPhase::Link(expected) if expected == sequence => {
                self.observation.disconnect_stream();
                self.phase = DisconnectPhase::Stream(core.sync(0).map_err(|error| {
                    format!("could not synchronize sample-stream disconnection: {error}")
                })?);
                Ok(false)
            }
            DisconnectPhase::Stream(expected) if expected == sequence => Ok(true),
            _ => Ok(false),
        }
    }
}

pub(super) fn create_sample_observation(
    core: pw::core::CoreRc,
    kind: ObservationKind,
    node: &super::NodeSnapshot,
    managed: bool,
    initial_revision: u64,
    sample_byte_limit: usize,
    setup: super::SampleObservationSetup,
) -> Result<SampleObservation, String> {
    let node_id = node.id;
    let super::SampleObservationSetup {
        loop_name,
        port: metadata_port,
        metadata,
    } = setup;
    let captured = Arc::new(ArrayQueue::new(14));
    let diagnostic = Arc::new(Mutex::new(None));
    let stream_node_id = Arc::new(AtomicU32::new(u32::MAX));
    let streaming = Arc::new(AtomicBool::new(false));
    let link_active = Arc::new(AtomicBool::new(false));
    let failed = Arc::new(AtomicBool::new(false));
    let accept_frame = Arc::new(AtomicBool::new(true));
    let collect_group = Arc::new(AtomicBool::new(false));
    let selection_mask = Arc::new(AtomicU16::new(1));
    let prepared_pool = Arc::new(Mutex::new(None));
    let callback_pool = Arc::clone(&prepared_pool);
    let capture = SampleCapture {
        accepted_classes: 0,
        selection_mask: Arc::clone(&selection_mask),
        acquisition: None,
        kind,
        sample_revision: initial_revision,
        format: SampleFormat::None,
        diagnostic: Arc::clone(&diagnostic),
        stream_node_id: Arc::clone(&stream_node_id),
        streaming: Arc::clone(&streaming),
        failed: Arc::clone(&failed),
        pool: None,
        captured: Arc::clone(&captured),
        accept_frame: Arc::clone(&accept_frame),
        collect_group: Arc::clone(&collect_group),
        last_header: None,
    };
    let stream_name = format!(
        "pipewireao-gui-{}-{node_id}",
        match kind {
            ObservationKind::Video => "video",
            ObservationKind::NdArray => "ndarray",
        }
    );
    let mut properties =
        sample_stream_properties(kind, node_id, &stream_name, loop_name.as_deref());
    let managed = if managed {
        if node.device_api != "pipewireao.queue"
            || node.queue_id.is_empty()
            || !node.media_class.ends_with("/Source")
        {
            return Err("managed observation requires a queue output".into());
        }
        let serial = node
            .object_serial
            .ok_or("missing managed source Node serial")?;
        let (port, Some(port_serial)) = metadata_port else {
            return Err("missing managed source Port serial".into());
        };
        properties.insert(
            *pw::keys::NODE_NAME,
            format!("pipewireao.observe.v1.{node_id}"),
        );
        properties.insert(
            "pipewireao.observe.v1",
            format!("{node_id}:{serial}:{port}:{port_serial}"),
        );
        Some(super::ManagedObservation::new(serial))
    } else {
        None
    };
    let stream = pw::stream::StreamRc::new(core, &stream_name, properties)
        .map_err(|error| format!("could not create sample stream: {error}"))?;

    let buffer_metadata = metadata.clone();
    let listener = stream
        .add_local_listener_with_user_data(capture)
        .state_changed(|stream, capture, _, state| {
            capture.streaming.store(
                matches!(state, pw::stream::StreamState::Streaming),
                Ordering::Release,
            );
            match state {
                pw::stream::StreamState::Paused | pw::stream::StreamState::Streaming => {
                    capture
                        .stream_node_id
                        .store(stream.node_id(), Ordering::Release);
                }
                pw::stream::StreamState::Error(error) => {
                    capture.failed.store(true, Ordering::Release);
                    *capture
                        .diagnostic
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                        Some(format!("sample stream failed: {error}"));
                }
                _ => {}
            }
        })
        .param_changed(move |stream, capture, id, param| {
            if id != spa::param::ParamType::Format.as_raw() {
                return;
            }
            let Some(param) = param else {
                capture.format = SampleFormat::None;
                clear_sample_queues(capture);
                *callback_pool.lock().unwrap_or_else(|p| p.into_inner()) = None;
                if capture.kind == ObservationKind::NdArray { let _ = capture.captured.push(CapturedSample::AcquisitionBoundary); }
                return;
            };
            let (media_type, media_subtype) = match spa::param::format_utils::parse_format(param) {
                Ok(media) => media,
                Err(error) => {
                    reject_sample_format(capture, format!("could not parse sample format: {error:?}"));
                    return;
                }
            };
            let format = match capture.kind {
                ObservationKind::Video
                    if media_type == spa::param::format::MediaType::Video
                        && media_subtype == spa::param::format::MediaSubtype::Raw =>
                {
                    let mut format = spa::param::video::VideoInfoRaw::default();
                    if let Err(error) = format.parse(param) {
                        reject_sample_format(capture, format!("could not parse video sample format: {error:?}"));
                        return;
                    }
                    SampleFormat::Video(format)
                }
                ObservationKind::NdArray
                    if media_type == spa::param::format::MediaType::Application
                        && media_subtype == spa::param::format::MediaSubtype::NdArray =>
                {
                    match parse_ndarray_capture_format(param) {
                        Ok(format) => SampleFormat::NdArray(Arc::new(format)),
                        Err(error) => {
                            reject_sample_format(capture, error);
                            return;
                        }
                    }
                }
                _ => {
                    let error = format!("unsupported sample media format for {:?}: {media_type:?}/{media_subtype:?}", capture.kind);
                    reject_sample_format(capture, error);
                    return;
                }
            };
            *capture
                .diagnostic
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
            let (byte_count, stride) = match &format {
                SampleFormat::Video(format) => {
                    let size = format.size();
                    let bytes_per_pixel = match format.format() {
                        spa::param::video::VideoFormat::GRAY8 => 1,
                        spa::param::video::VideoFormat::GRAY16_LE => 2,
                        unsupported => {
                            reject_sample_format(capture, format!("unsupported video sample pixel format: {unsupported:?}"));
                            return;
                        }
                    };
                    let Some(stride) = (size.width as usize).checked_mul(bytes_per_pixel) else {
                        reject_sample_format(capture, "video sample row byte count overflow".into());
                        return;
                    };
                    let Some(byte_count) = stride.checked_mul(size.height as usize) else {
                        reject_sample_format(capture, "video sample byte count overflow".into());
                        return;
                    };
                    (byte_count, stride)
                }
                SampleFormat::NdArray(format) => {
                    let ndarray = &format.native;
                    let Some(element_size) = ndarray.element_type().size() else {
                        reject_sample_format(capture, "unsupported ndarray sample element type".into());
                        return;
                    };
                    let shape = ndarray.shape();
                    let extent =
                        if ndarray.layout() == spa::param::format::NdArrayLayout::ColumnMajor {
                            shape.first()
                        } else {
                            shape.last()
                        };
                    let Some(&extent) = extent else {
                        reject_sample_format(capture, "ndarray sample shape is empty".into());
                        return;
                    };
                    let Some(stride) = (extent as usize).checked_mul(element_size) else {
                        reject_sample_format(capture, "ndarray sample row byte count overflow".into());
                        return;
                    };
                    (ndarray.byte_count(), stride)
                }
                SampleFormat::None => {
                    reject_sample_format(capture, "sample format is unavailable".into());
                    return;
                }
            };
            if sample_format_matches(&capture.format, &format) {
                return;
            }
            clear_sample_queues(capture);
            if capture.kind == ObservationKind::NdArray { let _ = capture.captured.push(CapturedSample::AcquisitionBoundary); }
            capture.format = format;
            *callback_pool.lock().unwrap_or_else(|p| p.into_inner()) = None;
            let telemetry = matches!(&capture.format, SampleFormat::NdArray(f)
                if pipewireao_gui::client::ObservationHistory::eligible_layout(
                    f.native.shape().len() as u32, f.display_shape[0], f.display_shape[1], byte_count, &f.schema));
            capture.pool = match SampleBufferPool::with_prepared_limit(byte_count, sample_byte_limit, telemetry) {
                Ok(pool) => Some(pool),
                Err(error) => {
                    *capture
                        .diagnostic
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error);
                    capture.failed.store(true, Ordering::Release);
                    return;
                }
            };
            *callback_pool.lock().unwrap_or_else(|p| p.into_inner()) = capture.pool.clone();
            let parameter_storage = match sample_buffer_parameters_with_metadata(byte_count, stride, &buffer_metadata) {
                Ok(parameters) => parameters,
                Err(error) => {
                    *capture
                        .diagnostic
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error);
                    capture.failed.store(true, Ordering::Release);
                    return;
                }
            };
            let mut params = parameter_storage
                .iter()
                .map(|bytes| {
                    Pod::from_bytes(bytes)
                        .expect("serialized sample buffer parameter must be a POD")
                })
                .collect::<Vec<_>>();
            if let Err(error) = stream.update_params(&mut params) {
                *capture
                    .diagnostic
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    Some(format!("could not negotiate sample buffers: {error}"));
                capture.failed.store(true, Ordering::Release);
            }
        })
        .process(|stream, capture| {
            // Small raw measurements are polled in order. Images and class
            // selectors keep their existing latest-per-class admission policy.
            let ordered = capture.selection_mask.load(Ordering::Acquire) == 1
                && capture.pool.as_ref().is_some_and(|pool| pool.telemetry);
            // Leases remain callback-local and no borrowed metadata escapes.
            let mut newest = [None, None, None, None, None, None, None, None, None, None, None, None];
            let mut order = 0u64;
            while let Some(buffer) = stream.dequeue_buffer() {
                if capture.failed.load(Ordering::Acquire) {
                    continue;
                }
                // Inspect only this owned lease. No callback-owned registry or
                // metadata reference survives returning the buffer to its pool.
                let contract = unsafe {
                    buffer
                        .as_raw_ptr()
                        .as_ref()
                        .and_then(|raw| raw.buffer.as_ref())
                        .ok_or("missing sample buffer")
                        .and_then(|raw| {
                            if raw.n_metas > spa::sys::SPA_META_MAX_RECORDS || (raw.n_metas != 0 && raw.metas.is_null()) {
                                return Err("missing sample metadata array");
                            }
                            let metas = if raw.n_metas == 0 {
                                &[]
                            } else {
                                std::slice::from_raw_parts(raw.metas, raw.n_metas as usize)
                            };
                            super::metadata::sample_metadata(metas)
                        })
                };
                let metadata = match contract {
                    Ok(value) => value,
                    Err(error) => { reject_sample_format(capture, error.into()); return; }
                };
                let acquisition = metadata.acquisition;
                let optical_classification = metadata.optical_classification;
                let trigger_classification = metadata.trigger_classification;

                let previous = capture.acquisition;
                observe_acquisition(capture, acquisition);
                if previous
                    .zip(acquisition)
                    .is_some_and(|(a, b)| !a.same_epoch(b))
                    || previous.is_some() != acquisition.is_some()
                {
                    newest = [None, None, None, None, None, None, None, None, None, None, None, None];
                }
                order += 1;
                let class = if capture.kind == ObservationKind::NdArray {
                    sample_class(trigger_classification.and_then(|fact| fact.trigger_state()), optical_classification)
                } else { 0 };
                let slot = if ordered { order as usize - 1 } else { class };
                keep_class_frame(&mut newest, order, slot, (buffer, acquisition, optical_classification, trigger_classification, class));
                if ordered && order == TELEMETRY_BATCH as u64 { break; }
            }
            let requested = capture.selection_mask.load(Ordering::Acquire)
                | u16::from(capture.collect_group.load(Ordering::Acquire));
            let selector_masks = if ordered {
                [0; 12]
            } else {
                let masks = class_request_masks(&newest, requested);
                retain_class_frames(&mut newest, requested);
                masks
            };
            while let Some((mut buffer, acquisition, optical_classification, trigger_classification, class)) = take_class_frame(&mut newest) {
                if !ordered && !admit_selected_frame(capture, selector_masks[class]) { continue; }
                let header = buffer
                    .find_meta::<spa::buffer::meta::MetaHeader>()
                    .map(|header| pipewireao_gui::client::SampleHeader {
                        sequence: header.seq(),
                        flags: header.flags().bits(),
                        offset: header.offset(),
                        timestamp_nanoseconds: (header.pts() != i64::MIN).then_some(header.pts()),
                        discontinuity: header
                            .flags()
                            .contains(spa::buffer::meta::MetaHeaderFlags::DISCONT),
                        corrupted: header
                            .flags()
                            .contains(spa::buffer::meta::MetaHeaderFlags::CORRUPTED),
                    });
                if (ordered || capture.collect_group.load(Ordering::Acquire))
                    && header.is_some()
                    && header == capture.last_header
                {
                    continue;
                }
                let metadata_records = match buffer.metadata_records(&[]) {
                    Ok(records) => super::metadata::CapturedMetadata::copy_from(records),
                    Err(_) => { reject_sample_format(capture, "invalid independent metadata".into()); return; }
                };
                let Some(data) = buffer.datas_mut().first_mut() else {
                    continue;
                };
                let chunk = data.chunk();
                let (Ok(offset), Ok(size)) = (
                    usize::try_from(chunk.offset()),
                    usize::try_from(chunk.size()),
                ) else {
                    continue;
                };
                let chunk_stride = chunk.stride();
                let Some(bytes) = data.data() else {
                    continue;
                };

                let SampleFormat::Video(video_format) = &capture.format else {
                    let SampleFormat::NdArray(format) = &capture.format else {
                        continue;
                    };
                    let Some(pool) = capture.pool.as_ref().cloned() else {
                        continue;
                    };
                    let packed_size = format.native.byte_count();
                    if capture.collect_group.load(Ordering::Acquire)
                        && packed_size > super::groups::MAX_MEMBER_BYTES
                    {
                        capture.failed.store(true, Ordering::Release);
                        continue;
                    }
                    let Some(mut packed) = pool.acquire() else {
                        continue;
                    };
                    if packed.len() != packed_size
                        || copy_chunk_bytes(bytes, offset, size, &mut packed).is_err()
                    {
                        pool.recycle(packed);
                        continue;
                    }
                    let sample_revision = next_sample_revision(&mut capture.sample_revision);
                    capture.last_header = header;
                    let frame = CapturedSample::NdArray(CapturedNdArrayFrame {
                        metadata_records,
                        trigger_classification,
                        optical_classification,
                        acquisition,
                        sample_revision,
                        header,
                        format: Arc::clone(format),
                        bytes: packed,
                        pool,
                    });
                    if let Err(frame) = capture.captured.push(frame) {
                        frame.recycle();
                    }
                    continue;
                };
                let video_size = video_format.size();
                let (format, bytes_per_pixel) = match video_format.format() {
                    spa::param::video::VideoFormat::GRAY8 => (VideoPixelFormat::Gray8, 1usize),
                    spa::param::video::VideoFormat::GRAY16_LE => (VideoPixelFormat::Gray16Le, 2usize),
                    _ => return,
                };
                let Some(row_bytes) = (video_size.width as usize).checked_mul(bytes_per_pixel) else {
                    continue;
                };
                let Some(stride) = video_stride(chunk_stride, row_bytes) else {
                    continue;
                };
                if stride < row_bytes {
                    continue;
                }
                let Some(required_source) = stride
                    .checked_mul(video_size.height.saturating_sub(1) as usize)
                    .and_then(|prefix| prefix.checked_add(row_bytes))
                else {
                    continue;
                };
                if required_source > size {
                    continue;
                }
                let Some(packed_size) = row_bytes.checked_mul(video_size.height as usize) else {
                    continue;
                };
                let Some(pool) = capture.pool.as_ref().cloned() else {
                    continue;
                };
                let Some(mut pixels) = pool.acquire() else {
                    continue;
                };
                if pixels.len() != packed_size {
                    pool.recycle(pixels);
                    continue;
                }
                if copy_chunk_rows(
                    bytes,
                    offset,
                    size,
                    stride,
                    row_bytes,
                    video_size.height as usize,
                    &mut pixels,
                )
                .is_err()
                {
                    pool.recycle(pixels);
                    continue;
                }
                let sample_revision = next_sample_revision(&mut capture.sample_revision);
                let frame = CapturedSample::Video(CapturedVideoFrame {
                    metadata_records,
                    trigger_classification,
                    optical_classification,
                    acquisition,
                    sample_revision,
                    header,
                    width: video_size.width,
                    height: video_size.height,
                    format,
                    pixels,
                    pool,
                });
                if let Err(frame) = capture.captured.push(frame) {
                    frame.recycle();
                }
            }
        })
        .register()
        .map_err(|error| format!("could not register sample stream listener: {error}"))?;

    let parameter_storage = sample_stream_parameters_with_metadata(kind, &metadata)?;
    let mut params = parameter_storage
        .iter()
        .map(|bytes| {
            Pod::from_bytes(bytes)
                .ok_or_else(|| "serialized sample stream parameter is not a POD".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()?;
    stream
        .connect(
            Direction::Input,
            Some(node_id),
            pw::stream::StreamFlags::DRIVER
                | pw::stream::StreamFlags::MAP_BUFFERS
                | pw::stream::StreamFlags::NO_CONVERT
                | pw::stream::StreamFlags::RT_PROCESS,
            &mut params,
        )
        .map_err(|error| format!("could not connect sample stream: {error}"))?;

    Ok(SampleObservation {
        kind,
        metadata,
        metadata_port,
        node_id,
        loop_name,
        captured,
        diagnostic,
        stream_node_id,
        streaming,
        link_active,
        failed,
        accept_frame,
        collect_group,
        selection_mask,
        prepared_pool,
        managed,
        link: RefCell::new(None),
        _listener: listener,
        stream,
    })
}

pub(super) fn sample_stream_properties(
    kind: ObservationKind,
    node_id: u32,
    stream_name: &str,
    loop_name: Option<&str>,
) -> pw::properties::PropertiesBox {
    let mut properties = pw::properties::PropertiesBox::new();
    properties.insert(
        *pw::keys::MEDIA_TYPE,
        match kind {
            ObservationKind::Video => "Video",
            ObservationKind::NdArray => "Application",
        },
    );
    properties.insert(*pw::keys::MEDIA_CATEGORY, "Capture");
    properties.insert(
        *pw::keys::MEDIA_ROLE,
        match kind {
            ObservationKind::Video => "Camera",
            ObservationKind::NdArray => "Analysis",
        },
    );
    // This stream is the clock driver for a pull-mode observation branch. These
    // properties are part of PipeWire's pull-stream contract: they allow the
    // graph to remain idle between GUI updates and propagate RequestProcess
    // events when the branch needs another sample.
    properties.insert("node.supports-lazy", "1");
    properties.insert("node.supports-request", "1");
    properties.insert(*pw::keys::TARGET_OBJECT, node_id.to_string());
    properties.insert(*pw::keys::NODE_NAME, stream_name);
    if let Some(loop_name) = loop_name {
        // Queue output placement is advertised by its owner. Inherit only the
        // exact selector, never its driver, groups, or scheduling class.
        properties.insert("node.loop.name", loop_name);
    }
    properties
}

pub(super) fn create_sample_link(
    core: &pw::core::CoreRc,
    output_node_id: u32,
    input_node_id: u32,
    ports: &HashMap<u32, PortSnapshot>,
    diagnostic: Arc<Mutex<Option<String>>>,
    active: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
) -> Result<SampleLink, String> {
    let mut properties = pw::properties::PropertiesBox::new();
    let output_port_id = unique_sample_port(ports, output_node_id, Direction::Output, "source")?;
    let input_port_id = unique_sample_port(ports, input_node_id, Direction::Input, "GUI stream")?;
    properties.insert(*pw::keys::LINK_OUTPUT_NODE, output_node_id.to_string());
    properties.insert(*pw::keys::LINK_OUTPUT_PORT, output_port_id.to_string());
    properties.insert(*pw::keys::LINK_INPUT_NODE, input_node_id.to_string());
    properties.insert(*pw::keys::LINK_INPUT_PORT, input_port_id.to_string());
    let link = core
        .create_object::<pw::link::Link>(pw::constants::LINK_FACTORY, &properties)
        .map_err(|error| format!("could not link sample stream: {error}"))?;
    let listener = link
        .add_listener_local()
        .info(move |info| {
            let state = info.state();
            active.store(
                matches!(state, pw::link::LinkState::Active),
                Ordering::Release,
            );
            if let pw::link::LinkState::Error(error) = state {
                failed.store(true, Ordering::Release);
                *diagnostic
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    Some(format!("sample link failed: {error}"));
            }
        })
        .register();
    Ok(SampleLink {
        listener: Some(listener),
        proxy: Some(link),
    })
}

pub(super) fn unique_sample_port(
    ports: &HashMap<u32, PortSnapshot>,
    node_id: u32,
    direction: Direction,
    role: &str,
) -> Result<u32, String> {
    let mut matches = ports
        .values()
        .filter(|port| port.node_id == node_id && port.direction == direction)
        .map(|port| port.id);
    let Some(port_id) = matches.next() else {
        return Err(format!(
            "sample {role} node {node_id} has no {} port",
            format!("{direction:?}").to_lowercase()
        ));
    };
    if matches.next().is_some() {
        return Err(format!(
            "sample {role} node {node_id} has multiple {} ports; the operator-view binding must identify one port",
            format!("{direction:?}").to_lowercase()
        ));
    }
    Ok(port_id)
}
