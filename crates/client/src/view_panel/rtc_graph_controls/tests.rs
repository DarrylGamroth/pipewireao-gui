use crate::test_ui::HeadlessContext as _;

use super::*;
use crate::rtc::{RtcCommand, RtcRequest, RtcState};

fn observed() -> RtcSnapshot {
    RtcSnapshot {
        connected: true,
        generation: 3,
        session_id: Some("session-a".into()),
        fresh_status: true,
        state: Some(RtcState::Ready),
        ..Default::default()
    }
}

fn render(
    panel: &mut RtcGraphControlsPanel,
    snapshot: &RtcSnapshot,
    size: egui::Vec2,
) -> Vec<RtcPanelAction> {
    let context = egui::Context::default();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        ..Default::default()
    };
    let mut actions = Vec::new();
    let _ = context.run_test_ui(input, |ui| panel.show(ui, snapshot, &mut actions));
    actions
}

#[test]
fn render_never_requests() {
    let snapshot = observed();
    for size in [egui::vec2(900.0, 600.0), egui::vec2(320.0, 240.0)] {
        let mut panel = RtcGraphControlsPanel::default();
        assert!(render(&mut panel, &snapshot, size).is_empty());
        assert!(render(&mut panel, &RtcSnapshot::default(), size).is_empty());
        let mut busy = snapshot.clone();
        busy.pending = Some(RtcRequest {
            id: "query-1".into(),
            generation: busy.generation,
            session_id: busy.session_id.clone(),
            command: RtcCommand::Status,
        });
        assert!(render(&mut panel, &busy, size).is_empty());
    }
}

#[test]
fn transaction_shows_the_bridge_refusal_reason_without_hovering() {
    let mut snapshot = observed();
    snapshot.history.push(crate::rtc::RtcLastOutcome::Rejected {
        request: RtcRequest {
            id: "write-1".into(),
            generation: snapshot.generation,
            session_id: snapshot.session_id.clone(),
            command: RtcCommand::PropertiesSet {
                graph: "processing".into(),
                values: [("loop:enabled".into(), crate::rtc::RtcScalar::Bool(false))].into(),
            },
        },
        accepted: false,
        rejection: crate::rtc::RtcRejection {
            field: "bridge.before_send".into(),
            message: "Graph control metadata is unavailable.".into(),
        },
    });
    let mut panel = RtcGraphControlsPanel::default();
    let output = egui::Context::default().run_test_ui(egui::RawInput::default(), |ui| {
        panel.show_transaction_content(ui, &snapshot, PanelContent::Display, &mut Vec::new());
    });
    let texts = rendered_text(&output);
    assert!(texts.iter().any(|text| text == "Not submitted"));
    assert!(
        texts
            .iter()
            .any(|text| text.contains("Graph control metadata is unavailable."))
    );
}

#[test]
fn session_settings_include_properties_and_transaction_without_duplicate_queries() {
    let context = egui::Context::default();
    let mut panel = RtcGraphControlsPanel::default();
    panel.set_parameter_bindings(&[binding()]);
    let mut actions = Vec::new();
    let settings = context.run_test_ui(egui::RawInput::default(), |ui| {
        panel.show_content(ui, &observed(), PanelContent::Settings, &mut actions)
    });
    let texts = rendered_text(&settings);
    assert!(texts.iter().any(|text| text == "Scalar properties"));
    assert!(texts.iter().any(|text| text == "Transaction"));
    assert!(texts.iter().any(|text| text == "Artifacts"));
    let position = |label| texts.iter().position(|text| text == label).unwrap();
    assert!(position("Scalar properties") < position("Artifacts"));
    assert!(position("Artifacts") < position("Transaction"));
    assert!(
        !texts
            .iter()
            .any(|text| matches!(text.as_str(), "Adoption" | "Artifacts and history"))
    );
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        panel.show_content(ui, &observed(), PanelContent::Combined, &mut actions)
    });
    let texts = rendered_text(&output);
    assert!(!texts.iter().any(|text| text == "Refresh catalog"));
    for absent in [
        "Settings",
        "Diagnostics",
        "Generation queries",
        "Load properties",
        "Refresh status",
        "Test matrix",
        "Import file…",
    ] {
        assert!(
            !texts.iter().any(|text| text == absent),
            "obsolete Controls surface: {absent}"
        );
    }
    assert!(actions.is_empty());
}

fn binding() -> crate::artifact::ParameterBinding {
    crate::artifact::ParameterBinding {
        title: "Test matrix".into(),
        graph: "processing".into(),
        parameter: "matrix".into(),
        shape: vec![2, 3],
        layout: crate::artifact::ArrayLayout::RowMajor,
        schema: "matrix/1".into(),
        units: None,
    }
}

fn rendered_text(output: &egui::FullOutput) -> Vec<String> {
    output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

fn modal_frame(
    context: &egui::Context,
    panel: &mut RtcGraphControlsPanel,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, Vec<RtcPanelAction>) {
    let mut actions = Vec::new();
    let output = context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            events,
            ..Default::default()
        },
        |ui| panel.show_transaction_content(ui, &observed(), PanelContent::Display, &mut actions),
    );
    (output, actions)
}

fn click_text(output: &egui::FullOutput, label: &str) -> Vec<egui::Event> {
    let position = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {label}"));
    let pointer = |pressed| egui::Event::PointerButton {
        pos: position,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    vec![
        egui::Event::PointerMoved(position),
        pointer(true),
        pointer(false),
    ]
}

#[test]
fn import_modal_emits_only_registration_and_cancel_intents() {
    let context = egui::Context::default();
    let mut panel = RtcGraphControlsPanel::default();
    panel.set_parameter_bindings(&[binding()]);
    panel.set_import_target(Some(binding()));
    panel.set_import_choices(
        false,
        Some(vec![(3, "Science image".into()), (7, "Other image".into())]),
    );
    let (_, actions) = modal_frame(&context, &mut panel, vec![]);
    assert!(actions.is_empty());
    let (output, actions) = modal_frame(&context, &mut panel, vec![]);
    assert!(actions.is_empty());
    assert!(
        rendered_text(&output)
            .iter()
            .any(|text| text == "Science image")
    );
    let (_, actions) = modal_frame(&context, &mut panel, click_text(&output, "Register image"));
    assert!(matches!(
        actions.as_slice(),
        [RtcPanelAction::ReadArtifact(3)]
    ));
    panel.set_import_choices(true, Some(vec![(3, "Science image".into())]));
    let (output, _) = modal_frame(&context, &mut panel, vec![]);
    assert!(
        modal_frame(&context, &mut panel, click_text(&output, "Register image"))
            .1
            .is_empty()
    );
    let (output, _) = modal_frame(&context, &mut panel, vec![]);
    let (_, actions) = modal_frame(&context, &mut panel, click_text(&output, "Cancel"));
    assert!(matches!(
        actions.as_slice(),
        [RtcPanelAction::ClearArtifact]
    ));
    assert!(panel.import_target.is_none());
    assert!(modal_frame(&context, &mut panel, vec![]).1.is_empty());
}

#[test]
fn control_errors_and_transaction_status_are_visible_in_workspace() {
    let context = egui::Context::default();
    let mut panel = RtcGraphControlsPanel::default();
    panel.set_error("Artifact preparation failed".into());
    panel.set_batch_state(false, Some("Sequence stopped".into()));
    let mut actions = Vec::new();
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        panel.show_transaction_content(ui, &observed(), PanelContent::Display, &mut actions)
    });
    let texts: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        })
        .collect();
    assert!(texts.contains(&"Artifact preparation failed"));
    assert!(texts.contains(&"Sequence stopped"));
    assert!(actions.is_empty());
}

#[test]
fn unavailable_artifact_operations_show_one_notice_and_cannot_emit_actions() {
    fn click(available: bool, label: &str) -> Vec<RtcPanelAction> {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut panel = RtcGraphControlsPanel::default();
        panel.set_artifact_controls(available);
        let mut actions = Vec::new();
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 1000.0),
            )),
            ..Default::default()
        };
        let first = context.run_test_ui(input(), |ui| panel.show(ui, &observed(), &mut actions));
        let mut open = input();
        open.events = click_text(&first, "Artifacts");
        context.run_test_ui(open, |ui| panel.show(ui, &observed(), &mut actions));
        let paint = context.run_test_ui(input(), |ui| {
            panel.show(ui, &observed(), &mut actions);
        });
        if !available {
            assert!(!rendered_text(&paint).iter().any(|text| text == label));
            assert!(
                rendered_text(&paint)
                    .iter()
                    .any(|text| text.contains("artifact catalog is not available"))
            );
            return actions;
        }
        let position = paint
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
            .expect("unavailable button must remain visible");
        for pressed in [true, false] {
            let mut input = input();
            input.events = vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ];
            context.run_test_ui(input, |ui| {
                panel.show(ui, &observed(), &mut actions);
            });
        }
        actions
    }
    assert_eq!(click(true, "Refresh catalog").len(), 1);
    assert!(click(false, "Refresh catalog").is_empty());
}

#[test]
fn session_settings_opens_transaction_without_submitting_or_staging() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut panel = RtcGraphControlsPanel::default();
    let mut actions = Vec::new();
    let paint = context.run_test_ui(egui::RawInput::default(), |ui| {
        panel.show_content(ui, &observed(), PanelContent::Settings, &mut actions);
    });
    let paint = context.run_test_ui(
        egui::RawInput {
            events: click_text(&paint, "Transaction"),
            ..Default::default()
        },
        |ui| panel.show_content(ui, &observed(), PanelContent::Settings, &mut actions),
    );
    assert!(
        !rendered_text(&paint)
            .iter()
            .any(|text| text == "Submit transaction")
    );
    context.run_test_ui(
        egui::RawInput {
            events: click_text(&paint, "Open transaction"),
            ..Default::default()
        },
        |ui| {
            panel.show_content(ui, &observed(), PanelContent::Settings, &mut actions);
        },
    );
    assert!(matches!(
        actions.as_slice(),
        [RtcPanelAction::OpenTransaction]
    ));
    let paint = context.run_test_ui(egui::RawInput::default(), |ui| {
        panel.show_transaction_content(ui, &observed(), PanelContent::Settings, &mut actions);
    });
    assert!(rendered_text(&paint).is_empty());
}

#[test]
fn native_catalog_is_browsable_without_staging_and_hidden_when_unavailable() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut panel = RtcGraphControlsPanel::default();
    panel.set_configuration(crate::configuration::ConfigurationSnapshot {
        available: true,
        catalog_requested: true,
        catalog: crate::configuration::CatalogPage {
            items: vec![crate::configuration::CatalogArtifact {
                id: "reference-1".into(),
                content_oid: "content".into(),
                commit_oid: "commit".into(),
                object_format: "sha256".into(),
                sequence: 1,
                manifest: serde_json::json!({"label":"Reference slopes", "scope":{"graph":"processing", "parameter":"slopes"}}),
            }],
            ..Default::default()
        },
        ..Default::default()
    });
    let mut actions = Vec::new();
    let first = context.run_test_ui(egui::RawInput::default(), |ui| {
        panel.show_content(ui, &observed(), PanelContent::Settings, &mut actions);
    });
    let paint = context.run_test_ui(
        egui::RawInput {
            events: click_text(&first, "Artifacts"),
            ..Default::default()
        },
        |ui| panel.show_content(ui, &observed(), PanelContent::Settings, &mut actions),
    );
    let texts = rendered_text(&paint);
    assert!(texts.iter().any(|text| text == "Reference slopes"));
    assert!(texts.iter().any(|text| text == "processing / slopes"));
    assert!(
        actions.is_empty(),
        "browsing must not stage or request anything"
    );
    panel.set_artifact_controls(false);
    let paint = context.run_test_ui(egui::RawInput::default(), |ui| {
        panel.show_content(ui, &observed(), PanelContent::Settings, &mut actions);
    });
    assert!(
        !rendered_text(&paint)
            .iter()
            .any(|text| text == "Reference slopes")
    );
    assert!(actions.is_empty());
}

#[test]
fn catalog_loads_once_when_artifacts_are_open_and_does_not_retry_errors() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut panel = RtcGraphControlsPanel::default();
    panel.set_configuration(crate::configuration::ConfigurationSnapshot {
        available: true,
        ..Default::default()
    });
    let mut actions = Vec::new();
    let collapsed = context.run_test_ui(egui::RawInput::default(), |ui| {
        panel.show_content(ui, &observed(), PanelContent::Settings, &mut actions);
    });
    assert!(actions.is_empty());
    let opening = context.run_test_ui(
        egui::RawInput {
            events: click_text(&collapsed, "Artifacts"),
            ..Default::default()
        },
        |ui| {
            panel.show_content(ui, &observed(), PanelContent::Settings, &mut actions);
        },
    );
    assert!(matches!(
        actions.as_slice(),
        [RtcPanelAction::RefreshCatalog(None)]
    ));
    assert!(
        rendered_text(&opening)
            .iter()
            .any(|text| text == "Loading artifacts…")
    );
    assert!(
        !rendered_text(&opening)
            .iter()
            .any(|text| text == "No artifacts in this catalog page.")
    );
    actions.clear();
    panel.set_configuration(crate::configuration::ConfigurationSnapshot {
        available: true,
        catalog_requested: true,
        ..Default::default()
    });
    let _ = context.run_test_ui(egui::RawInput::default(), |ui| {
        panel.show_content(ui, &observed(), PanelContent::Settings, &mut actions);
    });
    assert!(actions.is_empty());
    // An owner error keeps availability, and must wait for deliberate Refresh.
    panel.set_configuration(crate::configuration::ConfigurationSnapshot {
        available: true,
        catalog_requested: true,
        status: "Owner rejected request".into(),
        ..Default::default()
    });
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        panel.show_content(ui, &observed(), PanelContent::Settings, &mut actions);
    });
    assert!(actions.is_empty());
    let _ = context.run_test_ui(
        egui::RawInput {
            events: click_text(&output, "Refresh catalog"),
            ..Default::default()
        },
        |ui| {
            panel.show_content(ui, &observed(), PanelContent::Settings, &mut actions);
        },
    );
    assert!(matches!(
        actions.as_slice(),
        [RtcPanelAction::RefreshCatalog(None)]
    ));
}
