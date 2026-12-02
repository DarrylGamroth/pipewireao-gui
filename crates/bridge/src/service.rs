//! Transport-neutral bounded native protocol service and per-client state.
use super::wire::{self, id, long};
use crate::backend::observation::{ObservationSession, Profile, SampleSubscription};
#[cfg(test)]
use crate::observation::{Observation, SharedObservations};
use crate::pipewire_worker::GraphSnapshot;
#[cfg(test)]
use crate::pipewire_worker::PipeWireWorker;
use pipewire::spa::{self, pod::Value};
use pipewireao_gui::{
    bridge_protocol::{self, Kind},
    client::{
        NdArrayElementType, NdArrayLayout, NodeIdentity, ObservationKind, SampleClock,
        SampleSnapshot, SampleTiming,
    },
};
#[cfg(test)]
use std::time::Instant;
use std::{sync::Arc, thread, time::Duration};
/// Protocol identifier for the restricted read-only observation endpoints.
pub const PROTOCOL: &str = "pipewireao-bridge.v5";
pub(crate) const POLL: Duration = Duration::from_millis(5);
#[cfg(test)]
const STALL: Duration = Duration::from_secs(2);
/// Compatibility name for native backend configuration.
pub use crate::backend::Config as ServiceConfig;

/// One bounded transport receive result, independent of its framing protocol.
pub enum Receive {
    /// One complete owned binary application message, within the requested limit.
    Binary(Vec<u8>),
    /// The bounded receive interval elapsed without an application message.
    /// The service can poll native state and sample deadlines before trying again.
    Idle,
    /// The adapter handled transport control traffic, including any required reply.
    /// No application message is delivered by this result.
    Control,
    /// The peer closed the connection or the transport became unusable.
    /// This is terminal; the service must not resume or replay this connection.
    Closed,
}

/// Adapter for one authenticated connection with reliable, ordered messages.
///
/// Deliver each application message once, complete and in order. Bound receive
/// memory and read/write waits, and handle transport control traffic separately
/// from binary messages. The host owns authentication, protocol negotiation, and
/// global connection limits; the service owns native validation and per-client
/// sample credit. A closed or failed connection must never be rebound or replayed:
/// delivery failure can leave a submitted native mutation's outcome unknown.
pub trait BinaryTransport {
    /// Receive at most one complete application message after a bounded wait.
    ///
    /// Enforce `max_bytes` before delivering a binary message and bound input
    /// allocation as well as returned bytes. Report idle intervals and handled
    /// control traffic explicitly. Return `Closed` or an error on terminal
    /// transport failure; neither permits reconnecting or replaying requests.
    fn receive(&mut self, max_bytes: usize) -> Result<Receive, String>;
    /// Send one complete binary application message with bounded buffering and wait.
    ///
    /// Preserve ordering with earlier sends. An error terminates the connection;
    /// it does not establish whether the peer received the message and must not
    /// trigger an automatic retry.
    fn send(&mut self, bytes: Vec<u8>) -> Result<(), String>;
    /// Initiate transport closure with bounded work, reporting any failure.
    /// Closure does not resolve unknown native outcomes or permit request replay.
    fn close(&mut self) -> Result<(), String>;
}

/// Native application protocol and capability profile for a single connection.
/// Availability is checked by [`Service::supports`]; selecting an endpoint does
/// not itself authorize mutations or establish a verified native session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Endpoint {
    /// Graph, parameter, and optional native engineering messages.
    Events {
        /// Select the full observation and engineering subprotocol.
        full: bool,
    },
    /// Bounded owned sample delivery with one outstanding sample credit per client.
    Samples {
        /// Use the protocol with exact-port observation.
        full: bool,
    },
    /// RTC requests backed by the retained native session control adapter.
    Rtc {
        /// Use the RTC protocol with prepared-artifact operations.
        full: bool,
    },
    /// Native parity management requests using declared operator configuration.
    Management,
    /// Native parity session discovery and attachment selection requests.
    Sessions,
}
impl Endpoint {
    /// Application protocol identifier that a host must negotiate with the peer.
    pub fn protocol(self) -> &'static str {
        match self {
            Self::Sessions => pipewireao_gui::session_bridge::PROTOCOL,
            Self::Management => pipewireao_gui::management::PROTOCOL,
            Self::Rtc { full: true } => pipewireao_gui::rtc_bridge::FULL_PROTOCOL,
            Self::Rtc { full: false } => pipewireao_gui::rtc_bridge::PROTOCOL,
            Self::Events { full: true } | Self::Samples { full: true } => {
                pipewireao_gui::engineering::FULL_PROTOCOL
            }
            _ => PROTOCOL,
        }
    }
    /// Maximum admitted input message size in bytes, including application framing.
    /// Transport adapters must also enforce this limit during message assembly.
    pub fn max_request(self) -> usize {
        match self {
            Self::Sessions => pipewireao_gui::session_bridge::MAX_REQUEST,
            Self::Management => pipewireao_gui::management::MAX_REQUEST,
            Self::Rtc { .. } => pipewireao_gui::rtc_bridge::MAX_MESSAGE,
            _ => wire::MAX_REQUEST + bridge_protocol::HEADER_LEN,
        }
    }
    /// Response payload budget used to size bounded transport output buffers.
    /// Hosts must also allow for application and transport framing overhead;
    /// the web adapter reserves an additional 1024 bytes.
    pub fn max_response(self) -> usize {
        match self {
            Self::Sessions => pipewireao_gui::session_bridge::MAX_RESPONSE,
            Self::Management => pipewireao_gui::management::MAX_RESPONSE,
            _ => wire::MAX_REPLY,
        }
    }
}

/// POD protocol consumer of the shared typed native backend.
#[derive(Clone)]
pub struct Service {
    pub(crate) backend: Arc<crate::backend::Backend>,
}
impl Service {
    /// Start a backend and attach the existing POD protocol to it.
    pub fn start(options: ServiceConfig) -> Result<Arc<Self>, String> {
        Self::from_backend(crate::backend::Backend::start(options)?)
    }
    /// Reuse an existing typed backend; opens no new native resources.
    pub fn from_backend(backend: Arc<crate::backend::Backend>) -> Result<Arc<Self>, String> {
        if !cfg!(target_endian = "little") {
            return Err("prototype POD profile requires a little-endian host".into());
        }
        Ok(Arc::new(Self { backend }))
    }
    /// Select immutable resources admitted by the backend's session broker.
    pub fn select(&self, attachment: &str) -> Result<Arc<Self>, String> {
        Self::from_backend(self.backend.select(attachment)?)
    }
    /// Check availability of an existing POD endpoint.
    pub fn supports(&self, endpoint: Endpoint) -> bool {
        match endpoint {
            Endpoint::Rtc { full: true } => self.backend.full_rtc.is_some(),
            Endpoint::Rtc { full: false } => self.backend.rtc.is_some(),
            _ => true,
        }
    }
    /// Run one authenticated bounded POD connection; failures never permit replay.
    pub fn serve(
        &self,
        endpoint: Endpoint,
        transport: &mut dyn BinaryTransport,
    ) -> Result<(), String> {
        if !self.supports(endpoint) {
            return Err("Service endpoint unavailable".into());
        }
        match endpoint {
            Endpoint::Sessions => {
                crate::pod_controls::sessions_connection(transport, &self.backend)
            }
            Endpoint::Management => {
                crate::pod_controls::management_connection(transport, &self.backend)
            }
            Endpoint::Rtc { full } => {
                crate::pod_controls::rtc_connection(transport, &self.backend, full)
            }
            Endpoint::Events { full } | Endpoint::Samples { full } => {
                let session = self.backend.observation_session(profile(full))?;
                observation_connection(
                    transport,
                    session,
                    matches!(endpoint, Endpoint::Samples { .. }),
                    full,
                )
            }
        }
    }
}

pub(crate) fn receive(
    transport: &mut dyn BinaryTransport,
    max_bytes: usize,
) -> Result<Receive, String> {
    let message = transport.receive(max_bytes)?;
    if let Receive::Binary(bytes) = &message
        && bytes.len() > max_bytes
    {
        return Err("binary request exceeds service byte budget".into());
    }
    Ok(message)
}
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Window {
    next: u64,
    pub(crate) outstanding: Option<(u64, Instant)>,
}
#[cfg(test)]
impl Window {
    pub(crate) fn sent(&mut self, now: Instant) -> Result<u64, String> {
        if self.outstanding.is_some() {
            return Err("sample credit is occupied".into());
        }
        self.next = self.next.checked_add(1).ok_or("sample ID exhausted")?;
        self.outstanding = Some((self.next, now));
        Ok(self.next)
    }
    pub(crate) fn ack(&mut self, id: u64) -> Result<(), String> {
        if self.outstanding.map(|(pending, _)| pending) != Some(id) {
            return Err("unexpected sample acknowledgement".into());
        }
        self.outstanding = None;
        Ok(())
    }
    pub(crate) fn expired(&self, now: Instant) -> bool {
        self.outstanding
            .is_some_and(|(_, at)| now.duration_since(at) >= STALL)
    }
}

#[cfg(test)]
pub(crate) struct Subscription {
    observation: Observation,
}

fn send(
    socket: &mut dyn BinaryTransport,
    kind: Kind,
    request: u64,
    generation: u64,
    value: Value,
) -> Result<(), String> {
    socket
        .send(wire::message(kind, request, generation, value)?)
        .map_err(|_| "Binary delivery stopped".to_owned())
}

#[cfg(test)]
pub(crate) fn connection(
    socket: &mut dyn BinaryTransport,
    worker: PipeWireWorker,
    sample_path: bool,
    shared: &SharedObservations,
) -> Result<(), String> {
    connection_for(socket, worker, sample_path, shared, false)
}

#[cfg(test)]
pub(crate) fn connection_for(
    socket: &mut dyn BinaryTransport,
    worker: PipeWireWorker,
    sample_path: bool,
    shared: &SharedObservations,
    full: bool,
) -> Result<(), String> {
    observation_connection(
        socket,
        ObservationSession::from_worker(worker, Arc::new(shared.clone()), profile(full)),
        sample_path,
        full,
    )
}
pub(crate) fn profile(full: bool) -> Profile {
    if full {
        Profile::Full
    } else {
        Profile::Restricted
    }
}
fn observation_connection(
    socket: &mut dyn BinaryTransport,
    mut session: ObservationSession,
    sample_path: bool,
    full: bool,
) -> Result<(), String> {
    let initial = session.raw_snapshot()?;
    send(
        socket,
        Kind::Hello,
        0,
        initial.generation,
        Value::Struct(vec![
            Value::String(
                if full {
                    pipewireao_gui::engineering::FULL_PROTOCOL
                } else {
                    PROTOCOL
                }
                .into(),
            ),
            Value::Bool(true),
            Value::Int(profile(full).max_sample_bytes() as i32),
            Value::Int(wire::CHUNK_BYTES as i32),
            Value::Bool(true),
        ]),
    )?;
    let mut subscription: Option<SampleSubscription> = None;
    let mut published = None;
    loop {
        let snapshot = session.wire_snapshot(sample_path)?;
        for (id, event) in session.poll_engineering() {
            socket.send(wire::engineering_message(id, snapshot.generation, &event)?)?;
        }
        if session.needs_teardown() {
            return Err(
                "Native engineering outcome is unknown; connection retired without replay".into(),
            );
        }
        if let Some(sub) = &mut subscription
            && let Err(error) = sub.validate()
        {
            send(
                socket,
                Kind::Error,
                0,
                snapshot.generation,
                Value::Struct(vec![Value::String(error.clone())]),
            )?;
            let _ = socket.close();
            return Err(error);
        }
        if published != Some((snapshot.generation, snapshot.revision)) {
            send(
                socket,
                Kind::Registry,
                0,
                snapshot.generation,
                registry(&snapshot, sample_path)?,
            )?;
            published = Some((snapshot.generation, snapshot.revision));
        }
        if session.expired() {
            return Err("sample acknowledgement timed out".into());
        }
        match receive(socket, wire::MAX_REQUEST + bridge_protocol::HEADER_LEN)? {
            Receive::Binary(bytes) => {
                let request = bridge_protocol::decode(&bytes, wire::MAX_REQUEST)?;
                if request.header.kind == Kind::Engineering && full && !sample_path {
                    let typed = pipewireao_gui::engineering::decode_request(request.payload)?;
                    let local = typed.request_id();
                    let event = match session.engineering_request(
                        request.header.generation,
                        request.header.request_id,
                        typed,
                    ) {
                        Ok(event) => event,
                        Err(reason) => Some(pipewireao_gui::engineering::Event::Rejected {
                            request: local,
                            reason,
                        }),
                    };
                    if let Some(event) = event {
                        socket.send(wire::engineering_message(
                            request.header.request_id,
                            snapshot.generation,
                            &event,
                        )?)?;
                    }
                    thread::sleep(POLL);
                    continue;
                }
                match handle_session(
                    &session,
                    &snapshot,
                    sample_path,
                    &mut subscription,
                    request,
                    full,
                ) {
                    Ok(Some(value)) => send(
                        socket,
                        request.header.kind,
                        request.header.request_id,
                        snapshot.generation,
                        value,
                    )?,
                    Ok(None) => {}
                    Err(error) => send(
                        socket,
                        Kind::Error,
                        request.header.request_id,
                        snapshot.generation,
                        Value::Struct(vec![Value::String(error)]),
                    )?,
                }
                thread::sleep(POLL);
            }
            Receive::Closed => return Ok(()),
            Receive::Control => thread::sleep(POLL),
            Receive::Idle => {}
        }
        if let Some(sub) = &mut subscription
            && let Some(delivery) = sub.poll()?
        {
            let metadata = sample_metadata(&delivery.sample)?;
            let bytes = sample_bytes(&delivery.sample);
            if bytes.is_empty() || bytes.len() > profile(full).max_sample_bytes() {
                return Err("invalid network sample size".into());
            }
            send_sample_chunks(
                socket,
                snapshot.generation,
                delivery.id,
                &metadata,
                bytes,
                || session.expired(),
            )?;
        }
    }
}
pub(crate) fn handle_session(
    session: &ObservationSession,
    snapshot: &GraphSnapshot,
    sample_path: bool,
    subscription: &mut Option<SampleSubscription>,
    request: bridge_protocol::Message<'_>,
    full: bool,
) -> Result<Option<Value>, String> {
    let fields = wire::fields(request.payload)?;
    if request.header.generation != snapshot.generation {
        return Err("stale native connection generation".into());
    }
    match request.header.kind {
        Kind::Registry if fields.is_empty() => Ok(Some(registry(snapshot, sample_path)?)),
        Kind::Parameters => {
            let node = wire::source(snapshot, request.header.generation, &fields)?;
            session.parameters(NodeIdentity::with_object_serial(
                pipewireao_gui::client::ConnectionGeneration(snapshot.generation),
                u64::from(node.id),
                node.object_serial,
            ))?;
            Ok(Some(wire::parameters(node, &fields)?))
        }
        Kind::Subscribe if sample_path => {
            if subscription.is_some() || session.has_outstanding() {
                return Err("unsubscribe and acknowledge before changing source".into());
            }
            let desired = wire::subscription(snapshot, request.header.generation, &fields, full)?;
            *subscription = Some(session.subscribe(desired)?);
            Ok(Some(Value::Struct(vec![])))
        }
        Kind::UpdateRate if full && sample_path => {
            let [Value::Int(millis)] = fields.as_slice() else {
                return Err("UpdateRate requires one period Int".into());
            };
            let millis: u64 = (*millis)
                .try_into()
                .map_err(|_| "Observation period must be20..10000ms")?;
            subscription
                .as_mut()
                .ok_or("No active sample subscription")?
                .set_period(Duration::from_millis(millis))?;
            Ok(Some(Value::Struct(vec![])))
        }
        Kind::Unsubscribe if fields.is_empty() => {
            if session.has_outstanding() {
                return Err("acknowledge outstanding sample before unsubscribing".into());
            }
            *subscription = None;
            Ok(Some(Value::Struct(vec![])))
        }
        Kind::Ack if fields.is_empty() => {
            session.acknowledge(request.header.request_id)?;
            Ok(None)
        }
        _ => Err("unsupported operation on this read-only endpoint".into()),
    }
}

pub(crate) fn registry(snapshot: &GraphSnapshot, sample_path: bool) -> Result<Value, String> {
    wire::registry(
        snapshot,
        if sample_path {
            wire::RegistryProjection::Samples
        } else {
            wire::RegistryProjection::Full
        },
    )
}

#[cfg(test)]
pub(crate) fn handle(
    snapshot: &GraphSnapshot,
    sample_path: bool,
    shared: &SharedObservations,
    subscription: &mut Option<Subscription>,
    window: &mut Window,
    request: bridge_protocol::Message<'_>,
) -> Result<Option<Value>, String> {
    handle_for(
        snapshot,
        sample_path,
        shared,
        subscription,
        window,
        request,
        false,
    )
}
#[cfg(test)]
fn handle_for(
    snapshot: &GraphSnapshot,
    sample_path: bool,
    shared: &SharedObservations,
    subscription: &mut Option<Subscription>,
    window: &mut Window,
    request: bridge_protocol::Message<'_>,
    full: bool,
) -> Result<Option<Value>, String> {
    let fields = wire::fields(request.payload)?;
    if request.header.generation != snapshot.generation {
        return Err("stale native connection generation".into());
    }
    match request.header.kind {
        Kind::Registry if fields.is_empty() => Ok(Some(registry(snapshot, sample_path)?)),
        Kind::Parameters => Ok(Some(wire::parameters(
            wire::source(snapshot, request.header.generation, &fields)?,
            &fields,
        )?)),
        Kind::Subscribe if sample_path => {
            if subscription.is_some() || window.outstanding.is_some() {
                return Err("unsubscribe and acknowledge before changing source".into());
            }
            let desired = wire::subscription(snapshot, request.header.generation, &fields, full)?;
            let observation = shared.subscribe_selected(snapshot, &desired, full)?;
            *subscription = Some(Subscription { observation });
            Ok(Some(Value::Struct(vec![]))) // requested; not established
        }
        Kind::UpdateRate if full && sample_path => {
            let [Value::Int(millis)] = fields.as_slice() else {
                return Err("UpdateRate requires one period Int".into());
            };
            if !(20..=10000).contains(millis) {
                return Err("Observation period must be20..10000ms".into());
            }
            let sub = subscription
                .as_mut()
                .ok_or("No active sample subscription")?;
            let period = Duration::from_millis(*millis as u64);
            sub.observation.set_period(period)?;
            Ok(Some(Value::Struct(vec![])))
        }
        Kind::Unsubscribe if fields.is_empty() => {
            if window.outstanding.is_some() {
                return Err("acknowledge outstanding sample before unsubscribing".into());
            }
            *subscription = None;
            Ok(Some(Value::Struct(vec![])))
        }
        Kind::Ack if fields.is_empty() => {
            window.ack(request.header.request_id)?;
            Ok(None)
        }
        _ => Err("unsupported operation on this read-only endpoint".into()),
    }
}

#[cfg(test)]
pub(crate) type OwnedSample = (u64, Vec<u8>, Vec<u8>);
#[cfg(test)]
pub(crate) use crate::backend::observation::check_invalidation;

#[cfg(test)]
pub(crate) fn send_sample(
    socket: &mut dyn BinaryTransport,
    window: &mut Window,
    generation: u64,
    metadata: &[u8],
    bytes: &[u8],
) -> Result<(), String> {
    if bytes.is_empty() || bytes.len() > wire::MAX_SAMPLE {
        return Err("invalid network sample size".into());
    }
    let frame = window.sent(Instant::now())?;
    send_sample_chunks(socket, generation, frame, metadata, bytes, || {
        window.expired(Instant::now())
    })
}
fn send_sample_chunks(
    socket: &mut dyn BinaryTransport,
    generation: u64,
    frame: u64,
    metadata: &[u8],
    bytes: &[u8],
    expired: impl Fn() -> bool,
) -> Result<(), String> {
    for (index, chunk) in bytes.chunks(wire::CHUNK_BYTES).enumerate() {
        if expired() {
            return Err("sample transfer timed out".into());
        }
        socket
            .send(wire::sample_message(
                frame,
                generation,
                index * wire::CHUNK_BYTES,
                bytes.len(),
                metadata,
                chunk,
            )?)
            .map_err(|_| "Binary delivery stopped".to_owned())?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn sample(
    samples: crate::pipewire_worker::SamplePollSnapshot,
    source: NodeIdentity,
    kind: ObservationKind,
    previous_revision: Option<u64>,
) -> Result<Option<OwnedSample>, String> {
    sample_for_limit(samples, source, kind, previous_revision, wire::MAX_SAMPLE)
}
#[cfg(test)]
pub(crate) fn sample_for_limit(
    samples: crate::pipewire_worker::SamplePollSnapshot,
    source: NodeIdentity,
    kind: ObservationKind,
    previous_revision: Option<u64>,
    max_sample: usize,
) -> Result<Option<OwnedSample>, String> {
    crate::backend::observation::copy_sample_for_limit(
        samples,
        source,
        kind,
        previous_revision,
        max_sample,
    )?
    .map(|sample| {
        Ok((
            sample.sample_revision(),
            sample_metadata(&sample)?,
            sample_bytes(&sample).to_vec(),
        ))
    })
    .transpose()
}
pub(crate) fn sample_bytes(sample: &SampleSnapshot) -> &[u8] {
    match sample {
        SampleSnapshot::Video(frame) => &frame.pixels,
        SampleSnapshot::NdArray(frame) => &frame.bytes,
    }
}
pub(crate) fn sample_metadata(sample: &SampleSnapshot) -> Result<Vec<u8>, String> {
    let source = sample.source();
    let (
        shape,
        element,
        layout,
        schema,
        header,
        acquisition,
        optical_classification,
        trigger_classification,
    ) = match sample {
        SampleSnapshot::Video(frame) => (
            vec![id(frame.height), id(frame.width)],
            match frame.format {
                pipewireao_gui::client::VideoPixelFormat::Gray8 => {
                    spa::param::video::VideoFormat::GRAY8.as_raw()
                }
                pipewireao_gui::client::VideoPixelFormat::Gray16Le => {
                    spa::param::video::VideoFormat::GRAY16_LE.as_raw()
                }
            },
            0,
            String::new(),
            frame.header,
            None,
            None,
            None,
        ),
        SampleSnapshot::NdArray(frame) => (
            frame.native_shape.iter().copied().map(id).collect(),
            element_id(frame.element_type),
            layout_id(frame.layout),
            frame.schema.clone(),
            frame.header,
            frame.acquisition,
            frame.optical_classification,
            frame.trigger_classification,
        ),
    };
    let metadata_records = match sample {
        SampleSnapshot::Video(frame) => &frame.metadata_records,
        SampleSnapshot::NdArray(frame) => &frame.metadata_records,
    };
    pipewireao_gui::client::validate_sample_metadata_records(metadata_records)
        .map_err(str::to_owned)?;
    let mut fields = vec![
        id(source
            .object_id
            .try_into()
            .map_err(|_| "invalid source ID")?),
        long(source.object_serial.ok_or("missing source serial")?),
        long(sample.sample_revision()),
        id(match sample.kind() {
            ObservationKind::Video => 0,
            ObservationKind::NdArray => 1,
        }),
        Value::Struct(shape),
        id(element),
        id(layout),
        Value::String(schema),
        wire::sample_header(header),
        Value::Bool(acquisition.is_some()),
    ];
    fields.push(
        acquisition
            .map(|meta| {
                Value::Struct(vec![
                    Value::Bytes(meta.domain.to_vec()),
                    long(meta.generation),
                    long(meta.sequence),
                ])
            })
            .unwrap_or(Value::None),
    );
    use pipewireao_gui::operator_view::{OpticalClassification as O, TriggerClassification as T};
    fields.push(
        optical_classification
            .map(|c| {
                id(match c {
                    O::Absent => 0,
                    O::Unfringed => 1,
                    O::Fringed => 2,
                    O::Mixed => 3,
                })
            })
            .unwrap_or(Value::None),
    );
    fields.push(
        trigger_classification
            .map(|c| {
                id(match c {
                    T::Absent => 0,
                    T::Low => 1,
                    T::High => 2,
                    T::Mixed => 3,
                })
            })
            .unwrap_or(Value::None),
    );
    fields.push(Value::Struct(
        metadata_records
            .iter()
            .map(|record| {
                Value::Struct(vec![
                    id(record.type_id),
                    Value::String(record.name.clone()),
                    record.validity.map(Value::Bool).unwrap_or(Value::None),
                    Value::Struct(
                        record
                            .fields
                            .iter()
                            .map(|(name, value)| {
                                Value::Struct(vec![
                                    Value::String(name.clone()),
                                    Value::String(value.clone()),
                                ])
                            })
                            .collect(),
                    ),
                    Value::Bytes(record.bytes.clone()),
                    record
                        .timing
                        .as_ref()
                        .map(sample_timing)
                        .unwrap_or(Value::None),
                ])
            })
            .collect(),
    ));
    wire::pod(&Value::Struct(fields))
}
fn sample_timing(timing: &SampleTiming) -> Value {
    let (kind, clock, start, duration) = match timing {
        SampleTiming::Exposure {
            clock,
            start_nanoseconds,
            duration_nanoseconds,
        } => (
            0,
            clock,
            start_nanoseconds.as_ref(),
            duration_nanoseconds.as_ref(),
        ),
        SampleTiming::Reference {
            clock,
            timestamp_nanoseconds,
            duration_nanoseconds,
        } => (
            1,
            clock,
            Some(timestamp_nanoseconds),
            duration_nanoseconds.as_ref(),
        ),
    };
    let clock = match clock {
        SampleClock::Unavailable => 0,
        SampleClock::Monotonic => 1,
        SampleClock::Realtime => 2,
        SampleClock::Tai => 3,
        SampleClock::Model => 4,
    };
    Value::Struct(vec![
        id(kind),
        id(clock),
        start.cloned().map(Value::String).unwrap_or(Value::None),
        duration.cloned().map(Value::String).unwrap_or(Value::None),
    ])
}
fn element_id(element: NdArrayElementType) -> u32 {
    use spa::param::format::ElementType as Native;
    match element {
        NdArrayElementType::Bool8 => Native::Bool8.as_raw(),
        NdArrayElementType::I8 => Native::I8.as_raw(),
        NdArrayElementType::U8 => Native::U8.as_raw(),
        NdArrayElementType::I16Le => Native::I16Le.as_raw(),
        NdArrayElementType::U16Le => Native::U16Le.as_raw(),
        NdArrayElementType::I32Le => Native::I32Le.as_raw(),
        NdArrayElementType::U32Le => Native::U32Le.as_raw(),
        NdArrayElementType::I64Le => Native::I64Le.as_raw(),
        NdArrayElementType::U64Le => Native::U64Le.as_raw(),
        NdArrayElementType::I128Le => Native::I128Le.as_raw(),
        NdArrayElementType::U128Le => Native::U128Le.as_raw(),
        NdArrayElementType::F32Le => Native::F32Le.as_raw(),
        NdArrayElementType::F64Le => Native::F64Le.as_raw(),
        NdArrayElementType::Unsupported(raw) => raw,
    }
}
fn layout_id(layout: NdArrayLayout) -> u32 {
    use spa::param::format::NdArrayLayout as Native;
    match layout {
        NdArrayLayout::RowMajor => Native::RowMajor.as_raw(),
        NdArrayLayout::ColumnMajor => Native::ColumnMajor.as_raw(),
        NdArrayLayout::Unsupported(raw) => raw,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Default)]
    struct MemoryTransport {
        incoming: VecDeque<Receive>,
        outgoing: Vec<Vec<u8>>,
        limits: Vec<usize>,
    }
    impl BinaryTransport for MemoryTransport {
        fn receive(&mut self, max_bytes: usize) -> Result<Receive, String> {
            self.limits.push(max_bytes);
            Ok(self.incoming.pop_front().unwrap_or(Receive::Closed))
        }
        fn send(&mut self, bytes: Vec<u8>) -> Result<(), String> {
            self.outgoing.push(bytes);
            Ok(())
        }
        fn close(&mut self) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn registry_roundtrip_uses_only_an_owned_binary_transport() {
        let request = wire::message(Kind::Registry, 44, 0, Value::Struct(vec![])).unwrap();
        let mut transport = MemoryTransport {
            incoming: [
                Receive::Control,
                Receive::Idle,
                Receive::Binary(request),
                Receive::Closed,
            ]
            .into_iter()
            .collect(),
            ..MemoryTransport::default()
        };
        connection(
            &mut transport,
            PipeWireWorker::for_test(),
            false,
            &SharedObservations::new("absent-test".into()),
        )
        .unwrap();
        assert_eq!(transport.outgoing.len(), 3);
        let hello = bridge_protocol::decode(&transport.outgoing[0], wire::MAX_REPLY).unwrap();
        assert_eq!(hello.header.kind, Kind::Hello);
        let fields = wire::fields(hello.payload).unwrap();
        assert!(matches!(fields[1], Value::Bool(true)));
        let initial = bridge_protocol::decode(&transport.outgoing[1], wire::MAX_REPLY).unwrap();
        let response = bridge_protocol::decode(&transport.outgoing[2], wire::MAX_REPLY).unwrap();
        assert_eq!(initial.header.kind, Kind::Registry);
        assert_eq!(response.header.kind, Kind::Registry);
        assert_eq!(response.header.request_id, 44);
        assert_eq!(response.payload, initial.payload);
        assert_eq!(
            transport.limits,
            vec![Endpoint::Events { full: false }.max_request(); 4]
        );
    }

    #[test]
    fn service_rejects_oversized_input_even_if_an_adapter_violates_its_bound() {
        let mut transport = MemoryTransport {
            incoming: [Receive::Binary(vec![
                0;
                Endpoint::Events { full: false }
                    .max_request()
                    + 1
            ])]
            .into_iter()
            .collect(),
            ..MemoryTransport::default()
        };
        let result = connection(
            &mut transport,
            PipeWireWorker::for_test(),
            false,
            &SharedObservations::new("absent-test".into()),
        );
        assert_eq!(
            result.unwrap_err(),
            "binary request exceeds service byte budget"
        );
        assert_eq!(transport.outgoing.len(), 2);
    }
}
