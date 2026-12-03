//! Async POD transport with bounded, offloaded native operations.
//!
//! The host must cancel and drain connection futures rather than aborting them:
//! every native operation and native destructor is awaited before returning.
use crate::{
    backend::{
        ManagementSession, ObservationSession, RtcSession, SampleDelivery, SampleSubscription,
        SessionConnection,
    },
    pipewire_worker::GraphSnapshot,
    service::{self, Endpoint, Service},
    wire,
};
use axum::extract::ws::{CloseFrame, Message, WebSocket, close_code};
use futures_util::{Sink, SinkExt, StreamExt};
use pipewire::spa::pod::Value;
use pipewireao_gui::{
    bridge_protocol::{self, Kind},
    client::SampleSnapshot,
};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_RESPONSES: usize = 64;

pub(crate) async fn serve(
    endpoint: Endpoint,
    service: Arc<Service>,
    mut socket: WebSocket,
    stop: CancellationToken,
) -> Result<(), String> {
    // Startup may wait for native initialization. Do not cancel this await:
    // ownership of the resulting session must reach the destructor below.
    let (service, opened) = tokio::task::spawn_blocking(move || {
        let opened = Native::open(endpoint, &service);
        (service, opened)
    })
    .await
    .map_err(|error| error.to_string())?;
    let mut native = None;
    let (result, mut socket) = match opened {
        Ok((opened, hello)) => {
            native = Some(opened);
            match run(endpoint, &mut native, &mut socket, &stop, hello).await {
                Ok(()) => (Ok(()), Some(socket)),
                Err(ConnectionError::Other(error)) => (Err(error), Some(socket)),
                // A canceled sample send may have queued a partial frame. Closing
                // gracefully could flush it after the delivery deadline.
                Err(ConnectionError::SampleWrite(error)) => {
                    drop(socket);
                    (Err(error), None)
                }
            }
        }
        Err(error) => {
            if matches!(endpoint, Endpoint::Rtc { .. }) {
                let frame = rtc_startup_rejection(&error);
                let _ =
                    tokio::time::timeout(WRITE_TIMEOUT, socket.send(Message::Close(Some(frame))))
                        .await;
            }
            (Err(error), Some(socket))
        }
    };
    // Native shutdown can join worker threads. Await it even after socket error,
    // timeout, or cancellation, so module unload cannot race native destruction.
    let cleanup = tokio::task::spawn_blocking(move || drop((native, service)))
        .await
        .map_err(|error| error.to_string());
    if let Some(socket) = &mut socket {
        let _ = tokio::time::timeout(WRITE_TIMEOUT, socket.close()).await;
    }
    result.and(cleanup)
}

// WebSocket control frames reserve two of their 125 bytes for the close code.
fn bounded_close_reason(reason: &str) -> String {
    let mut end = reason.len().min(123);
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    reason[..end].to_owned()
}

fn rtc_startup_rejection(error: &str) -> CloseFrame {
    // Native errors can contain host paths. Expose only known admission messages.
    let detail = match error {
        "RTC client capacity reached; disconnect an unused GUI or wait for cleanup"
        | "RTC worker capacity is occupied; wait for bounded cleanup"
        | "RTC operation is busy"
        | "RTC controls unavailable"
        | "Service endpoint unavailable"
        | "RTC generations exhausted"
        | "Configuration does not select an RTC session" => error,
        _ => "native attachment unavailable",
    };
    CloseFrame {
        code: close_code::POLICY,
        reason: bounded_close_reason(&format!("RTC attachment rejected: {detail}")).into(),
    }
}

async fn operation<T: Send + 'static>(
    native: &mut Option<Native>,
    action: impl FnOnce(&mut Native) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let mut owned = native.take().ok_or("Native connection is retired")?;
    let (owned, result) = tokio::task::spawn_blocking(move || {
        let result = action(&mut owned);
        (owned, result)
    })
    .await
    .map_err(|error| error.to_string())?;
    *native = Some(owned);
    result
}

async fn send(
    socket: &mut (impl Sink<Message, Error = axum::Error> + Unpin),
    stop: &CancellationToken,
    bytes: Vec<u8>,
    deadline: Option<Instant>,
) -> Result<(), String> {
    let now = Instant::now();
    let deadline = deadline.unwrap_or(now + WRITE_TIMEOUT);
    if deadline <= now {
        return Err("Binary delivery timed out".into());
    }
    tokio::select! {
        biased;
        _ = stop.cancelled() => Err("Connection stopped".into()),
        _ = tokio::time::sleep_until(deadline) => Err("Binary delivery timed out".into()),
        result = socket.send(Message::Binary(bytes.into())) => result
            .map_err(|error| format!("Binary delivery stopped: {error}")),
    }
}

enum ConnectionError {
    Other(String),
    SampleWrite(String),
}

impl From<String> for ConnectionError {
    fn from(error: String) -> Self {
        Self::Other(error)
    }
}

async fn run(
    endpoint: Endpoint,
    native: &mut Option<Native>,
    socket: &mut WebSocket,
    stop: &CancellationToken,
    hello: Option<Vec<u8>>,
) -> Result<(), ConnectionError> {
    if let Some(hello) = hello {
        send(socket, stop, hello, None).await?;
    }
    loop {
        if stop.is_cancelled() {
            return Ok(());
        }
        let batch = operation(native, Native::poll).await?;
        for message in batch.messages {
            send(socket, stop, message, None).await?;
        }
        if let Some(error) = batch.terminal {
            return Err(error.into());
        }
        let incoming = tokio::select! {
            biased;
            _ = stop.cancelled() => return Ok(()),
            message = socket.next() => Some(message),
            _ = tokio::time::sleep(service::POLL) => None,
        };
        if let Some(incoming) = incoming {
            match incoming {
                Some(Ok(Message::Binary(bytes))) => {
                    if bytes.len() > endpoint.max_request() {
                        return Err("binary request exceeds service byte budget"
                            .to_owned()
                            .into());
                    }
                    let bytes = bytes.to_vec();
                    let messages = operation(native, move |native| native.request(&bytes)).await?;
                    for message in messages {
                        send(socket, stop, message, None).await?;
                    }
                }
                Some(Ok(Message::Ping(_))) => {
                    // Tungstenite queues the matching pong while reading.
                    tokio::select! {
                        biased;
                        _ = stop.cancelled() => return Ok(()),
                        result = tokio::time::timeout(WRITE_TIMEOUT, socket.flush()) => {
                            result.map_err(|_| "Control delivery timed out".to_owned())?
                                .map_err(|_| "Control delivery stopped".to_owned())?;
                        }
                    }
                }
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return Ok(()),
                Some(Ok(_)) => {
                    return Err("only binary application messages are supported"
                        .to_owned()
                        .into());
                }
            }
            // Preserve bounded request processing and allow other connections
            // to progress even when a peer continuously supplies messages.
            tokio::select! {
                biased;
                _ = stop.cancelled() => return Ok(()),
                _ = tokio::time::sleep(service::POLL) => {}
            }
        }
        if matches!(endpoint, Endpoint::Samples { .. })
            && let Some(sample) = operation(native, Native::sample).await?
        {
            send_sample(socket, stop, &sample)
                .await
                .map_err(ConnectionError::SampleWrite)?;
        }
    }
}

async fn send_sample(
    socket: &mut (impl Sink<Message, Error = axum::Error> + Unpin),
    stop: &CancellationToken,
    sample: &Sample,
) -> Result<(), String> {
    let bytes = service::sample_bytes(&sample.sample);
    for (index, chunk) in bytes.chunks(wire::CHUNK_BYTES).enumerate() {
        if Instant::now() >= sample.deadline {
            return Err("sample transfer timed out".into());
        }
        let message = wire::sample_message(
            sample.id,
            sample.generation,
            index * wire::CHUNK_BYTES,
            bytes.len(),
            &sample.metadata,
            chunk,
        )?;
        send(socket, stop, message, Some(sample.deadline)).await?;
    }
    Ok(())
}

enum Native {
    Observation(Box<Observation>),
    Rtc(Box<RtcSession>),
    Management(Box<ManagementSession>),
    Sessions(SessionConnection),
}

struct Observation {
    session: ObservationSession,
    subscription: Option<SampleSubscription>,
    snapshot: GraphSnapshot,
    published: Option<(u64, u64)>,
    sample_path: bool,
    full: bool,
}

#[derive(Default)]
struct Batch {
    messages: Vec<Vec<u8>>,
    terminal: Option<String>,
}

struct Sample {
    generation: u64,
    id: u64,
    deadline: Instant,
    metadata: Vec<u8>,
    sample: SampleSnapshot,
}

impl Sample {
    fn from_delivery(
        delivery: SampleDelivery,
        generation: u64,
        max_bytes: usize,
    ) -> Result<Self, String> {
        let bytes = service::sample_bytes(&delivery.sample);
        if bytes.is_empty() || bytes.len() > max_bytes {
            return Err("invalid network sample size".into());
        }
        Ok(Self {
            generation,
            id: delivery.id,
            deadline: delivery.deadline.into(),
            metadata: service::sample_metadata(&delivery.sample)?,
            sample: delivery.sample,
        })
    }
}

impl Native {
    fn open(endpoint: Endpoint, service: &Service) -> Result<(Self, Option<Vec<u8>>), String> {
        if !service.supports(endpoint) {
            return Err("Service endpoint unavailable".into());
        }
        match endpoint {
            Endpoint::Sessions => {
                let session = service.backend.open_sessions()?;
                let hello = pipewireao_gui::session_bridge::encode_response(&session.hello())?;
                Ok((Self::Sessions(session), Some(hello)))
            }
            Endpoint::Management => {
                let session = service.backend.open_management()?;
                let hello = pipewireao_gui::management::encode_response(&session.hello())?;
                Ok((Self::Management(Box::new(session)), Some(hello)))
            }
            Endpoint::Rtc { full } => Ok((
                Self::Rtc(Box::new(service.backend.open_rtc(service::profile(full))?)),
                None,
            )),
            Endpoint::Events { full } | Endpoint::Samples { full } => {
                let session = service
                    .backend
                    .observation_session(service::profile(full))?;
                let snapshot = session.raw_snapshot()?;
                let hello = wire::message(
                    Kind::Hello,
                    0,
                    snapshot.generation,
                    Value::Struct(vec![
                        Value::String(endpoint.protocol().into()),
                        Value::Bool(true),
                        Value::Int(service::profile(full).max_sample_bytes() as i32),
                        Value::Int(wire::CHUNK_BYTES as i32),
                        Value::Bool(true),
                    ]),
                )?;
                Ok((
                    Self::Observation(Box::new(Observation {
                        session,
                        subscription: None,
                        snapshot,
                        published: None,
                        sample_path: matches!(endpoint, Endpoint::Samples { .. }),
                        full,
                    })),
                    Some(hello),
                ))
            }
        }
    }

    fn poll(&mut self) -> Result<Batch, String> {
        let mut batch = Batch::default();
        match self {
            Self::Sessions(_) => {}
            Self::Management(session) => {
                for _ in 0..MAX_RESPONSES {
                    let Some(response) = session.poll() else {
                        break;
                    };
                    batch
                        .messages
                        .push(pipewireao_gui::management::encode_response(&response)?);
                }
            }
            Self::Rtc(session) => {
                for _ in 0..MAX_RESPONSES {
                    let Some(response) = session.poll() else {
                        break;
                    };
                    batch
                        .messages
                        .push(pipewireao_gui::rtc_bridge::encode_response_for(
                            session.profile(),
                            &response,
                        )?);
                }
            }
            Self::Observation(observation) => {
                let Observation {
                    session,
                    subscription,
                    snapshot,
                    published,
                    sample_path,
                    ..
                } = observation.as_mut();
                *snapshot = session.wire_snapshot(*sample_path)?;
                for (id, event) in session.poll_engineering() {
                    batch.messages.push(wire::engineering_message(
                        id,
                        snapshot.generation,
                        &event,
                    )?);
                }
                if session.needs_teardown() {
                    batch.terminal = Some(
                        "Native engineering outcome is unknown; connection retired without replay"
                            .into(),
                    );
                    return Ok(batch);
                }
                if let Some(subscription) = subscription
                    && let Err(error) = subscription.validate()
                {
                    batch
                        .messages
                        .push(error_message(0, snapshot.generation, error.clone())?);
                    batch.terminal = Some(error);
                    return Ok(batch);
                }
                if *published != Some((snapshot.generation, snapshot.revision)) {
                    batch.messages.push(wire::message(
                        Kind::Registry,
                        0,
                        snapshot.generation,
                        service::registry(snapshot, *sample_path)?,
                    )?);
                    *published = Some((snapshot.generation, snapshot.revision));
                }
                if session.expired() {
                    batch.terminal = Some("sample acknowledgement timed out".into());
                }
            }
        }
        Ok(batch)
    }

    fn request(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, String> {
        use pipewireao_gui::{management, rtc_bridge, session_bridge};
        let mut messages = Vec::new();
        match self {
            Self::Sessions(session) => {
                let request = session_bridge::decode_request(bytes)?;
                let id = request.id;
                let response =
                    session
                        .request(request)
                        .unwrap_or_else(|detail| session_bridge::Response {
                            generation: session.generation(),
                            id,
                            event: session_bridge::Event::Error { detail },
                        });
                messages.push(session_bridge::encode_response(&response)?);
            }
            Self::Management(session) => {
                let request = management::decode_request(bytes)?;
                let id = request.id;
                if let Err(detail) = session.request(request) {
                    messages.push(management::encode_response(&management::Response {
                        generation: session.generation(),
                        id,
                        event: management::Event::Error {
                            kind: management::ErrorKind::Rejected,
                            detail,
                        },
                    })?);
                }
            }
            Self::Rtc(session) => {
                let request = rtc_bridge::decode_request_for(session.profile(), bytes)?;
                let id = request.id;
                if let Err(detail) = session.request(request) {
                    messages.push(rtc_bridge::encode_response_for(
                        session.profile(),
                        &rtc_bridge::Response {
                            generation: session.generation(),
                            id,
                            event: rtc_bridge::Event::Rejected(detail),
                        },
                    )?);
                }
            }
            Self::Observation(observation) => {
                let Observation {
                    session,
                    subscription,
                    snapshot,
                    sample_path,
                    full,
                    ..
                } = observation.as_mut();
                let request = bridge_protocol::decode(bytes, wire::MAX_REQUEST)?;
                if request.header.kind == Kind::Engineering && *full && !*sample_path {
                    let typed = pipewireao_gui::engineering::decode_request(request.payload)?;
                    let local = typed.request_id();
                    let event = session
                        .engineering_request(
                            request.header.generation,
                            request.header.request_id,
                            typed,
                        )
                        .unwrap_or_else(|reason| {
                            Some(pipewireao_gui::engineering::Event::Rejected {
                                request: local,
                                reason,
                            })
                        });
                    if let Some(event) = event {
                        messages.push(wire::engineering_message(
                            request.header.request_id,
                            snapshot.generation,
                            &event,
                        )?);
                    }
                } else {
                    match service::handle_session(
                        session,
                        snapshot,
                        *sample_path,
                        subscription,
                        request,
                        *full,
                    ) {
                        Ok(Some(value)) => messages.push(wire::message(
                            request.header.kind,
                            request.header.request_id,
                            snapshot.generation,
                            value,
                        )?),
                        Ok(None) => {}
                        Err(error) => messages.push(error_message(
                            request.header.request_id,
                            snapshot.generation,
                            error,
                        )?),
                    }
                }
            }
        }
        Ok(messages)
    }

    fn sample(&mut self) -> Result<Option<Sample>, String> {
        let Self::Observation(observation) = self else {
            return Ok(None);
        };
        let Observation {
            subscription: Some(subscription),
            snapshot,
            full,
            ..
        } = observation.as_mut()
        else {
            return Ok(None);
        };
        let Some(delivery) = subscription.poll()? else {
            return Ok(None);
        };
        Sample::from_delivery(
            delivery,
            snapshot.generation,
            service::profile(*full).max_sample_bytes(),
        )
        .map(Some)
    }
}

fn error_message(id: u64, generation: u64, detail: String) -> Result<Vec<u8>, String> {
    wire::message(
        Kind::Error,
        id,
        generation,
        Value::Struct(vec![Value::String(detail)]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn stalled_final_chunk_expires_at_the_sample_deadline() {
        use futures_util::sink::unfold;
        use pipewireao_gui::client::{
            ConnectionGeneration, NodeIdentity, SampleBytes, VideoFrameSnapshot, VideoPixelFormat,
        };
        use std::cell::Cell;
        use std::future::{pending, ready};
        use tokio::time::sleep;

        let deadline = Instant::now() + WRITE_TIMEOUT;
        let total = wire::CHUNK_BYTES + 1;
        let delivery = SampleDelivery {
            id: 3,
            deadline: deadline.into_std(),
            sample: SampleSnapshot::Video(VideoFrameSnapshot {
                source: NodeIdentity::with_object_serial(ConnectionGeneration(7), 10, Some(100)),
                metadata_records: Vec::new(),
                sample_revision: 1,
                header: None,
                width: total as u32,
                height: 1,
                format: VideoPixelFormat::Gray8,
                pixels: Arc::new(SampleBytes::new(vec![19; total])),
            }),
        };
        assert!(Sample::from_delivery(delivery.clone(), 7, total - 1).is_err());
        let sample = Sample::from_delivery(delivery, 7, total).unwrap();
        let stalled_on_final_chunk = Cell::new(false);
        let mut stalled = Box::pin(unfold(0, |offset, message| {
            let stalled_on_final_chunk = &stalled_on_final_chunk;
            let sample = &sample;
            async move {
                let chunk = if offset == 0 { wire::CHUNK_BYTES } else { 1 };
                assert!(matches!(message, Message::Binary(bytes)
                    if bytes == wire::sample_message(3, 7, offset, total, &sample.metadata, &vec![19; chunk]).unwrap()));
                if offset != 0 {
                    stalled_on_final_chunk.set(true);
                    pending::<()>().await;
                }
                sleep(WRITE_TIMEOUT - Duration::from_millis(100)).await;
                Ok::<_, axum::Error>(wire::CHUNK_BYTES)
            }
        }));
        let received = std::cell::RefCell::new(Vec::new());
        let mut healthy = unfold((), |(), message| {
            let Message::Binary(bytes) = message else {
                panic!("expected a sample chunk");
            };
            let message = bridge_protocol::decode(&bytes, wire::MAX_REPLY).unwrap();
            assert_eq!(message.header.kind, Kind::Sample);
            assert_eq!(message.header.request_id, 3);
            assert_eq!(message.header.generation, 7);
            let fields = wire::fields(message.payload).unwrap();
            let [
                Value::Long(offset),
                Value::Long(size),
                Value::Bytes(metadata),
                Value::Bytes(chunk),
            ] = fields.as_slice()
            else {
                panic!("invalid sample chunk");
            };
            let mut received = received.borrow_mut();
            assert_eq!(*offset as usize, received.len());
            assert_eq!(*size as usize, total);
            assert_eq!(metadata, &sample.metadata);
            assert!(!chunk.is_empty() && chunk.len() <= wire::CHUNK_BYTES);
            received.extend_from_slice(chunk);
            ready(Ok::<_, axum::Error>(()))
        });
        let stop = CancellationToken::new();
        let (result, ()) = tokio::join!(send_sample(&mut stalled, &stop, &sample), async {
            sleep(WRITE_TIMEOUT - Duration::from_millis(50)).await;
            send_sample(&mut healthy, &stop, &sample).await.unwrap();
            assert!(Instant::now() < deadline);
        },);
        assert_eq!(result.unwrap_err(), "Binary delivery timed out");
        assert!(stalled_on_final_chunk.get());
        assert_eq!(*received.borrow(), vec![19; total]);
        assert_eq!(Instant::now(), deadline);
        assert!(send_sample(&mut healthy, &stop, &sample).await.is_err());
        assert!(
            send(&mut healthy, &stop, vec![4], Some(deadline))
                .await
                .is_err()
        );
        assert_eq!(received.borrow().len(), total);
    }

    #[test]
    fn close_reasons_fit_the_control_frame_without_splitting_utf8() {
        for reason in ["x".repeat(200), "é".repeat(100), "🔒".repeat(40)] {
            let bounded = bounded_close_reason(&reason);
            assert!(bounded.len() <= 123);
            assert!(reason.starts_with(&bounded));
            assert!(
                bounded.len() + reason[bounded.len()..].chars().next().unwrap().len_utf8() > 123
            );
        }
        assert_eq!(bounded_close_reason("short reason"), "short reason");
    }

    #[test]
    fn rtc_startup_rejection_exposes_safe_admission_failures_only() {
        let capacity = "RTC client capacity reached; disconnect an unused GUI or wait for cleanup";
        let frame = rtc_startup_rejection(capacity);
        assert_eq!(frame.code, close_code::POLICY);
        assert_eq!(
            frame.reason.as_str(),
            format!("RTC attachment rejected: {capacity}")
        );
        assert!(frame.reason.len() <= 123);
        let frame = rtc_startup_rejection("Could not open /private/native/session/control.json");
        assert_eq!(
            frame.reason.as_str(),
            "RTC attachment rejected: native attachment unavailable"
        );
        assert!(!frame.reason.contains("/private"));
    }
}
