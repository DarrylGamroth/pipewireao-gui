use super::*;
use crate::test_ui::HeadlessContext as _;
use crate::{
    client::{
        ConnectionGeneration, ConnectionStatus, NodeIdentity, NodeSnapshot, ObservationId,
        ObservationKind, ViewBinding,
    },
    view_panel::PanelContent,
};

fn render_native_value(
    tab: &PanelTab,
    content: PanelContent,
) -> (Vec<ClientIntent>, Vec<RtcPanelAction>) {
    let mut views = vec![crate::workspace::tests::native_mirror_view()];
    let nodes = ["demanded", "applied", "offset", "residual"]
        .into_iter()
        .enumerate()
        .map(|(index, role)| NodeSnapshot {
            identity: Some(NodeIdentity::new(
                ConnectionGeneration(1),
                10 + index as u64,
            )),
            name: role.into(),
            media_name: role.into(),
            media_class: "Data/Source".into(),
            ..Default::default()
        })
        .collect();
    let snapshot = ClientSnapshot {
        connection_status: ConnectionStatus::Connected,
        nodes,
        ..Default::default()
    };
    views[0].update(&snapshot);

    let mut graph_panel = GraphPanel::default();
    let mut intents = Vec::new();
    let mut rtc_panel = RtcPanel::default();
    let mut rtc_graph_controls_panel = RtcGraphControlsPanel::default();
    let mut rtc_actions = Vec::new();
    let rtc_snapshot = crate::rtc::RtcSnapshot::default();
    let context = egui::Context::default();
    let _ = context.run_test_ui(egui::RawInput::default(), |ui| {
        PanelRenderer {
            event_log: &Default::default(),
            fits_inspection: &mut crate::fits_inspection::FitsInspectionPanel::default(),
            inspection_actions: &mut Vec::new(),
            graph_panel: &mut graph_panel,
            views: &mut views,
            snapshot: &snapshot,
            intents: &mut intents,
            show_source_control_tooltips: true,
            direct_engineering_access: true,
            panel_preview: false,
            rtc_panel: &mut rtc_panel,
            rtc_graph_controls_panel: &mut rtc_graph_controls_panel,
            rtc_snapshot: &rtc_snapshot,
            session_matches: false,
            graph_session_matches: false,
            rtc_graphs: &[],
            rtc_actions: &mut rtc_actions,
        }
        .show(ui, tab, content);
    });
    assert!(
        intents.is_empty() && rtc_actions.is_empty(),
        "painting created automatic work"
    );
    let mut lifecycle = crate::workspace::panel_lifecycle::PanelFrame::default();
    lifecycle.record(tab, content, &intents, &rtc_actions);
    lifecycle.complete(
        &mut views,
        crate::workspace::panel_lifecycle::PanelUpdate {
            rtc: &rtc_snapshot,
            session_matches: false,
            now: 0.0,
            preview: false,
        },
        &mut intents,
        &mut rtc_actions,
    );
    (intents, rtc_actions)
}

#[test]
fn registered_tabs_route_to_their_static_kind_and_view_role() {
    use DeformableMirrorValues as Values;
    use PanelRoute as Route;
    use ViewRole as Role;

    let cases = [
        (PanelTab::Graph, Route::Graph),
        (PanelTab::RtcSession, Route::RtcSession),
        (PanelTab::RtcTransaction, Route::RtcTransaction),
        (PanelTab::RequestHistory, Route::RequestHistory),
        (PanelTab::RtcGraphControls, Route::Removed),
        (PanelTab::ActuatorLayoutStudy, Route::Removed),
        (
            PanelTab::View("primary-a".into()),
            Route::View("primary-a", Role::Primary),
        ),
        (
            PanelTab::View("primary-b".into()),
            Route::View("primary-b", Role::Primary),
        ),
        (
            PanelTab::DmControl("mirror".into()),
            Route::View("mirror", Role::ShapeControl),
        ),
        (
            PanelTab::DmApplied("mirror".into()),
            Route::View("mirror", Role::Values(Values::Applied)),
        ),
        (
            PanelTab::DmOffset("mirror".into()),
            Route::View("mirror", Role::Values(Values::EngineeringOffset)),
        ),
        (
            PanelTab::DmResidual("mirror".into()),
            Route::View("mirror", Role::Values(Values::Residual)),
        ),
        (PanelTab::PyramidDifferentialSignalPreview, Route::Removed),
    ];

    for (tab, expected) in cases {
        assert_eq!(tab.route(), expected, "tab {tab:?}");
    }
}

#[test]
fn native_view_routes_request_only_their_product_outside_settings() {
    for (tab, binding, source_id) in [
        (PanelTab::View("dm".into()), ViewBinding::Demanded, 10),
        (
            PanelTab::DmControl("dm".into()),
            ViewBinding::EngineeringOffset,
            12,
        ),
        (PanelTab::DmApplied("dm".into()), ViewBinding::Applied, 11),
        (
            PanelTab::DmOffset("dm".into()),
            ViewBinding::EngineeringOffset,
            12,
        ),
        (PanelTab::DmResidual("dm".into()), ViewBinding::Residual, 13),
    ] {
        for content in [
            PanelContent::Display,
            PanelContent::Settings,
            PanelContent::Combined,
        ] {
            let (intents, rtc_actions) = render_native_value(&tab, content);
            assert!(
                rtc_actions.is_empty(),
                "presentation routing must not emit RTC mutations"
            );
            if content == PanelContent::Settings {
                assert!(
                    intents.is_empty(),
                    "Settings must not request an observation"
                );
            } else {
                assert!(
                    !intents.is_empty() && intents.iter().all(|intent| matches!(
                        intent,
                        ClientIntent::RequestObservation { observation, kind: ObservationKind::NdArray, source }
                            if *observation == ObservationId::new("dm", binding)
                                && *source == NodeIdentity::new(ConnectionGeneration(1), source_id)
                    )),
                    "{tab:?} in {content:?} routed to the wrong observation: {intents:?}"
                );
            }
        }
    }
}

#[test]
fn rtc_session_owns_settings_and_legacy_controls_have_no_presentation() {
    assert!(PanelTab::RtcSession.has_settings());
    assert!(!PanelTab::RtcGraphControls.has_settings());
    assert!(!PanelTab::RtcTransaction.has_settings());
    assert!(!PanelTab::RequestHistory.has_settings());
    assert_eq!(PanelTab::RtcGraphControls.route(), PanelRoute::Removed);
    for tab in [
        PanelTab::RtcSession,
        PanelTab::RtcTransaction,
        PanelTab::RequestHistory,
        PanelTab::RtcGraphControls,
    ] {
        for content in [
            PanelContent::Display,
            PanelContent::Settings,
            PanelContent::Combined,
        ] {
            let (intents, actions) = render_native_value(&tab, content);
            assert!(intents.is_empty() && actions.is_empty());
        }
    }
}
