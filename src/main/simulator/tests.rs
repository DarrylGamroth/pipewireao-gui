use super::*;
use pipewireao_gui::rtc::RtcSessionVerification;

fn record(remote: &Path) -> RtcSessionRecord {
    let native = crate::native_rtc::session::discovery::decode_record(include_bytes!(
        "../../../tests/data/native-session/record.pod"
    ))
    .unwrap();
    RtcSessionRecord {
        label: native.label,
        session_id: native.session_id,
        owner_pid: native.owner_pid,
        incarnation: native.incarnation,
        remote: remote.to_str().unwrap().into(),
        node_name: native.node_name,
    }
}

fn intent(runtime: &Path, record: &RtcSessionRecord) -> PendingReconnect {
    PendingReconnect {
        runtime: runtime.to_path_buf(),
        view: "simulator".into(),
        fence: SessionFence {
            generation: 0,
            session_id: "previous-session".into(),
        },
        session_id: record.session_id.clone(),
        locator: runtime
            .join("pipewireao-rtc/sessions")
            .join(format!("session-{}.pod", record.session_id))
            .to_str()
            .unwrap()
            .into(),
    }
}

fn entry(record: RtcSessionRecord) -> RtcSessionEntry {
    RtcSessionEntry {
        record: Some(record),
        verification: RtcSessionVerification::Unverified,
        detail: String::new(),
    }
}

#[test]
fn replacement_reconnect_requires_exact_native_record_and_receipt_locator() {
    let runtime = tempfile::tempdir().unwrap();
    let record = record(&runtime.path().join("absent-private-core"));
    let mut reconnect = intent(runtime.path(), &record);
    let entries = vec![entry(record.clone())];
    assert_eq!(reconnect.record(&entries).unwrap(), record);
    reconnect.session_id = "87654321-1234-1234-1234-123456789abc".into();
    assert!(reconnect.record(&entries).is_err());
    reconnect.locator = runtime
        .path()
        .join("pipewireao-rtc/sessions")
        .join(format!("session-{}.pod", reconnect.session_id))
        .to_str()
        .unwrap()
        .into();
    assert!(
        reconnect.record(&entries).is_err(),
        "matching locator cannot substitute a different discovered UUID"
    );
    reconnect = intent(runtime.path(), &record);
    reconnect.locator = runtime
        .path()
        .join("saved-locator.json")
        .to_str()
        .unwrap()
        .into();
    assert!(reconnect.record(&entries).is_err());
    reconnect = intent(runtime.path(), &record);
    assert!(reconnect.record(&[]).is_err());
    assert!(
        reconnect
            .record(&[entries[0].clone(), entries[0].clone()])
            .is_err()
    );
    for verification in [
        RtcSessionVerification::Malformed,
        RtcSessionVerification::Inaccessible,
        RtcSessionVerification::Replaced,
    ] {
        let mut rejected = entries[0].clone();
        rejected.verification = verification;
        assert!(reconnect.record(&[rejected]).is_err());
    }
}

#[test]
fn replacement_reconnect_enters_native_async_selection_without_json_locator_attachment() {
    let _lock = crate::rtc_adapter::WORKER_TEST.lock().unwrap();
    let runtime = tempfile::tempdir().unwrap();
    let private = tempfile::tempdir().unwrap();
    let record = record(&private.path().join("absent-private-core"));
    let mut app = PipeWireAoApp::new(crate::tests::example_config(), None, false);
    app.rtc_auto_select = false;
    app.rtc_session_entries = vec![entry(record.clone())];
    app.simulator_client.reconnect = Some(intent(runtime.path(), &record));
    app.finish_simulator_reconnect();
    assert_eq!(
        app.rtc_selection_pending.as_deref(),
        Some(record.session_id.as_str())
    );
    assert!(
        app.rtc_attach_pending,
        "native verification remains asynchronous"
    );
    assert!(
        app.rtc_selected_session.is_none(),
        "discovery alone confers no attachment"
    );
    assert!(!app.rtc_model.snapshot().connected);
    assert!(
        app.simulator_client.reconnect.is_none(),
        "explicit intent is consumed once"
    );
    app.disconnect_rtc();
}

#[test]
fn disconnect_or_intervening_selection_cancels_deferred_replacement_reconnect() {
    let runtime = tempfile::tempdir().unwrap();
    let record = record(&runtime.path().join("absent-private-core"));
    for change in 0..3 {
        let mut app = PipeWireAoApp::new(crate::tests::example_config(), None, false);
        app.rtc_auto_select = false;
        app.rtc_session_entries = vec![entry(record.clone())];
        app.simulator_client.reconnect = Some(intent(runtime.path(), &record));
        app.rtc_discovery = Some(crate::rtc_adapter::RtcDiscovery::pending_test_discovery());
        app.finish_simulator_reconnect();
        assert!(
            app.simulator_client.reconnect.is_some(),
            "discovery must finish before selection"
        );
        assert!(app.rtc_session.active.is_none());
        match change {
            0 => app.disconnect_rtc(),
            1 => app.rtc_selection_pending = Some("intervening-selection".into()),
            _ => {
                app.rtc_model.connect();
            }
        }
        app.rtc_discovery = None;
        app.finish_simulator_reconnect();
        assert!(app.simulator_client.reconnect.is_none());
        assert!(app.rtc_session.active.is_none());
        assert!(!app.rtc_attach_pending);
        assert!(app.rtc_selected_session.is_none());
    }
}
