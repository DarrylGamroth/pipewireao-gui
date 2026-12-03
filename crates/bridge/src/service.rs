//! POD endpoint configuration, observation requests and sample metadata.
use super::wire::{self, id, long};
use crate::backend::observation::{ObservationSession, Profile, SampleSubscription};
use crate::pipewire_worker::GraphSnapshot;
use pipewire::spa::{self, pod::Value};
use pipewireao_gui::{
    bridge_protocol::{self, Kind},
    client::{
        NdArrayElementType, NdArrayLayout, NodeIdentity, ObservationKind, SampleClock,
        SampleSnapshot, SampleTiming,
    },
};
use std::{sync::Arc, time::Duration};
/// Protocol identifier for the restricted read-only observation endpoints.
pub const PROTOCOL: &str = "pipewireao-bridge.v5";
pub(crate) const POLL: Duration = Duration::from_millis(5);
/// Compatibility name for native backend configuration.
pub use crate::backend::Config as ServiceConfig;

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
}

pub(crate) fn profile(full: bool) -> Profile {
    if full {
        Profile::Full
    } else {
        Profile::Restricted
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
mod sample_tests;
#[cfg(test)]
mod tests;
