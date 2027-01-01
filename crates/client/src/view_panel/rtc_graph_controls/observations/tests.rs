use crate::view_panel::rtc_history::show_history;
use std::collections::BTreeMap;

use super::*;
use crate::rtc::{RtcOutcome, RtcRequest, RtcResult, RtcScalar};
use crate::test_ui::HeadlessContext as _;

fn snapshot() -> RtcSnapshot {
    let values = BTreeMap::from([
        ("loop:gain".into(), RtcScalar::Double(0.7)),
        ("loop:pole".into(), RtcScalar::Double(0.99)),
    ]);
    RtcSnapshot {
        connected: true,
        generation: 3,
        session_id: Some("session-a".into()),
        history: vec![
            RtcLastOutcome::Unknown {
                request: RtcRequest {
                    id: "lost-1".into(),
                    generation: 2,
                    session_id: Some("earlier-session".into()),
                    command: RtcCommand::PropertiesSet {
                        guard: None,
                        graph: "processing".into(),
                        values: values.clone(),
                    },
                },
                detail: "The response was lost; no retry was sent.".into(),
            },
            RtcLastOutcome::Accepted {
                request: RtcRequest {
                    id: "requested-2".into(),
                    generation: 3,
                    session_id: Some("session-a".into()),
                    command: RtcCommand::PropertiesSet {
                        guard: None,
                        graph: "processing".into(),
                        values,
                    },
                },
                outcome: RtcOutcome::Requested,
                result: RtcResult::PropertiesSet {
                    graph: "processing".into(),
                    generations: BTreeMap::new(),
                    active_adoption_observed: false,
                },
            },
        ],
        ..Default::default()
    }
}

fn frame(
    context: &egui::Context,
    snapshot: &RtcSnapshot,
    width: f32,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 700.0),
            )),
            events,
            ..Default::default()
        },
        |ui| show_history(ui, snapshot),
    )
}

fn text_shapes(output: &egui::FullOutput) -> Vec<&egui::epaint::TextShape> {
    fn visit<'a>(shape: &'a egui::Shape, texts: &mut Vec<&'a egui::epaint::TextShape>) {
        match shape {
            egui::Shape::Text(text) => texts.push(text),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    visit(shape, texts);
                }
            }
            _ => {}
        }
    }
    let mut texts = Vec::new();
    for shape in &output.shapes {
        visit(&shape.shape, &mut texts);
    }
    texts
}

fn click_text(output: &egui::FullOutput, label: &str) -> Vec<egui::Event> {
    let text = text_shapes(output)
        .into_iter()
        .find(|text| text.galley.text() == label)
        .unwrap_or_else(|| panic!("missing text: {label}"));
    let pos = text.pos + text.galley.rect.center().to_vec2();
    vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

#[test]
fn empty_history_distinguishes_retired_requests_from_current_entries() {
    let snapshot = RtcSnapshot {
        retired_outcomes: 3,
        ..Default::default()
    };
    let output = frame(&egui::Context::default(), &snapshot, 580.0, vec![]);
    let labels = text_shapes(&output)
        .into_iter()
        .map(|t| t.galley.text())
        .collect::<Vec<_>>();
    assert!(labels.contains(&"3 request outcomes not retained in history"));
    assert!(labels.contains(&"No local requests recorded."));
}

#[test]
fn history_table_retains_complete_transaction_and_unknown_session_details_at_both_widths() {
    for width in [340.0, 1000.0] {
        let snapshot = snapshot();
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        frame(&context, &snapshot, width, vec![]);
        let mut output = frame(&context, &snapshot, width, vec![]);
        if width > 900.0 {
            let texts = text_shapes(&output);
            for header in ["Request", "Operation", "Target", "Outcome"] {
                assert!(texts.iter().any(|text| text.galley.text() == header));
            }
            let outcome_header = texts
                .iter()
                .find(|text| text.galley.text() == "Outcome")
                .unwrap();
            assert!(
                outcome_header.pos.x > width * 0.7,
                "history table remained content-sized"
            );
            // A scalar transaction with two properties occupies one request row.
            assert_eq!(
                texts
                    .iter()
                    .filter(|text| text.galley.text() == "requested-2")
                    .count(),
                1
            );
            assert!(texts.iter().any(|text| text.galley.text() == "processing"));
            assert!(texts.iter().any(|text| text.galley.text() == "Requested"));
            assert!(
                texts
                    .iter()
                    .any(|text| text.galley.text() == "Unknown outcome · not retried")
            );
        }
        output = frame(
            &context,
            &snapshot,
            width,
            click_text(&output, "lost-1 · earlier"),
        );
        let texts = text_shapes(&output);
        for expected in [
            "Earlier session or connection generation",
            "The response was lost; no retry was sent.",
            "Issued session: earlier-session · generation 2",
            "loop:gain: 0.7 (double)",
            "loop:pole: 0.99 (double)",
        ] {
            assert!(
                texts.iter().any(|text| text.galley.text() == expected),
                "missing {expected} at width{width}"
            );
        }
        // Passive rendering retains the selected unknown result and its full identity.
        output = frame(&context, &snapshot, width, vec![]);
        assert!(
            text_shapes(&output)
                .iter()
                .any(|text| text.galley.text() == "The response was lost; no retry was sent.")
        );
        assert!(matches!(
            target_outcome(&snapshot, "processing", "loop:gain", false),
            Some(RtcLastOutcome::Accepted {
                outcome: RtcOutcome::Requested,
                ..
            })
        ));
    }
}

#[test]
fn session_history_uses_the_same_table_for_queries_and_retained_unknowns() {
    for width in [340.0, 1000.0] {
        let mut snapshot = snapshot();
        snapshot.history.push(RtcLastOutcome::Unknown {
            request: RtcRequest {
                id: "query-3".into(),
                generation: 2,
                session_id: Some("earlier-session".into()),
                command: RtcCommand::Status,
            },
            detail: "Status response lost".into(),
        });
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let render = |events| {
            context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| show_history(ui, &snapshot),
            )
        };
        render(vec![]);
        let output = render(vec![]);
        if width > 900.0 {
            let texts = text_shapes(&output);
            for expected in [
                "Request",
                "Operation",
                "Target",
                "Outcome",
                "Status",
                "Property update",
                "processing",
            ] {
                assert!(
                    texts.iter().any(|text| text.galley.text() == expected),
                    "missing {expected}"
                );
            }
            assert!(
                texts
                    .iter()
                    .find(|text| text.galley.text() == "Outcome")
                    .unwrap()
                    .pos
                    .x
                    > width * 0.7
            );
        }
        let output = render(click_text(&output, "query-3 · earlier"));
        for expected in [
            "Status response lost",
            "Issued session: earlier-session · generation 2",
        ] {
            assert!(
                text_shapes(&output)
                    .iter()
                    .any(|text| text.galley.text() == expected)
            );
        }
    }
}

#[test]
fn adoption_feedback_keeps_requested_active_and_unknown_outcomes_distinct() {
    let mut snapshot = snapshot();
    snapshot.fresh_status = true;
    snapshot.property_generations.insert(
        ("processing".into(), "loop".into()),
        crate::rtc::RtcGeneration {
            requested: 5,
            active: Some(4),
        },
    );
    snapshot.parameter_generations.insert(
        ("processing".into(), "offset".into()),
        crate::rtc::RtcGeneration {
            requested: 7,
            active: None,
        },
    );
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let render = |snapshot: &RtcSnapshot, events| {
        context.run_test_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| show_generations(ui, snapshot),
        )
    };
    let first = render(&snapshot, vec![]);
    assert!(
        !text_shapes(&first)
            .iter()
            .any(|text| text.galley.text() == "Requested 5")
    );
    render(&snapshot, click_text(&first, "Update status"));
    let output = render(&snapshot, vec![]);
    for label in [
        "Requested 5",
        "Active 4",
        "Requested 7",
        "Active unavailable",
        "Awaiting active adoption",
    ] {
        assert!(
            text_shapes(&output)
                .iter()
                .any(|text| text.galley.text() == label),
            "missing {label}"
        );
    }
    snapshot
        .property_generations
        .get_mut(&("processing".into(), "loop".into()))
        .unwrap()
        .active = Some(5);
    let output = render(&snapshot, vec![]);
    assert!(
        text_shapes(&output)
            .iter()
            .any(|text| text.galley.text() == "Adoption observed")
    );
    // Observing a generation cannot resolve the retained unknown request.
    assert!(matches!(
        snapshot.history[0],
        RtcLastOutcome::Unknown { .. }
    ));
    snapshot.fresh_status = false;
    let output = render(&snapshot, vec![]);
    assert!(
        !text_shapes(&output)
            .iter()
            .any(|text| text.galley.text() == "Adoption observed")
    );
    assert!(
        text_shapes(&output)
            .iter()
            .any(|text| text.galley.text() == "Retained observations · session status unavailable")
    );
}

#[test]
fn background_reads_do_not_move_control_rows() {
    let context = egui::Context::default();
    let mut snapshot = snapshot();
    snapshot.history.clear();
    let render = |snapshot: &RtcSnapshot| {
        context.run_test_ui(egui::RawInput::default(), |ui| {
            show_activity(ui, snapshot);
            ui.label("Editable row");
        })
    };
    let row_y = |output: &egui::FullOutput| {
        text_shapes(output)
            .into_iter()
            .find(|text| text.galley.text() == "Editable row")
            .unwrap()
            .pos
            .y
    };
    let idle_y = row_y(&render(&snapshot));
    snapshot.pending = Some(RtcRequest {
        id: "read".into(),
        generation: snapshot.generation,
        session_id: snapshot.session_id.clone(),
        command: RtcCommand::Properties {
            graph: "processing".into(),
        },
    });
    assert_eq!(row_y(&render(&snapshot)), idle_y);
    snapshot.pending.as_mut().unwrap().command = RtcCommand::PropertiesSet {
        guard: None,
        graph: "processing".into(),
        values: BTreeMap::from([("loop:gain".into(), RtcScalar::Float(-0.3))]),
    };
    assert!(row_y(&render(&snapshot)) > idle_y);
}
