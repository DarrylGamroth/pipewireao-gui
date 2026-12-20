use super::*;
use crate::{PanelTab, test_ui::HeadlessContext as _};
use pipewireao_gui::client::ConnectionStatus;
use pipewireao_gui::rtc::{RtcCommand, RtcEvent, RtcOutcome, RtcReply, RtcResult, RtcState};

fn input() -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000.0, 700.0),
        )),
        ..Default::default()
    }
}

fn text_position(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
    output
        .shapes
        .iter()
        // Dialog headings precede the identically titled action button.
        .rev()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing rendered text: {label}"))
}

fn click(position: egui::Pos2) -> egui::RawInput {
    egui::RawInput {
        events: vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        ..input()
    }
}

fn app(preview: bool) -> PipeWireAoApp {
    PipeWireAoApp::new(crate::tests::example_config(), None, preview)
}

fn assert_connection_status(
    app: &PipeWireAoApp,
    context: &egui::Context,
    rtc: &str,
    pipewire: &str,
) {
    let output = context.run_test_ui(input(), |ui| app.show_connection_status(ui));
    let labels: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        })
        .collect();
    assert_eq!(labels, ["RTC", rtc, "PipeWire", pipewire]);
}

#[test]
fn connection_action_is_visible_in_preview_and_disconnected_mode() {
    for preview in [true, false] {
        let mut app = app(preview);
        let context = egui::Context::default();
        let before_rtc = app.rtc_model.snapshot();
        let before_client = app.client_model.snapshot().clone();
        let _ = context.run_test_ui(input(), |ui| {
            app.show_workspace_menu(ui);
        });
        let output = context.run_test_ui(input(), |ui| {
            app.show_workspace_menu(ui);
        });
        text_position(&output, "File");
        text_position(&output, "Preferences");
        let position = text_position(&output, "Connect…");
        let _ = context.run_test_ui(click(position), |ui| {
            assert_eq!(
                app.show_workspace_menu(ui),
                Some(workstation_menu::Action::Connection)
            );
        });
        app.open_connection_dialog(ConnectionDialog::Session);
        assert_eq!(app.panel_preview, preview);
        assert_eq!(app.rtc_model.snapshot(), before_rtc);
        assert_eq!(app.client_model.snapshot().revision, before_client.revision);
        assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
    }
}

#[test]
fn connected_header_opens_connection_dialog_without_detaching() {
    let mut app = app(false);
    app.rtc_model.connect();
    let before = app.rtc_model.snapshot();
    let context = egui::Context::default();
    let _ = context.run_test_ui(input(), |ui| {
        app.show_workspace_menu(ui);
    });
    let output = context.run_test_ui(input(), |ui| {
        app.show_workspace_menu(ui);
    });
    let position = text_position(&output, "Connection…");
    assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.text() == "Connect…")));
    let _ = context.run_test_ui(click(position), |ui| {
        assert_eq!(
            app.show_workspace_menu(ui),
            Some(workstation_menu::Action::Connection)
        );
    });
    assert_eq!(
        app.rtc_model.snapshot(),
        before,
        "menu rendering returns an action without dispatching lifecycle requests"
    );
}

#[test]
fn opening_and_cancelling_either_dialog_preserves_preview_and_models() {
    for preview in [true, false] {
        for dialog in [ConnectionDialog::Session, ConnectionDialog::PipeWire] {
            let mut app = app(preview);
            let context = egui::Context::default();
            let before = app.rtc_model.snapshot();
            let revision = app.client_model.snapshot().revision;
            let presentations = app
                .views
                .iter()
                .map(|view| view.presentation())
                .collect::<Vec<_>>();
            app.open_connection_dialog(dialog);
            let _ = context.run_test_ui(input(), |ui| app.show_connection_dialog(ui));
            let output = context.run_test_ui(input(), |ui| app.show_connection_dialog(ui));
            let position = text_position(&output, "Cancel");
            let _ = context.run_test_ui(click(position), |ui| app.show_connection_dialog(ui));
            assert!(app.connection_dialog.is_none());
            assert_eq!(app.panel_preview, preview);
            assert_eq!(app.rtc_model.snapshot(), before);
            assert_eq!(app.client_model.snapshot().revision, revision);
            assert_eq!(
                app.views
                    .iter()
                    .map(|view| view.presentation())
                    .collect::<Vec<_>>(),
                presentations
            );
            assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
            assert!(!app.direct_engineering_access);
        }
    }
}

#[test]
fn escape_dismisses_without_attaching_and_preserves_pending_request() {
    let mut app = app(false);
    app.rtc_model.connect();
    app.rtc_model.request(RtcCommand::Status).unwrap();
    let before = app.rtc_model.snapshot();
    app.open_connection_dialog(ConnectionDialog::Session);
    let context = egui::Context::default();
    let _ = context.run_test_ui(input(), |ui| app.show_connection_dialog(ui));
    let _ = context.run_test_ui(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..input()
        },
        |ui| app.show_connection_dialog(ui),
    );
    assert!(app.connection_dialog.is_none());
    assert_eq!(app.rtc_model.snapshot(), before);
    assert!(app.rtc_session.active.is_none());
}

#[test]
fn explicit_connection_leaves_preview_but_waits_for_fresh_verification() {
    let mut app = app(true);
    // An embedded NUL cannot identify a valid locator. This checks the GUI
    // transition without addressing any existing deployment.
    let selected = app.navigation.selected().cloned();
    app.connect_session("\0".into());
    assert!(!app.panel_preview);
    assert!(app.adapter.is_none());
    assert!(!app.direct_engineering_access);
    let snapshot = app.rtc_model.snapshot();
    assert!(!snapshot.connected && snapshot.pending.is_none());
    assert!(!snapshot.fresh_status && snapshot.session_id.is_none());
    assert_eq!(app.navigation.selected(), selected.as_ref());
    app.reveal_panel(PanelTab::RtcSession);
    let context = egui::Context::default();
    let output = context.run_test_ui(input(), |ui| app.show_dock_area(ui));
    text_position(&output, "Disconnected");
    for label in ["Start", "Stop", "Reset"] {
        let button = text_position(&output, label);
        let _ = context.run_test_ui(click(button), |ui| app.show_dock_area(ui));
        assert_eq!(
            app.rtc_model.snapshot(),
            snapshot,
            "unverified {label} is disabled"
        );
    }
    app.disconnect_rtc();
    assert!(!app.rtc_model.snapshot().connected);
}

#[test]
fn blank_connection_does_not_leave_preview() {
    let mut app = app(true);
    app.connect_session("  ".into());
    assert!(app.panel_preview);
    assert!(app.rtc_session.active.is_none());
    assert!(app.rtc_model.snapshot().pending.is_none());
}

#[test]
fn dialog_button_explicitly_connects_without_a_lifecycle_request() {
    let mut app = app(true);
    app.open_connection_dialog(ConnectionDialog::Session);
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let _ = context.run_test_ui(input(), |ui| app.show_connection_dialog(ui));
    let output = context.run_test_ui(input(), |ui| app.show_connection_dialog(ui));
    let advanced = text_position(&output, "Advanced");
    let output = context.run_test_ui(click(advanced), |ui| app.show_connection_dialog(ui));
    let field = text_position(&output, "/run/user/…/control.json");
    let _ = context.run_test_ui(click(field), |ui| app.show_connection_dialog(ui));
    // Too long for any locator path: this cannot reach a real endpoint.
    let _ = context.run_test_ui(
        egui::RawInput {
            events: vec![egui::Event::Text("x".repeat(256))],
            ..input()
        },
        |ui| app.show_connection_dialog(ui),
    );
    assert!(app.panel_preview);
    assert!(app.rtc_session.active.is_none());
    let output = context.run_test_ui(input(), |ui| app.show_connection_dialog(ui));
    let button = text_position(&output, "Connect to session");
    let _ = context.run_test_ui(click(button), |ui| app.show_connection_dialog(ui));
    assert!(!app.panel_preview);
    assert!(app.connection_dialog.is_some());
    assert!(!app.rtc_model.snapshot().connected);
    assert!(app.rtc_model.snapshot().pending.is_none());
    assert!(app.adapter.is_none());
    app.disconnect_rtc();
}

#[test]
fn connection_status_uses_owner_evidence_independently_of_pipewire() {
    let mut app = app(false);
    let context = egui::Context::default();
    assert_connection_status(&app, &context, "Disconnected", "Disconnected");
    app.rtc_attach_pending = true;
    assert_connection_status(&app, &context, "Verifying…", "Disconnected");
    app.rtc_attach_pending = false;
    let generation = app.rtc_model.connect();
    let request = app.rtc_model.request(RtcCommand::Status).unwrap();
    assert_connection_status(&app, &context, "Querying status…", "Disconnected");
    app.rtc_model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: None,
            id: request.id,
            session_id: Some("fixture-session".into()),
            state: Some(RtcState::Running),
            response: Ok((
                RtcOutcome::Observed,
                RtcResult::Status {
                    lifecycle_state: RtcState::Running,
                    running: true,
                    owned_nodes: 2,
                    owned_links: 1,
                    discarded_buffers: 0,
                },
            )),
        },
    });
    assert_connection_status(&app, &context, "Running", "Disconnected");
    let request = app.rtc_model.request(RtcCommand::Status).unwrap();
    app.rtc_model.apply(RtcEvent::Unknown {
        generation,
        id: request.id,
        detail: "fixture disconnect".into(),
    });
    assert_connection_status(&app, &context, "Disconnected", "Disconnected");
}

#[test]
fn pending_non_status_query_does_not_claim_status_refresh() {
    let mut app = app(false);
    app.rtc_model.connect();
    app.rtc_model.request(RtcCommand::Groups).unwrap();
    let context = egui::Context::default();
    assert_connection_status(&app, &context, "Status unavailable", "Disconnected");
}

#[test]
fn selected_endpoint_does_not_claim_a_live_rtc_connection() {
    let mut app = app(false);
    let generation = app.rtc_model.connect();
    let request = app.rtc_model.request(RtcCommand::Status).unwrap();
    let context = egui::Context::default();
    for failed in [false, true] {
        if failed {
            app.rtc_model.apply(RtcEvent::Unknown {
                generation,
                id: request.id.clone(),
                detail: "endpoint unavailable".into(),
            });
        }
        // A live native client is retained until an unknown result, then retired.
        assert_eq!(app.rtc_model.snapshot().connected, !failed);
        assert!(!app.rtc_model.snapshot().fresh_status);
        app.reveal_panel(PanelTab::RtcSession);
        let output = context.run_test_ui(input(), |ui| app.show_dock_area(ui));
        text_position(
            &output,
            if failed {
                "Disconnected"
            } else {
                "Status stale · Refresh required"
            },
        );
        assert!(
            !output
                .shapes
                .iter()
                .any(|shape| matches!(&shape.shape, egui::Shape::Text(text)
                if matches!(text.galley.text(), "Ready" | "Running")))
        );
        let groups = app.navigation_groups();
        let rtc = groups.iter().find(|group| group.id == "rtc").unwrap();
        let row = rtc
            .panels
            .iter()
            .find(|panel| panel.id == PanelTab::RtcSession)
            .unwrap();
        assert_eq!(
            row.status,
            if failed {
                "RTC endpoint not selected"
            } else {
                "RTC endpoint selected · status required"
            }
        );
        assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
    }
}

#[test]
fn pipewire_dialog_connects_only_the_observer_on_explicit_click() {
    let mut app = app(true);
    // Exceeds the Unix socket address limit; never addresses a live remote.
    app.remote = "x".repeat(256);
    let before_rtc = app.rtc_model.snapshot();
    app.open_connection_dialog(ConnectionDialog::PipeWire);
    let context = egui::Context::default();
    let _ = context.run_test_ui(input(), |ui| app.show_connection_dialog(ui));
    let output = context.run_test_ui(input(), |ui| app.show_connection_dialog(ui));
    assert!(app.panel_preview && app.adapter.is_none());
    let position = text_position(&output, "Connect PipeWire");
    let _ = context.run_test_ui(click(position), |ui| app.show_connection_dialog(ui));
    assert!(!app.panel_preview);
    assert!(app.adapter.is_some());
    assert!(app.connection_dialog.is_none());
    assert!(app.rtc_session.active.is_none());
    assert_eq!(app.rtc_model.snapshot(), before_rtc);
    assert!(!app.direct_engineering_access);
    app.disconnect();
}

#[test]
fn pipewire_status_uses_model_evidence_not_adapter_or_remote_draft() {
    use pipewireao_gui::client::{AdapterEvent, ConnectionGeneration, GraphSnapshot};
    let mut app = app(false);
    let context = egui::Context::default();
    for (revision, connection_status, label) in [
        (1, ConnectionStatus::Connecting, "Connecting…"),
        (2, ConnectionStatus::Connected, "0 nodes"),
    ] {
        app.client_model.reduce_event(AdapterEvent::Graph {
            generation: ConnectionGeneration(1),
            revision,
            snapshot: GraphSnapshot {
                connection_status,
                ..GraphSnapshot::default()
            },
        });
        app.remote = "unsubmitted remote draft".into();
        assert!(app.adapter.is_none());
        assert_connection_status(&app, &context, "Disconnected", label);
    }
}

#[test]
fn reconnect_verifies_the_retained_rtc_while_pipewire_is_connected() {
    use pipewireao_gui::{
        client::{AdapterEvent, ConnectionGeneration, GraphSnapshot},
        rtc::RtcSessionRecord,
    };

    let mut app = app(false);
    let context = egui::Context::default();
    let sockets = tempfile::tempdir().unwrap();
    app.remote = sockets.path().join("fixture-remote").display().to_string();
    app.connect(&context);
    assert!(app.adapter.is_some());
    app.client_model.reduce_event(AdapterEvent::Graph {
        generation: ConnectionGeneration(1),
        revision: 2,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            ..GraphSnapshot::default()
        },
    });
    let generation = app.rtc_model.connect();
    let (rtc, _peer) = crate::rtc_adapter::RtcAdapter::test_peer(generation);
    app.rtc_session.active = Some(rtc);
    let record = RtcSessionRecord {
        label: "fixture".into(),
        session_id: "fixture-session".into(),
        owner_pid: 1,
        incarnation: 7,
        remote: app.remote.clone(),
        node_name: "fixture-session".into(),
    };
    app.last_rtc_session = Some(record.clone());
    app.connection_dialog = Some(ConnectionDialog::Session);
    assert!(!app.can_reconnect());

    app.apply_rtc_event(RtcEvent::ConnectionLost {
        generation,
        detail: "fixture request connection lost".into(),
    });
    assert!(app.can_reconnect());
    assert!(!app.rtc_model.snapshot_ref().connected);
    let _ = context.run_test_ui(input(), |ui| app.show_connection_dialog(ui));
    let output = context.run_test_ui(input(), |ui| app.show_connection_dialog(ui));
    let position = text_position(&output, "Reconnect");
    let _ = context.run_test_ui(click(position), |ui| app.show_connection_dialog(ui));
    assert_eq!(
        app.rtc_selection_pending.as_deref(),
        Some(record.session_id.as_str())
    );
    assert!(app.rtc_attach_pending && app.rtc_session.selecting());
    assert!(!app.can_reconnect());
    assert_eq!(app.rtc_model.snapshot_ref().generation, generation);
    assert!(!app.rtc_model.snapshot_ref().connected);
    assert!(app.adapter.is_some());
    assert_eq!(
        app.client_model.snapshot().connection_status,
        ConnectionStatus::Connected
    );
}

#[test]
fn reconnect_repairs_pipewire_without_reselecting_a_connected_rtc() {
    use pipewireao_gui::rtc::RtcSessionRecord;

    let mut app = app(false);
    let context = egui::Context::default();
    let sockets = tempfile::tempdir().unwrap();
    app.remote = sockets.path().join("fixture-remote").display().to_string();
    app.connect(&context);
    assert!(app.adapter.is_some());
    assert_eq!(
        app.client_model.snapshot().connection_status,
        ConnectionStatus::Disconnected
    );
    for connected_rtc in [false, true] {
        if connected_rtc {
            let generation = app.rtc_model.connect();
            let (rtc, _peer) = crate::rtc_adapter::RtcAdapter::test_peer(generation);
            app.rtc_session.active = Some(rtc);
            app.last_rtc_session = Some(RtcSessionRecord {
                label: "fixture".into(),
                session_id: "fixture-session".into(),
                owner_pid: 1,
                incarnation: 7,
                remote: app.remote.clone(),
                node_name: "fixture-session".into(),
            });
            app.rtc_graph_remote = Some(app.remote.clone());
        }
        let rtc = app.rtc_model.snapshot();
        let graph_remote = app.rtc_graph_remote.clone();
        app.open_connection_dialog(ConnectionDialog::PipeWire);
        let _ = context.run_test_ui(input(), |ui| app.show_connection_dialog(ui));
        let output = context.run_test_ui(input(), |ui| app.show_connection_dialog(ui));
        let position = text_position(&output, "Reconnect");
        let _ = context.run_test_ui(click(position), |ui| app.show_connection_dialog(ui));
        assert!(app.connection_dialog.is_none());
        assert!(app.adapter.is_some());
        assert_eq!(app.rtc_model.snapshot(), rtc);
        assert_eq!(app.rtc_session.active.is_some(), connected_rtc);
        assert_eq!(app.rtc_graph_remote, graph_remote);
        assert!(!app.rtc_attach_pending && !app.rtc_session.selecting());
    }
}

#[test]
fn satellite_spots_opens_from_file_without_attaching() {
    let mut app = app(false);
    let context = egui::Context::default();
    let mut paint = |input| {
        context.run_test_ui(input, |ui| {
            assert_eq!(app.show_workspace_menu(ui), None);
        })
    };
    let _ = paint(input());
    let file = text_position(&paint(input()), "File");
    let _ = paint(click(file));
    let _ = paint(input());
    let monitor = text_position(&paint(input()), "Satellite spots…");
    let _ = paint(click(monitor));
    assert!(app.satellite_spots.is_some());
    assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
}
