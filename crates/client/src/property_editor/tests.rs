use super::*;
use crate::client::{
    AdapterEvent, AdapterRequest, ClientModel, ClientSnapshot, ConnectionGeneration,
    ConnectionStatus, DraftSubmissionState, EnumerationChoice, GraphSnapshot, LocalRequestId,
    NodeIdentity, NodeSnapshot, PropertyDraft, PropertyKey, PropertyRequestSnapshot,
    PropsObservation, PropsObservationKind, SourceControlObservation,
};
use crate::test_ui::HeadlessContext as _;

fn controls(shape: PropertyShape) -> SourceControlSnapshot {
    let value = shape.default_value();
    SourceControlSnapshot {
        source: NodeIdentity::new(ConnectionGeneration(1), 10),
        prop_info_revision: 1,
        props_revision: 1,
        diagnostic: None,
        properties: vec![PropertySnapshot {
            info: PropInfoSnapshot {
                key: PropertyKey::Name("setting".into()),
                name: "setting".into(),
                display_name: None,
                description: None,
                group: None,
                visibility: None,
                shape,
                writable: true,
                role: PropertyRole::Value,
            },
            observed: ObservedPropertyValue::Value(value),
            draft: None,
            in_flight: None,
            last_result: None,
        }],
    }
}

fn request(controls: &SourceControlSnapshot, value: PropertyValue) -> PropertyRequestSnapshot {
    PropertyRequestSnapshot {
        request_id: LocalRequestId(1),
        source: controls.source,
        key: controls.properties[0].info.key.clone(),
        value,
        prop_info_revision: 1,
        base_props_revision: 1,
        stage: RequestStage::Submitted,
    }
}

fn graph(controls: &SourceControlSnapshot, revision: u64) -> AdapterEvent {
    AdapterEvent::Graph {
        generation: ConnectionGeneration(1),
        revision,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                identity: Some(controls.source),
                name: "source".into(),
                media_class: "Video/Source".into(),
                media_name: "raw-pixels".into(),
                has_controls: true,
                ..Default::default()
            }],
            controls: vec![SourceControlObservation {
                source: controls.source,
                prop_info_revision: controls.prop_info_revision,
                properties: vec![controls.properties[0].info.clone()],
                props: Some(PropsObservation {
                    revision: controls.props_revision,
                    kind: PropsObservationKind::CompleteSnapshot,
                    values: BTreeMap::from([(
                        controls.properties[0].info.key.clone(),
                        match &controls.properties[0].observed {
                            ObservedPropertyValue::Value(value) => value.clone(),
                            _ => panic!("fixture requires an observed value"),
                        },
                    )]),
                }),
                diagnostic: None,
            }],
            ..Default::default()
        },
    }
}

fn frame(
    context: &egui::Context,
    controls: &SourceControlSnapshot,
    access: bool,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, Vec<ClientIntent>) {
    let mut intents = Vec::new();
    let output = context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 400.0),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            let label_width = settings_label_width(ui.available_width());
            show_settings_grid(ui, "property-test", |ui| {
                show_entry(
                    ui,
                    controls,
                    &controls.properties[0],
                    label_width,
                    PropertyTreeOptions {
                        searching: false,
                        flatten_controls: false,
                        show_tooltips: false,
                        direct_engineering_access: access,
                    },
                    &mut intents,
                    &mut PropertyEdits::default(),
                );
            });
        },
    );
    (output, intents)
}

pub(super) fn numeric_edit(output: egui::FullOutput, value: f64) -> egui::Event {
    use egui::accesskit::{Action, ActionData, ActionRequest, Role, TreeId};

    let target_node = output
        .platform_output
        .accesskit_update
        .unwrap()
        .nodes
        .into_iter()
        .find_map(|(id, node)| (node.role() == Role::SpinButton).then_some(id))
        .expect("numeric property widget");
    egui::Event::AccessKitActionRequest(ActionRequest {
        action: Action::SetValue,
        target_node,
        target_tree: TreeId::ROOT,
        data: Some(ActionData::NumericValue(value)),
    })
}

#[test]
fn queued_property_edit_requires_the_same_enabled_source_and_metadata() {
    let previous = controls(PropertyShape::Integer {
        storage: crate::client::IntegerStorage::Int,
        constraint: crate::client::IntegerConstraint {
            default: 10,
            minimum: Some(0),
            maximum: Some(100),
            step: None,
        },
    });
    let mut replacement = previous.clone();
    replacement.properties[0].info.key = PropertyKey::Name("replacement".into());
    replacement.properties[0].info.name = "replacement".into();
    let mut other_source = previous.clone();
    other_source.source.object_serial = Some(2);
    let mut revised = previous.clone();
    revised.prop_info_revision += 1;

    for (current, access) in [
        (&replacement, true),
        (&other_source, true),
        (&revised, true),
        (&previous, false),
    ] {
        let context = egui::Context::default();
        context.enable_accesskit();
        let (output, intents) = frame(&context, &previous, true, vec![]);
        assert!(intents.is_empty());
        let (_, intents) = frame(&context, current, access, vec![numeric_edit(output, 27.0)]);
        assert!(intents.is_empty(), "{intents:?}");
    }

    let context = egui::Context::default();
    context.enable_accesskit();
    revised.props_revision = 7;
    let (output, _) = frame(&context, &revised, true, vec![]);
    let (_, intents) = frame(&context, &revised, true, vec![numeric_edit(output, 27.0)]);
    assert!(
        matches!(intents.as_slice(), [ClientIntent::UpdatePropertyDraft {
        source, prop_info_revision: 2, base_props_revision: 7,
        key, value: PropertyValue::Integer(27),
    }] if *source == revised.source && *key == revised.properties[0].info.key)
    );
}

fn text_position(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
    fn positions(shape: &egui::Shape, label: &str, found: &mut Vec<egui::Pos2>) {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                found.push(text.pos + text.galley.rect.center().to_vec2());
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    positions(shape, label, found);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    for shape in &output.shapes {
        positions(&shape.shape, label, &mut found);
    }
    // When the current choice also appears in an open menu, select its menu row.
    found
        .into_iter()
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or_else(|| panic!("missing rendered text: {label}"))
}

#[test]
fn shared_property_editor_separates_controls_from_preceding_settings() {
    fn separator_between(shape: &egui::Shape, above: f32, below: f32) -> bool {
        match shape {
            egui::Shape::LineSegment { points, .. } => {
                points[0].y == points[1].y
                    && above < points[0].y
                    && points[0].y < below
                    && (points[1].x - points[0].x).abs() > 150.0
            }
            egui::Shape::Vec(shapes) => shapes
                .iter()
                .any(|shape| separator_between(shape, above, below)),
            _ => false,
        }
    }

    for width in [280.0, 800.0] {
        let context = egui::Context::default();
        let mut editor = PropertyEditor::default();
        let mut intents = Vec::new();
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 500.0),
                )),
                ..Default::default()
            },
            |ui| {
                ui.label("Image settings");
                editor.show(ui, "camera", None, false, false, &mut intents);
            },
        );
        let above = text_position(&output, "Image settings").y;
        let below = text_position(&output, "No advertised properties.").y;
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| { separator_between(&shape.shape, above, below) })
        );
        assert!(intents.is_empty());
    }
}

fn click(position: egui::Pos2) -> Vec<egui::Event> {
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
    ]
}

fn enumeration() -> SourceControlSnapshot {
    let mut controls = controls(PropertyShape::Enumeration {
        default: -9,
        choices: vec![
            EnumerationChoice {
                value: -9,
                label: "Minus nine".into(),
            },
            EnumerationChoice {
                value: 42,
                label: "Forty two".into(),
            },
            EnumerationChoice {
                value: 103,
                label: "One hundred three".into(),
            },
        ],
    });
    controls.properties[0].info.key = PropertyKey::Name("genicam.TriggerMode".into());
    controls.properties[0].info.name = "genicam.TriggerMode".into();
    controls.properties[0].info.display_name = Some("TriggerMode".into());
    controls
}

#[test]
fn enumeration_selection_emits_exact_intent() {
    let context = egui::Context::default();
    let controls = enumeration();
    frame(&context, &controls, true, vec![]);
    let (output, _) = frame(&context, &controls, true, vec![]);
    frame(
        &context,
        &controls,
        true,
        click(text_position(&output, "Minus nine")),
    );
    let (menu, _) = frame(&context, &controls, true, vec![]);
    let (_, intents) = frame(
        &context,
        &controls,
        true,
        click(text_position(&menu, "Forty two")),
    );
    assert_eq!(intents.len(), 1);
    assert!(matches!(&intents[0], ClientIntent::UpdatePropertyDraft {
        source, prop_info_revision: 1, base_props_revision: 1, key, value: PropertyValue::Enumeration(42),
    } if *source == controls.source && *key == controls.properties[0].info.key));
    let mut model = ClientModel::default();
    model.reduce_event(graph(&controls, 1));
    let requests = model.reduce_intent(intents.into_iter().next().unwrap());
    assert!(matches!(
        &requests[..],
        [AdapterRequest::SetProperty {
            value: PropertyValue::Enumeration(42),
            ..
        }]
    ));
}

#[test]
fn continuous_typing_retains_pending_value() {
    for stage in [RequestStage::Requested, RequestStage::Submitted] {
        let context = egui::Context::default();
        let controls = controls(PropertyShape::String {
            default: "a".into(),
        });
        let mut model = ClientModel::default();
        model.reduce_event(graph(&controls, 1));
        frame(&context, &controls, true, vec![]);
        let (output, _) = frame(&context, &controls, true, vec![]);
        frame(
            &context,
            &controls,
            true,
            click(text_position(&output, "a")),
        );
        let (_, intents) = frame(
            &context,
            &controls,
            true,
            vec![egui::Event::Text("b".into())],
        );
        let requests = model.reduce_intent(
            intents
                .into_iter()
                .next()
                .expect("typing must emit an intent"),
        );
        assert!(
            matches!(&requests[..], [AdapterRequest::SetProperty { value: PropertyValue::String(value), .. }] if value == "ab")
        );
        let request = requests[0].request_id().unwrap();
        model.reduce_event(AdapterEvent::RequestStage {
            generation: ConnectionGeneration(1),
            request,
            stage: stage.clone(),
        });
        let pending = &model.snapshot().controls[&controls.source];
        let (_, intents) = frame(&context, pending, true, vec![egui::Event::Text("c".into())]);
        assert!(
            matches!(&intents[..], [ClientIntent::UpdatePropertyDraft { value: PropertyValue::String(value), .. }] if value == "abc")
        );
        assert!(
            model
                .reduce_intent(intents.into_iter().next().unwrap())
                .is_empty()
        );
        let pending = &model.snapshot().controls[&controls.source];
        let (output, intents) = frame(&context, pending, true, vec![]);
        text_position(&output, "abc");
        assert!(intents.is_empty());
        assert_eq!(
            pending.properties[0].observed,
            ObservedPropertyValue::Value(PropertyValue::String("a".into()))
        );
        assert_eq!(
            property_state(&pending.properties[0]),
            if stage == RequestStage::Requested {
                "requested"
            } else {
                "submitted"
            }
        );
    }
}

#[test]
fn unchanged_enumeration_choice_emits_no_intent() {
    let context = egui::Context::default();
    let controls = enumeration();
    frame(&context, &controls, true, vec![]);
    let (output, _) = frame(&context, &controls, true, vec![]);
    frame(
        &context,
        &controls,
        true,
        click(text_position(&output, "Minus nine")),
    );
    let (menu, _) = frame(&context, &controls, true, vec![]);
    let (_, intents) = frame(
        &context,
        &controls,
        true,
        click(text_position(&menu, "Minus nine")),
    );
    assert!(intents.is_empty());
}

#[test]
fn disabled_enumeration_does_not_open_or_emit_an_intent() {
    for writable in [false, true] {
        let context = egui::Context::default();
        let mut controls = enumeration();
        controls.properties[0].info.writable = writable;
        let access = !writable;
        frame(&context, &controls, access, vec![]);
        let (output, _) = frame(&context, &controls, access, vec![]);
        let (_, intents) = frame(
            &context,
            &controls,
            access,
            click(text_position(&output, "Minus nine")),
        );
        assert!(intents.is_empty());
        assert!(!egui::Popup::is_any_open(&context));
    }
}

#[test]
fn editable_value_precedence_preserves_observation_and_request_state() {
    let context = egui::Context::default();
    let mut controls = controls(PropertyShape::String {
        default: "default".into(),
    });
    controls.properties[0].observed =
        ObservedPropertyValue::Value(PropertyValue::String("observed".into()));
    controls.properties[0].in_flight =
        Some(request(&controls, PropertyValue::String("pending".into())));
    controls.properties[0].draft = Some(PropertyDraft {
        value: PropertyValue::String("queued".into()),
        submission_state: DraftSubmissionState::ReadyToSubmit,
    });
    let (output, intents) = frame(&context, &controls, true, vec![]);
    text_position(&output, "queued");
    assert!(intents.is_empty());
    assert_eq!(property_state(&controls.properties[0]), "submitted");

    controls.properties[0].draft = None;
    let (output, _) = frame(&context, &controls, true, vec![]);
    text_position(&output, "pending");
    let mut completed = controls.properties[0].in_flight.take().unwrap();
    for (stage, label) in [
        (
            RequestStage::Rejected {
                reason: "owner rejected".into(),
            },
            "rejected",
        ),
        (
            RequestStage::Indeterminate {
                reason: "disconnected".into(),
            },
            "indeterminate",
        ),
        (
            RequestStage::ObservedAfterSubmission {
                matches_requested: false,
            },
            "observed adjusted value",
        ),
    ] {
        completed.stage = stage;
        controls.properties[0].last_result = Some(completed.clone());
        let (output, intents) = frame(&context, &controls, true, vec![]);
        text_position(&output, "observed");
        assert!(intents.is_empty());
        assert_eq!(property_state(&controls.properties[0]), label);
    }
    for observed in [
        ObservedPropertyValue::Unknown,
        ObservedPropertyValue::Unavailable,
    ] {
        controls.properties[0].observed = observed;
        let (output, intents) = frame(&context, &controls, true, vec![]);
        text_position(&output, "default");
        assert!(intents.is_empty());
    }
}

#[test]
fn request_failure_renders_queued_edit_without_changing_observation() {
    for stage in [
        RequestStage::Rejected {
            reason: "owner rejected".into(),
        },
        RequestStage::Indeterminate {
            reason: "reply lost".into(),
        },
    ] {
        let context = egui::Context::default();
        let controls = controls(PropertyShape::String {
            default: "a".into(),
        });
        let mut model = ClientModel::default();
        model.reduce_event(graph(&controls, 1));
        let edit = |value: &str| ClientIntent::UpdatePropertyDraft {
            source: controls.source,
            prop_info_revision: 1,
            base_props_revision: 1,
            key: controls.properties[0].info.key.clone(),
            value: PropertyValue::String(value.into()),
        };
        let requests = model.reduce_intent(edit("ab"));
        let request = requests[0].request_id().unwrap();
        model.reduce_event(AdapterEvent::RequestStage {
            generation: ConnectionGeneration(1),
            request,
            stage: RequestStage::Submitted,
        });
        assert!(model.reduce_intent(edit("abc")).is_empty());
        let unknown = matches!(stage, RequestStage::Indeterminate { .. });
        let follow_up = model.reduce_event(AdapterEvent::RequestStage {
            generation: ConnectionGeneration(1),
            request,
            stage: stage.clone(),
        });
        let pending = &model.snapshot().controls[&controls.source];
        let property = &pending.properties[0];
        assert_eq!(
            property.observed,
            ObservedPropertyValue::Value(PropertyValue::String("a".into()))
        );
        assert_eq!(property.last_result.as_ref().unwrap().stage, stage);
        if unknown {
            assert!(follow_up.is_empty());
            assert!(property.in_flight.is_none());
            assert_eq!(
                property.draft.as_ref().unwrap().submission_state,
                DraftSubmissionState::NeedsValidation
            );
            assert_eq!(property_state(property), "indeterminate");
        } else {
            assert!(
                matches!(&follow_up[..], [AdapterRequest::SetProperty { value: PropertyValue::String(value), .. }] if value == "abc")
            );
            assert!(property.draft.is_none());
            assert_eq!(property_state(property), "requested");
        }
        let (output, intents) = frame(&context, pending, true, vec![]);
        text_position(&output, "abc");
        assert!(intents.is_empty());
    }
}

#[test]
fn display_metadata_is_optional_and_target_neutral() {
    let mut controls = enumeration();
    let info = &mut controls.properties[0].info;
    assert_eq!(property_display_name(info), "TriggerMode");
    info.display_name = Some("Trigger mode".into());
    assert_eq!(property_display_name(info), "Trigger mode");
    info.display_name = None;
    assert_eq!(property_display_name(info), "genicam.TriggerMode");
}

#[test]
fn generic_editor_preserves_names_without_display_metadata() {
    let context = egui::Context::default();
    let mut controls = controls(PropertyShape::Boolean { default: false });
    controls.properties[0].info.name = "genicam.Width".into();
    let (output, intents) = frame(&context, &controls, false, vec![]);
    text_position(&output, "genicam.Width");
    assert!(intents.is_empty());
}

#[test]
fn boolean_momentary_commands_submit_true() {
    assert_eq!(
        command_value(&PropertyShape::Boolean { default: false }),
        PropertyValue::Boolean(true)
    );
}

#[test]
fn momentary_command_reports_the_submission_boundary() {
    let mut controls = controls(PropertyShape::Boolean { default: false });
    let request = request(&controls, PropertyValue::Boolean(true));
    controls.properties[0].info.role = PropertyRole::MomentaryCommand;
    controls.properties[0].last_result = Some(request);
    assert_eq!(property_state(&controls.properties[0]), "submitted");
}

#[test]
fn search_matches_display_labels_and_exact_advertised_names() {
    let mut controls = enumeration();
    controls.properties[0].info.display_name = Some("Trigger mode".into());
    controls.properties[0].info.description = Some("Select external triggering".into());
    controls.properties[0].info.group =
        Some(vec!["AcquisitionControl".into(), "TriggerControl".into()]);
    for search in [
        "trigger mode",
        "genicam.trigger",
        "external",
        "acquisitioncontrol/triggercontrol",
    ] {
        let tree = property_tree(&controls, PropertyVisibility::Beginner, search);
        assert_eq!(
            tree.children["AcquisitionControl"].children["TriggerControl"].entries,
            vec![0],
            "search {search}"
        );
    }
    assert!(
        property_tree(&controls, PropertyVisibility::Guru, "exposure")
            .children
            .is_empty()
    );
    assert_eq!(
        controls.properties[0].info.key,
        PropertyKey::Name("genicam.TriggerMode".into())
    );
}

#[test]
fn visibility_filters_nested_properties_even_when_search_matches() {
    let mut controls = enumeration();
    let property = controls.properties[0].clone();
    controls.properties = [
        None,
        Some(PropertyVisibility::Expert),
        Some(PropertyVisibility::Guru),
        Some(PropertyVisibility::Invisible),
    ]
    .into_iter()
    .map(|visibility| {
        let mut property = property.clone();
        property.info.visibility = visibility;
        property.info.group = Some(vec!["AcquisitionControl".into(), "TriggerControl".into()]);
        property
    })
    .collect();
    for (visibility, indices) in [
        (PropertyVisibility::Beginner, vec![0]),
        (PropertyVisibility::Expert, vec![0, 1]),
        (PropertyVisibility::Guru, vec![0, 1, 2]),
    ] {
        let tree = property_tree(&controls, visibility, "trigger");
        assert_eq!(
            tree.children["AcquisitionControl"].children["TriggerControl"].entries,
            indices
        );
    }
}

#[test]
fn momentary_commands_require_writability_and_engineering_opt_in() {
    for (writable, access) in [(true, false), (false, true), (true, true)] {
        let context = egui::Context::default();
        let mut controls = controls(PropertyShape::Boolean { default: false });
        let info = &mut controls.properties[0].info;
        info.key = PropertyKey::Name("genicam-command.Reset".into());
        info.name = "genicam-command.Reset".into();
        info.display_name = Some("Reset".into());
        info.role = PropertyRole::MomentaryCommand;
        info.writable = writable;
        frame(&context, &controls, access, vec![]);
        let (output, _) = frame(&context, &controls, access, vec![]);
        text_position(&output, "Reset");
        let (_, intents) = frame(
            &context,
            &controls,
            access,
            click(text_position(&output, "Submit")),
        );
        if writable && access {
            assert!(matches!(&intents[..], [ClientIntent::UpdatePropertyDraft {
                key: PropertyKey::Name(key), value: PropertyValue::Boolean(true), ..
            }] if key == "genicam-command.Reset"));
        } else {
            assert!(intents.is_empty());
        }
        assert_eq!(
            controls.properties[0].observed,
            ObservedPropertyValue::Value(PropertyValue::Boolean(false))
        );
    }
}

fn surface_frame(
    context: &egui::Context,
    events: Vec<egui::Event>,
    mut show: impl FnMut(&mut egui::Ui, &mut Vec<ClientIntent>),
) -> (egui::FullOutput, Vec<ClientIntent>) {
    let mut intents = Vec::new();
    let output = context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100.0, 1200.0),
            )),
            events,
            ..Default::default()
        },
        |ui| show(ui, &mut intents),
    );
    (output, intents)
}

#[test]
fn property_labels_share_settings_left_alignment() {
    let mut controls = controls(PropertyShape::String {
        default: "1".into(),
    });
    let property = controls.properties[0].clone();
    controls.properties = ["Gain", "Gamma", "DeviceFirmwareVersion", "ExposureTime"]
        .into_iter()
        .map(|name| {
            let mut property = property.clone();
            property.info.name = name.into();
            property.info.key = PropertyKey::Name(name.into());
            property
        })
        .collect();
    for font_scale in [1.0, 1.4] {
        let context = egui::Context::default();
        context.global_style_mut(|style| {
            for font in style.text_styles.values_mut() {
                font.size *= font_scale;
            }
        });
        for width in [240.0, 320.0, 700.0, 320.0] {
            for _ in 0..2 {
                let mut intents = Vec::new();
                let mut expected_width = 0.0;
                let output = context.run_test_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 400.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        ui.indent("category", |ui| {
                            expected_width = crate::view_panel::layout::settings_label_width(
                                ui.available_width(),
                            );
                            show_settings_grid(ui, "label-alignment", |ui| {
                                ui.label("Reference");
                                ui.label("Value");
                                ui.end_row();
                                for property in &controls.properties {
                                    show_entry(
                                        ui,
                                        &controls,
                                        property,
                                        expected_width,
                                        PropertyTreeOptions {
                                            searching: false,
                                            flatten_controls: false,
                                            show_tooltips: false,
                                            direct_engineering_access: false,
                                        },
                                        &mut intents,
                                        &mut PropertyEdits::default(),
                                    );
                                }
                            });
                        });
                    },
                );
                let left = |label: &str| {
                    output
                        .shapes
                        .iter()
                        .find_map(|shape| match &shape.shape {
                            egui::Shape::Text(text) if text.galley.text() == label => {
                                Some(text.pos.x)
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("missing label: {label}"))
                };
                for property in &controls.properties {
                    assert!(
                        (left(&property.info.name) - left("Reference")).abs() < 1.0,
                        "{} is centered at width {width}, scale {font_scale}",
                        property.info.name,
                    );
                }
                for shape in &output.shapes {
                    if let egui::Shape::Text(text) = &shape.shape
                        && controls
                            .properties
                            .iter()
                            .any(|p| p.info.name == text.galley.text())
                    {
                        assert!(
                            text.galley.size().x <= expected_width + 1.0,
                            "label width {} exceeds expected {} at width {width}, scale {font_scale}",
                            text.galley.size().x,
                            expected_width
                        );
                    }
                }
                assert!(intents.is_empty());
            }
        }
    }
}

#[test]
fn nested_categories_keep_enumeration_menus_and_keys_independent() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut controls = enumeration();
    controls.properties[0].info.group = Some(vec!["Camera A".into(), "AcquisitionControl".into()]);
    let mut second = controls.properties[0].clone();
    second.info.key = PropertyKey::Name("genicam.TriggerSource".into());
    second.info.name = "genicam.TriggerSource".into();
    second.info.display_name = Some("TriggerSource".into());
    second.info.group = Some(vec!["Camera B".into(), "AcquisitionControl".into()]);
    second.observed = ObservedPropertyValue::Value(PropertyValue::Enumeration(103));
    controls.properties.push(second);
    let mut editor = PropertyEditor {
        search: "trigger".into(),
        ..Default::default()
    };
    let mut render = |events| {
        surface_frame(&context, events, |ui, intents| {
            editor.show(ui, "test", Some(&controls), false, true, intents)
        })
    };
    render(vec![]);
    let (output, _) = render(vec![]);
    text_position(&output, "TriggerMode");
    text_position(&output, "TriggerSource");
    render(click(text_position(&output, "One hundred three")));
    let (menu, _) = render(vec![]);
    let (_, intents) = render(click(text_position(&menu, "Forty two")));
    assert!(matches!(&intents[..], [ClientIntent::UpdatePropertyDraft {
        key: PropertyKey::Name(key), value: PropertyValue::Enumeration(42), ..
    }] if key == "genicam.TriggerSource"));
}

#[test]
fn video_and_graph_surfaces_reuse_generic_controls_in_settings_and_combined_views() {
    use crate::graph_panel::GraphPanel;
    use crate::operator_view::{OperatorViewSpec, SourceBinding, VideoSourceView};
    use crate::view_panel::{PanelContent, ViewPanel, ViewPanelOptions};

    for content in [PanelContent::Settings, PanelContent::Combined] {
        for video in [false, true] {
            let controls = enumeration();
            let snapshot = ClientSnapshot {
                connection_generation: Some(controls.source.connection_generation),
                connection_status: ConnectionStatus::Connected,
                nodes: vec![NodeSnapshot {
                    identity: Some(controls.source),
                    name: "source".into(),
                    media_name: "raw-pixels".into(),
                    media_class: "Video/Source".into(),
                    has_controls: true,
                    ..Default::default()
                }],
                controls: BTreeMap::from([(controls.source, controls.clone())]),
                ..Default::default()
            };
            let mut video_panel = ViewPanel::new(OperatorViewSpec::VideoSource(VideoSourceView {
                id: "video".into(),
                title: "Video".into(),
                group: None,
                overlay: None,
                source: SourceBinding {
                    optical_classification: None,
                    trigger_state: None,
                    node_name: "source".into(),
                    media_name: "raw-pixels".into(),
                },
                egui: None,
                ratatui: None,
            }));
            video_panel.update(&snapshot);
            let mut graph_panel = GraphPanel::default();
            let context = egui::Context::default();
            context.global_style_mut(|style| style.animation_time = 0.0);
            let mut render = |access, events| {
                surface_frame(&context, events, |ui, intents| {
                    let options = ViewPanelOptions {
                        content,
                        show_tooltips: false,
                        direct_engineering_access: access,
                    };
                    if video {
                        video_panel.show_content(ui, &snapshot, options, intents);
                    } else {
                        graph_panel.show_content(ui, &snapshot, options, intents);
                    }
                })
            };
            render(false, vec![]);
            let (mut output, _) = render(false, vec![]);
            if !video {
                render(false, click(text_position(&output, "Advanced")));
                (output, _) = render(false, vec![]);
            }
            render(false, click(text_position(&output, "General")));
            let (output, _) = render(false, vec![]);
            text_position(&output, "TriggerMode");
            let (_, intents) = render(false, click(text_position(&output, "Minus nine")));
            assert!(intents.is_empty());
            assert!(!egui::Popup::is_any_open(&context));
            render(true, vec![]);
            let (output, _) = render(true, vec![]);
            render(true, click(text_position(&output, "Minus nine")));
            assert!(
                egui::Popup::is_any_open(&context),
                "video {video}, content {content:?}"
            );
            let (menu, _) = render(true, vec![]);
            let (_, intents) = render(true, click(text_position(&menu, "Forty two")));
            assert!(
                matches!(&intents[..], [ClientIntent::UpdatePropertyDraft {
                source, key: PropertyKey::Name(key), value: PropertyValue::Enumeration(42), ..
            }] if *source == controls.source && key == "genicam.TriggerMode"),
                "video {video}, content {content:?}: {intents:?}"
            );
        }
    }
}

#[test]
fn visibility_selector_requires_advertised_visibility_metadata() {
    for advertised in [false, true] {
        let context = egui::Context::default();
        let mut source = controls(PropertyShape::Boolean { default: false });
        source.properties[0].info.visibility = advertised.then_some(PropertyVisibility::Beginner);
        let output = context.run_test_ui(Default::default(), |ui| {
            PropertyEditor::default().show(
                ui,
                "generic",
                Some(&source),
                false,
                false,
                &mut Vec::new(),
            );
        });
        assert_eq!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Visibility")), advertised);
    }
}

#[test]
fn read_only_boolean_status_uses_observed_text_and_never_submits() {
    for (observed, expected) in [
        (
            ObservedPropertyValue::Value(PropertyValue::Boolean(true)),
            "True",
        ),
        (
            ObservedPropertyValue::Value(PropertyValue::Boolean(false)),
            "False",
        ),
        (ObservedPropertyValue::Unknown, "—"),
        (ObservedPropertyValue::Unavailable, "—"),
    ] {
        let mut controls = controls(PropertyShape::Boolean { default: true });
        controls.properties[0].info.writable = false;
        controls.properties[0].observed = observed;
        for access in [false, true] {
            let context = egui::Context::default();
            let (output, intents) = frame(&context, &controls, access, Vec::new());
            assert!(intents.is_empty());
            let position = text_position(&output, expected);
            if expected == "—" {
                text_position(&output, property_state(&controls.properties[0]));
            }
            let (_, intents) = frame(&context, &controls, access, click(position));
            assert!(intents.is_empty());
        }
    }
}

#[test]
fn property_tooltips_retain_the_wire_name_and_description() {
    let mut controls = enumeration();
    let info = &mut controls.properties[0].info;
    info.name = "correction:gain".into();
    info.display_name = Some("gain".into());
    info.description = Some("Correction gain".into());
    assert_eq!(property_tooltip(info), "correction:gain\n\nCorrection gain");
    info.description = None;
    assert_eq!(property_tooltip(info), "correction:gain");
    info.description = Some(info.name.clone());
    assert_eq!(property_tooltip(info), "correction:gain");
    info.writable = false;
    assert_eq!(
        property_tooltip(info),
        "correction:gain\n\nRead-only in this view."
    );
}

#[test]
fn rtc_settings_flatten_controls_but_keep_owner_status_collapsed() {
    let mut controls = controls(PropertyShape::Boolean { default: false });
    controls.properties[0].info.name = "Gain".into();
    controls.properties[0].info.group = Some(vec!["Loop".into(), "Controls".into()]);
    let mut status = controls.properties[0].clone();
    status.info.name = "Active generation".into();
    status.info.key = PropertyKey::Name("active".into());
    status.info.group = Some(vec!["Loop".into(), "Status".into()]);
    status.info.writable = false;
    controls.properties.push(status);
    let tree = property_tree(&controls, PropertyVisibility::Beginner, "");
    let loop_tree = &tree.children["Loop"];
    for flatten_controls in [false, true] {
        let context = egui::Context::default();
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            show_tree(
                ui,
                loop_tree,
                &controls,
                "Loop",
                PropertyTreeOptions {
                    searching: false,
                    flatten_controls,
                    show_tooltips: false,
                    direct_engineering_access: true,
                },
                &mut Vec::new(),
                &mut PropertyEdits::default(),
            );
        });
        let texts: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        assert_eq!(texts.contains(&"Controls"), !flatten_controls);
        assert_eq!(texts.contains(&"Gain"), flatten_controls);
        assert!(texts.contains(&"Status"));
        assert!(!texts.contains(&"Active generation"));
    }
    assert_eq!(
        controls.properties[0].info.group.as_deref(),
        Some(["Loop".to_owned(), "Controls".to_owned()].as_slice())
    );
    assert_eq!(
        controls.properties[1].info.group.as_deref(),
        Some(["Loop".to_owned(), "Status".to_owned()].as_slice())
    );
}

#[test]
fn float_editor_preserves_visible_precision_and_underlying_value() {
    use crate::client::{FloatConstraint, FloatStorage};
    for (storage, value, expected) in [
        (FloatStorage::Float, f64::from(-0.297_f32), "-0.297"),
        (
            FloatStorage::Double,
            -0.297_123_456_789_f64,
            "-0.297123456789",
        ),
    ] {
        let controls = controls(PropertyShape::Float {
            storage,
            constraint: FloatConstraint {
                default: value,
                minimum: None,
                maximum: None,
                step: None,
            },
        });
        let mut draft = PropertyValue::Float(value);
        let before = draft.clone();
        let paint = egui::Context::default().run_test_ui(egui::RawInput::default(), |ui| {
            edit_value(ui, &controls.properties[0].info, &mut draft);
        });
        assert!(paint.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == expected)), "display must retain {expected}");
        assert_eq!(draft, before);
    }
}

#[test]
fn panel_settings_search_reuses_the_advertised_property_editor() {
    let mut controls = enumeration();
    controls.properties[0].info.display_name = Some("Trigger mode".into());
    let mut other = controls.properties[0].clone();
    other.info.name = "ExposureTime".into();
    other.info.key = PropertyKey::Name(other.info.name.clone());
    other.info.display_name = Some("Exposure time".into());
    controls.properties.push(other);

    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut editor = PropertyEditor::default();
    let mut intents = Vec::new();
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        let id = ui.make_persistent_id(("settings-search", "camera"));
        ui.data_mut(|data| data.insert_temp(id, "trigger mode".to_owned()));
        settings_search::show(ui, "camera", |ui| {
            assert!(editor.matches_settings(ui, Some(&controls)));
            editor.show(ui, "camera", Some(&controls), false, true, &mut intents);
        });
    });
    let shows = |label| {
        output.shapes.iter().any(
            |shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label),
        )
    };
    assert!(shows("Trigger mode"));
    assert!(!shows("Exposure time"));
    assert!(!shows("Search properties"));
    assert!(intents.is_empty());
}
