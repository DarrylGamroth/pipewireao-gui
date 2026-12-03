//! Per-connection POD state for registry events and sample subscriptions.

use super::{Batch, Endpoint, POLL, Service, profile, sample_bytes, sample_metadata};
use crate::{
    backend::{ObservationSession, SampleDelivery, SampleSubscription},
    pipewire_worker::{GraphSnapshot, NativeNotifier},
    wire,
};
use pipewire::spa::pod::Value;
use pipewireao_gui::{
    bridge_protocol::{self, Kind},
    client::{ConnectionGeneration, NodeIdentity, SampleSnapshot},
    engineering,
};
use std::time::{Duration, Instant};

pub(crate) struct Observation {
    session: ObservationSession,
    subscription: Option<SampleSubscription>,
    snapshot: GraphSnapshot,
    published: Option<(u64, u64)>,
    sample_path: bool,
    full: bool,
}

impl Observation {
    pub(crate) fn open(
        endpoint: Endpoint,
        service: &Service,
        full: bool,
        notify: NativeNotifier,
    ) -> Result<(Self, Vec<u8>), String> {
        let profile = profile(full);
        let sample_path = matches!(endpoint, Endpoint::Samples { .. });
        let session =
            service
                .backend
                .observation_session_with_notifier(profile, !sample_path, notify)?;
        let snapshot = session.raw_snapshot()?;
        let hello = wire::message(
            Kind::Hello,
            0,
            snapshot.generation,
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
                snapshot,
                published: None,
                sample_path,
                full,
            },
            hello,
        ))
    }

    pub(crate) fn poll(&mut self) -> Result<Batch, String> {
        self.snapshot = self.session.wire_snapshot(self.sample_path)?;
        let generation = self.snapshot.generation;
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
            match subscription.poll_snapshot(now, Some(&self.snapshot)) {
                Ok(delivery) => {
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
        let revision = (generation, self.snapshot.revision);
        if self.published != Some(revision) {
            batch.messages.push(wire::message(
                Kind::Registry,
                0,
                generation,
                registry(&self.snapshot, self.sample_path)?,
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
        let request = bridge_protocol::decode(bytes, wire::MAX_REQUEST)?;
        let generation = self.snapshot.generation;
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
            match handle_session(
                &self.session,
                &self.snapshot,
                self.sample_path,
                &mut self.subscription,
                request,
                self.full,
            ) {
                Ok(Some(value)) => Some(wire::message(request.header.kind, id, generation, value)?),
                Ok(None) => None,
                Err(error) => Some(error_message(id, generation, error)?),
            }
        };
        Ok(reply.into_iter().collect())
    }

    pub(crate) fn sample_changes(&mut self) -> Option<&mut tokio::sync::watch::Receiver<()>> {
        self.subscription.as_mut().map(SampleSubscription::changes)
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
                ConnectionGeneration(snapshot.generation),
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

fn registry(snapshot: &GraphSnapshot, sample_path: bool) -> Result<Value, String> {
    wire::registry(
        snapshot,
        if sample_path {
            wire::RegistryProjection::Samples
        } else {
            wire::RegistryProjection::Full
        },
    )
}

fn error_message(id: u64, generation: u64, detail: String) -> Result<Vec<u8>, String> {
    wire::message(
        Kind::Error,
        id,
        generation,
        Value::Struct(vec![Value::String(detail)]),
    )
}
