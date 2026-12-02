//! Opt-in hardware observation; never sends property or acquisition commands.
use super::*;
use crate::test_ui::HeadlessContext as _;
use pipewireao_gui::{
    client::{
        ClientIntent, ClientModel, ObservedPropertyValue, PropertyKey, PropertyRole, ViewBinding,
    },
    property_editor::PropertyEditor,
};
use std::{thread, time::Instant};

#[test]
#[ignore = "requires an explicitly provided isolated eGrabber camera graph"]
fn native_egrabber_properties_and_optional_images_use_shared_controls() {
    let remote =
        std::env::var("PIPEWIREAO_EGRABBER_TEST_REMOTE").expect("isolated test remote required");
    let name = std::env::var("PIPEWIREAO_EGRABBER_TEST_SOURCE")
        .expect("exact published camera name required");
    let context = egui::Context::default();
    let mut adapter = NativeAdapter::start(Arc::new(|| {}), remote).unwrap();
    let mut model = ClientModel::default();
    let deadline = Instant::now() + Duration::from_secs(20);
    let source = loop {
        for event in adapter.poll() {
            assert!(model.reduce_event(event).is_empty());
        }
        if let Some(node) = model
            .snapshot()
            .nodes
            .iter()
            .find(|node| node.name == name && node.has_controls)
        {
            let source = node.identity.unwrap();
            if model
                .snapshot()
                .controls_for(source)
                .is_some_and(|controls| controls.props_revision > 0)
            {
                break source;
            }
        }
        assert!(
            Instant::now() < deadline,
            "camera controls unavailable: connection={:?}, nodes={:?}, controls={:?}, diagnostic={:?}",
            model.snapshot().connection_status,
            model
                .snapshot()
                .nodes
                .iter()
                .map(|node| (&node.name, node.has_controls))
                .collect::<Vec<_>>(),
            model.snapshot().controls,
            model.snapshot().diagnostic
        );
        thread::sleep(Duration::from_millis(20));
    };
    let controls = model.snapshot().controls_for(source).unwrap();
    assert!(controls.diagnostic.is_none(), "{:?}", controls.diagnostic);
    assert!(
        controls
            .properties
            .iter()
            .any(|property| property.info.writable)
    );
    assert!(
        controls
            .properties
            .iter()
            .any(|property| !property.info.writable)
    );

    let mut observed_values = 0;
    for property in &controls.properties {
        let info = &property.info;
        if info.name.starts_with("genicam-command.") {
            assert_eq!(info.role, PropertyRole::MomentaryCommand);
        }
        if let Some(label) = info
            .name
            .strip_prefix("genicam.")
            .or_else(|| info.name.strip_prefix("genicam-command."))
        {
            assert_eq!(info.display_name.as_deref(), Some(label));
            assert_eq!(info.key, PropertyKey::Name(info.name.clone()));
        }
        if matches!(property.observed, ObservedPropertyValue::Value(_)) {
            observed_values += 1;
        }
    }
    assert!(observed_values > 0);
    let mut editor = PropertyEditor::default();
    for access in [false, true, false] {
        let mut intents = vec![];
        let _ = context.run_test_ui(egui::RawInput::default(), |ui| {
            editor.show(
                ui,
                "physical-camera",
                Some(controls),
                true,
                access,
                &mut intents,
            );
        });
        assert!(
            intents.is_empty(),
            "rendering or toggling access emitted a mutation"
        );
    }
    println!(
        "Physical camera {}: {} property descriptors, {} observed values; exact names/keys and shared controls verified",
        name,
        controls.properties.len(),
        observed_values
    );
    if let Ok(image_name) = std::env::var("PIPEWIREAO_EGRABBER_TEST_IMAGE_NODE") {
        let image_source = model
            .snapshot()
            .nodes
            .iter()
            .find(|node| node.name == image_name)
            .expect("image source absent")
            .identity
            .unwrap();
        let observation = ObservationId::new("physical-camera-test", ViewBinding::Source);
        let requests = model.reduce_intent(ClientIntent::RequestObservation {
            observation: observation.clone(),
            kind: ObservationKind::Video,
            source: image_source,
        });
        for request in requests {
            assert!(matches!(request, AdapterRequest::RequestObservation { .. }));
            adapter.submit(request.clone()).unwrap();
            model.adapter_submission_succeeded(&request);
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut revisions = std::collections::BTreeSet::new();
        while revisions.len() < 3 {
            for event in adapter.poll() {
                assert!(model.reduce_event(event).is_empty());
            }
            if let Some(frame) = model.snapshot().video_frame(image_source) {
                assert!(frame.width > 0 && frame.height > 0 && !frame.pixels.is_empty());
                if revisions.insert(frame.sample_revision) {
                    println!(
                        "Camera frame revision {}: {} × {} {:?}, {} bytes",
                        frame.sample_revision,
                        frame.width,
                        frame.height,
                        frame.format,
                        frame.pixels.len()
                    );
                }
            }
            assert!(
                Instant::now() < deadline,
                "camera frames unavailable: {:?}",
                model.snapshot().diagnostic
            );
            thread::sleep(Duration::from_millis(40));
        }
        for request in model.reduce_intent(ClientIntent::StopObservation {
            observation,
            kind: ObservationKind::Video,
        }) {
            assert!(matches!(request, AdapterRequest::StopObservation { .. }));
            adapter.submit(request.clone()).unwrap();
            model.adapter_submission_succeeded(&request);
        }
    }
}
