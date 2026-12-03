//! Share read-only discovery for sockets on the same configured PipeWire remote.

use crate::{
    pipewire_worker::{
        ConnectionStatus, GraphSnapshot, GraphSnapshots, NativeNotifier, PipeWireWorker,
    },
    wire::{self, RegistryProjection},
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::watch;

pub(crate) struct ObservationRegistry {
    pub(crate) worker: Mutex<PipeWireWorker>,
    snapshots: GraphSnapshots,
    changes: watch::Sender<()>,
    payloads: Mutex<RegistryPayloads>,
}

impl ObservationRegistry {
    pub(crate) fn open(
        connect: impl FnOnce(NativeNotifier) -> Result<PipeWireWorker, String>,
    ) -> Result<Arc<Self>, String> {
        let changes = watch::Sender::new(());
        let published = changes.clone();
        let worker = connect(Arc::new(move || {
            published.send_replace(());
        }))?;
        Ok(Arc::new(Self::new(worker, changes)))
    }

    pub(crate) fn new(worker: PipeWireWorker, changes: watch::Sender<()>) -> Self {
        Self {
            snapshots: worker.snapshots(),
            worker: Mutex::new(worker),
            changes,
            payloads: Mutex::default(),
        }
    }

    pub(crate) fn snapshot(&self) -> Arc<GraphSnapshot> {
        self.snapshots.latest()
    }

    pub(crate) fn changes(&self) -> watch::Receiver<()> {
        self.changes.subscribe()
    }
    pub(crate) fn payload(
        &self,
        snapshot: &Arc<GraphSnapshot>,
        status: ConnectionStatus,
        projection: RegistryProjection,
    ) -> Result<Arc<Vec<u8>>, String> {
        let mut payloads = self.payloads.lock().unwrap_or_else(|p| p.into_inner());
        let slot = match projection {
            RegistryProjection::Full => &mut payloads.events,
            RegistryProjection::Samples => &mut payloads.samples,
        };
        if let Some(cached) = slot
            && std::ptr::eq(cached.snapshot.as_ptr(), Arc::as_ptr(snapshot))
            && cached.status == status
        {
            return Ok(Arc::clone(&cached.payload));
        }

        let payload = Arc::new(wire::pod(&wire::registry(snapshot, status, projection)?)?);
        *slot = Some(RegistryPayload {
            snapshot: Arc::downgrade(snapshot),
            status,
            payload: Arc::clone(&payload),
        });
        Ok(payload)
    }
}

#[derive(Default)]
struct RegistryPayloads {
    events: Option<RegistryPayload>,
    samples: Option<RegistryPayload>,
}

struct RegistryPayload {
    // Keep the identity allocation alive without retaining the old graph.
    snapshot: Weak<GraphSnapshot>,
    status: ConnectionStatus,
    payload: Arc<Vec<u8>>,
}

#[derive(Clone, Default)]
pub(super) struct ReadOnlyRegistries(Arc<Mutex<BTreeMap<Arc<str>, Weak<ObservationRegistry>>>>);

impl ReadOnlyRegistries {
    pub(super) fn open(
        &self,
        remote: &Arc<str>,
        connect: impl FnOnce(NativeNotifier) -> Result<PipeWireWorker, String>,
    ) -> Result<Arc<ObservationRegistry>, String> {
        let (result, retired) = {
            let mut entries = self.0.lock().unwrap_or_else(|p| p.into_inner());
            entries.retain(|_, entry| entry.strong_count() != 0);
            let previous = entries.get(remote).and_then(Weak::upgrade);
            if let Some(current) = previous.as_ref()
                && current.snapshot().connection_status != ConnectionStatus::Disconnected
            {
                return Ok(Arc::clone(current));
            }
            // Pin the previous incarnation to its old peers. The replacement
            // is available only to later opens, even at the same socket path.
            let result = ObservationRegistry::open(connect);
            if let Ok(registry) = &result {
                entries.insert(Arc::clone(remote), Arc::downgrade(registry));
            }
            (result, previous)
        };
        // Dropping the last owner may wait for native retirement.
        drop(retired);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(generation: u64, status: ConnectionStatus) -> PipeWireWorker {
        PipeWireWorker::for_test_snapshot(GraphSnapshot {
            generation,
            core_cookie: (status == ConnectionStatus::Connected).then_some(generation as u32),
            connection_status: status,
            ..GraphSnapshot::default()
        })
    }

    #[test]
    fn reuses_the_live_snapshot_for_exactly_one_remote() {
        let registries = ReadOnlyRegistries::default();
        let remote = Arc::from("first");
        let first = registries
            .open(&remote, |_| Ok(worker(1, ConnectionStatus::Connected)))
            .unwrap();
        let peer = registries
            .open(&remote, |_| panic!("duplicate registry"))
            .unwrap();
        let other = registries
            .open(&Arc::from("other"), |_| {
                Ok(worker(2, ConnectionStatus::Connected))
            })
            .unwrap();
        assert!(Arc::ptr_eq(&first.snapshot(), &peer.snapshot()));
        assert_eq!(other.snapshot().generation, 2);
        drop((first, peer));
        let next = registries
            .open(&remote, |_| Ok(worker(3, ConnectionStatus::Connected)))
            .unwrap();
        assert_eq!(next.snapshot().generation, 3);
    }

    #[test]
    fn caches_each_projection_for_the_exact_snapshot_and_status() {
        let registry =
            ObservationRegistry::open(|_| Ok(worker(1, ConnectionStatus::Connected))).unwrap();
        let snapshot = registry.snapshot();
        let status = ConnectionStatus::Connected;
        let events = registry
            .payload(&snapshot, status, RegistryProjection::Full)
            .unwrap();
        let samples = registry
            .payload(&snapshot, status, RegistryProjection::Samples)
            .unwrap();
        assert!(!Arc::ptr_eq(&events, &samples));
        assert!(Arc::ptr_eq(
            &events,
            &registry
                .payload(&snapshot, status, RegistryProjection::Full)
                .unwrap()
        ));
        assert!(Arc::ptr_eq(
            &samples,
            &registry
                .payload(&snapshot, status, RegistryProjection::Samples)
                .unwrap()
        ));

        let connecting = registry
            .payload(
                &snapshot,
                ConnectionStatus::Connecting,
                RegistryProjection::Samples,
            )
            .unwrap();
        assert_ne!(samples, connecting);

        let replacement = Arc::new(GraphSnapshot {
            diagnostic: Some("replacement".into()),
            ..(*snapshot).clone()
        });
        let revised = registry
            .payload(&replacement, status, RegistryProjection::Full)
            .unwrap();
        assert_ne!(events, revised);
    }

    #[test]
    fn a_disconnected_registry_is_replaced_only_for_new_peers() {
        let registries = ReadOnlyRegistries::default();
        let remote = Arc::from("restarted");
        let old = registries
            .open(&remote, |_| Ok(worker(1, ConnectionStatus::Disconnected)))
            .unwrap();
        let current = registries
            .open(&remote, |_| Ok(worker(2, ConnectionStatus::Connected)))
            .unwrap();
        assert_eq!(old.snapshot().generation, 1);
        assert_eq!(
            old.snapshot().connection_status,
            ConnectionStatus::Disconnected
        );
        assert_eq!(current.snapshot().generation, 2);
        assert_eq!(current.snapshot().core_cookie, Some(2));
    }
}
