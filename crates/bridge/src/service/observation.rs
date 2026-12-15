//! Per-connection POD state for registry events and sample subscriptions.

use super::{Batch, Endpoint, POLL, Service, profile, sample_bytes, sample_metadata};
use crate::{
    backend::{
        ObservationSession, SampleDelivery, SampleSubscription, observation::verify_identity,
    },
    pipewire_worker::{ConnectionStatus, GraphSnapshot},
    wire,
};
use pipewire::spa::pod::Value;
use pipewireao_gui::{
    bridge_protocol::{self, Kind},
    client::{ConnectionGeneration, NodeIdentity, SampleSnapshot},
    engineering,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::watch;

pub(crate) struct Observation {
    session: ObservationSession,
    subscription: Option<SampleSubscription>,
    generation: u64,
    registry_changes: watch::Receiver<()>,
    published: Option<(u64, ConnectionStatus)>,
    sample_path: bool,
    full: bool,
}

impl Observation {
    pub(crate) fn open(
        endpoint: Endpoint,
        service: &Service,
        full: bool,
    ) -> Result<(Self, Vec<u8>), String> {
        let profile = profile(full);
        let sample_path = matches!(endpoint, Endpoint::Samples { .. });
        let (session, generation) = service
            .backend
            .web_observation_session(profile, !sample_path)?;
        let registry_changes = session.registry_changes()?;
        let hello = wire::message(
            Kind::Hello,
            0,
            generation,
            Value::Struct(vec![
                Value::String(endpoint.protocol().into()),
                Value::Bool(true),
                Value::Int(profile.max_sample_bytes() as i32),
                Value::Int(wire::CHUNK_BYTES as i32),
                Value::Bool(true),
            ]),
        )?;
        Ok((
            Self {
                session,
                subscription: None,
                generation,
                registry_changes,
                published: None,
                sample_path,
                full,
            },
            hello,
        ))
    }

    pub(crate) fn poll(&mut self) -> Result<Batch, String> {
        // A publication racing the snapshot read leaves a change pending.
        self.registry_changes.borrow_and_update();
        let snapshot = self.session.raw_snapshot()?;
        let generation = self.generation;
        let mut batch = Batch::default();
        for (id, event) in self.session.poll_engineering() {
            batch
                .messages
                .push(wire::engineering_message(id, generation, &event)?);
        }
        if self.session.needs_teardown() {
            batch.terminal = Some(
                "Native engineering outcome is unknown; connection retired without replay".into(),
            );
            return Ok(batch);
        }
        let now = Instant::now();
        if let Some(subscription) = &mut self.subscription {
            match subscription.poll_snapshot(now, Some(&snapshot)) {
                Ok(delivery) => {
                    if let Some(d) = &delivery {
                        let prefix = subscription.history_prefix(&d.sample);
                        for chunk in prefix.chunks(512 * 1024) {
                            batch.messages.push(wire::message(
                                Kind::History,
                                d.id,
                                generation,
                                Value::Bytes(chunk.to_vec()),
                            )?);
                        }
                    }
                    batch.sample = delivery
                        .map(|delivery| {
                            Sample::from_delivery(
                                delivery,
                                generation,
                                profile(self.full).max_sample_bytes(),
                            )
                        })
                        .transpose()?;
                    batch.wake_at = subscription.next_wake(now);
                }
                Err(error) => {
                    batch
                        .messages
                        .push(error_message(0, generation, error.clone())?);
                    batch.terminal = Some(error);
                    return Ok(batch);
                }
            }
        }
        let status = self.session.wire_status(&snapshot, self.sample_path);
        let revision = (snapshot.revision, status);
        if self.published != Some(revision) {
            batch.messages.push(self.session.registry_message(
                &snapshot,
                status,
                self.sample_path,
                0,
                generation,
            )?);
            self.published = Some(revision);
        }
        if self.session.expired() {
            batch.terminal = Some("sample acknowledgement timed out".into());
        }
        if self.session.engineering_pending() {
            batch.wake_at = Some(now + POLL);
        }
        Ok(batch)
    }

    pub(crate) fn request(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, String> {
        self.request_message(bridge_protocol::decode(bytes, wire::MAX_REQUEST)?)
    }

    pub(crate) fn try_acknowledge(&mut self, bytes: &[u8]) -> Option<Result<Vec<Vec<u8>>, String>> {
        // An acknowledgement contains only the envelope and an empty POD Struct.
        // Keep variable-sized decoding and native requests on the blocking pool.
        if !self.sample_path
            || bytes.len() != bridge_protocol::HEADER_LEN + size_of::<pipewire::spa::sys::spa_pod>()
        {
            return None;
        }
        let request = bridge_protocol::decode(bytes, wire::MAX_REQUEST).ok()?;
        (request.header.kind == Kind::Ack).then(|| self.request_message(request))
    }

    fn request_message(
        &mut self,
        request: bridge_protocol::Message<'_>,
    ) -> Result<Vec<Vec<u8>>, String> {
        let generation = self.generation;
        let id = request.header.request_id;
        let reply = if request.header.kind == Kind::Engineering && self.full && !self.sample_path {
            let typed = engineering::decode_request(request.payload)?;
            let local = typed.request_id();
            let event = self
                .session
                .engineering_request(request.header.generation, id, typed)
                .unwrap_or_else(|reason| {
                    Some(engineering::Event::Rejected {
                        request: local,
                        reason,
                    })
                });
            event
                .map(|event| wire::engineering_message(id, generation, &event))
                .transpose()?
        } else {
            let snapshot = self.session.raw_snapshot()?;
            match handle_session(
                &self.session,
                &snapshot,
                generation,
                self.sample_path,
                &mut self.subscription,
                request,
                self.full,
            ) {
                Ok(Some(message)) => Some(message),
                Ok(None) => None,
                Err(error) => Some(error_message(id, generation, error)?),
            }
        };
        Ok(reply.into_iter().collect())
    }

    pub(crate) async fn changed(&mut self) {
        if let Some(subscription) = &mut self.subscription {
            tokio::select! {
                _ = self.registry_changes.changed() => {},
                _ = subscription.changes().changed() => {},
            }
        } else {
            let _ = self.registry_changes.changed().await;
        }
    }
}

pub(crate) struct Sample {
    pub(crate) generation: u64,
    pub(crate) id: u64,
    pub(crate) deadline: Instant,
    pub(crate) metadata: Vec<u8>,
    sample: SampleSnapshot,
}

impl Sample {
    pub(crate) fn from_delivery(
        delivery: SampleDelivery,
        generation: u64,
        max_bytes: usize,
    ) -> Result<Self, String> {
        let bytes = sample_bytes(&delivery.sample);
        if bytes.is_empty() || bytes.len() > max_bytes {
            return Err("invalid network sample size".into());
        }
        Ok(Self {
            generation,
            id: delivery.id,
            deadline: delivery.deadline,
            metadata: sample_metadata(&delivery.sample)?,
            sample: delivery.sample,
        })
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        sample_bytes(&self.sample)
    }
}

pub(super) fn handle_session(
    session: &ObservationSession,
    snapshot: &Arc<GraphSnapshot>,
    generation: u64,
    sample_path: bool,
    subscription: &mut Option<SampleSubscription>,
    request: bridge_protocol::Message<'_>,
    full: bool,
) -> Result<Option<Vec<u8>>, String> {
    let fields = wire::fields(request.payload)?;
    if request.header.generation != generation {
        return Err("stale native connection generation".into());
    }
    let reply = match request.header.kind {
        Kind::Registry if fields.is_empty() => {
            let status = session.wire_status(snapshot, sample_path);
            return session
                .registry_message(
                    snapshot,
                    status,
                    sample_path,
                    request.header.request_id,
                    generation,
                )
                .map(Some);
        }
        Kind::Parameters => {
            let node = wire::source(snapshot, snapshot.generation, &fields)?;
            verify_identity(
                snapshot,
                NodeIdentity::with_object_serial(
                    ConnectionGeneration(snapshot.generation),
                    u64::from(node.id),
                    node.object_serial,
                ),
            )?;
            Some(wire::parameters(node, &fields)?)
        }
        Kind::Subscribe if sample_path => {
            if subscription.is_some() || session.has_outstanding() {
                return Err("unsubscribe and acknowledge before changing source".into());
            }
            if session.wire_status(snapshot, true) != ConnectionStatus::Connected {
                return Err("Native connection identity changed or disconnected".into());
            }
            let (fields, history) = match fields.as_slice() {
                [fields @ .., Value::Bool(true)] => (fields, true),
                other => (other, false),
            };
            let desired = wire::subscription(snapshot, snapshot.generation, fields, full)?;
            if history
                && (desired.kind != pipewireao_gui::client::ObservationKind::NdArray
                    || !desired.selection.is_raw()
                    || desired.port.is_some())
            {
                return Err("History requires a raw ndarray source".into());
            }
            let mut sub = session.subscribe(desired)?;
            sub.history = history.then_some(None);
            *subscription = Some(sub);
            Some(Value::Struct(vec![]))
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
            Some(Value::Struct(vec![]))
        }
        Kind::Unsubscribe if fields.is_empty() => {
            if session.has_outstanding() {
                return Err("acknowledge outstanding sample before unsubscribing".into());
            }
            *subscription = None;
            Some(Value::Struct(vec![]))
        }
        Kind::Ack if fields.is_empty() => {
            session.acknowledge(request.header.request_id)?;
            None
        }
        _ => return Err("unsupported operation on this read-only endpoint".into()),
    };
    reply
        .map(|value| {
            wire::message(
                request.header.kind,
                request.header.request_id,
                generation,
                value,
            )
        })
        .transpose()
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
    use crate::{observation::SharedObservations, pipewire_worker::PipeWireWorker};

    #[test]
    fn inline_acknowledgements_keep_request_validation() {
        let session = ObservationSession::from_worker(
            PipeWireWorker::for_test(),
            Arc::new(SharedObservations::new("test".into())),
            profile(true),
        );
        let generation = 11;
        let mut observation = Observation {
            registry_changes: session.registry_changes().unwrap(),
            session,
            subscription: None,
            generation,
            published: None,
            sample_path: true,
            full: true,
        };

        for (epoch, expected) in [
            (generation, "Unexpected sample acknowledgement"),
            (generation + 1, "stale native connection generation"),
        ] {
            let request = wire::message(Kind::Ack, 1, epoch, Value::Struct(vec![])).unwrap();
            let reply = observation.try_acknowledge(&request).unwrap().unwrap();
            assert_eq!(
                reply,
                vec![error_message(1, generation, expected.into()).unwrap()]
            );
        }

        let mut malformed = wire::message(Kind::Ack, 2, generation, Value::Struct(vec![])).unwrap();
        malformed[bridge_protocol::HEADER_LEN..].fill(0);
        assert_eq!(
            observation.try_acknowledge(&malformed).unwrap().unwrap(),
            observation.request(&malformed).unwrap()
        );
        assert!(
            observation
                .try_acknowledge(&malformed[..bridge_protocol::HEADER_LEN - 1])
                .is_none()
        );
        malformed[0] = 0;
        assert!(observation.try_acknowledge(&malformed).is_none());
        assert!(observation.request(&malformed).is_err());

        for (kind, fields) in [(Kind::Registry, vec![]), (Kind::Ack, vec![Value::Int(1)])] {
            let request = wire::message(kind, 3, generation, Value::Struct(fields)).unwrap();
            assert!(observation.try_acknowledge(&request).is_none());
        }
        observation.sample_path = false;
        let request = wire::message(Kind::Ack, 4, generation, Value::Struct(vec![])).unwrap();
        assert!(observation.try_acknowledge(&request).is_none());
    }
}
