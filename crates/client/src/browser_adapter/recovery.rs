//! Bounded new read-only attempts; a failed socket or native lease is never reused.

use super::projection::Registry;
use crate::client::*;
use std::{collections::BTreeSet, time::Duration};
use web_time::Instant;

pub(super) const INITIAL_DELAY: Duration = Duration::from_millis(500);
const MAX_DELAY: Duration = Duration::from_secs(5);

pub(super) struct Recovery {
    pub source: NodeIdentity,
    pub kind: ObservationKind,
    pub observations: BTreeSet<ObservationId>,
    pub port: Option<PortObservation>,
    pub selection: NdArraySelection,
    pub next_attempt: Instant,
    /// Delay after another failure. Only a completely admitted frame resets it.
    pub delay: Duration,
}

impl Recovery {
    pub fn new(
        source: NodeIdentity,
        kind: ObservationKind,
        observations: BTreeSet<ObservationId>,
        port: Option<PortObservation>,
        now: Instant,
        delay: Duration,
    ) -> Self {
        Self {
            source,
            kind,
            observations,
            port,
            selection: NdArraySelection::default(),
            next_attempt: now + delay,
            delay: (delay * 2).min(MAX_DELAY),
        }
    }

    pub fn defer(&mut self, now: Instant) {
        self.next_attempt = now + self.delay;
        self.delay = (self.delay * 2).min(MAX_DELAY);
    }

    pub fn is_current(&self, registry: &Registry, generation: ConnectionGeneration) -> bool {
        if self.source.connection_generation != generation
            || registry.graph.connection_status != ConnectionStatus::Connected
            || self.source.object_serial.is_none()
            || !registry.contains(self.source)
            || !registry
                .graph
                .nodes
                .iter()
                .any(|node| node.identity == Some(self.source))
        {
            return false;
        }
        self.port.as_ref().is_none_or(|port| {
            let snapshot = ClientSnapshot {
                connection_generation: Some(generation),
                connection_status: registry.graph.connection_status,
                nodes: registry.graph.nodes.clone(),
                ports: registry.graph.ports.clone(),
                links: registry.graph.links.clone(),
                ..Default::default()
            };
            port.source == self.source && port.is_current(&snapshot)
        })
    }
}

/// Remove one due attempt. The caller invokes this once per adapter poll.
pub(super) fn take_due(waiting: &mut Vec<Recovery>, now: Instant) -> Option<Recovery> {
    let index = waiting.iter().position(|retry| retry.next_attempt <= now)?;
    Some(waiting.remove(index))
}

/// Waiting IDs already reserve capacity in the combined active/waiting set.
/// Other retired IDs remain tombstoned until an explicit Stop or disconnect.
pub(super) fn retired_without_waiting(
    retired: &BTreeSet<ObservationId>,
    waiting: &[Recovery],
) -> BTreeSet<ObservationId> {
    retired
        .iter()
        .filter(|id| !waiting.iter().any(|retry| retry.observations.contains(*id)))
        .cloned()
        .collect()
}

/// A stopped logical observation must never reappear on a later timer tick.
pub(super) fn stop(
    waiting: &mut Vec<Recovery>,
    observation: &ObservationId,
    kind: ObservationKind,
) {
    for retry in waiting.iter_mut().filter(|retry| retry.kind == kind) {
        retry.observations.remove(observation);
    }
    waiting.retain(|retry| !retry.observations.is_empty());
}
