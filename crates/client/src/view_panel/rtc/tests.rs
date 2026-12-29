use std::collections::BTreeMap;

use super::*;
use crate::test_ui::HeadlessContext as _;

#[test]
fn session_button_colors_stay_steady_during_background_reads() {
    fn colors(snapshot: &RtcSnapshot) -> Vec<egui::epaint::ClippedShape> {
        let context = egui::Context::default();
        let mut panel = RtcPanel::default();
        let binding = loop_binding();
        panel.update_correction_loops(&[binding], true, false);
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            panel.show_controls(ui, snapshot, &mut Vec::new());
            panel.show_correction_loops(ui, snapshot, &mut Vec::new());
        });
        output.shapes
    }
    let mut snapshot = observed();
    let binding = loop_binding();
    snapshot.properties.insert(
        binding.graph,
        [(binding.property, RtcScalar::Bool(true))].into(),
    );
    let idle = colors(&snapshot);
    snapshot.pending = Some(crate::rtc::RtcRequest {
        id: "background".into(),
        generation: snapshot.generation,
        session_id: snapshot.session_id.clone(),
        command: RtcCommand::Status,
    });
    snapshot.pending_observation = true;
    assert_eq!(colors(&snapshot), idle);
    snapshot.pending_observation = false;
    assert_ne!(
        colors(&snapshot),
        idle,
        "foreground work must still disable controls"
    );
}

#[test]
fn session_clicks_wait_for_background_read_once_and_cancel_on_identity_loss() {
    for label in ["Start", "Stop", "Reset", "Open", "Close"] {
        let context = egui::Context::default();
        let mut panel = RtcPanel::default();
        let binding = loop_binding();
        panel.update_correction_loops(std::slice::from_ref(&binding), true, false);
        let mut snapshot = observed();
        if matches!(label, "Start" | "Reset") {
            snapshot.state = Some(crate::rtc::RtcState::Ready);
        }
        snapshot.properties.insert(
            binding.graph.clone(),
            [(binding.property.clone(), RtcScalar::Bool(label != "Close"))].into(),
        );
        snapshot.pending = Some(crate::rtc::RtcRequest {
            id: "background".into(),
            generation: snapshot.generation,
            session_id: snapshot.session_id.clone(),
            command: RtcCommand::Status,
        });
        snapshot.pending_observation = true;
        let mut actions = Vec::new();
        let mut frame = |panel: &mut RtcPanel, events| {
            context.run_test_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    panel.show_controls(ui, &snapshot, &mut actions);
                    panel.show_correction_loops(ui, &snapshot, &mut actions);
                },
            )
        };
        frame(&mut panel, vec![]);
        let output = frame(&mut panel, vec![]);
        let position = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .unwrap();
        frame(
            &mut panel,
            vec![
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
        );
        assert!(
            actions.is_empty(),
            "{label}: no concurrent native submission"
        );
        assert!(panel.take_action(&snapshot).is_none());
        assert!(
            !panel.controls_available(&snapshot),
            "one queued action at a time"
        );
        snapshot.pending = None;
        snapshot.pending_observation = false;
        let action = panel.take_action(&snapshot).expect(label);
        match (&action, label) {
            (RtcPanelAction::Command(RtcCommand::SessionStart), "Start")
            | (RtcPanelAction::Command(RtcCommand::SessionStop), "Stop")
            | (RtcPanelAction::Command(RtcCommand::Reset), "Reset") => (),
            (RtcPanelAction::SetCorrectionLoop { closed, .. }, "Open" | "Close") => {
                assert_eq!(*closed, label == "Close")
            }
            _ => panic!("wrong action for {label}"),
        }
        assert!(panel.take_action(&snapshot).is_none(), "never replay");
        for invalidation in 0..4 {
            panel.pending_action = Some((
                snapshot.generation,
                snapshot.session_id.clone(),
                match &action {
                    RtcPanelAction::Command(command) => RtcPanelAction::Command(command.clone()),
                    RtcPanelAction::SetCorrectionLoop {
                        guard,
                        binding,
                        closed,
                        generation,
                        session_id,
                    } => RtcPanelAction::SetCorrectionLoop {
                        guard: guard.clone(),
                        binding: binding.clone(),
                        closed: *closed,
                        generation: *generation,
                        session_id: session_id.clone(),
                    },
                    _ => unreachable!(),
                },
            ));
            let mut changed = snapshot.clone();
            match invalidation {
                0 => changed.connected = false,
                1 => changed.generation += 1,
                2 => changed.session_id = Some("another-session".into()),
                _ => {
                    changed.fresh_status = false;
                }
            }
            assert!(panel.take_action(&changed).is_none());
            assert!(
                panel.take_action(&snapshot).is_none(),
                "cancelled intent must not return"
            );
        }
    }
}

fn render(panel: &mut RtcPanel, snapshot: &RtcSnapshot, size: egui::Vec2) -> Vec<RtcPanelAction> {
    let context = egui::Context::default();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        ..Default::default()
    };
    let mut actions = Vec::new();
    let _ = context.run_test_ui(input, |ui| panel.show(ui, snapshot, &mut actions));
    actions
}

fn observed() -> RtcSnapshot {
    RtcSnapshot {
        connected: true,
        generation: 3,
        session_id: Some("session-a".into()),
        fresh_status: true,
        state: Some(crate::rtc::RtcState::Running),
        ..Default::default()
    }
}

#[test]
fn session_activity_keeps_accepted_updates_in_history_only() {
    use crate::rtc::{RtcLastOutcome, RtcOutcome, RtcRequest, RtcResult};
    let mut snapshot = observed();
    for command in [
        RtcCommand::PropertiesSet {
            guard: None,
            graph: "processing".into(),
            values: [("controller:closed".into(), RtcScalar::Bool(false))].into(),
        },
        RtcCommand::Parameter {
            graph: "processing".into(),
            parameter: "matrix".into(),
            element_type: "Float32".into(),
            dimensions: vec![1],
            schema: "test".into(),
            path: "/tmp/test".into(),
        },
    ] {
        let result = match &command {
            RtcCommand::PropertiesSet { graph, .. } => RtcResult::PropertiesSet {
                graph: graph.clone(),
                generations: BTreeMap::new(),
                active_adoption_observed: true,
            },
            RtcCommand::Parameter {
                graph, parameter, ..
            } => RtcResult::Parameter {
                graph: graph.clone(),
                parameter: parameter.clone(),
                generation: None,
                active_adoption_observed: true,
            },
            _ => unreachable!(),
        };
        let outcome = RtcLastOutcome::Accepted {
            request: RtcRequest {
                id: "request-7".into(),
                generation: snapshot.generation,
                session_id: snapshot.session_id.clone(),
                command,
            },
            outcome: RtcOutcome::Active,
            result,
        };
        snapshot.history.push(outcome);
        let history = snapshot.history.clone();
        let output = egui::Context::default().run_test_ui(egui::RawInput::default(), |ui| {
            observations::show_activity(ui, &snapshot, |_| true);
        });
        assert!(
            !output
                .shapes
                .iter()
                .any(|shape| matches!(&shape.shape, egui::Shape::Text(_))),
            "routine accepted updates belong only in history"
        );
        assert_eq!(snapshot.history, history);
    }
}

#[test]
fn session_activity_keeps_rejections_and_unknown_outcomes_explicit() {
    use crate::rtc::{RtcLastOutcome, RtcRejection, RtcRequest};
    let request = RtcRequest {
        id: "request-8".into(),
        generation: 3,
        session_id: Some("session-a".into()),
        command: RtcCommand::SessionStop,
    };
    for (outcome, label) in [
        (
            RtcLastOutcome::Rejected {
                accepted: false,
                request: request.clone(),
                rejection: RtcRejection {
                    field: "lifecycle".into(),
                    message: "busy".into(),
                },
            },
            "Stop · Rejected by owner",
        ),
        (
            RtcLastOutcome::Unknown {
                request: request.clone(),
                detail: "lost reply".into(),
            },
            "Stop · Unknown outcome · not retried",
        ),
    ] {
        let mut snapshot = observed();
        snapshot.history.push(outcome);
        let context = egui::Context::default();
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            observations::show_activity(ui, &snapshot, |_| true);
        });
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.text() == label)));
    }
}

#[test]
fn session_details_render_owned_counts_as_body_rows() {
    let context = egui::Context::default();
    let mut snapshot = observed();
    snapshot.status = Some(crate::rtc::RtcResult::Status {
        lifecycle_state: crate::rtc::RtcState::Running,
        running: true,
        owned_nodes: 14,
        owned_links: 0,
        discarded_buffers: 0,
    });
    let output = context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 600.0),
            )),
            ..Default::default()
        },
        |ui| observations::show(ui, &snapshot),
    );
    let texts: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some((
                text.galley.text().to_owned(),
                text.galley.job.sections[0].format.font_id.size,
            )),
            _ => None,
        })
        .collect();
    for expected in ["Owned nodes", "14", "Owned links", "0", "Discarded buffers"] {
        assert!(
            texts.iter().any(|(text, _)| text == expected),
            "missing {expected}"
        );
    }
    let body_size = context.global_style().text_styles[&egui::TextStyle::Body].size;
    for expected in ["Owned nodes", "Owned links", "Discarded buffers"] {
        let size = texts.iter().find(|(text, _)| text == expected).unwrap().1;
        assert_eq!(size, body_size, "{expected} should use body text");
    }
}

#[test]
fn session_help_keeps_unknown_outcome_guidance_in_the_shared_table() {
    let context = egui::Context::default();
    let panel = RtcPanel::default();
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        panel.show_help(
            ui,
            &RtcSnapshot {
                connected: true,
                fresh_status: true,
                session_id: Some("session".into()),
                ..Default::default()
            },
            false,
        );
    });
    let text = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ");
    assert!(!text.contains("Loop controls"));
    for expected in [
        "Start / Stop",
        "Reset",
        "Refresh",
        "Disconnect",
        "Leave RTC running",
        "Unknown outcome",
        "no automatic retry",
        "Lost response",
        "Refresh cannot resolve",
    ] {
        assert!(text.contains(expected), "missing {expected}");
    }
}

#[test]
fn session_help_tracks_connection_and_control_capabilities() {
    let ctx = egui::Context::default();
    let mut panel = RtcPanel::default();
    panel.set_lifecycle_controls(false);
    panel.update_correction_loops(&[loop_binding()], true, false);
    for (snapshot, preview, expected) in [
        (RtcSnapshot::default(), false, "Open Connection"),
        (observed(), true, "Preview"),
        (observed(), false, "Loop controls"),
    ] {
        let output = ctx.run_test_ui(egui::RawInput::default(), |ui| {
            panel.show_help(ui, &snapshot, preview)
        });
        let text = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains(expected));
        assert!(!text.contains("Start / Stop"));
    }
}

#[test]
fn disconnected_and_observed_busy_panels_render_without_automatic_actions() {
    let sizes = [egui::vec2(900.0, 600.0), egui::vec2(320.0, 240.0)];
    for size in sizes {
        let mut panel = RtcPanel::default();
        assert!(render(&mut panel, &RtcSnapshot::default(), size).is_empty());

        let mut busy = observed();
        busy.pending = Some(crate::rtc::RtcRequest {
            id: "request-1".into(),
            generation: busy.generation,
            session_id: busy.session_id.clone(),
            command: RtcCommand::Status,
        });
        assert!(render(&mut panel, &busy, size).is_empty());
    }
}

#[test]
fn observation_refresh_does_not_change_operator_drafts() {
    let mut panel = RtcPanel {
        group: "science".into(),
        ..Default::default()
    };
    let expected = panel.group.clone();

    let mut snapshot = observed();
    let actions = render(&mut panel, &snapshot, egui::vec2(900.0, 600.0));
    assert!(actions.is_empty());
    snapshot.state = Some(crate::rtc::RtcState::Ready);
    snapshot.groups = Some(Default::default());
    assert!(render(&mut panel, &snapshot, egui::vec2(320.0, 240.0)).is_empty());
    assert_eq!(expected, panel.group);
}

#[test]
fn losing_verification_retires_a_deferred_operator_action() {
    let mut panel = RtcPanel::default();
    let mut snapshot = observed();
    panel.update(&snapshot);
    snapshot.pending = Some(crate::rtc::RtcRequest {
        id: "status".into(),
        generation: snapshot.generation,
        session_id: snapshot.session_id.clone(),
        command: RtcCommand::Status,
    });
    snapshot.pending_observation = true;
    let mut actions = Vec::new();
    panel.issue_action(
        &snapshot,
        RtcPanelAction::Command(RtcCommand::SessionStop),
        &mut actions,
    );
    assert!(actions.is_empty());
    assert!(panel.pending_action.is_some());

    snapshot.fresh_status = false;
    panel.update(&snapshot);
    snapshot.pending = None;
    snapshot.fresh_status = true;
    panel.update(&snapshot);
    assert!(panel.take_action(&snapshot).is_none());
}

#[test]
fn shared_connection_editor_requires_explicit_click_and_trims_endpoint() {
    let context = egui::Context::default();
    let mut panel = RtcPanel::default();
    let mut actions = Vec::new();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(600.0, 400.0),
        )),
        ..Default::default()
    };
    let render = |panel: &mut RtcPanel, actions: &mut Vec<RtcPanelAction>| {
        context.run_test_ui(input.clone(), |ui| {
            panel.show_connection(ui, &RtcSnapshot::default(), actions)
        })
    };
    let _ = render(&mut panel, &mut actions);
    let blank = render(&mut panel, &mut actions);
    let position = blank
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Connect to session" => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            _ => None,
        })
        .unwrap();
    let click = || egui::RawInput {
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
        ..input.clone()
    };
    let _ = context.run_test_ui(click(), |ui| {
        panel.show_connection(ui, &RtcSnapshot::default(), &mut actions)
    });
    assert!(
        actions.is_empty(),
        "blank endpoint button must remain disabled"
    );
    panel.socket_path = "  /explicit-deployment/control.json  ".into();
    let _ = render(&mut panel, &mut actions);
    assert!(
        actions.is_empty(),
        "editing a connection draft must not attach"
    );
    let _ = context.run_test_ui(click(), |ui| {
        panel.show_connection(ui, &RtcSnapshot::default(), &mut actions)
    });
    assert_eq!(actions.len(), 1);
    assert!(
        matches!(&actions[0], RtcPanelAction::Connect(path) if path == "/explicit-deployment/control.json")
    );
}

#[test]
fn session_display_omits_connection_and_group_editors() {
    let context = egui::Context::default();
    let mut panel = RtcPanel::default();
    let snapshot = observed();
    let mut actions = Vec::new();
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        panel.show_content(ui, &snapshot, PanelContent::Display, &mut actions);
    });
    let texts: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        })
        .collect();
    assert!(actions.is_empty());
    assert!(texts.contains(&"Diagnostics"));
    let settings = context.run_test_ui(egui::RawInput::default(), |ui| {
        panel.show_content(ui, &snapshot, PanelContent::Settings, &mut actions);
    });
    assert!(settings.shapes.iter().all(|shape| {
        !matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Diagnostics")
    }));
    for absent in [
        "Connection",
        "Native session locator",
        "Execution groups",
        "Group",
        "Disconnect RTC",
    ] {
        assert!(
            !texts.contains(&absent),
            "duplicate or diagnostic editor in display: {absent}"
        );
    }
}

#[test]
fn restricted_host_disables_lifecycle_but_retains_status_refresh() {
    fn click_command(lifecycle: bool, label: &str) -> Vec<RtcPanelAction> {
        let context = egui::Context::default();
        let mut snapshot = observed();
        if matches!(label, "Start" | "Reset") {
            snapshot.state = Some(crate::rtc::RtcState::Ready);
        }
        let mut panel = RtcPanel::default();
        panel.set_lifecycle_controls(lifecycle);
        let mut actions = Vec::new();
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            panel.show_controls(ui, &snapshot, &mut actions);
        });
        let position = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .expect("painted command");
        let events = vec![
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
        ];
        let _ = context.run_test_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                panel.show_controls(ui, &snapshot, &mut actions);
            },
        );
        actions
    }
    for label in ["Start", "Stop", "Reset"] {
        assert!(click_command(false, label).is_empty());
        assert!(
            matches!(click_command(true, label).as_slice(), [RtcPanelAction::Command(command)] if command.is_mutation())
        );
    }
    assert!(matches!(
        click_command(false, "Refresh").as_slice(),
        [RtcPanelAction::Command(RtcCommand::Status)]
    ));
}

fn loop_binding() -> CorrectionLoopBinding {
    CorrectionLoopBinding {
        id: "correction".into(),
        title: "Correction".into(),
        graph: "processing".into(),
        property: "controller:closed".into(),
    }
}

#[test]
fn correction_loop_buttons_emit_explicit_fenced_intents_without_optimistic_state() {
    let context = egui::Context::default();
    let binding = loop_binding();
    let mut panel = RtcPanel::default();
    panel.update_correction_loops(std::slice::from_ref(&binding), true, false);
    let mut snapshot = observed();
    snapshot.properties.insert(
        binding.graph.clone(),
        [(binding.property.clone(), RtcScalar::Bool(true))].into(),
    );
    let mut actions = Vec::new();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(700.0, 600.0),
        )),
        ..Default::default()
    };
    for (label, closed) in [("Open", false), ("Close", true)] {
        let input = egui::RawInput {
            time: Some(if closed { 2.0 } else { 1.0 }),
            ..input.clone()
        };
        snapshot
            .properties
            .get_mut(&binding.graph)
            .unwrap()
            .insert(binding.property.clone(), RtcScalar::Bool(!closed));
        let _ = context.run_test_ui(input.clone(), |ui| panel.show(ui, &snapshot, &mut actions));
        let output =
            context.run_test_ui(input.clone(), |ui| panel.show(ui, &snapshot, &mut actions));
        assert!(actions.is_empty());
        let button = |label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.pos + text.galley.rect.center().to_vec2())
                    }
                    _ => None,
                })
                .unwrap()
        };
        let position = button(label);
        let click = egui::RawInput {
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
            ..input.clone()
        };
        let _ = context.run_test_ui(click, |ui| panel.show(ui, &snapshot, &mut actions));
        assert!(
            matches!(actions.pop(), Some(RtcPanelAction::SetCorrectionLoop { binding: issued, closed: value, generation: 3, session_id, guard: None }) if issued == binding && value == closed && session_id == "session-a")
        );
        assert_eq!(observed_loop(&binding, &snapshot, true), Some(!closed));
    }
    snapshot.pending = Some(crate::rtc::RtcRequest {
        id: "pending".into(),
        generation: 3,
        session_id: snapshot.session_id.clone(),
        command: RtcCommand::Status,
    });
    assert!(render(&mut panel, &snapshot, egui::vec2(320.0, 240.0)).is_empty());
}

#[test]
fn correction_loop_state_requires_verified_exact_bool_owner_readback() {
    let binding = loop_binding();
    let mut snapshot = observed();
    assert_eq!(observed_loop(&binding, &snapshot, true), None);
    snapshot.properties.insert(
        binding.graph.clone(),
        [(binding.property.clone(), RtcScalar::Int(1))].into(),
    );
    assert_eq!(observed_loop(&binding, &snapshot, true), None);
    snapshot
        .properties
        .get_mut(&binding.graph)
        .unwrap()
        .insert(binding.property.clone(), RtcScalar::Bool(false));
    assert_eq!(observed_loop(&binding, &snapshot, true), Some(false));
    assert_eq!(observed_loop(&binding, &snapshot, false), None);
    snapshot.fresh_status = false;
    assert_eq!(observed_loop(&binding, &snapshot, true), None);
    snapshot.fresh_status = true;
    snapshot.connected = false;
    assert_eq!(observed_loop(&binding, &snapshot, true), None);
}

#[test]
fn correction_loop_submission_waits_for_readback_and_unknown_outcome_never_retries() {
    use crate::rtc::{
        RtcEvent, RtcLastOutcome, RtcModel, RtcOutcome, RtcReply, RtcRequest, RtcResult, RtcState,
    };
    let binding = loop_binding();
    let mut model = RtcModel::new();
    model.connect();
    let reply = |model: &mut RtcModel, request: RtcRequest, result, outcome| {
        model.apply(RtcEvent::Reply {
            generation: request.generation,
            reply: RtcReply {
                accepted: Some(true),
                id: request.id,
                session_id: Some("session-a".into()),
                state: Some(RtcState::Running),
                response: Ok((outcome, result)),
            },
        })
    };
    let request = model.request(RtcCommand::Status).unwrap();
    reply(
        &mut model,
        request,
        RtcResult::Status {
            lifecycle_state: RtcState::Running,
            running: true,
            owned_nodes: 1,
            owned_links: 0,
            discarded_buffers: 0,
        },
        RtcOutcome::Observed,
    );
    let properties = |closed| RtcResult::Properties {
        graph: binding.graph.clone(),
        values: [(binding.property.clone(), RtcScalar::Bool(closed))].into(),
    };
    let query = || RtcCommand::Properties {
        graph: binding.graph.clone(),
    };
    let update = |closed| RtcCommand::PropertiesSet {
        guard: None,
        graph: binding.graph.clone(),
        values: [(binding.property.clone(), RtcScalar::Bool(closed))].into(),
    };
    let request = model.request(query()).unwrap();
    reply(&mut model, request, properties(true), RtcOutcome::Observed);
    let request = model.request(update(false)).unwrap();
    assert_eq!(
        observed_loop(&binding, &model.snapshot(), true),
        Some(true),
        "request is not observation"
    );
    reply(
        &mut model,
        request,
        RtcResult::PropertiesSet {
            graph: binding.graph.clone(),
            active_adoption_observed: false,
            generations: Default::default(),
        },
        RtcOutcome::Submitted,
    );
    assert_eq!(
        observed_loop(&binding, &model.snapshot(), true),
        None,
        "submitted is not active adoption"
    );
    let request = model.request(query()).unwrap();
    reply(&mut model, request, properties(false), RtcOutcome::Observed);
    assert_eq!(
        observed_loop(&binding, &model.snapshot(), true),
        Some(false)
    );
    let request = model.request(update(true)).unwrap();
    model.apply(RtcEvent::Unknown {
        generation: request.generation,
        id: request.id.clone(),
        detail: "lost reply".into(),
    });
    assert_eq!(observed_loop(&binding, &model.snapshot(), true), None);
    assert!(model.request(update(true)).is_err());
    let mut panel = RtcPanel::default();
    panel.update_correction_loops(&[binding], true, false);
    assert!(render(&mut panel, &model.snapshot(), egui::vec2(320.0, 240.0)).is_empty());
    assert!(
        matches!(model.snapshot().history.last(), Some(RtcLastOutcome::Unknown { request: lost, .. }) if lost == &request)
    );
}

#[test]
fn routine_observations_keep_refresh_steady_and_coalesce_explicit_reads() {
    let context = egui::Context::default();
    let mut panel = RtcPanel::default();
    panel.set_lifecycle_controls(false);
    let mut snapshot = observed();
    let mut actions = Vec::new();
    let mut frame = |panel: &mut RtcPanel, snapshot: &RtcSnapshot, events| {
        context.run_test_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                panel.show_controls(ui, snapshot, &mut actions);
            },
        )
    };
    frame(&mut panel, &snapshot, vec![]);
    frame(&mut panel, &snapshot, vec![]);
    let idle = frame(&mut panel, &snapshot, vec![]);
    snapshot.pending = Some(crate::rtc::RtcRequest {
        id: "background".into(),
        generation: snapshot.generation,
        session_id: snapshot.session_id.clone(),
        command: RtcCommand::Properties {
            graph: "processing".into(),
        },
    });
    snapshot.pending_observation = true;
    let reading = frame(&mut panel, &snapshot, vec![]);
    assert_eq!(
        idle.shapes, reading.shapes,
        "routine reads must not change button paint"
    );
    let position = reading
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Refresh" => {
                Some(text.pos + text.galley.size() / 2.0)
            }
            _ => None,
        })
        .unwrap();
    for _ in 0..2 {
        frame(
            &mut panel,
            &snapshot,
            vec![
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
        );
    }
    assert!(
        actions.is_empty(),
        "never submit a second native request while a read is pending"
    );
    assert!(panel.take_refresh(&snapshot).is_none());
    snapshot.pending = None;
    snapshot.pending_observation = false;
    assert_eq!(panel.take_refresh(&snapshot), Some(RtcCommand::Status));
    assert!(
        panel.take_refresh(&snapshot).is_none(),
        "repeated clicks coalesce into one read"
    );
}

#[test]
fn queued_refresh_does_not_cross_connection_or_session_changes() {
    for change in 0..3 {
        let mut snapshot = observed();
        let mut panel = RtcPanel {
            pending_refresh: Some((snapshot.generation, snapshot.session_id.clone())),
            ..Default::default()
        };
        match change {
            0 => snapshot.generation += 1,
            1 => snapshot.session_id = Some("replacement".into()),
            2 => snapshot.connected = false,
            _ => unreachable!(),
        }
        assert!(panel.take_refresh(&snapshot).is_none());
        assert!(panel.pending_refresh.is_none());
        snapshot = observed();
        assert!(panel.take_refresh(&snapshot).is_none());
    }
}

#[test]
fn loop_table_keeps_distinct_rows_states_actions_and_exact_dispatch() {
    let mut panel = RtcPanel::default();
    let bindings: Vec<_> = [
        ("fast", "Fast", "fast:closed"),
        ("slow", "Slow", "slow:closed"),
        ("missing", "Missing", "missing:closed"),
    ]
    .into_iter()
    .map(|(id, title, property)| CorrectionLoopBinding {
        id: id.into(),
        title: title.into(),
        graph: "science".into(),
        property: property.into(),
    })
    .collect();
    panel.update_correction_loops(&bindings, true, false);
    let mut snapshot = observed();
    snapshot.properties.insert(
        "science".into(),
        [
            ("fast:closed".into(), RtcScalar::Bool(true)),
            ("slow:closed".into(), RtcScalar::Bool(false)),
        ]
        .into(),
    );
    let context = egui::Context::default();
    let mut actions = Vec::new();
    let mut frame = |events, time, actions: &mut Vec<RtcPanelAction>| {
        context.run_test_ui(
            egui::RawInput {
                events,
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700., 500.),
                )),
                ..Default::default()
            },
            |ui| panel.show_correction_loops(ui, &snapshot, actions),
        )
    };
    frame(vec![], 1.0, &mut actions);
    let output = frame(vec![], 1.01, &mut actions);
    let text: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text),
            _ => None,
        })
        .collect();
    for label in [
        "Loop controls",
        "Loop",
        "State",
        "Actions",
        "Fast",
        "Slow",
        "Missing",
        "Open",
        "Closed",
        "Unknown",
    ] {
        assert!(
            text.iter().any(|t| t.galley.text() == label),
            "missing {label}"
        );
    }
    assert_eq!(
        text.iter()
            .filter(|t| matches!(t.galley.text(), "Open" | "Close"))
            .count(),
        4,
        "one observed Open state and three primary actions"
    );
    let row_y = |name| text.iter().find(|t| t.galley.text() == name).unwrap().pos.y;
    assert!(row_y("Fast") < row_y("Slow") && row_y("Slow") < row_y("Missing"));
    for (row, label, closed, time) in [
        (0, "Open", false, 2.),
        (1, "Close", true, 3.),
        (2, "Close", true, 4.),
    ] {
        let title_y = row_y(&bindings[row].title);
        let button = text
            .iter()
            .find(|t| t.galley.text() == label && (t.pos.y - title_y).abs() < 2.)
            .unwrap();
        let position = button.pos + button.galley.size() / 2.;
        frame(
            vec![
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
            time,
            &mut actions,
        );
        if row < 2 {
            assert!(
                matches!(actions.pop(), Some(RtcPanelAction::SetCorrectionLoop { binding, closed: target, generation: 3, session_id, guard: None })
                if binding == bindings[row] && target == closed && session_id == "session-a")
            );
        } else {
            assert!(actions.is_empty(), "unknown state is disabled");
        }
    }
}

#[test]
fn loop_activity_is_scoped_to_exact_current_binding_without_resurfacing_old_errors() {
    use crate::rtc::{RtcLastOutcome, RtcOutcome, RtcRejection, RtcRequest, RtcResult};
    let mut panel = RtcPanel::default();
    let first = loop_binding();
    let second = CorrectionLoopBinding {
        id: "other".into(),
        title: "Other".into(),
        property: "other:closed".into(),
        ..first.clone()
    };
    panel.update_correction_loops(&[first.clone(), second.clone()], true, false);
    let mut snapshot = observed();
    snapshot.properties.insert(
        first.graph.clone(),
        [
            (first.property.clone(), RtcScalar::Bool(true)),
            (second.property.clone(), RtcScalar::Bool(false)),
        ]
        .into(),
    );
    let request = RtcRequest {
        id: "loop-1".into(),
        generation: 3,
        session_id: snapshot.session_id.clone(),
        command: RtcCommand::PropertiesSet {
            guard: None,
            graph: second.graph.clone(),
            values: [(second.property.clone(), RtcScalar::Bool(true))].into(),
        },
    };
    let render = |panel: &mut RtcPanel, snapshot: &RtcSnapshot| {
        let context = egui::Context::default();
        let mut frame = || {
            context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(700., 500.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    panel.show_correction_loops(ui, snapshot, &mut Vec::new());
                    observations::show_activity(ui, snapshot, |request| {
                        !panel.loop_request_matches(snapshot, request)
                    });
                },
            )
        };
        frame();
        frame()
    };
    snapshot.pending = Some(request.clone());
    let output = render(&mut panel, &snapshot);
    let texts: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text),
            _ => None,
        })
        .collect();
    let pending: Vec<_> = texts
        .iter()
        .filter(|t| t.galley.text() == "Update in flight")
        .collect();
    assert_eq!(pending.len(), 1);
    let other_y = texts
        .iter()
        .find(|t| t.galley.text() == "Other")
        .unwrap()
        .pos
        .y;
    assert!((pending[0].pos.y - other_y).abs() < 2.);
    assert!(
        !texts
            .iter()
            .any(|t| t.galley.text().contains("Property update")),
        "no duplicate activity row"
    );
    snapshot.pending = None;
    let rejected = RtcLastOutcome::Rejected {
        request: request.clone(),
        accepted: false,
        rejection: RtcRejection {
            field: "controller".into(),
            message: "owner refused".into(),
        },
    };
    snapshot.history.push(rejected);
    let output = render(&mut panel, &snapshot);
    assert_eq!(output.shapes.iter().filter(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Update rejected")).count(), 1);
    let mut other_request = request.clone();
    if let RtcCommand::PropertiesSet { values, .. } = &mut other_request.command {
        *values = [(first.property.clone(), RtcScalar::Bool(false))].into();
    }
    snapshot.history.push(RtcLastOutcome::Accepted {
        request: other_request,
        outcome: RtcOutcome::Active,
        result: RtcResult::PropertiesSet {
            graph: first.graph.clone(),
            generations: BTreeMap::new(),
            active_adoption_observed: true,
        },
    });
    let output = render(&mut panel, &snapshot);
    assert_eq!(output.shapes.iter().filter(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Update rejected")).count(), 1,
        "another loop's acceptance must not erase this loop's failure");
    snapshot.history.push(RtcLastOutcome::Accepted {
        request: request.clone(),
        outcome: RtcOutcome::Active,
        result: RtcResult::PropertiesSet {
            graph: second.graph.clone(),
            generations: BTreeMap::new(),
            active_adoption_observed: true,
        },
    });
    let output = render(&mut panel, &snapshot);
    assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text().to_lowercase().contains("rejected") || text.galley.text().contains("Update ·"))), "new acceptance retires the old error");
    snapshot.history.push(RtcLastOutcome::Unknown {
        request: request.clone(),
        detail: "reply lost".into(),
    });
    let output = render(&mut panel, &snapshot);
    assert_eq!(output.shapes.iter().filter(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Unknown update outcome")).count(), 1);
    let mut unrelated = request.clone();
    if let RtcCommand::PropertiesSet { values, .. } = &mut unrelated.command {
        *values = [("unrelated:gain".into(), RtcScalar::Float(0.5))].into();
    }
    snapshot.pending = Some(unrelated.clone());
    assert!(
        !panel.loop_request_matches(&snapshot, &unrelated),
        "same graph is not a loop match"
    );
    let output = render(&mut panel, &snapshot);
    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text().contains("unrelated:gain") && text.galley.text().contains("In flight"))));
    for change in 0..3 {
        let mut stale = request.clone();
        match change {
            0 => stale.generation += 1,
            1 => stale.session_id = Some("replaced".into()),
            _ => {
                if let RtcCommand::PropertiesSet { graph, .. } = &mut stale.command {
                    *graph = "another-graph".into();
                }
            }
        }
        assert!(!panel.loop_request_matches(&snapshot, &stale));
    }
    panel.loops.session_matches = false;
    assert!(!panel.loop_request_matches(&snapshot, &request));
    let output = render(&mut panel, &snapshot);
    assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Update rejected" || text.galley.text() == "Unknown update outcome")),
        "unmatched configuration cannot attribute a result to a loop row");
}

#[test]
fn loop_and_status_tables_have_distinct_scroll_area_ids_in_the_same_frame() {
    let mut panel = RtcPanel::default();
    let binding = loop_binding();
    panel.update_correction_loops(std::slice::from_ref(&binding), true, false);
    let mut snapshot = observed();
    snapshot.properties.insert(
        binding.graph,
        [(binding.property, RtcScalar::Bool(true))].into(),
    );
    let context = egui::Context::default();
    context.options_mut(|options| options.warn_on_id_clash = true);
    for _ in 0..2 {
        let mut actions = Vec::new();
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700., 500.),
                )),
                ..Default::default()
            },
            |ui| {
                panel.show_correction_loops(ui, &snapshot, &mut actions);
                observations::show(ui, &snapshot);
            },
        );
        let diagnostics: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text().contains("ScrollArea ID") => {
                    Some(text.galley.text())
                }
                _ => None,
            })
            .collect();
        assert!(
            diagnostics.is_empty(),
            "tables must not share ScrollArea IDs: {diagnostics:?}"
        );
        assert!(actions.is_empty());
    }
}

#[test]
fn loop_table_rows_are_compact_and_all_cells_share_a_centerline() {
    let mut panel = RtcPanel::default();
    let bindings: Vec<_> = ["First", "Second"]
        .into_iter()
        .enumerate()
        .map(|(index, title)| CorrectionLoopBinding {
            id: title.into(),
            title: title.into(),
            graph: "science".into(),
            property: format!("controller{index}:closed"),
        })
        .collect();
    panel.update_correction_loops(&bindings, true, false);
    let mut snapshot = observed();
    snapshot.properties.insert(
        "science".into(),
        bindings
            .iter()
            .map(|binding| (binding.property.clone(), RtcScalar::Bool(true)))
            .collect(),
    );
    let context = egui::Context::default();
    let mut frame = || {
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700., 400.),
                )),
                ..Default::default()
            },
            |ui| panel.show_correction_loops(ui, &snapshot, &mut Vec::new()),
        )
    };
    frame();
    let output = frame();
    let texts: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text),
            _ => None,
        })
        .collect();
    let names: Vec<_> = ["First", "Second"]
        .into_iter()
        .map(|title| {
            texts
                .iter()
                .find(|text| text.galley.text() == title)
                .unwrap()
        })
        .collect();
    assert!(
        (names[1].pos.y - names[0].pos.y - 32.).abs() < 1.,
        "rows should be 32 points apart"
    );
    for name in names {
        let center = name.pos.y + name.galley.size().y / 2.;
        for label in ["Closed", "Open"] {
            let other = texts
                .iter()
                .filter(|text| text.galley.text() == label)
                .min_by(|a, b| {
                    (a.pos.y + a.galley.size().y / 2. - center)
                        .abs()
                        .total_cmp(&(b.pos.y + b.galley.size().y / 2. - center).abs())
                })
                .unwrap();
            assert!(
                (other.pos.y + other.galley.size().y / 2. - center).abs() < 1.,
                "{label} must align with the loop name"
            );
        }
    }
}

#[test]
fn queued_loop_change_is_cancelled_when_the_session_stops() {
    let binding = loop_binding();
    let mut snapshot = observed();
    snapshot.state = Some(crate::rtc::RtcState::Ready);
    snapshot.properties.insert(
        binding.graph.clone(),
        [(binding.property.clone(), RtcScalar::Bool(true))].into(),
    );
    let mut panel = RtcPanel::default();
    panel.update_correction_loops(std::slice::from_ref(&binding), true, false);
    panel.pending_action = Some((
        snapshot.generation,
        snapshot.session_id.clone(),
        RtcPanelAction::SetCorrectionLoop {
            guard: None,
            binding,
            closed: false,
            generation: snapshot.generation,
            session_id: snapshot.session_id.clone().unwrap(),
        },
    ));
    assert!(panel.take_action(&snapshot).is_none());
    assert!(panel.pending_action.is_none());
}

#[test]
fn queued_lifecycle_change_is_cancelled_when_its_state_no_longer_applies() {
    use crate::rtc::RtcState;
    for (command, state) in [
        (RtcCommand::SessionStart, RtcState::Running),
        (RtcCommand::Reset, RtcState::Running),
        (RtcCommand::SessionStop, RtcState::Ready),
    ] {
        let mut snapshot = observed();
        snapshot.state = Some(state);
        let mut panel = RtcPanel {
            pending_action: Some((
                snapshot.generation,
                snapshot.session_id.clone(),
                RtcPanelAction::Command(command),
            )),
            ..Default::default()
        };
        assert!(panel.take_action(&snapshot).is_none());
        assert!(panel.pending_action.is_none());
    }
}
