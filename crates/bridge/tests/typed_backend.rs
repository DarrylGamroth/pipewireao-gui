//! An external consumer imports only typed operations, without a binary transport.
use pipewireao_bridge::backend::SubscriptionRequest;
use pipewireao_bridge::{
    backend::{Backend, Config, Profile},
    service::{Endpoint, Service},
};
use pipewireao_gui::client::{ConnectionGeneration, NodeIdentity, ObservationKind};
use std::{sync::Arc, time::Duration};

#[test]
fn typed_client_inspects_and_rejects_unavailable_authority_without_a_protocol() {
    let private = tempfile::tempdir().unwrap();
    let mut options = Config::default();
    options.remote = private
        .path()
        .join("absent-private-core")
        .to_string_lossy()
        .into_owned();
    let backend = Backend::start(options).unwrap();
    let session = backend.observation_session(Profile::Restricted).unwrap();
    let registry = session.registry().unwrap();
    assert!(registry.snapshot.nodes.is_empty());
    let mut full = backend.observation_session(Profile::Full).unwrap();
    let generation = full.registry().unwrap().generation;
    assert!(
        full.engineering_request(
            generation.0,
            1,
            pipewireao_gui::engineering::Request::Enable(true)
        )
        .unwrap_err()
        .contains("host opt-in")
    );
    assert!(backend.open_rtc(Profile::Restricted).is_err());
    let mut management = backend.open_management().unwrap();
    let generation = management.generation();
    use pipewireao_gui::management as protocol;
    management
        .request(protocol::Request {
            id: 1,
            generation,
            action: protocol::Action::Catalog { after: None },
        })
        .unwrap();
    assert!(matches!(
        management.poll().unwrap().event,
        protocol::Event::Error {
            kind: protocol::ErrorKind::Unavailable,
            ..
        }
    ));
    assert!(backend.open_sessions().is_ok());
    let stale = NodeIdentity::with_object_serial(ConnectionGeneration(0), 1, Some(1));
    assert!(session.parameters(stale).is_err());
    assert!(
        session
            .subscribe(SubscriptionRequest {
                source: stale,
                kind: ObservationKind::NdArray,
                period: Duration::from_millis(33),
                port: None,
                selection: Default::default(),
            })
            .is_err()
    );
    assert!(!session.has_outstanding());
    assert!(session.acknowledge(1).is_err());
}

#[test]
fn pod_adapter_reuses_typed_backend_ownership_and_capabilities() {
    let private = tempfile::tempdir().unwrap();
    let mut options = Config::default();
    options.remote = private
        .path()
        .join("absent-private-core")
        .to_string_lossy()
        .into_owned();
    let backend = Backend::start(options).unwrap();
    let service = Service::from_backend(Arc::clone(&backend)).unwrap();
    assert_eq!(Arc::strong_count(&backend), 2);
    assert!(service.supports(Endpoint::Events { full: false }));
    assert!(service.supports(Endpoint::Events { full: true }));
    assert!(service.supports(Endpoint::Management));
    drop(service);
    assert_eq!(Arc::strong_count(&backend), 1);
}
