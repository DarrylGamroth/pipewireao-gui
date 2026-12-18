use super::*;
use crate::client::{
    AdapterEvent, ClientModel, ConnectionGeneration, ConnectionStatus, GraphSnapshot, NodeIdentity,
    NodeSnapshot, ObservationId, ObservationKind, ViewBinding,
};
use crate::test_ui::HeadlessContext as _;

fn native_model() -> ClientModel {
    let mut model = ClientModel::default();
    model.reduce_event(AdapterEvent::Graph {
        generation: ConnectionGeneration(1),
        revision: 1,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: ["demanded", "applied", "offset", "residual"]
                .into_iter()
                .enumerate()
                .map(|(index, name)| NodeSnapshot {
                    identity: Some(NodeIdentity::new(
                        ConnectionGeneration(1),
                        index as u64 + 10,
                    )),
                    name: name.into(),
                    media_name: name.into(),
                    media_class: "Data/Source".into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        },
    });
    model
}

fn native_views() -> Vec<ViewPanel> {
    let model = native_model();
    let mut view = crate::workspace::tests::native_mirror_view();
    view.update(model.snapshot());
    vec![view]
}

fn complete(
    frame: PanelFrame,
    views: &mut [ViewPanel],
    preview: bool,
    intents: &mut Vec<ClientIntent>,
    actions: &mut Vec<RtcPanelAction>,
) -> bool {
    frame.complete(
        views,
        PanelUpdate {
            rtc: &RtcSnapshot::default(),
            session_matches: false,
            now: 1.0,
            preview,
        },
        intents,
        actions,
    )
}

fn request_bindings(intents: &[ClientIntent]) -> Vec<ViewBinding> {
    intents
        .iter()
        .map(|intent| match intent {
            ClientIntent::RequestObservation {
                observation,
                kind,
                source,
            } => {
                assert_eq!(observation.view_id, "dm");
                assert_eq!(*kind, ObservationKind::NdArray);
                assert_eq!(source.connection_generation, ConnectionGeneration(1));
                observation.binding
            }
            _ => panic!("expected an automatic native observation request"),
        })
        .collect()
}

#[test]
fn headless_completion_requests_only_presented_products() {
    let mut views = native_views();
    let mut intents = Vec::new();
    let mut actions = Vec::new();
    assert!(!complete(
        PanelFrame::default(),
        &mut views,
        false,
        &mut intents,
        &mut actions
    ));
    assert!(intents.is_empty());
    for (tab, expected) in [
        (PanelTab::View("dm".into()), ViewBinding::Demanded),
        (PanelTab::DmApplied("dm".into()), ViewBinding::Applied),
        (
            PanelTab::DmOffset("dm".into()),
            ViewBinding::EngineeringOffset,
        ),
        (PanelTab::DmResidual("dm".into()), ViewBinding::Residual),
        (
            PanelTab::DmControl("dm".into()),
            ViewBinding::EngineeringOffset,
        ),
    ] {
        for content in [PanelContent::Display, PanelContent::Combined] {
            let mut frame = PanelFrame::default();
            frame.record(&tab, content, &intents, &actions);
            assert!(!complete(
                frame,
                &mut views,
                false,
                &mut intents,
                &mut actions
            ));
            assert_eq!(request_bindings(&intents), [expected]);
            assert!(actions.is_empty());
            intents.clear();
        }
    }
}

#[test]
fn settings_and_explicit_host_preview_gate_suppress_observation_requests() {
    let mut views = native_views();
    for (content, preview) in [
        (PanelContent::Settings, false),
        (PanelContent::Combined, true),
    ] {
        let mut intents = vec![ClientIntent::ClearObservations];
        let mut actions = vec![RtcPanelAction::ViewGraph];
        let mut frame = PanelFrame::default();
        for tab in [
            PanelTab::View("dm".into()),
            PanelTab::DmApplied("dm".into()),
            PanelTab::DmOffset("dm".into()),
            PanelTab::DmResidual("dm".into()),
            PanelTab::DmControl("dm".into()),
        ] {
            frame.record(&tab, content, &intents, &actions);
        }
        assert!(!complete(
            frame,
            &mut views,
            preview,
            &mut intents,
            &mut actions
        ));
        assert!(matches!(
            intents.as_slice(),
            [ClientIntent::ClearObservations]
        ));
        assert!(matches!(actions.as_slice(), [RtcPanelAction::ViewGraph]));
    }
}

#[test]
fn automatic_requests_keep_ordinary_boundaries_and_equal_position_order() {
    let mut views = native_views();
    let mut intents = vec![ClientIntent::ClearObservations];
    let mut actions = vec![RtcPanelAction::ViewGraph];
    let mut frame = PanelFrame::default();
    frame.record(
        &PanelTab::DmApplied("dm".into()),
        PanelContent::Display,
        &intents,
        &actions,
    );
    frame.record(
        &PanelTab::DmOffset("dm".into()),
        PanelContent::Display,
        &intents,
        &actions,
    );
    intents.push(ClientIntent::ClearObservations);
    actions.push(RtcPanelAction::Disconnect);
    frame.record(
        &PanelTab::DmResidual("dm".into()),
        PanelContent::Display,
        &intents,
        &actions,
    );
    intents.push(ClientIntent::ClearObservations);
    actions.push(RtcPanelAction::ClearArtifact);
    complete(frame, &mut views, false, &mut intents, &mut actions);
    assert!(matches!(intents[0], ClientIntent::ClearObservations));
    assert_eq!(
        request_bindings(&intents[1..3]),
        [ViewBinding::Applied, ViewBinding::EngineeringOffset]
    );
    assert!(matches!(intents[3], ClientIntent::ClearObservations));
    assert_eq!(request_bindings(&intents[4..5]), [ViewBinding::Residual]);
    assert!(matches!(intents[5], ClientIntent::ClearObservations));
    assert_eq!(intents.len(), 6);
    assert!(matches!(
        actions.as_slice(),
        [
            RtcPanelAction::ViewGraph,
            RtcPanelAction::Disconnect,
            RtcPanelAction::ClearArtifact
        ]
    ));
}

#[test]
fn non_view_and_missing_view_presentations_preserve_ordinary_actions() {
    let mut views = native_views();
    let mut intents = vec![ClientIntent::ClearObservations];
    let mut actions = vec![RtcPanelAction::ViewGraph];
    let mut frame = PanelFrame::default();
    for tab in [
        PanelTab::Graph,
        PanelTab::RtcSession,
        PanelTab::View("removed".into()),
    ] {
        frame.record(&tab, PanelContent::Combined, &intents, &actions);
    }
    intents.push(ClientIntent::ClearObservations);
    actions.push(RtcPanelAction::Disconnect);
    complete(frame, &mut views, false, &mut intents, &mut actions);
    assert!(matches!(
        intents.as_slice(),
        [
            ClientIntent::ClearObservations,
            ClientIntent::ClearObservations
        ]
    ));
    assert!(matches!(
        actions.as_slice(),
        [RtcPanelAction::ViewGraph, RtcPanelAction::Disconnect]
    ));
}

#[test]
fn offset_and_shape_presentations_share_one_client_subscription() {
    let mut views = native_views();
    let mut model = native_model();
    let mut intents = Vec::new();
    let mut actions = Vec::new();
    let mut frame = PanelFrame::default();
    for tab in [
        PanelTab::DmOffset("dm".into()),
        PanelTab::DmControl("dm".into()),
    ] {
        frame.record(&tab, PanelContent::Display, &intents, &actions);
    }
    complete(frame, &mut views, false, &mut intents, &mut actions);
    assert_eq!(
        request_bindings(&intents),
        [
            ViewBinding::EngineeringOffset,
            ViewBinding::EngineeringOffset
        ]
    );
    // Reuse the public reducer: it owns duplicate suppression, not the host.
    let mut requests = Vec::new();
    for intent in intents {
        requests.extend(model.reduce_intent(intent));
    }
    assert_eq!(requests.len(), 1);
    for retained in [
        PanelTab::DmOffset("dm".into()),
        PanelTab::DmControl("dm".into()),
    ] {
        let mut stops = Vec::new();
        crate::workspace::release_closed_observations(
            |tab| *tab == retained,
            &mut views,
            &mut stops,
        );
        assert!(!stops.iter().any(|intent| matches!(intent, ClientIntent::StopObservation { observation, .. } if observation.binding == ViewBinding::EngineeringOffset)));
    }
    let mut stops = Vec::new();
    crate::workspace::release_closed_observations(|_| false, &mut views, &mut stops);
    assert!(stops.iter().any(|intent| matches!(intent, ClientIntent::StopObservation { observation, .. } if observation == &ObservationId::new("dm", ViewBinding::EngineeringOffset))));
}

#[test]
fn inactive_open_product_releases_and_reveals_its_observation() {
    let mut views = native_views();
    let mut model = native_model();
    let mut intents = Vec::new();
    let mut actions = Vec::new();
    let mut first = PanelFrame::default();
    first.record(
        &PanelTab::DmApplied("dm".into()),
        PanelContent::Display,
        &intents,
        &actions,
    );
    complete(first, &mut views, false, &mut intents, &mut actions);
    for intent in intents.drain(..) {
        model.reduce_intent(intent);
    }
    let applied = ObservationId::new("dm", ViewBinding::Applied);

    let mut second = PanelFrame::default();
    second.record(
        &PanelTab::View("dm".into()),
        PanelContent::Display,
        &intents,
        &actions,
    );
    let displayed = second.displayed_tabs();
    complete(second, &mut views, false, &mut intents, &mut actions);
    assert_eq!(request_bindings(&intents), [ViewBinding::Demanded]);
    crate::workspace::release_undisplayed_observations(
        |tab| matches!(tab, PanelTab::View(_) | PanelTab::DmApplied(_)),
        &displayed,
        model.snapshot(),
        &mut views,
        &mut intents,
    );
    assert!(intents.iter().any(|intent| matches!(intent, ClientIntent::StopObservation { observation, .. } if observation == &applied)));
    for intent in intents.drain(..) {
        model.reduce_intent(intent);
    }
    let mut reveal = PanelFrame::default();
    reveal.record(
        &PanelTab::DmApplied("dm".into()),
        PanelContent::Display,
        &intents,
        &actions,
    );
    complete(reveal, &mut views, false, &mut intents, &mut actions);
    assert!(request_bindings(&intents).contains(&ViewBinding::Applied));
}

fn shape_settings_frame(
    context: &egui::Context,
    view: &mut ViewPanel,
    rtc: &RtcSnapshot,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 1200.0),
            )),
            events,
            ..Default::default()
        },
        |ui| view.show_live_dm_control_content(ui, PanelContent::Settings, rtc, true),
    )
}

fn click_shape_setting(
    context: &egui::Context,
    view: &mut ViewPanel,
    rtc: &RtcSnapshot,
    label: &str,
) {
    let output = shape_settings_frame(context, view, rtc, Vec::new());
    let position = output
        .shapes
        .iter()
        .rev()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.galley.rect.translate(text.pos.to_vec2()).center())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("shape setting {label:?} is rendered"));
    shape_settings_frame(
        context,
        view,
        rtc,
        vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    shape_settings_frame(
        context,
        view,
        rtc,
        vec![egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
}

fn observe_offset(model: &mut ClientModel, revision: u64, values: [f32; 3]) {
    use crate::client::{
        NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout, SampleBytes, SampleSnapshot,
    };
    let source = NodeIdentity::new(ConnectionGeneration(1), 12);
    model.reduce_event(AdapterEvent::Sample {
        generation: ConnectionGeneration(1),
        sample: SampleSnapshot::NdArray(NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            source,
            sample_revision: revision,
            header: None,
            native_shape: vec![3],
            native_rank: 1,
            rows: 1,
            columns: 3,
            element_type: NdArrayElementType::F32Le,
            layout: NdArrayLayout::RowMajor,
            schema: crate::schemas::PDM_ENGINEERING_OFFSET_V1.into(),
            bytes: std::sync::Arc::new(SampleBytes::new(
                values.into_iter().flat_map(f32::to_le_bytes).collect(),
            )),
        }),
    });
}

fn queued_shape_edit() -> (ClientModel, Vec<ViewPanel>, RtcSnapshot) {
    let mut model = native_model();
    let source = NodeIdentity::new(ConnectionGeneration(1), 12);
    model.reduce_intent(ClientIntent::RequestObservation {
        observation: ObservationId::new("dm", ViewBinding::EngineeringOffset),
        kind: ObservationKind::NdArray,
        source,
    });
    observe_offset(&mut model, 1, [0.01, 0.02, 0.03]);
    let mut views = vec![crate::workspace::tests::native_mirror_view()];
    views[0].update(model.snapshot());
    let rtc = RtcSnapshot {
        connected: true,
        fresh_status: true,
        generation: 1,
        session_id: Some("owner".into()),
        ..Default::default()
    };
    reconcile_controls(&mut views, &rtc, 0.0);
    assert_eq!(views[0].dm_control_source(), Some(source));
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    shape_settings_frame(&context, &mut views[0], &rtc, Vec::new());
    assert!(!views[0].dm_control_needs_update());
    click_shape_setting(&context, &mut views[0], &rtc, "Manual actuator offsets");
    click_shape_setting(&context, &mut views[0], &rtc, "Select actuator");
    click_shape_setting(&context, &mut views[0], &rtc, "0");
    // The last painted zero is the inline reset beside the manual offset.
    click_shape_setting(&context, &mut views[0], &rtc, "0");
    assert!(views[0].dm_control_needs_update());
    assert!(!views[0].dm_control_awaiting_observation());
    (model, views, rtc)
}

#[test]
fn deliberate_shape_edit_waits_for_host_completion_and_keeps_rtc_action_order() {
    let (_, mut views, rtc) = queued_shape_edit();
    let source = NodeIdentity::new(ConnectionGeneration(1), 12);
    let mut intents = Vec::new();
    let mut actions = vec![RtcPanelAction::ViewGraph];
    let mut frame = PanelFrame::default();
    frame.record(
        &PanelTab::DmControl("dm".into()),
        PanelContent::Settings,
        &intents,
        &actions,
    );
    actions.push(RtcPanelAction::Disconnect);
    assert!(frame.complete(
        &mut views,
        PanelUpdate {
            rtc: &rtc,
            session_matches: true,
            now: 1.0,
            preview: false
        },
        &mut intents,
        &mut actions
    ));
    assert!(intents.is_empty());
    assert!(
        matches!(actions.as_slice(), [RtcPanelAction::ViewGraph, RtcPanelAction::ApplyDmOffset { source: issued_source, view_id, values, generation: 1, session_id, .. }, RtcPanelAction::Disconnect] if *issued_source == source && view_id == "dm" && values == &[0.0, 0.02, 0.03] && session_id == "owner")
    );
}

#[test]
fn same_frame_hide_cancels_unsent_shape_edit_in_both_dispatch_orders() {
    use crate::workspace::{
        PanelAction, discard_closed_shape_edits, release_undisplayed_observations,
    };

    for observations_first in [false, true] {
        let (model, mut views, rtc) = queued_shape_edit();
        let tab = PanelTab::DmControl("dm".into());
        let mut tiles =
            crate::workspace::tiles::TileWorkspace::new(&[(tab.clone(), "Shape".into())], &views);
        let mut frame = PanelFrame::default();
        let mut intents = Vec::new();
        let mut actions = vec![RtcPanelAction::ViewGraph];
        frame.record(&tab, PanelContent::Combined, &intents, &actions);
        let displayed = frame.displayed_tabs();
        assert!(frame.complete(
            &mut views,
            PanelUpdate {
                rtc: &rtc,
                session_matches: true,
                now: 1.0,
                preview: false
            },
            &mut intents,
            &mut actions,
        ));
        assert!(matches!(
            actions.as_slice(),
            [
                RtcPanelAction::ViewGraph,
                RtcPanelAction::ApplyDmOffset { .. }
            ]
        ));
        assert!(views[0].dm_control_awaiting_observation());
        intents.clear();

        tiles.queue(PanelAction::Hide(tab.clone()));
        assert!(tiles.visible(&tab));
        assert!(!tiles.admits(&tab));
        let release = |views: &mut [ViewPanel], intents: &mut Vec<ClientIntent>| {
            release_undisplayed_observations(
                |tab| tiles.admits(tab),
                &displayed,
                model.snapshot(),
                views,
                intents,
            );
        };
        if observations_first {
            release(&mut views, &mut intents);
        }
        discard_closed_shape_edits(|tab| tiles.admits(tab), &mut views, &mut actions);
        if !observations_first {
            release(&mut views, &mut intents);
        }
        assert!(matches!(actions.as_slice(), [RtcPanelAction::ViewGraph]));
        assert!(!views[0].dm_control_needs_update());
        assert!(!views[0].dm_control_awaiting_observation());

        assert!(intents.iter().any(|intent| {
            matches!(intent, ClientIntent::StopObservation { observation, .. } if observation.binding == ViewBinding::EngineeringOffset)
        }));
        tiles.finish_frame();
        assert!(!tiles.visible(&tab));
        tiles.reveal(&tab);
        assert!(tiles.admits(&tab));
        assert!(views[0].take_dm_control_action(&rtc, true, 2.0).is_none());
    }
}

#[test]
fn hidden_issued_shape_keeps_offset_until_adoption_or_deadline() {
    use crate::rtc::{RtcCommand, RtcLastOutcome, RtcOutcome, RtcRequest, RtcResult};
    for adopt in [false, true] {
        let (mut model, mut views, mut rtc) = queued_shape_edit();
        let mut intents = Vec::new();
        let mut actions = Vec::new();
        let tab = PanelTab::DmControl("dm".into());
        let mut tiles =
            crate::workspace::tiles::TileWorkspace::new(&[(tab.clone(), "Shape".into())], &views);
        let mut frame = PanelFrame::default();
        frame.record(&tab, PanelContent::Display, &intents, &actions);
        frame.complete(
            &mut views,
            PanelUpdate {
                rtc: &rtc,
                session_matches: true,
                now: 1.0,
                preview: false,
            },
            &mut intents,
            &mut actions,
        );
        assert!(
            matches!(actions.as_slice(), [RtcPanelAction::ApplyDmOffset { values, .. }] if values == &[0.0, 0.02, 0.03])
        );
        let binding = views[0]
            .dm_shape_control_binding()
            .unwrap()
            .parameter
            .clone();
        let request = RtcRequest {
            id: "offset-1".into(),
            generation: rtc.generation,
            session_id: rtc.session_id.clone(),
            command: RtcCommand::Parameter {
                graph: binding.graph.clone(),
                parameter: binding.parameter.clone(),
                element_type: "F32_LE".into(),
                dimensions: binding.shape.clone(),
                schema: binding.schema.clone(),
                path: "/fixture".into(),
            },
        };
        actions.clear(); // The host has dispatched the edit and admitted this exact request.
        views[0].set_dm_control_request(request.clone());
        rtc.pending = Some(request.clone());
        tiles.queue(crate::workspace::PanelAction::Hide(tab.clone()));
        assert!(!tiles.admits(&tab));
        crate::workspace::discard_closed_shape_edits(
            |tab| tiles.admits(tab),
            &mut views,
            &mut actions,
        );
        assert!(actions.is_empty());
        assert!(views[0].dm_control_awaiting_observation());
        intents.clear();
        crate::workspace::release_undisplayed_observations(
            |tab| tiles.admits(tab),
            &Default::default(),
            model.snapshot(),
            &mut views,
            &mut intents,
        );
        assert!(!intents.iter().any(|intent| matches!(intent, ClientIntent::StopObservation { observation, .. } if observation.binding == ViewBinding::EngineeringOffset)));
        for intent in intents.drain(..) {
            model.reduce_intent(intent);
        }
        tiles.finish_frame();
        assert!(!tiles.visible(&tab));
        // An empty presentation does not dispatch a hidden editor's work.
        assert!(!PanelFrame::default().complete(
            &mut views,
            PanelUpdate {
                rtc: &rtc,
                session_matches: true,
                now: 2.0,
                preview: false
            },
            &mut intents,
            &mut actions
        ));
        assert!(intents.is_empty() && actions.is_empty());
        if adopt {
            rtc.pending = None;
            rtc.last = Some(RtcLastOutcome::Accepted {
                request,
                outcome: RtcOutcome::Submitted,
                result: RtcResult::Parameter {
                    graph: binding.graph,
                    parameter: binding.parameter,
                    generation: None,
                    active_adoption_observed: false,
                },
            });
            reconcile_controls(&mut views, &rtc, 2.0);
            assert!(views[0].dm_control_awaiting_observation());
            observe_offset(&mut model, 2, [0.0, 0.02, 0.03]);
            views[0].update(model.snapshot());
            reconcile_controls(&mut views, &rtc, 2.1);
            let control = views[0].dm_control_state().unwrap();
            assert!(control.observed_acknowledged());
            assert_eq!(control.observed(), &[0.0, 0.02, 0.03]);
        } else {
            reconcile_controls(&mut views, &rtc, 30.9);
            assert!(views[0].dm_control_awaiting_observation());
            reconcile_controls(&mut views, &rtc, 31.0);
        }
        assert!(!views[0].dm_control_awaiting_observation());
        crate::workspace::release_undisplayed_observations(
            |tab| tiles.admits(tab),
            &Default::default(),
            model.snapshot(),
            &mut views,
            &mut intents,
        );
        assert!(intents.iter().any(|intent| matches!(intent, ClientIntent::StopObservation { observation, .. } if observation.binding == ViewBinding::EngineeringOffset)));
        assert!(views[0].take_dm_control_action(&rtc, true, 32.0).is_none());
    }
}

#[test]
fn only_display_content_counts_as_presented_for_streams() {
    let mut frame = PanelFrame::default();
    frame.record(
        &PanelTab::View("image".into()),
        PanelContent::Settings,
        &[],
        &[],
    );
    frame.record(
        &PanelTab::DmApplied("dm".into()),
        PanelContent::Display,
        &[],
        &[],
    );
    frame.record(
        &PanelTab::View("detached".into()),
        PanelContent::Combined,
        &[],
        &[],
    );
    assert!(
        !frame
            .displayed_tabs()
            .contains(&PanelTab::View("image".into()))
    );
    assert!(
        frame
            .displayed_tabs()
            .contains(&PanelTab::DmApplied("dm".into()))
    );
    assert!(
        frame
            .displayed_tabs()
            .contains(&PanelTab::View("detached".into()))
    );
}

#[test]
fn open_chart_collects_offscreen_unless_disabled_and_explicit_hide_stops_it() {
    use crate::operator_view::{ConfigLimits, parse_and_validate};
    use crate::view_panel::ViewPresentation;
    use std::{collections::HashSet, num::NonZeroUsize};
    let document = parse_and_validate(
        r#"schema_version: 11
view:
- id: chart
  title: History
  kind: time_series
  expected_schema: test/1
  units: nm
  y_axis_title: Value
  channels: [{ index: 0, title: Value }]
  source: {node_name: demanded, media_name: demanded}
"#,
        ConfigLimits {
            max_views: NonZeroUsize::new(16).unwrap(),
            max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
            max_title_bytes: NonZeroUsize::new(160).unwrap(),
        },
    )
    .unwrap();
    let model = native_model();
    let mut views = vec![ViewPanel::new(document.views()[0].clone())];
    let mut intents = Vec::new();
    crate::workspace::release_undisplayed_observations(
        |_| true,
        &HashSet::new(),
        model.snapshot(),
        &mut views,
        &mut intents,
    );
    assert!(intents.iter().any(|i|matches!(i,ClientIntent::RequestObservation{observation,..} if observation.view_id=="chart")));
    let mut presentation = views[0].presentation().unwrap();
    let ViewPresentation::TimeSeries { display, .. } = &mut presentation else {
        panic!()
    };
    display.background_history = false;
    assert!(views[0].restore_presentation(&presentation));
    intents.clear();
    crate::workspace::release_undisplayed_observations(
        |_| true,
        &HashSet::new(),
        model.snapshot(),
        &mut views,
        &mut intents,
    );
    assert!(
        !intents
            .iter()
            .any(|i| matches!(i, ClientIntent::RequestObservation { .. }))
    );
    intents.clear();
    crate::workspace::release_undisplayed_observations(
        |_| false,
        &HashSet::new(),
        model.snapshot(),
        &mut views,
        &mut intents,
    );
    assert!(
        !intents
            .iter()
            .any(|i| matches!(i, ClientIntent::RequestObservation { .. }))
    );
    assert!(intents.iter().any(|i|matches!(i,ClientIntent::StopObservation{observation,..} if observation.view_id=="chart")));

    views[0]
        .chart_settings()
        .unwrap()
        .activate(crate::view_panel::ChartSetting::RecordHidden);
    intents.clear();
    crate::workspace::release_undisplayed_observations(
        |_| false,
        &HashSet::new(),
        model.snapshot(),
        &mut views,
        &mut intents,
    );
    assert!(intents.iter().any(|i|matches!(i,ClientIntent::RequestObservation{observation,..} if observation.view_id=="chart")));
    assert!(
        !intents
            .iter()
            .any(|i| matches!(i, ClientIntent::StopObservation { .. }))
    );
}
