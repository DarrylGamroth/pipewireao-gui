//! Preserve owner ordering across selector sockets before local revision assignment.
use crate::client::{NodeIdentity, PortObservation, SampleAcquisition};

#[derive(Default)]
pub(super) struct Freshness(Vec<Route>);
struct Route {
    source: NodeIdentity,
    port: Option<PortObservation>,
    revision: u64,
    acquisition: Option<SampleAcquisition>,
}
impl Freshness {
    pub fn accept(
        &mut self,
        source: NodeIdentity,
        port: Option<&PortObservation>,
        revision: u64,
        acquisition: Option<SampleAcquisition>,
    ) -> bool {
        if let Some(route) = self
            .0
            .iter_mut()
            .find(|route| route.source == source && route.port.as_ref() == port)
        {
            if revision < route.revision {
                // An older matching classification is useful within the same
                // epoch, but cannot roll the source back to a retired epoch.
                return match (route.acquisition, acquisition) {
                    (None, None) => true,
                    (Some(current), Some(incoming)) => current.same_epoch(incoming),
                    _ => false,
                };
            }
            route.revision = revision;
            route.acquisition = acquisition;
        } else {
            self.0.push(Route {
                source,
                port: port.cloned(),
                revision,
                acquisition,
            });
        }
        true
    }
    pub fn retain(&mut self, active: &[(NodeIdentity, Option<&PortObservation>)]) {
        self.0.retain(|route| {
            active
                .iter()
                .any(|(source, port)| *source == route.source && *port == route.port.as_ref())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ConnectionGeneration;
    #[test]
    fn delayed_selector_cannot_restore_retired_epoch_before_local_reordering() {
        let source = NodeIdentity::with_object_serial(ConnectionGeneration(1), 2, Some(3));
        let epoch = |generation| {
            Some(SampleAcquisition {
                domain: [1; 16],
                generation,
                sequence: 1,
            })
        };
        let mut guard = Freshness::default();
        assert!(guard.accept(source, None, 100, epoch(2)));
        assert!(guard.accept(source, None, 90, epoch(2)));
        assert!(!guard.accept(source, None, 95, epoch(1)));
        assert!(!guard.accept(source, None, 96, None));
        assert!(guard.accept(source, None, 101, epoch(3)));
        assert!(!guard.accept(source, None, 100, epoch(2)));
        guard.retain(&[(source, None)]);
        assert!(!guard.accept(source, None, 99, epoch(1)));
        guard.retain(&[]);
        // The last socket closed: the new native owner may restart revisions.
        assert!(guard.accept(source, None, 1, epoch(4)));
    }
}
