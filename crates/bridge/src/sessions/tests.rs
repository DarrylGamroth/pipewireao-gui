use super::*;
use crate::limit_fixture;
use pipewireao_gui::bridge_pod::{self, Value};
use std::os::unix::fs::PermissionsExt;

const VIEW: &str = "schema_version: 11\nview: []\n";
fn configuration() -> Configuration {
    Configuration {
        text: VIEW.as_bytes().to_vec(),
        colormaps: Vec::new(),
        document: operator_view::parse_and_validate(VIEW, ConfigLimits::DEFAULT).unwrap(),
    }
}
fn setup() -> (tempfile::TempDir, Arc<SessionBroker>) {
    let root = tempfile::tempdir().unwrap();
    let registry = root.path().join("pipewireao-rtc/sessions");
    std::fs::create_dir_all(&registry).unwrap();
    for path in [
        root.path(),
        root.path().join("pipewireao-rtc").as_path(),
        registry.as_path(),
    ] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let broker = SessionBroker::at(
        Some(root.path().to_path_buf()),
        root.path().join("default").to_string_lossy().into_owned(),
        configuration(),
    )
    .unwrap();
    (root, broker)
}
fn record(root: &Path, uuid: &str) -> SessionRecord {
    SessionRecord {
        label: "Duplicate label".into(),
        session_id: uuid.into(),
        owner_pid: 42,
        incarnation: 3,
        remote: root.join("private").to_string_lossy().into_owned(),
        node_name: "rtc.supervisor".into(),
    }
}
fn publish(root: &Path, record: &SessionRecord) {
    let bytes = bridge_pod::encode(&Value::Struct(vec![
        Value::Int(1),
        Value::String(record.label.clone()),
        Value::String(record.session_id.clone()),
        Value::Id(record.owner_pid),
        Value::Long(record.incarnation),
        Value::String(record.remote.clone()),
        Value::String(record.node_name.clone()),
    ]))
    .unwrap();
    let path = root
        .join("pipewireao-rtc/sessions")
        .join(format!("session-{}.pod", record.session_id));
    std::fs::write(&path, bytes).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}
fn choices(broker: &SessionBroker) -> Vec<Choice> {
    let Event::Choices { choices, .. } = broker.refresh().unwrap() else {
        panic!("choices")
    };
    choices
}
fn first_session(choices: &[Choice]) -> ChoiceId {
    choices
        .iter()
        .find_map(|c| match c {
            Choice::Session { id, .. } => Some(*id),
            _ => None,
        })
        .unwrap()
}

#[test]
fn discovery_keeps_opaque_ids_and_exact_immutable_record_without_native_authority() {
    let (root, broker) = setup();
    let first = record(root.path(), "12345678-1234-1234-1234-123456789abc");
    publish(root.path(), &first);
    let rows = choices(&broker);
    assert_eq!(rows.len(), 2);
    let id = first_session(&rows);
    let selected = broker.select_hint(id, None).unwrap();
    let target = broker.resolve(&selected.attachment).unwrap();
    assert_eq!(target.record().unwrap().session_id, first.session_id);
    assert_eq!(target.remote(), first.remote);
    assert!(
        !serde_json::to_string(&rows)
            .unwrap()
            .contains(&first.remote)
    );
    assert_eq!(first_session(&choices(&broker)), id);
    let mut replaced = first.clone();
    replaced.incarnation += 1;
    publish(root.path(), &replaced);
    let next = first_session(&choices(&broker));
    assert_ne!(id, next);
    assert!(broker.select_hint(id, None).is_err());
    assert_eq!(target.record().unwrap().incarnation, first.incarnation);
    assert_eq!(
        broker
            .resolve(&selected.attachment)
            .unwrap()
            .record()
            .unwrap()
            .incarnation,
        first.incarnation
    );
    broker.release(&selected.attachment).unwrap();
    assert!(broker.resolve(&selected.attachment).is_err());
    assert_eq!(target.remote(), first.remote); // existing contexts remain pinned
}

#[test]
fn registered_and_uploaded_session_configurations_enforce_operator_view_limits() {
    let broker =
        SessionBroker::at(None, "/test/remote".into(), Configuration::empty().unwrap()).unwrap();
    let Choice::Standalone { id, .. } = choices(&broker)[0] else {
        panic!("standalone")
    };
    let original = broker.select_hint(id, None).unwrap();
    limit_fixture::assert_operator_view_limits(|text| {
        broker.configure_target(&original.attachment, text, Vec::new())
    });

    limit_fixture::assert_operator_view_limits(|text| {
        let document = serde_yaml_ng::from_str(&text).unwrap();
        let configuration = Configuration {
            text: text.into_bytes(),
            colormaps: Vec::new(),
            document,
        };
        SessionBroker::at(None, "/test/remote".into(), configuration)
    });
}

#[test]
fn standalone_and_new_configuration_leave_host_default_and_other_contexts_unchanged() {
    let (_root, broker) = setup();
    let rows = choices(&broker);
    let Choice::Standalone { id, .. } = rows[0] else {
        panic!("standalone")
    };
    let original = broker.select_hint(id, None).unwrap();
    let old = broker.resolve(&original.attachment).unwrap();
    assert!(old.record().is_none());
    let yaml = "schema_version: 11\ncolormap_files: [../never-opened.yaml]\nview: []\n";
    let palette = "schema_version: 1\ncolormap: [{id: changed, name: Changed, colors: [[0,0,0],[255,255,255]]}]\n";
    let changed = broker
        .configure_target(&original.attachment, yaml.into(), vec![palette.into()])
        .unwrap();
    let target = broker.resolve(&changed.attachment).unwrap();
    assert_ne!(changed.attachment, original.attachment);
    assert_eq!(target.configuration().text, yaml.as_bytes());
    assert_eq!(target.configuration().colormaps, vec![palette.as_bytes()]);
    assert_eq!(old.configuration().text, VIEW.as_bytes());
    assert_eq!(
        broker
            .resolve(&broker.select_hint(id, None).unwrap().attachment)
            .unwrap()
            .configuration()
            .text,
        VIEW.as_bytes()
    );
    assert!(
        broker
            .configure_target(&changed.attachment, yaml.into(), Vec::new())
            .is_err()
    );
    assert!(
        broker
            .configure_target(&changed.attachment, "invalid YAML".into(), Vec::new())
            .is_err()
    );
}

#[test]
fn selecting_session_or_standalone_preserves_current_uploaded_views_and_resources() {
    let (root, broker) = setup();
    let first = record(root.path(), "12345678-1234-1234-1234-123456789abc");
    let mut second = record(root.path(), "22345678-1234-1234-1234-123456789abc");
    second.remote = root.path().join("second").to_string_lossy().into_owned();
    publish(root.path(), &first);
    publish(root.path(), &second);
    let rows = choices(&broker);
    let standalone = rows
        .iter()
        .find_map(|choice| match choice {
            Choice::Standalone { id, .. } => Some(*id),
            _ => None,
        })
        .unwrap();
    let session_id = |uuid: &str| {
        rows.iter()
            .find_map(|choice| match choice {
                Choice::Session { id, hint, .. } if hint.session_id == uuid => Some(*id),
                _ => None,
            })
            .unwrap()
    };
    let initial = broker.select_hint(standalone, None).unwrap();
    let default_target = broker.resolve(&initial.attachment).unwrap();
    let yaml = "schema_version: 11\ncolormap_files: [uploaded.yaml]\nview:\n- kind: ndarray\n  id: uploaded\n  title: Uploaded\n  source: {node_name: science, media_name: image}\n  egui: {open_on_start: true, colormap: changed, preserve_square_elements: true}\n";
    let palette = "schema_version: 1\ncolormap: [{id: changed, name: Changed, colors: [[0,0,0],[255,255,255]]}]\n";
    let uploaded = broker
        .configure_target(&initial.attachment, yaml.into(), vec![palette.into()])
        .unwrap();
    let uploaded_target = broker.resolve(&uploaded.attachment).unwrap();
    let selected_first = broker
        .select_hint(session_id(&first.session_id), Some(&uploaded.attachment))
        .unwrap();
    let first_target = broker.resolve(&selected_first.attachment).unwrap();
    let selected_second = broker
        .select_hint(
            session_id(&second.session_id),
            Some(&selected_first.attachment),
        )
        .unwrap();
    let second_target = broker.resolve(&selected_second.attachment).unwrap();
    let selected_standalone = broker
        .select_hint(standalone, Some(&selected_second.attachment))
        .unwrap();
    let standalone_target = broker.resolve(&selected_standalone.attachment).unwrap();
    for target in [
        &uploaded_target,
        &first_target,
        &second_target,
        &standalone_target,
    ] {
        assert!(Arc::ptr_eq(
            &target.configuration,
            &uploaded_target.configuration
        ));
        assert_eq!(target.configuration().text, yaml.as_bytes());
        assert_eq!(target.configuration().colormaps, vec![palette.as_bytes()]);
        assert_eq!(target.document().views()[0].id(), "uploaded");
    }
    assert_eq!(first_target.record().unwrap().session_id, first.session_id);
    assert_eq!(first_target.remote(), first.remote);
    assert_eq!(
        second_target.record().unwrap().session_id,
        second.session_id
    );
    assert_eq!(second_target.remote(), second.remote);
    assert!(uploaded_target.record().is_none());
    assert!(standalone_target.record().is_none());
    assert_eq!(default_target.configuration().text, VIEW.as_bytes());
    assert!(default_target.document().views().is_empty());
    broker.release(&uploaded.attachment).unwrap();
    assert!(
        broker
            .select_hint(standalone, Some(&uploaded.attachment))
            .is_err()
    );
}

#[test]
fn bounded_attachments_evict_only_unused_contexts_and_never_rebind() {
    let (_root, broker) = setup();
    let Choice::Standalone { id, .. } = choices(&broker)[0] else {
        panic!("standalone")
    };
    let first = broker.select_hint(id, None).unwrap();
    let pinned = broker.resolve(&first.attachment).unwrap();
    for _ in 0..MAX_ATTACHMENTS {
        broker.select_hint(id, None).unwrap();
    }
    assert!(broker.resolve(&first.attachment).is_ok());
    let mut pinned_all = Vec::new();
    for _ in 0..MAX_ATTACHMENTS - 1 {
        let selected = broker.select_hint(id, None).unwrap();
        pinned_all.push(broker.resolve(&selected.attachment).unwrap());
    }
    assert!(broker.select_hint(id, None).is_err());
    drop(pinned_all);
    drop(pinned);
    assert!(broker.select_hint(id, None).is_ok());
}

#[test]
fn reconnect_requires_exact_completed_owner_locator_and_fresh_discovery() {
    let (root, broker) = setup();
    let first = record(root.path(), "12345678-1234-1234-1234-123456789abc");
    publish(root.path(), &first);
    let locator = root.path().join("replacement.json");
    let body = serde_json::json!({"version":1,"profile":"pipewireao.rtc.session/1","remote":first.remote,"node":first.node_name,"owner_pid":first.owner_pid,"instance":first.incarnation,"session_uuid":first.session_id});
    std::fs::write(&locator, serde_json::to_vec(&body).unwrap()).unwrap();
    let native_locator = root.path().join("replacement.pod");
    std::fs::copy(
        root.path()
            .join("pipewireao-rtc/sessions")
            .join(format!("session-{}.pod", first.session_id)),
        &native_locator,
    )
    .unwrap();
    for locator in [&locator, &native_locator] {
        let locator = locator.to_str().unwrap();
        let selected = broker.reconnect(locator, &first.session_id, None).unwrap();
        assert_eq!(
            broker
                .resolve(&selected.attachment)
                .unwrap()
                .record()
                .unwrap()
                .session_id,
            first.session_id
        );
        assert!(
            broker
                .reconnect(locator, "22345678-1234-1234-1234-123456789abc", None)
                .is_err()
        );
    }
    let mut replaced = first.clone();
    replaced.incarnation += 1;
    publish(root.path(), &replaced);
    for locator in [&locator, &native_locator] {
        assert!(
            broker
                .reconnect(locator.to_str().unwrap(), &first.session_id, None)
                .is_err()
        );
    }
}

#[test]
fn session_channels_reject_cross_connection_stale_and_repeated_correlations() {
    let (_root, broker) = setup();
    let mut first = SessionConnection::new(Arc::clone(&broker)).unwrap();
    let mut second = SessionConnection::new(broker).unwrap();
    let request = Request {
        generation: first.generation(),
        id: 1,
        action: Action::Refresh,
    };
    assert!(second.request(request.clone()).is_err());
    assert!(first.request(request.clone()).is_ok());
    assert!(first.request(request).is_err());
    assert!(
        first
            .request(Request {
                generation: first.generation(),
                id: 2,
                action: Action::Select {
                    choice_id: 0,
                    current_attachment: None
                }
            })
            .is_err()
    );
}

impl SessionBroker {
    fn select_hint(&self, id: ChoiceId, attachment: Option<&str>) -> Result<Selected, String> {
        self.insert(self.target(id, attachment, |_| Ok(()))?)
    }
}

#[test]
fn vanished_candidate_leaves_the_live_attachment_admitted() {
    let (root, broker) = setup();
    let vanished = record(root.path(), "12345678-1234-1234-1234-123456789abc");
    publish(root.path(), &vanished);
    let rows = choices(&broker);
    let Choice::Standalone { id, .. } = rows[0] else {
        panic!("standalone choice")
    };
    let current = broker.select(id, None).unwrap();
    let mut session = SessionConnection::new(broker.clone()).unwrap();
    assert!(
        session
            .request(Request {
                generation: session.generation(),
                id: 1,
                action: Action::Select {
                    choice_id: first_session(&rows),
                    current_attachment: Some(current.attachment.clone()),
                },
            })
            .is_err()
    );
    assert!(broker.resolve(&current.attachment).is_ok());
    assert_eq!(broker.registry.lock().unwrap().attachments.len(), 1);
}
