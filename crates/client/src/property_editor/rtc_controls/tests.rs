use std::collections::BTreeMap;

use super::*;
use crate::client::{
    ConnectionGeneration, IntegerConstraint, IntegerStorage, NodeIdentity, NodeSnapshot,
    ObservedPropertyValue, PropInfoSnapshot, PropertyRole, PropertyShape, PropertySnapshot,
    PropertyValue,
};
use crate::rtc::{RtcLastOutcome, RtcScalar, RtcState};
use crate::test_ui::HeadlessContext as _;

fn fixture() -> (SourceControlSnapshot, RtcSnapshot, RtcPropertyEditor) {
    let controls = SourceControlSnapshot {
        source: NodeIdentity::with_object_serial(ConnectionGeneration(1), 42, Some(99)),
        prop_info_revision: 3,
        props_revision: 5,
        diagnostic: None,
        properties: [("loop:count", "Count", 10), ("loop:limit", "Limit", 20)]
            .into_iter()
            .map(|(name, label, value)| PropertySnapshot {
                info: PropInfoSnapshot {
                    key: PropertyKey::Name(name.into()),
                    name: name.into(),
                    display_name: Some(label.into()),
                    description: Some("Publisher description".into()),
                    group: None,
                    visibility: None,
                    shape: PropertyShape::Integer {
                        storage: IntegerStorage::Int,
                        constraint: IntegerConstraint {
                            default: value,
                            minimum: Some(0),
                            maximum: Some(100),
                            step: None,
                        },
                    },
                    writable: true,
                    role: PropertyRole::Value,
                },
                observed: ObservedPropertyValue::Value(PropertyValue::Integer(value)),
                draft: None,
                in_flight: None,
                last_result: None,
            })
            .collect(),
    };
    let rtc = RtcSnapshot {
        connected: true,
        generation: 7,
        session_id: Some("session-a".into()),
        fresh_status: true,
        state: Some(RtcState::Running),
        properties: BTreeMap::from([(
            "processing".into(),
            BTreeMap::from([
                ("loop:count".into(), RtcScalar::Int(10)),
                ("loop:limit".into(), RtcScalar::Int(20)),
            ]),
        )]),
        ..RtcSnapshot::default()
    };
    let client = ClientSnapshot {
        nodes: vec![NodeSnapshot {
            identity: Some(controls.source),
            name: "processing".into(),
            has_controls: true,
            ..Default::default()
        }],
        controls: BTreeMap::from([(controls.source, controls.clone())]),
        ..Default::default()
    };
    let mut editor = RtcPropertyEditor::default();
    editor.update(&client, &rtc, &["processing".into()], true);
    (controls, rtc, editor)
}

fn input(events: Vec<egui::Event>) -> egui::RawInput {
    let focused = events
        .iter()
        .rev()
        .find_map(|event| match event {
            egui::Event::WindowFocused(focused) => Some(*focused),
            _ => None,
        })
        .unwrap_or(true);
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 700.0),
        )),
        events,
        focused,
        ..Default::default()
    }
}

fn single_frame(
    context: &egui::Context,
    editor: &mut RtcPropertyEditor,
    widgets: &mut PropertyEditor,
    controls: &SourceControlSnapshot,
    rtc: &RtcSnapshot,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, Vec<RtcPanelAction>) {
    let mut actions = Vec::new();
    let output = context.run_test_ui(input(events), |ui| {
        editor.show_single(
            ui,
            widgets,
            Some(controls),
            true,
            "processing",
            RtcPropertySession {
                snapshot: rtc,
                matches: true,
                actions: &mut actions,
            },
        );
    });
    (output, actions)
}

fn settings_frame(
    context: &egui::Context,
    editor: &mut RtcPropertyEditor,
    widgets: &mut PropertyEditor,
    rtc: &RtcSnapshot,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, Vec<RtcPanelAction>) {
    let mut actions = Vec::new();
    let output = context.run_test_ui(input(events), |ui| {
        editor.show_settings(
            ui,
            widgets,
            RtcPropertySession {
                snapshot: rtc,
                matches: true,
                actions: &mut actions,
            },
        );
    });
    (output, actions)
}

fn transaction_frame(
    context: &egui::Context,
    editor: &mut RtcPropertyEditor,
    rtc: &RtcSnapshot,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, Vec<RtcPanelAction>) {
    transaction_frame_at_width(context, editor, rtc, 900.0, events)
}

fn transaction_frame_at_width(
    context: &egui::Context,
    editor: &mut RtcPropertyEditor,
    rtc: &RtcSnapshot,
    width: f32,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, Vec<RtcPanelAction>) {
    let mut actions = Vec::new();
    let mut input = input(events);
    input.screen_rect.as_mut().unwrap().max.x = width;
    let output = context.run_test_ui(input, |ui| {
        editor.show_transaction(ui, rtc, &mut actions);
    });
    (output, actions)
}

fn text_position(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
    fn visit(shape: &egui::Shape, label: &str, positions: &mut Vec<egui::Pos2>) {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                positions.push(text.pos + text.galley.rect.center().to_vec2());
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    visit(shape, label, positions);
                }
            }
            _ => {}
        }
    }
    let mut positions = Vec::new();
    for shape in &output.shapes {
        visit(&shape.shape, label, &mut positions);
    }
    // Proposed values are rightmost in the table and below observations when stacked.
    positions
        .into_iter()
        .max_by(|left, right| left.x.total_cmp(&right.x).then(left.y.total_cmp(&right.y)))
        .unwrap_or_else(|| panic!("missing rendered text: {label}"))
}

fn pointer(position: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: position,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

fn click(position: egui::Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(position),
        pointer(position, true),
        pointer(position, false),
    ]
}

fn assert_command(actions: &[RtcPanelAction], key: &str, value: i64) {
    let [RtcPanelAction::Command(command)] = actions else {
        panic!("expected exactly one RTC command");
    };
    assert_eq!(
        command,
        &RtcCommand::PropertiesSet {
            guard: None,
            graph: "processing".into(),
            values: BTreeMap::from([(key.into(), RtcScalar::Int(i32::try_from(value).unwrap()))]),
        }
    );
}

#[test]
fn rendering_both_editors_never_submits_a_property() {
    let (controls, rtc, mut editor) = fixture();
    let context = egui::Context::default();
    let mut widgets = PropertyEditor {
        search: "loop:".into(),
        ..Default::default()
    };
    for _ in 0..3 {
        let (_, actions) =
            single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![]);
        assert!(actions.is_empty());
    }
    let context = egui::Context::default();
    for _ in 0..3 {
        let (_, actions) = transaction_frame(&context, &mut editor, &rtc, vec![]);
        assert!(actions.is_empty());
    }
    assert!(!editor.single.as_ref().unwrap().drafts.has_drafts());
    assert!(!editor.transaction.as_ref().unwrap().drafts.has_drafts());
}

#[test]
fn settings_drag_stages_locally_and_sends_exact_owner_command_only_on_release() {
    let (_, rtc, mut editor) = fixture();
    let context = egui::Context::default();
    let mut widgets = PropertyEditor {
        search: "loop:".into(),
        ..Default::default()
    };
    settings_frame(&context, &mut editor, &mut widgets, &rtc, vec![]);
    let (output, _) = settings_frame(&context, &mut editor, &mut widgets, &rtc, vec![]);
    let start = text_position(&output, "10");
    let (_, actions) = settings_frame(
        &context,
        &mut editor,
        &mut widgets,
        &rtc,
        vec![egui::Event::PointerMoved(start), pointer(start, true)],
    );
    assert!(actions.is_empty());
    for distance in [15.0, 25.0] {
        let (_, actions) = settings_frame(
            &context,
            &mut editor,
            &mut widgets,
            &rtc,
            vec![egui::Event::PointerMoved(start + egui::vec2(distance, 0.0))],
        );
        assert!(actions.is_empty());
    }
    let (_, _, PropertyValue::Integer(value)) = editor
        .single
        .as_ref()
        .unwrap()
        .drafts
        .changes()
        .next()
        .unwrap()
    else {
        panic!("expected a local integer draft during drag");
    };
    let expected = *value;
    assert_ne!(expected, 10);
    let end = start + egui::vec2(25.0, 0.0);
    let (_, actions) = settings_frame(
        &context,
        &mut editor,
        &mut widgets,
        &rtc,
        vec![pointer(end, false)],
    );
    assert_command(&actions, "loop:count", expected);
    assert!(!editor.single.as_ref().unwrap().drafts.has_drafts());
    for _ in 0..2 {
        assert!(
            settings_frame(&context, &mut editor, &mut widgets, &rtc, vec![])
                .1
                .is_empty()
        );
    }
}

fn background_read(rtc: &mut RtcSnapshot) {
    rtc.pending_observation = true;
    rtc.pending = Some(crate::rtc::RtcRequest {
        id: "background-read".into(),
        generation: rtc.generation,
        session_id: rtc.session_id.clone(),
        command: RtcCommand::Properties {
            graph: "processing".into(),
        },
    });
}

fn completed_drag_during_read(
    context: &egui::Context,
    editor: &mut RtcPropertyEditor,
    widgets: &mut PropertyEditor,
    controls: &SourceControlSnapshot,
    rtc: &RtcSnapshot,
) -> i64 {
    single_frame(context, editor, widgets, controls, rtc, vec![]);
    let (paint, _) = single_frame(context, editor, widgets, controls, rtc, vec![]);
    let start = text_position(&paint, "10");
    let end = start + egui::vec2(25.0, 0.0);
    for events in [
        vec![egui::Event::PointerMoved(start), pointer(start, true)],
        vec![egui::Event::PointerMoved(end)],
        vec![pointer(end, false)],
    ] {
        assert!(
            single_frame(context, editor, widgets, controls, rtc, events)
                .1
                .is_empty()
        );
    }
    let target = editor.single.as_ref().unwrap();
    assert_eq!(
        target.completed.len(),
        1,
        "finished intent must survive the read"
    );
    let (_, _, PropertyValue::Integer(value)) = target.drafts.changes().next().unwrap() else {
        panic!("expected an integer edit");
    };
    assert_ne!(*value, 10);
    *value
}

#[test]
fn routine_scalar_reads_preserve_widget_paint_and_geometry() {
    let (controls, mut rtc, mut editor) = fixture();
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut widgets = PropertyEditor {
        search: "loop:".into(),
        ..Default::default()
    };
    for _ in 0..3 {
        single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![]);
    }
    let (idle, _) = single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![]);
    background_read(&mut rtc);
    let (reading, actions) =
        single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![]);
    assert!(actions.is_empty());
    // These are the actual egui paint shapes: positions, widget frames and colors.
    assert_eq!(reading.shapes, idle.shapes);
    rtc.pending_observation = false;
    let (explicit_read, actions) =
        single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![]);
    assert!(actions.is_empty());
    assert_ne!(
        explicit_read.shapes, idle.shapes,
        "explicit requests still disable editing"
    );
    rtc.pending = None;
    rtc.pending_observation = false;
    let (after, actions) =
        single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![]);
    assert!(actions.is_empty());
    assert_eq!(after.shapes, idle.shapes);
}

#[test]
fn scalar_completion_during_read_submits_once_after_unchanged_observation() {
    let (controls, mut rtc, mut editor) = fixture();
    background_read(&mut rtc);
    let context = egui::Context::default();
    let mut widgets = PropertyEditor {
        search: "loop:".into(),
        ..Default::default()
    };
    let value = completed_drag_during_read(&context, &mut editor, &mut widgets, &controls, &rtc);
    assert!(
        single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![])
            .1
            .is_empty()
    );
    rtc.pending = None;
    rtc.pending_observation = false;
    let (_, actions) = single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![]);
    assert_command(&actions, "loop:count", value);
    assert!(!editor.single.as_ref().unwrap().drafts.has_drafts());
    assert!(
        single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![])
            .1
            .is_empty()
    );
}

#[test]
fn deferred_scalar_completion_cancels_on_conflict_or_binding_loss() {
    for change in 0..7 {
        let (mut controls, mut rtc, mut editor) = fixture();
        background_read(&mut rtc);
        let context = egui::Context::default();
        let mut widgets = PropertyEditor {
            search: "loop:".into(),
            ..Default::default()
        };
        completed_drag_during_read(&context, &mut editor, &mut widgets, &controls, &rtc);
        rtc.pending = None;
        rtc.pending_observation = false;
        match change {
            0 => {
                rtc.properties
                    .get_mut("processing")
                    .unwrap()
                    .insert("loop:count".into(), RtcScalar::Int(11));
            }
            1 => rtc.generation += 1,
            2 => rtc.session_id = Some("replacement-session".into()),
            3 => controls.prop_info_revision += 1,
            4 => controls.source.object_serial = Some(100),
            5 => rtc.fresh_status = false,
            6 => rtc.connected = false,
            _ => unreachable!(),
        }
        assert!(
            single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![])
                .1
                .is_empty(),
            "change {change}"
        );
        assert!(editor.single.as_ref().unwrap().completed.is_empty());
        // Recovering availability or the old owner value cannot replay the intent.
        rtc.connected = true;
        rtc.fresh_status = true;
        rtc.properties
            .get_mut("processing")
            .unwrap()
            .insert("loop:count".into(), RtcScalar::Int(10));
        assert!(
            single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![])
                .1
                .is_empty()
        );
    }
}

#[test]
fn deferred_scalar_completion_cancels_when_hidden_unfocused_or_superseded() {
    for change in 0..6 {
        let (controls, mut rtc, mut editor) = fixture();
        background_read(&mut rtc);
        let context = egui::Context::default();
        let mut widgets = PropertyEditor {
            search: "loop:".into(),
            ..Default::default()
        };
        let value =
            completed_drag_during_read(&context, &mut editor, &mut widgets, &controls, &rtc);
        let mut events = Vec::new();
        match change {
            0 => widgets.search = "loop:limit".into(),
            1 => {
                // Finish a whole hidden frame before reopening the surface.
                context.run_test_ui(input(vec![]), |_| {});
                editor.finish_frame(context.cumulative_frame_nr().saturating_sub(1));
                assert!(editor.single.is_none());
            }
            2 => events.push(egui::Event::WindowFocused(false)),
            3 => editor.set_submission_busy(true),
            4 => {
                rtc.pending_observation = false;
            }
            5 => {
                let (paint, _) =
                    single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![]);
                let position = text_position(&paint, &value.to_string());
                // Starting another drag cancels the old finished value even before movement.
                events = vec![egui::Event::PointerMoved(position), pointer(position, true)];
            }
            _ => unreachable!(),
        }
        assert!(
            single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, events)
                .1
                .is_empty()
        );
        assert!(
            editor.single.as_ref().unwrap().completed.is_empty(),
            "change {change}"
        );
        widgets.search = "loop:".into();
        editor.set_submission_busy(false);
        rtc.pending = None;
        rtc.pending_observation = false;
        assert!(
            single_frame(
                &context,
                &mut editor,
                &mut widgets,
                &controls,
                &rtc,
                vec![egui::Event::WindowFocused(true)]
            )
            .1
            .is_empty(),
            "change {change}"
        );
    }
}

#[test]
fn transaction_edits_wait_for_submit_and_are_separate_from_settings_edits() {
    let (controls, rtc, mut editor) = fixture();
    let transaction_context = egui::Context::default();
    transaction_frame(&transaction_context, &mut editor, &rtc, vec![]);
    transaction_frame(&transaction_context, &mut editor, &rtc, vec![]);
    let (output, _) = transaction_frame(&transaction_context, &mut editor, &rtc, vec![]);
    transaction_frame(
        &transaction_context,
        &mut editor,
        &rtc,
        click(text_position(&output, "Select target")),
    );
    let (output, _) = transaction_frame(&transaction_context, &mut editor, &rtc, vec![]);
    transaction_frame(
        &transaction_context,
        &mut editor,
        &rtc,
        click(text_position(&output, "Limit")),
    );
    let (output, actions) = transaction_frame(&transaction_context, &mut editor, &rtc, vec![]);
    assert!(actions.is_empty());
    assert!(!editor.transaction.as_ref().unwrap().drafts.has_drafts());
    let start = text_position(&output, "20");
    assert!(
        transaction_frame(
            &transaction_context,
            &mut editor,
            &rtc,
            vec![egui::Event::PointerMoved(start), pointer(start, true)],
        )
        .1
        .is_empty()
    );
    for distance in [15.0, 25.0] {
        assert!(
            transaction_frame(
                &transaction_context,
                &mut editor,
                &rtc,
                vec![egui::Event::PointerMoved(start + egui::vec2(distance, 0.0))],
            )
            .1
            .is_empty()
        );
    }
    assert!(
        transaction_frame(
            &transaction_context,
            &mut editor,
            &rtc,
            vec![pointer(start + egui::vec2(25.0, 0.0), false)],
        )
        .1
        .is_empty()
    );
    let Some(Proposal::Scalar {
        value: PropertyValue::Integer(value),
        ..
    }) = &editor.composer
    else {
        panic!("expected an entered integer proposal");
    };
    let expected_transaction = *value;
    assert_ne!(expected_transaction, 20);
    assert!(!editor.transaction.as_ref().unwrap().drafts.has_drafts());
    let (output, _) = transaction_frame(&transaction_context, &mut editor, &rtc, vec![]);
    let (_, actions) = transaction_frame(
        &transaction_context,
        &mut editor,
        &rtc,
        click(text_position(&output, "+ Add")),
    );
    assert!(actions.is_empty());
    assert!(editor.composer.is_none());
    let (_, _, staged) = editor
        .transaction
        .as_ref()
        .unwrap()
        .drafts
        .changes()
        .next()
        .unwrap();
    assert_eq!(staged, &PropertyValue::Integer(expected_transaction));

    let context = egui::Context::default();
    let mut widgets = PropertyEditor {
        search: "loop:".into(),
        ..Default::default()
    };
    single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![]);
    let (output, _) = single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![]);
    let start = text_position(&output, "10");
    single_frame(
        &context,
        &mut editor,
        &mut widgets,
        &controls,
        &rtc,
        vec![egui::Event::PointerMoved(start), pointer(start, true)],
    );
    for distance in [15.0, 25.0] {
        assert!(
            single_frame(
                &context,
                &mut editor,
                &mut widgets,
                &controls,
                &rtc,
                vec![egui::Event::PointerMoved(start + egui::vec2(distance, 0.0))],
            )
            .1
            .is_empty()
        );
    }
    let (_, _, PropertyValue::Integer(value)) = editor
        .single
        .as_ref()
        .unwrap()
        .drafts
        .changes()
        .next()
        .unwrap()
    else {
        panic!("expected a separate Settings draft");
    };
    let expected_single = *value;
    let (_, actions) = single_frame(
        &context,
        &mut editor,
        &mut widgets,
        &controls,
        &rtc,
        vec![pointer(start + egui::vec2(25.0, 0.0), false)],
    );
    assert_command(&actions, "loop:count", expected_single);
    assert_eq!(
        editor
            .transaction
            .as_ref()
            .unwrap()
            .drafts
            .changes()
            .count(),
        1
    );
    assert!(!editor.single.as_ref().unwrap().drafts.has_drafts());

    let (output, actions) = transaction_frame(&transaction_context, &mut editor, &rtc, vec![]);
    assert!(actions.is_empty());
    let (_, actions) = transaction_frame(
        &transaction_context,
        &mut editor,
        &rtc,
        click(text_position(&output, "Submit transaction")),
    );
    assert_command(&actions, "loop:limit", expected_transaction);
    assert!(!editor.transaction.as_ref().unwrap().drafts.has_drafts());
    assert!(
        transaction_frame(&transaction_context, &mut editor, &rtc, vec![])
            .1
            .is_empty()
    );
}

struct GraphFixture {
    context: egui::Context,
    graph: crate::graph_panel::GraphPanel,
    rtc_panel: crate::view_panel::RtcGraphControlsPanel,
    client: ClientSnapshot,
    rtc: RtcSnapshot,
    graphs: Vec<String>,
}

impl GraphFixture {
    fn new(managed: bool) -> Self {
        let (mut controls, mut rtc, _) = fixture();
        controls.properties.truncate(1);
        let property = &mut controls.properties[0];
        property.info.key = PropertyKey::Name("loop:enabled".into());
        property.info.name = "loop:enabled".into();
        property.info.display_name = Some("Enabled".into());
        property.info.group = Some(vec!["General".into()]);
        property.info.shape = PropertyShape::Boolean { default: false };
        property.observed = ObservedPropertyValue::Value(PropertyValue::Boolean(false));
        rtc.properties.insert(
            "processing".into(),
            BTreeMap::from([("loop:enabled".into(), RtcScalar::Bool(false))]),
        );
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        Self {
            context,
            graph: crate::graph_panel::GraphPanel::default(),
            rtc_panel: crate::view_panel::RtcGraphControlsPanel::default(),
            client: ClientSnapshot {
                connection_generation: Some(controls.source.connection_generation),
                connection_status: crate::client::ConnectionStatus::Connected,
                nodes: vec![NodeSnapshot {
                    identity: Some(controls.source),
                    name: "processing".into(),
                    media_class: "Stream/Output/Application".into(),
                    has_controls: true,
                    ..Default::default()
                }],
                controls: BTreeMap::from([(controls.source, controls)]),
                ..Default::default()
            },
            rtc,
            graphs: vec![
                if managed {
                    "processing"
                } else {
                    "another-graph"
                }
                .into(),
            ],
        }
    }

    fn render(
        &mut self,
        matches: bool,
        engineering: bool,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Vec<ClientIntent>, Vec<RtcPanelAction>) {
        self.rtc_panel
            .update_advertised_controls(&self.client, &self.rtc, &self.graphs, matches);
        let mut intents = Vec::new();
        let mut actions = Vec::new();
        let output = self.context.run_test_ui(input(events), |ui| {
            self.graph.show_content_with_rtc(
                ui,
                &self.client,
                crate::view_panel::ViewPanelOptions {
                    show_tooltips: false,
                    direct_engineering_access: engineering,
                    content: crate::view_panel::PanelContent::Settings,
                },
                &mut intents,
                Some(crate::graph_panel::GraphRtcControls {
                    snapshot: &self.rtc,
                    graphs: &self.graphs,
                    session_matches: matches,
                    actions: &mut actions,
                    panel: &mut self.rtc_panel,
                }),
            );
        });
        (output, intents, actions)
    }

    fn open_controls(&mut self, matches: bool, engineering: bool) -> egui::FullOutput {
        let (mut output, _, _) = self.render(matches, engineering, vec![]);
        // Declared RTC graphs keep normal Controls even when verification is stale.
        // Only the direct generic editor moved under Advanced.
        let controls_section = if self.graphs.contains(&self.client.nodes[0].name) {
            "Controls"
        } else {
            "Advanced"
        };
        for section in [controls_section, "General"] {
            // Let the grid settle before clicking the next disclosure.
            for _ in 0..3 {
                let (next, intents, actions) = self.render(matches, engineering, vec![]);
                output = next;
                assert!(intents.is_empty());
                assert!(actions.is_empty());
            }
            let (_, intents, actions) =
                self.render(matches, engineering, click(text_position(&output, section)));
            assert!(intents.is_empty());
            assert!(actions.is_empty());
        }
        for _ in 0..3 {
            let (next, intents, actions) = self.render(matches, engineering, vec![]);
            output = next;
            assert!(intents.is_empty());
            assert!(actions.is_empty());
        }
        output
    }
}

fn checkbox_position(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
    fn visit(shape: &egui::Shape, label: egui::Pos2, rectangles: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Rect(rect)
                if (rect.rect.width() - rect.rect.height()).abs() < 0.1
                    && (8.0..30.0).contains(&rect.rect.width())
                    && (rect.rect.center().y - label.y).abs() < 3.0
                    && rect.rect.center().x > label.x =>
            {
                rectangles.push(rect.rect);
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    visit(shape, label, rectangles);
                }
            }
            _ => {}
        }
    }
    let label = text_position(output, label);
    let mut rectangles = Vec::new();
    for shape in &output.shapes {
        visit(&shape.shape, label, &mut rectangles);
    }
    // egui paints the widget frame and icon separately. Their intersection is
    // inside the same checkbox, without relying on either paint layer's count.
    let common = rectangles
        .into_iter()
        .reduce(egui::Rect::intersect)
        .expect("expected a checkbox beside the property label");
    assert!(common.is_positive(), "checkbox paint layers must overlap");
    common.center()
}

#[test]
fn transaction_shows_boolean_checkboxes_with_a_read_only_observed_value() {
    let mut fixture = GraphFixture::new(true);
    let editor = &mut fixture.rtc_panel.properties;
    editor.update(&fixture.client, &fixture.rtc, &fixture.graphs, true);
    transaction_frame(&fixture.context, editor, &fixture.rtc, vec![]);
    let key = PropertyKey::Name("loop:enabled".into());
    let target = editor.transaction.as_ref().unwrap();
    editor.composer = Some(Proposal::Scalar {
        proposal: RtcScalarProposal::new(&target.graph, &key, &target.controls, &fixture.rtc)
            .unwrap(),
        value: PropertyValue::Boolean(false),
    });
    fixture.context.enable_accesskit();
    let (output, actions) = transaction_frame(&fixture.context, editor, &fixture.rtc, vec![]);
    assert!(actions.is_empty());
    let tree = output.platform_output.accesskit_update.unwrap();
    let boxes = tree
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::accesskit::Role::CheckBox)
        .collect::<Vec<_>>();
    assert_eq!(boxes.len(), 2);
    for (_, checkbox) in &boxes {
        assert_eq!(checkbox.toggled(), Some(egui::accesskit::Toggled::False));
    }
    let (observed, _) = boxes
        .iter()
        .find(|(_, checkbox)| checkbox.is_disabled())
        .unwrap();
    let (proposed, _) = boxes
        .iter()
        .find(|(_, checkbox)| !checkbox.is_disabled())
        .unwrap();
    for (checkbox, expected) in [(observed, false), (proposed, true)] {
        let click = egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: *checkbox,
            data: None,
        });
        let (_, actions) = transaction_frame(&fixture.context, editor, &fixture.rtc, vec![click]);
        assert!(actions.is_empty());
        assert!(
            matches!(&editor.composer, Some(Proposal::Scalar { value: PropertyValue::Boolean(value), .. }) if *value == expected)
        );
    }
    let (output, actions) = transaction_frame(&fixture.context, editor, &fixture.rtc, vec![]);
    assert!(actions.is_empty());
    let (_, actions) = transaction_frame(
        &fixture.context,
        editor,
        &fixture.rtc,
        click(text_position(&output, "+ Add")),
    );
    assert!(actions.is_empty());
    let (output, _) = transaction_frame(&fixture.context, editor, &fixture.rtc, vec![]);
    let (_, actions) = transaction_frame(
        &fixture.context,
        editor,
        &fixture.rtc,
        click(text_position(&output, "Submit transaction")),
    );
    assert!(matches!(
        actions.as_slice(),
        [RtcPanelAction::Command(RtcCommand::PropertiesSet { values, .. })]
            if values.get("loop:enabled") == Some(&RtcScalar::Bool(true))
    ));
}

#[test]
fn graph_settings_routes_declared_graphs_through_matching_rtc_and_preserves_native_boundary() {
    for (managed, matches, engineering) in [
        (true, true, false),
        (true, false, true),
        (false, true, false),
        (false, true, true),
    ] {
        let mut fixture = GraphFixture::new(managed);
        let output = fixture.open_controls(matches, engineering);
        let position = if managed && !matches {
            text_position(&output, "No")
        } else {
            checkbox_position(&output, "Enabled")
        };
        let (_, intents, actions) = fixture.render(matches, engineering, click(position));
        if managed && matches {
            assert!(
                intents.is_empty(),
                "managed graph must not emit direct native intents"
            );
            let [RtcPanelAction::Command(command)] = actions.as_slice() else {
                panic!("matching declared graph must emit exactly one RTC command");
            };
            assert_eq!(
                command,
                &RtcCommand::PropertiesSet {
                    guard: None,
                    graph: "processing".into(),
                    values: BTreeMap::from([("loop:enabled".into(), RtcScalar::Bool(true))]),
                }
            );
        } else if !managed && engineering {
            assert!(actions.is_empty());
            assert!(matches!(
                intents.as_slice(),
                [ClientIntent::UpdatePropertyDraft {
                    key: PropertyKey::Name(name),
                    value: PropertyValue::Boolean(true),
                    ..
                }] if name == "loop:enabled"
            ));
        } else {
            assert!(intents.is_empty());
            assert!(actions.is_empty());
        }
    }
}

#[test]
fn transaction_owner_is_retired_when_native_graph_disappears_or_is_replaced() {
    for replaced in [false, true] {
        let (controls, rtc, mut editor) = fixture();
        let context = egui::Context::default();
        transaction_frame(&context, &mut editor, &rtc, vec![]);
        let target = editor.transaction.as_mut().unwrap();
        target
            .drafts
            .stage(
                &PropertyKey::Name("loop:limit".into()),
                PropertyValue::Integer(25),
                &controls,
                &rtc,
            )
            .unwrap();
        assert!(target.drafts.has_drafts());
        let mut client = ClientSnapshot::default();
        if replaced {
            let mut replacement = controls.clone();
            replacement.source.object_serial = Some(100);
            client.nodes.push(NodeSnapshot {
                identity: Some(replacement.source),
                name: "processing".into(),
                has_controls: true,
                ..Default::default()
            });
            client.controls.insert(replacement.source, replacement);
        }
        editor.update(&client, &rtc, &["processing".into()], true);
        assert!(editor.transaction.is_none());
        assert!(
            editor
                .error
                .as_ref()
                .is_some_and(|error| error.contains("discarded"))
        );
        // Cached owner values cannot preserve the vanished source's drafts.
        assert!(rtc.properties.contains_key("processing"));
        let (_, actions) = transaction_frame(&context, &mut editor, &rtc, vec![]);
        assert!(actions.is_empty());
        if replaced {
            let target = editor.transaction.as_ref().unwrap();
            assert_eq!(target.controls.source.object_serial, Some(100));
            assert!(!target.drafts.has_drafts());
        } else {
            assert!(editor.transaction.is_none());
            assert!(editor.candidates.is_empty());
        }
    }
}

#[test]
fn transaction_table_fills_the_panel_after_initial_content_sizing() {
    for width in [900.0, 1400.0] {
        let (controls, rtc, mut editor) = fixture();
        let context = egui::Context::default();
        let mut target = Target::new("processing", &controls);
        target.update(&controls, &rtc, true);
        target
            .drafts
            .stage(
                &PropertyKey::Name("loop:count".into()),
                PropertyValue::Integer(10),
                &controls,
                &rtc,
            )
            .unwrap();
        editor.transaction = Some(target);
        let mut output = None;
        for _ in 0..4 {
            output = Some(context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 700.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let mut actions = Vec::new();
                    editor.show_transaction(ui, &rtc, &mut actions);
                    assert!(actions.is_empty());
                },
            ));
        }
        let remove = text_position(&output.unwrap(), "- Remove");
        assert!(
            remove.x > width * 0.8,
            "table remained content-sized at width {width}: Remove at {remove:?}"
        );
    }
}

fn artifact_binding(parameter: &str) -> ParameterBinding {
    ParameterBinding {
        title: format!("Artifact {parameter}"),
        graph: "processing".into(),
        parameter: parameter.into(),
        shape: vec![2, 3],
        layout: crate::artifact::ArrayLayout::RowMajor,
        schema: "matrix/1".into(),
        units: Some("m".into()),
    }
}

fn catalog_artifact(id: &str, binding: &ParameterBinding) -> CatalogArtifact {
    CatalogArtifact {
        id: id.into(),
        content_oid: "content".into(),
        commit_oid: "commit".into(),
        object_format: "sha1".into(),
        sequence: 1,
        manifest: serde_json::json!({
            "label": format!("Stored {id}"),
            "scope": {"session_label":"test", "graph":binding.graph, "parameter":binding.parameter},
            "schema": binding.schema,
            "preparation": {"target_type":"Float32", "target_shape":binding.shape, "BUNIT":"m"}
        }),
    }
}

fn preview() -> ArtifactPreview {
    ArtifactPreview {
        file: "Registered matrix".into(),
        dataset: "image".into(),
        source_type: "Float32".into(),
        shape: vec![2, 3],
        units: Some("m".into()),
        attributes: BTreeMap::new(),
    }
}

fn select_artifact(editor: &mut RtcPropertyEditor, binding: &ParameterBinding) {
    editor.composer = Some(Proposal::Artifact(Box::new(ArtifactDraft {
        binding: binding.clone(),
        selection: None,
        label: String::new(),
        preview: None,
    })));
}

fn add_artifact(
    context: &egui::Context,
    editor: &mut RtcPropertyEditor,
    rtc: &RtcSnapshot,
    binding: &ParameterBinding,
) {
    transaction_frame(context, editor, rtc, vec![]);
    select_artifact(editor, binding);
    let artifact = catalog_artifact(&format!("prepared-{}", binding.parameter), binding);
    let selection = editor.registered_artifact(&artifact, binding).unwrap();
    assert!(editor.artifact_prepared(&selection, preview()));
    let (output, _) = transaction_frame(context, editor, rtc, vec![]);
    let (_, actions) =
        transaction_frame(context, editor, rtc, click(text_position(&output, "+ Add")));
    assert!(actions.is_empty());
    assert!(editor.composer.is_none());
}

#[test]
fn table_catalog_choice_prepares_then_submits_mixed_updates_without_discarding_drafts() {
    let (controls, rtc, mut editor) = fixture();
    let binding = artifact_binding("matrix");
    editor.set_parameter_bindings(std::slice::from_ref(&binding));
    editor.set_configuration(ConfigurationSnapshot {
        available: true,
        catalog_requested: true,
        catalog: crate::configuration::CatalogPage {
            items: vec![catalog_artifact("git-matrix", &binding)],
            ..Default::default()
        },
        ..Default::default()
    });
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    transaction_frame(&context, &mut editor, &rtc, vec![]);
    select_artifact(&mut editor, &binding);
    assert!(editor.artifacts.is_empty());
    let (output, actions) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    assert!(actions.is_empty());
    let (_, import_actions) = transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&output, "Import file…")),
    );
    assert!(
        matches!(import_actions.as_slice(), [RtcPanelAction::ChooseArtifact(target)] if target == &binding)
    );
    assert!(editor.artifacts.is_empty());
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&output, "Select artifact")),
    );
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    let (_, actions) = transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&output, "Stored git-matrix")),
    );
    let [RtcPanelAction::LoadCatalogArtifact(id, target)] = actions.as_slice() else {
        panic!("catalog selection must only request preparation");
    };
    assert_eq!(id, "git-matrix");
    assert_eq!(target, &binding);
    let selection = CatalogSelection {
        id: id.clone(),
        binding: target.clone(),
    };
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    assert!(
        transaction_frame(
            &context,
            &mut editor,
            &rtc,
            click(text_position(&output, "+ Add"))
        )
        .1
        .is_empty()
    );
    assert!(editor.artifacts.is_empty());
    assert!(editor.artifact_prepared(&selection, preview()));
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    assert!(
        transaction_frame(
            &context,
            &mut editor,
            &rtc,
            click(text_position(&output, "+ Add"))
        )
        .1
        .is_empty()
    );
    assert!(editor.composer.is_none());
    assert_eq!(editor.artifacts[0].selection.as_ref(), Some(&selection));
    assert!(editor.artifacts[0].preview.is_some());
    editor
        .transaction
        .as_mut()
        .unwrap()
        .drafts
        .stage(
            &PropertyKey::Name("loop:count".into()),
            PropertyValue::Integer(27),
            &controls,
            &rtc,
        )
        .unwrap();
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    let (_, actions) = transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&output, "Submit transaction")),
    );
    let [
        RtcPanelAction::SubmitUpdates {
            properties: Some(RtcCommand::PropertiesSet { graph, values, .. }),
            artifacts,
        },
    ] = actions.as_slice()
    else {
        panic!("expected one mixed sequence action");
    };
    assert_eq!(graph, "processing");
    assert_eq!(
        values,
        &BTreeMap::from([("loop:count".into(), RtcScalar::Int(27))])
    );
    assert_eq!(artifacts, &[selection]);
    assert_eq!(editor.artifacts.len(), 1);
    assert!(editor.transaction.as_ref().unwrap().drafts.has_drafts());
    editor.transaction_submitted();
    assert!(editor.artifacts.is_empty());
    assert!(!editor.transaction.as_ref().unwrap().drafts.has_drafts());
}

#[test]
fn artifact_only_submission_requires_every_row_prepared_and_keeps_display_order() {
    let (_, rtc, mut editor) = fixture();
    let bindings = [artifact_binding("second"), artifact_binding("first")];
    editor.set_parameter_bindings(&bindings);
    let context = egui::Context::default();
    for binding in &bindings {
        add_artifact(&context, &mut editor, &rtc, binding);
    }
    let selections: Vec<_> = bindings
        .iter()
        .map(|binding| CatalogSelection {
            id: format!("git-{}", binding.parameter),
            binding: binding.clone(),
        })
        .collect();
    for (row, selection) in editor.artifacts.iter_mut().zip(&selections) {
        row.selection = Some(selection.clone());
        row.preview = None;
    }
    assert!(editor.artifact_prepared(&selections[0], preview()));
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    assert!(
        transaction_frame(
            &context,
            &mut editor,
            &rtc,
            click(text_position(&output, "Submit transaction"))
        )
        .1
        .is_empty()
    );
    assert!(editor.artifact_prepared(&selections[1], preview()));
    editor.set_preparation_busy(true);
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    assert!(
        transaction_frame(
            &context,
            &mut editor,
            &rtc,
            click(text_position(&output, "Submit transaction"))
        )
        .1
        .is_empty()
    );
    editor.set_preparation_busy(false);
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    let (_, actions) = transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&output, "Submit transaction")),
    );
    let [
        RtcPanelAction::SubmitUpdates {
            properties: None,
            artifacts,
        },
    ] = actions.as_slice()
    else {
        panic!("expected artifact-only sequence");
    };
    assert_eq!(artifacts, &selections);
    editor.set_batch_state(true, Some("Submitting updates".into()));
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    assert!(
        transaction_frame(
            &context,
            &mut editor,
            &rtc,
            click(text_position(&output, "Submit transaction"))
        )
        .1
        .is_empty()
    );
    let (_, actions) = transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&output, "- Remove")),
    );
    assert!(actions.is_empty());
    assert_eq!(editor.artifacts.len(), 2);
}

#[test]
fn artifact_callbacks_reject_changed_removed_and_redeclared_rows_but_survive_catalog_paging() {
    let (_, rtc, mut editor) = fixture();
    let binding = artifact_binding("matrix");
    editor.set_parameter_bindings(std::slice::from_ref(&binding));
    let context = egui::Context::default();
    add_artifact(&context, &mut editor, &rtc, &binding);
    let old = CatalogSelection {
        id: "old".into(),
        binding: binding.clone(),
    };
    let current = CatalogSelection {
        id: "current".into(),
        binding: binding.clone(),
    };
    editor.artifacts[0].selection = Some(current.clone());
    editor.artifacts[0].label = "Retained label".into();
    assert!(!editor.artifact_prepared(&old, preview()));
    editor.set_configuration(ConfigurationSnapshot::default());
    assert!(editor.artifact_prepared(&current, preview()));
    assert_eq!(editor.artifacts[0].selection.as_ref(), Some(&current));
    assert_eq!(editor.artifacts[0].label, "Retained label");
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    let (_, actions) = transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&output, "- Remove")),
    );
    assert!(actions.is_empty());
    assert!(!editor.artifact_prepared(&current, preview()));
    add_artifact(&context, &mut editor, &rtc, &binding);
    editor.artifacts[0].selection = Some(current.clone());
    let mut replacement = binding;
    replacement.schema = "matrix/2".into();
    editor.set_parameter_bindings(&[replacement]);
    assert!(!editor.artifact_prepared(&current, preview()));
}

#[test]
fn catalog_choices_require_declared_target_shape_type_schema_and_units() {
    let binding = artifact_binding("matrix");
    let artifact = catalog_artifact("git", &binding);
    assert!(crate::artifact::catalog_matches_parameter(
        &artifact, &binding
    ));
    for (pointer, value) in [
        ("/scope/graph", serde_json::json!("other")),
        ("/scope/parameter", serde_json::json!("other")),
        ("/schema", serde_json::json!("other")),
        ("/preparation/target_type", serde_json::json!("Float64")),
        ("/preparation/target_shape", serde_json::json!([3, 2])),
        ("/preparation/BUNIT", serde_json::json!("mm")),
    ] {
        let mut invalid = artifact.clone();
        *invalid.manifest.pointer_mut(pointer).unwrap() = value;
        assert!(
            !crate::artifact::catalog_matches_parameter(&invalid, &binding),
            "accepted {pointer}"
        );
    }
}

#[test]
fn artifact_drafts_survive_pending_queries_but_invalidate_on_owner_or_freshness_loss() {
    let (controls, rtc, mut editor) = fixture();
    let binding = artifact_binding("matrix");
    editor.set_parameter_bindings(std::slice::from_ref(&binding));
    let client = ClientSnapshot {
        nodes: vec![NodeSnapshot {
            identity: Some(controls.source),
            name: "processing".into(),
            ..Default::default()
        }],
        controls: BTreeMap::from([(controls.source, controls)]),
        ..Default::default()
    };
    let context = egui::Context::default();
    add_artifact(&context, &mut editor, &rtc, &binding);
    let selection = CatalogSelection {
        id: "git".into(),
        binding: binding.clone(),
    };
    editor.artifacts[0].selection = Some(selection.clone());
    let mut pending = rtc.clone();
    pending.fresh_status = false;
    pending.pending = Some(crate::rtc::RtcRequest {
        id: "query".into(),
        generation: rtc.generation,
        session_id: rtc.session_id.clone(),
        command: RtcCommand::Status,
    });
    editor.update(&client, &pending, &["processing".into()], false);
    assert!(editor.artifact_prepared(&selection, preview()));
    editor.update(&client, &rtc, &["processing".into()], true);
    assert_eq!(editor.artifacts.len(), 1);
    pending.pending = None;
    editor.update(&client, &pending, &["processing".into()], false);
    assert!(editor.artifacts.is_empty());
    assert!(!editor.artifact_prepared(&selection, preview()));
    editor.update(&client, &rtc, &["processing".into()], true);
    add_artifact(&context, &mut editor, &rtc, &binding);
    editor.artifacts[0].selection = Some(selection.clone());
    let mut changed = rtc.clone();
    changed.generation += 1;
    editor.update(&client, &changed, &["processing".into()], true);
    assert!(!editor.artifact_prepared(&selection, preview()));
}

#[test]
fn prepared_artifact_status_fits_inside_its_table_cell() {
    let (_, rtc, mut editor) = fixture();
    let binding = artifact_binding("offset");
    editor.set_parameter_bindings(std::slice::from_ref(&binding));
    let context = egui::Context::default();
    add_artifact(&context, &mut editor, &rtc, &binding);
    let selection = CatalogSelection {
        id: "git-offset".into(),
        binding,
    };
    editor.artifacts[0].selection = Some(selection.clone());
    assert!(editor.artifact_prepared(&selection, preview()));
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    let paint = output
        .shapes
        .iter()
        .find(|paint| {
            matches!(&paint.shape,
        egui::Shape::Text(text) if text.galley.text() == "Prepared")
        })
        .expect("prepared status is rendered");
    let egui::Shape::Text(text) = &paint.shape else {
        unreachable!()
    };
    assert!(
        paint
            .clip_rect
            .expand(1.0)
            .contains_rect(egui::Rect::from_min_size(text.pos, text.galley.size())),
        "prepared status is clipped outside the Proposed cell"
    );
}

#[test]
fn registration_selects_only_the_matching_live_composer_or_staged_target() {
    let (_, rtc, mut editor) = fixture();
    let binding = artifact_binding("matrix");
    editor.set_parameter_bindings(std::slice::from_ref(&binding));
    let context = egui::Context::default();
    transaction_frame(&context, &mut editor, &rtc, vec![]);
    select_artifact(&mut editor, &binding);
    let artifact = catalog_artifact("registered", &binding);
    let selection = editor.registered_artifact(&artifact, &binding).unwrap();
    assert!(editor.artifacts.is_empty(), "registration must not Add");
    let Some(Proposal::Artifact(row)) = &editor.composer else {
        panic!("artifact composer was lost");
    };
    assert_eq!(row.selection.as_ref(), Some(&selection));
    assert!(row.preview.is_none());
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    assert!(
        transaction_frame(
            &context,
            &mut editor,
            &rtc,
            click(text_position(&output, "+ Add"))
        )
        .1
        .is_empty()
    );
    assert!(
        editor.artifacts.is_empty(),
        "unprepared registration cannot Add"
    );
    assert!(editor.artifact_prepared(&selection, preview()));
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&output, "+ Add")),
    );
    assert_eq!(editor.artifacts.len(), 1);
    let replacement = catalog_artifact("replacement", &binding);
    let replacement_selection = editor.registered_artifact(&replacement, &binding).unwrap();
    assert_eq!(
        editor.artifacts[0].selection.as_ref(),
        Some(&replacement_selection)
    );
    assert!(editor.artifacts[0].preview.is_none());
    assert!(!editor.artifact_prepared(&selection, preview()));
    editor.transaction_submitted();
    edit_count_proposal(&mut editor, &rtc, 11);
    assert!(editor.registered_artifact(&artifact, &binding).is_none());
    assert!(!editor.artifact_prepared(&replacement_selection, preview()));
}

fn edit_count_proposal(editor: &mut RtcPropertyEditor, rtc: &RtcSnapshot, value: i64) {
    let target = editor.transaction.as_ref().unwrap();
    editor.composer = Some(Proposal::Scalar {
        proposal: RtcScalarProposal::new(
            &target.graph,
            &PropertyKey::Name("loop:count".into()),
            &target.controls,
            rtc,
        )
        .unwrap(),
        value: PropertyValue::Integer(value),
    });
}

#[test]
fn queued_scalar_edit_cannot_change_a_replacement_transaction_proposal() {
    let (_, rtc, mut editor) = fixture();
    let context = egui::Context::default();
    context.enable_accesskit();
    transaction_frame(&context, &mut editor, &rtc, vec![]);
    edit_count_proposal(&mut editor, &rtc, 11);
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    let original_edit = super::super::tests::numeric_edit(output, 27.0);
    let target = editor.transaction.as_ref().unwrap();
    let key = PropertyKey::Name("loop:limit".into());
    editor.composer = Some(Proposal::Scalar {
        proposal: RtcScalarProposal::new(&target.graph, &key, &target.controls, &rtc).unwrap(),
        value: PropertyValue::Integer(20),
    });
    let (output, actions) = transaction_frame(&context, &mut editor, &rtc, vec![original_edit]);
    assert!(actions.is_empty());
    assert!(matches!(
        editor.composer,
        Some(Proposal::Scalar {
            value: PropertyValue::Integer(20),
            ..
        })
    ));

    let current_edit = super::super::tests::numeric_edit(output, 30.0);
    let (_, actions) = transaction_frame(&context, &mut editor, &rtc, vec![current_edit]);
    assert!(actions.is_empty());
    assert!(matches!(
        editor.composer,
        Some(Proposal::Scalar {
            value: PropertyValue::Integer(30),
            ..
        })
    ));
}

#[test]
fn transaction_requires_a_new_proposal_after_owner_value_changes() {
    let (_, mut rtc, mut editor) = fixture();
    let context = egui::Context::default();
    transaction_frame(&context, &mut editor, &rtc, vec![]);
    edit_count_proposal(&mut editor, &rtc, 27);
    rtc.properties
        .get_mut("processing")
        .unwrap()
        .insert("loop:count".into(), RtcScalar::Int(12));
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    text_position(
        &output,
        "The observed value changed. Select the target again.",
    );
    let (_, actions) = transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&output, "+ Add")),
    );
    assert!(actions.is_empty());
    assert!(!editor.transaction.as_ref().unwrap().drafts.has_drafts());

    edit_count_proposal(&mut editor, &rtc, 27);
    let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    let (_, actions) = transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&output, "+ Add")),
    );
    assert!(actions.is_empty());
    assert!(editor.composer.is_none());
    assert_eq!(
        editor
            .transaction
            .as_ref()
            .unwrap()
            .drafts
            .changes()
            .next()
            .unwrap()
            .1,
        &RtcScalar::Int(12)
    );
}

#[test]
fn scalar_composer_is_discarded_on_metadata_revision_change() {
    let (mut controls, rtc, mut editor) = fixture();
    let context = egui::Context::default();
    transaction_frame(&context, &mut editor, &rtc, vec![]);
    edit_count_proposal(&mut editor, &rtc, 27);
    controls.prop_info_revision += 1;
    let client = ClientSnapshot {
        nodes: vec![NodeSnapshot {
            identity: Some(controls.source),
            name: "processing".into(),
            ..Default::default()
        }],
        controls: BTreeMap::from([(controls.source, controls)]),
        ..Default::default()
    };
    editor.update(&client, &rtc, &["processing".into()], true);
    assert!(editor.composer.is_none());
    assert!(!editor.transaction.as_ref().unwrap().drafts.has_drafts());
}

#[test]
fn artifact_composer_is_discarded_on_declaration_and_session_change() {
    let (_, mut rtc, mut editor) = fixture();
    let binding = artifact_binding("matrix");
    editor.set_parameter_bindings(std::slice::from_ref(&binding));
    let context = egui::Context::default();
    transaction_frame(&context, &mut editor, &rtc, vec![]);
    select_artifact(&mut editor, &binding);
    let selection = editor
        .registered_artifact(&catalog_artifact("git", &binding), &binding)
        .unwrap();
    let mut changed = binding.clone();
    changed.schema = "matrix/2".into();
    editor.set_parameter_bindings(&[changed]);
    assert!(editor.composer.is_none());
    assert!(!editor.artifact_prepared(&selection, preview()));
    editor.set_parameter_bindings(std::slice::from_ref(&binding));
    select_artifact(&mut editor, &binding);
    let selection = editor
        .registered_artifact(&catalog_artifact("git", &binding), &binding)
        .unwrap();
    rtc.generation += 1;
    editor.update(
        &ClientSnapshot::default(),
        &rtc,
        &["processing".into()],
        true,
    );
    assert!(editor.composer.is_none());
    assert!(!editor.artifact_prepared(&selection, preview()));
}

#[test]
fn scalar_settings_preserve_dirty_drafts_after_another_client_changes_the_owner() {
    let (controls, mut rtc, mut editor) = fixture();
    let context = egui::Context::default();
    let mut widgets = PropertyEditor::default();
    assert!(
        settings_frame(&context, &mut editor, &mut widgets, &rtc, vec![])
            .1
            .is_empty()
    );
    let key = PropertyKey::Name("loop:count".into());
    editor
        .single
        .as_mut()
        .unwrap()
        .drafts
        .stage(&key, PropertyValue::Integer(42), &controls, &rtc)
        .unwrap();
    rtc.properties
        .get_mut("processing")
        .unwrap()
        .insert("loop:count".into(), RtcScalar::Int(12));
    for _ in 0..3 {
        assert!(
            settings_frame(&context, &mut editor, &mut widgets, &rtc, vec![])
                .1
                .is_empty()
        );
    }
    let drafts = &editor.single.as_ref().unwrap().drafts;
    assert!(drafts.has_conflict(&rtc));
    assert!(drafts.command(&controls, &rtc, true).is_err());
    assert_eq!(
        drafts.changes().next().unwrap().2,
        &PropertyValue::Integer(42)
    );
}

#[test]
fn transaction_drafts_remain_local_and_editable_during_background_reads() {
    let (controls, mut rtc, mut editor) = fixture();
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    transaction_frame(&context, &mut editor, &rtc, vec![]);
    rtc.pending = Some(crate::rtc::RtcRequest {
        id: "background-read".into(),
        generation: rtc.generation,
        session_id: rtc.session_id.clone(),
        command: RtcCommand::Properties {
            graph: "processing".into(),
        },
    });
    let target = editor.transaction.as_mut().unwrap();
    let projection = target.drafts.projected_controls(&controls, &rtc, true);
    assert!(
        projection
            .properties
            .iter()
            .all(|property| property.info.writable)
    );
    target
        .drafts
        .stage(
            &PropertyKey::Name("loop:count".into()),
            PropertyValue::Integer(42),
            &controls,
            &rtc,
        )
        .unwrap();
    assert!(target.drafts.command(&controls, &rtc, true).is_err());
    for _ in 0..2 {
        assert!(
            transaction_frame(&context, &mut editor, &rtc, vec![])
                .1
                .is_empty()
        );
    }
    rtc.pending = None;
    // A read completing does not submit the staged transaction.
    let (output, actions) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    assert!(actions.is_empty());
    let (_, actions) = transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&output, "Submit transaction")),
    );
    assert_command(&actions, "loop:count", 42);
}

fn staged_submit() -> (
    egui::Context,
    SourceControlSnapshot,
    RtcSnapshot,
    RtcPropertyEditor,
) {
    let (controls, rtc, mut editor) = fixture();
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    transaction_frame(&context, &mut editor, &rtc, vec![]);
    editor
        .transaction
        .as_mut()
        .unwrap()
        .drafts
        .stage(
            &PropertyKey::Name("loop:count".into()),
            PropertyValue::Integer(42),
            &controls,
            &rtc,
        )
        .unwrap();
    (context, controls, rtc, editor)
}

fn submit_during_observation(
    context: &egui::Context,
    editor: &mut RtcPropertyEditor,
    rtc: &mut RtcSnapshot,
) -> crate::rtc::RtcRequest {
    // The read starts between pointer press and release, reproducing the race
    // after an operator sees an enabled Submit button.
    let (paint, _) = transaction_frame(context, editor, rtc, vec![]);
    let position = text_position(&paint, "Submit transaction");
    assert!(
        transaction_frame(
            context,
            editor,
            rtc,
            vec![egui::Event::PointerMoved(position), pointer(position, true),]
        )
        .1
        .is_empty()
    );
    background_read(rtc);
    assert!(
        transaction_frame(context, editor, rtc, vec![pointer(position, false)])
            .1
            .is_empty()
    );
    assert!(
        editor.has_completed_scalar_edit(),
        "the explicit Submit must reserve the next idle frame"
    );
    rtc.pending.as_ref().unwrap().clone()
}

fn accept_submit_observation(rtc: &mut RtcSnapshot, request: crate::rtc::RtcRequest) {
    rtc.pending = None;
    rtc.pending_observation = false;
    rtc.last = Some(RtcLastOutcome::Accepted {
        request,
        outcome: crate::rtc::RtcOutcome::Observed,
        result: crate::rtc::RtcResult::Properties {
            graph: "processing".into(),
            values: rtc.properties["processing"].clone(),
        },
    });
}

#[test]
fn transaction_submit_during_observation_emits_exactly_once_after_accepted_read() {
    for mixed in [false, true] {
        let (context, _, mut rtc, mut editor) = staged_submit();
        let bindings = [artifact_binding("second"), artifact_binding("first")];
        if mixed {
            editor.set_parameter_bindings(&bindings);
            for binding in &bindings {
                add_artifact(&context, &mut editor, &rtc, binding);
            }
        }
        let selections: Vec<_> = editor
            .artifacts
            .iter()
            .filter_map(|row| row.selection.clone())
            .collect();
        let request = submit_during_observation(&context, &mut editor, &mut rtc);
        for _ in 0..2 {
            assert!(
                transaction_frame(&context, &mut editor, &rtc, vec![])
                    .1
                    .is_empty()
            );
        }
        accept_submit_observation(&mut rtc, request);
        let (_, actions) = transaction_frame(&context, &mut editor, &rtc, vec![]);
        if mixed {
            let [
                RtcPanelAction::SubmitUpdates {
                    properties: Some(command),
                    artifacts,
                },
            ] = actions.as_slice()
            else {
                panic!("one mixed update sequence must preserve the staged values");
            };
            assert_eq!(
                command,
                &RtcCommand::PropertiesSet {
                    guard: None,
                    graph: "processing".into(),
                    values: BTreeMap::from([("loop:count".into(), RtcScalar::Int(42))]),
                }
            );
            assert_eq!(artifacts, &selections);
        } else {
            assert_command(&actions, "loop:count", 42);
        }
        assert!(!editor.has_completed_scalar_edit());
        for _ in 0..3 {
            assert!(
                transaction_frame(&context, &mut editor, &rtc, vec![])
                    .1
                    .is_empty(),
                "Submit is never replayed"
            );
        }
    }
}

#[test]
fn transaction_submit_paint_remains_stable_during_automatic_read() {
    let (context, _, mut rtc, mut editor) = staged_submit();
    transaction_frame(&context, &mut editor, &rtc, vec![]);
    let (idle, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    background_read(&mut rtc);
    let (reading, actions) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    let paint = |output: &egui::FullOutput| {
        output.shapes.iter().filter(|paint| {
        matches!(&paint.shape, egui::Shape::Text(text) if text.galley.text() == "Submit transaction")
    }).cloned().collect::<Vec<_>>()
    };
    assert_eq!(paint(&idle), paint(&reading));
    assert!(actions.is_empty());
    rtc.pending_observation = false;
    let (_, actions) = transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&reading, "Submit transaction")),
    );
    assert!(actions.is_empty(), "an explicit read cannot queue Submit");
    assert!(!editor.has_completed_scalar_edit());
    rtc.pending.as_mut().unwrap().command = RtcCommand::PropertiesSet {
        guard: None,
        graph: "processing".into(),
        values: BTreeMap::new(),
    };
    rtc.pending_observation = true;
    let (_, actions) = transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&reading, "Submit transaction")),
    );
    assert!(actions.is_empty(), "a mutation cannot queue Submit");
    assert!(!editor.has_completed_scalar_edit());
}

#[test]
fn transaction_submit_requires_the_exact_read_acceptance_and_never_retries() {
    for outcome in [
        "rejected",
        "unknown",
        "missing",
        "id",
        "generation",
        "session",
        "command",
        "superseded",
    ] {
        let (context, _, mut rtc, mut editor) = staged_submit();
        let request = submit_during_observation(&context, &mut editor, &mut rtc);
        accept_submit_observation(&mut rtc, request.clone());
        match outcome {
            "rejected" => {
                rtc.last = Some(RtcLastOutcome::Rejected {
                    accepted: false,
                    request: request.clone(),
                    rejection: crate::rtc::RtcRejection {
                        field: "request".into(),
                        message: "read failed".into(),
                    },
                })
            }
            "unknown" => {
                rtc.last = Some(RtcLastOutcome::Unknown {
                    request: request.clone(),
                    detail: "lost reply".into(),
                })
            }
            "missing" => rtc.last = None,
            "superseded" => {
                background_read(&mut rtc);
                rtc.pending.as_mut().unwrap().id = "next-read".into();
            }
            other => {
                let Some(RtcLastOutcome::Accepted { request, .. }) = &mut rtc.last else {
                    unreachable!()
                };
                match other {
                    "id" => request.id = "different".into(),
                    "generation" => request.generation += 1,
                    "session" => request.session_id = Some("replacement".into()),
                    "command" => request.command = RtcCommand::Status,
                    _ => unreachable!(),
                }
            }
        }
        assert!(
            transaction_frame(&context, &mut editor, &rtc, vec![])
                .1
                .is_empty(),
            "{outcome}"
        );
        assert!(!editor.has_completed_scalar_edit(), "{outcome}");
        // Even a late acceptance of the original read cannot revive the intent.
        accept_submit_observation(&mut rtc, request);
        for _ in 0..2 {
            assert!(
                transaction_frame(&context, &mut editor, &rtc, vec![])
                    .1
                    .is_empty(),
                "{outcome}"
            );
        }
    }
}

#[test]
fn transaction_submit_cancels_changed_context_draft_and_artifact_selection() {
    for change in [
        "conflict",
        "draft",
        "disconnect",
        "generation",
        "session",
        "metadata",
        "source",
        "bindings",
        "artifact",
        "preparation",
        "busy",
    ] {
        let (context, controls, mut rtc, mut editor) = staged_submit();
        let binding = artifact_binding("matrix");
        editor.set_parameter_bindings(std::slice::from_ref(&binding));
        add_artifact(&context, &mut editor, &rtc, &binding);
        let request = submit_during_observation(&context, &mut editor, &mut rtc);
        match change {
            "conflict" => {
                rtc.properties
                    .get_mut("processing")
                    .unwrap()
                    .insert("loop:count".into(), RtcScalar::Int(11));
            }
            "draft" => editor
                .transaction
                .as_mut()
                .unwrap()
                .drafts
                .stage(
                    &PropertyKey::Name("loop:count".into()),
                    PropertyValue::Integer(43),
                    &controls,
                    &rtc,
                )
                .unwrap(),
            "disconnect" => rtc.connected = false,
            "generation" => rtc.generation += 1,
            "session" => rtc.session_id = Some("replacement".into()),
            "metadata" => {
                editor
                    .transaction
                    .as_mut()
                    .unwrap()
                    .controls
                    .prop_info_revision += 1
            }
            "source" => {
                editor
                    .transaction
                    .as_mut()
                    .unwrap()
                    .controls
                    .source
                    .object_serial = Some(100)
            }
            "bindings" => editor.set_parameter_bindings(&[]),
            "artifact" => editor.artifacts[0].selection.as_mut().unwrap().id = "different".into(),
            "preparation" => editor.artifacts[0].preview = None,
            "busy" => editor.set_submission_busy(true),
            _ => unreachable!(),
        }
        assert!(
            transaction_frame(&context, &mut editor, &rtc, vec![])
                .1
                .is_empty(),
            "{change}"
        );
        assert!(!editor.has_completed_scalar_edit(), "{change}");
        editor.set_submission_busy(false);
        rtc.connected = true;
        accept_submit_observation(&mut rtc, request);
        for _ in 0..2 {
            assert!(
                transaction_frame(&context, &mut editor, &rtc, vec![])
                    .1
                    .is_empty(),
                "{change}"
            );
        }
    }
}

#[test]
fn transaction_submit_cancels_discarded_or_hidden_surface_without_stalling_reads() {
    for hidden in [false, true] {
        let (context, _, mut rtc, mut editor) = staged_submit();
        let request = submit_during_observation(&context, &mut editor, &mut rtc);
        if hidden {
            context.run_test_ui(input(vec![]), |_| {});
            editor.finish_frame(context.cumulative_frame_nr().saturating_sub(1));
        } else {
            let (paint, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
            assert!(
                transaction_frame(
                    &context,
                    &mut editor,
                    &rtc,
                    click(text_position(&paint, "Discard transaction"))
                )
                .1
                .is_empty()
            );
        }
        assert!(
            !editor.has_completed_scalar_edit(),
            "cancelled Submit must release read scheduling"
        );
        accept_submit_observation(&mut rtc, request);
        for _ in 0..3 {
            assert!(
                transaction_frame(&context, &mut editor, &rtc, vec![])
                    .1
                    .is_empty()
            );
        }
    }
}

fn assert_text_visible(output: &egui::FullOutput, label: &str, width: f32) {
    let mut found = false;
    for paint in &output.shapes {
        if let egui::Shape::Text(text) = &paint.shape
            && text.galley.text() == label
        {
            found = true;
            let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
            assert!(
                rect.min.x >= 0.0 && rect.max.x <= width,
                "{label} exceeds {width}px: {rect:?}"
            );
            assert!(
                paint.clip_rect.expand(1.0).contains_rect(rect),
                "{label} is clipped: {rect:?} in {:?}",
                paint.clip_rect
            );
        }
    }
    assert!(found, "missing rendered text: {label}");
}

#[test]
fn narrow_transaction_selects_edits_stages_and_explicitly_submits_inside_shelf() {
    for width in [320.0, 360.0] {
        let (_, rtc, mut editor) = fixture();
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        for _ in 0..3 {
            assert!(
                transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![])
                    .1
                    .is_empty()
            );
        }
        let (output, _) = transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![]);
        for label in [
            "Select target",
            "Observed",
            "Proposed",
            "+ Add",
            "Submit transaction",
            "Discard transaction",
            "Reload values",
        ] {
            assert_text_visible(&output, label, width);
        }
        transaction_frame_at_width(
            &context,
            &mut editor,
            &rtc,
            width,
            click(text_position(&output, "Select target")),
        );
        let (output, _) = transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![]);
        transaction_frame_at_width(
            &context,
            &mut editor,
            &rtc,
            width,
            click(text_position(&output, "Limit")),
        );
        let (output, actions) =
            transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![]);
        assert!(actions.is_empty());
        assert_text_visible(&output, "20", width);
        let start = text_position(&output, "20");
        transaction_frame_at_width(
            &context,
            &mut editor,
            &rtc,
            width,
            vec![egui::Event::PointerMoved(start), pointer(start, true)],
        );
        for distance in [15.0, 25.0] {
            assert!(
                transaction_frame_at_width(
                    &context,
                    &mut editor,
                    &rtc,
                    width,
                    vec![egui::Event::PointerMoved(start + egui::vec2(distance, 0.0))]
                )
                .1
                .is_empty()
            );
        }
        assert!(
            transaction_frame_at_width(
                &context,
                &mut editor,
                &rtc,
                width,
                vec![pointer(start + egui::vec2(25.0, 0.0), false)]
            )
            .1
            .is_empty()
        );
        let Some(Proposal::Scalar {
            value: PropertyValue::Integer(expected),
            ..
        }) = editor.composer.as_ref()
        else {
            panic!("expected an edited scalar proposal");
        };
        let expected = *expected;
        assert_ne!(expected, 20);
        assert!(!editor.transaction.as_ref().unwrap().drafts.has_drafts());
        let (output, _) = transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![]);
        assert_text_visible(&output, "+ Add", width);
        assert!(
            transaction_frame_at_width(
                &context,
                &mut editor,
                &rtc,
                width,
                click(text_position(&output, "+ Add"))
            )
            .1
            .is_empty()
        );
        assert!(editor.transaction.as_ref().unwrap().drafts.has_drafts());
        let (output, actions) =
            transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![]);
        assert!(actions.is_empty());
        for label in [
            "- Remove",
            "Submit transaction",
            "Discard transaction",
            "Reload values",
        ] {
            assert_text_visible(&output, label, width);
        }
        let (_, actions) = transaction_frame_at_width(
            &context,
            &mut editor,
            &rtc,
            width,
            click(text_position(&output, "Submit transaction")),
        );
        assert_command(&actions, "loop:limit", expected);
        assert!(!editor.transaction.as_ref().unwrap().drafts.has_drafts());
        assert!(
            transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![])
                .1
                .is_empty()
        );
    }
}

#[test]
fn narrow_transaction_artifact_uses_catalog_preparation_and_explicit_submit() {
    for width in [320.0, 360.0] {
        let (_, rtc, mut editor) = fixture();
        let binding = artifact_binding("matrix");
        editor.set_parameter_bindings(std::slice::from_ref(&binding));
        editor.set_configuration(ConfigurationSnapshot {
            available: true,
            catalog_requested: true,
            catalog: crate::configuration::CatalogPage {
                items: vec![catalog_artifact("git-matrix", &binding)],
                ..Default::default()
            },
            ..Default::default()
        });
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let (output, _) = transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![]);
        transaction_frame_at_width(
            &context,
            &mut editor,
            &rtc,
            width,
            click(text_position(&output, "Select target")),
        );
        let (output, _) = transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![]);
        transaction_frame_at_width(
            &context,
            &mut editor,
            &rtc,
            width,
            click(text_position(&output, &binding.title)),
        );
        let (output, _) = transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![]);
        for label in ["Select artifact", "Import file…", "+ Add"] {
            assert_text_visible(&output, label, width);
        }
        transaction_frame_at_width(
            &context,
            &mut editor,
            &rtc,
            width,
            click(text_position(&output, "Select artifact")),
        );
        let (output, _) = transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![]);
        let (_, actions) = transaction_frame_at_width(
            &context,
            &mut editor,
            &rtc,
            width,
            click(text_position(&output, "Stored git-matrix")),
        );
        let [RtcPanelAction::LoadCatalogArtifact(id, target)] = actions.as_slice() else {
            panic!("catalog selection must only request preparation");
        };
        let selection = CatalogSelection {
            id: id.clone(),
            binding: target.clone(),
        };
        assert_eq!(selection.binding, binding);
        let (output, _) = transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![]);
        assert!(
            transaction_frame_at_width(
                &context,
                &mut editor,
                &rtc,
                width,
                click(text_position(&output, "+ Add"))
            )
            .1
            .is_empty()
        );
        assert!(editor.artifacts.is_empty());
        assert!(editor.artifact_prepared(&selection, preview()));
        let (output, _) = transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![]);
        assert_text_visible(&output, "Prepared", width);
        assert!(
            transaction_frame_at_width(
                &context,
                &mut editor,
                &rtc,
                width,
                click(text_position(&output, "+ Add"))
            )
            .1
            .is_empty()
        );
        assert_eq!(editor.artifacts.len(), 1);
        let (output, _) = transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![]);
        for label in ["Prepared", "- Remove", "Submit transaction"] {
            assert_text_visible(&output, label, width);
        }
        let (_, actions) = transaction_frame_at_width(
            &context,
            &mut editor,
            &rtc,
            width,
            click(text_position(&output, "Submit transaction")),
        );
        assert!(
            matches!(actions.as_slice(), [RtcPanelAction::SubmitUpdates { properties: None, artifacts }] if artifacts == &[selection])
        );
    }
}

#[test]
fn narrow_transaction_keeps_long_graph_selector_inside_shelf() {
    for width in [320.0, 360.0] {
        let (_, rtc, mut editor) = fixture();
        let graph = "fixture-frame-graph-with-a-long-owner-advertised-name";
        editor.candidates[0].0 = graph.into();
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        for _ in 0..3 {
            transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![]);
        }
        let (output, actions) =
            transaction_frame_at_width(&context, &mut editor, &rtc, width, vec![]);
        assert_text_visible(&output, graph, width);
        assert!(actions.is_empty());
    }
}

#[test]
fn transaction_submission_busy_retains_draft_and_never_sends_after_unblocking() {
    let (controls, rtc, mut editor) = fixture();
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    transaction_frame(&context, &mut editor, &rtc, vec![]);
    editor
        .transaction
        .as_mut()
        .unwrap()
        .drafts
        .stage(
            &PropertyKey::Name("loop:count".into()),
            PropertyValue::Integer(42),
            &controls,
            &rtc,
        )
        .unwrap();
    editor.set_submission_busy(true);
    let (paint, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    let (_, actions) = transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&paint, "Submit transaction")),
    );
    assert!(actions.is_empty());
    assert!(editor.transaction.as_ref().unwrap().drafts.has_drafts());
    editor.set_submission_busy(false);
    let (paint, actions) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    assert!(actions.is_empty(), "unblocking must never submit a draft");
    let (_, actions) = transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&paint, "Submit transaction")),
    );
    assert_command(&actions, "loop:count", 42);
}

#[test]
fn graph_settings_submission_busy_disables_edits_without_consuming_a_change() {
    let mut fixture = GraphFixture::new(true);
    fixture.open_controls(true, false);
    fixture.rtc_panel.set_submission_busy(true);
    let (paint, _, _) = fixture.render(true, false, vec![]);
    let (_, intents, actions) =
        fixture.render(true, false, click(checkbox_position(&paint, "Enabled")));
    assert!(intents.is_empty() && actions.is_empty());
    fixture.rtc_panel.set_submission_busy(false);
    let (paint, intents, actions) = fixture.render(true, false, vec![]);
    assert!(
        intents.is_empty() && actions.is_empty(),
        "unblocking must not send"
    );
    let (_, intents, actions) =
        fixture.render(true, false, click(checkbox_position(&paint, "Enabled")));
    assert!(intents.is_empty());
    assert!(
        matches!(actions.as_slice(), [RtcPanelAction::Command(RtcCommand::PropertiesSet { values, .. })]
        if values.get("loop:enabled") == Some(&RtcScalar::Bool(true)))
    );
}

#[test]
fn transaction_reload_paint_is_stable_during_background_reads() {
    let (_, mut rtc, mut editor) = fixture();
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    transaction_frame(&context, &mut editor, &rtc, vec![]);
    transaction_frame(&context, &mut editor, &rtc, vec![]);
    let (idle, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    rtc.pending = Some(crate::rtc::RtcRequest {
        id: "background".into(),
        generation: rtc.generation,
        session_id: rtc.session_id.clone(),
        command: RtcCommand::Properties {
            graph: "processing".into(),
        },
    });
    rtc.pending_observation = true;
    let (reading, actions) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    assert!(actions.is_empty());
    let reload_paint = |output: &egui::FullOutput| {
        output.shapes.iter()
        .filter(|paint| matches!(&paint.shape, egui::Shape::Text(text) if text.galley.text() == "Reload values"))
        .cloned().collect::<Vec<_>>()
    };
    assert_eq!(
        reload_paint(&idle),
        reload_paint(&reading),
        "background reads must not change Reload paint"
    );
}

#[test]
fn transaction_reload_coalesces_and_is_fenced_to_connection_and_target() {
    for cancel in ["none", "disconnect", "generation", "session", "target"] {
        let (_, mut rtc, mut editor) = fixture();
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        transaction_frame(&context, &mut editor, &rtc, vec![]);
        let (output, _) = transaction_frame(&context, &mut editor, &rtc, vec![]);
        let position = text_position(&output, "Reload values");
        rtc.pending = Some(crate::rtc::RtcRequest {
            id: "background".into(),
            generation: rtc.generation,
            session_id: rtc.session_id.clone(),
            command: RtcCommand::Properties {
                graph: "processing".into(),
            },
        });
        rtc.pending_observation = true;
        for _ in 0..2 {
            let (_, actions) = transaction_frame(&context, &mut editor, &rtc, click(position));
            assert!(actions.is_empty(), "no concurrent request");
        }
        assert!(editor.pending_reload.is_some());
        assert!(editor.take_reload_values(&rtc).is_none());
        match cancel {
            "disconnect" => rtc.connected = false,
            "generation" => rtc.generation += 1,
            "session" => rtc.session_id = Some("replacement".into()),
            "target" => editor.transaction = None,
            _ => {}
        }
        // Cancellation also occurs while an old read remains pending.
        if cancel != "none" {
            assert!(editor.take_reload_values(&rtc).is_none());
            assert!(editor.pending_reload.is_none());
        }
        rtc.pending = None;
        rtc.pending_observation = false;
        let command = editor.take_reload_values(&rtc);
        if cancel == "none" {
            assert_eq!(
                command,
                Some(RtcCommand::Properties {
                    graph: "processing".into()
                })
            );
        } else {
            assert!(command.is_none());
        }
        assert!(
            editor.take_reload_values(&rtc).is_none(),
            "one read per click group"
        );
    }
}

#[test]
fn artifact_popup_requests_catalog_only_after_opening_and_waits_for_host_result() {
    let (_, rtc, mut editor) = fixture();
    let binding = artifact_binding("matrix");
    editor.set_parameter_bindings(std::slice::from_ref(&binding));
    editor.set_configuration(ConfigurationSnapshot {
        available: true,
        ..Default::default()
    });
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    transaction_frame(&context, &mut editor, &rtc, vec![]);
    select_artifact(&mut editor, &binding);
    let (output, actions) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    assert!(actions.is_empty());
    let (_, actions) = transaction_frame(
        &context,
        &mut editor,
        &rtc,
        click(text_position(&output, "Select artifact")),
    );
    assert!(matches!(
        actions.as_slice(),
        [RtcPanelAction::RefreshCatalog(None)]
    ));
    editor.set_configuration(ConfigurationSnapshot {
        available: true,
        catalog_requested: true,
        ..Default::default()
    });
    let (_, actions) = transaction_frame(&context, &mut editor, &rtc, vec![]);
    assert!(
        actions.is_empty(),
        "an empty response must not restart catalogue reads"
    );
}

#[test]
fn graph_controls_follow_stage_identity_and_preserve_write_keys() {
    let (mut controls, _, _) = fixture();
    let source = controls.source;
    for name in ["loop2:count", "other:limit", "global"] {
        let mut extra = controls.properties[0].clone();
        extra.info.name = name.into();
        extra.info.key = PropertyKey::Name(name.into());
        controls.properties.push(extra);
    }
    let client = ClientSnapshot {
        controls: BTreeMap::from([(source, controls.clone())]),
        ..Default::default()
    };
    let selected = client.graph_controls_for(source, Some("loop")).unwrap();
    assert_eq!(selected.properties, controls.properties[..2]);
    assert_eq!(
        client
            .graph_controls_for(source, Some("other"))
            .unwrap()
            .properties,
        controls.properties[3..4]
    );
    assert!(
        client
            .graph_controls_for(source, Some("missing"))
            .unwrap()
            .properties
            .is_empty()
    );
    assert_eq!(
        client.graph_controls_for(source, None).as_deref(),
        Some(&controls)
    );
}

#[test]
fn switching_stages_discards_hidden_edits_without_submitting() {
    let (mut controls, rtc, mut editor) = fixture();
    let context = egui::Context::default();
    let mut widgets = PropertyEditor::default();
    single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![]);
    let key = controls.properties[0].info.key.clone();
    let target = editor.single.as_mut().unwrap();
    target
        .drafts
        .stage(&key, PropertyValue::Integer(42), &controls, &rtc)
        .unwrap();
    target.completed.insert(key);
    controls.properties.clear();
    let (_, actions) = single_frame(&context, &mut editor, &mut widgets, &controls, &rtc, vec![]);
    assert!(actions.is_empty());
    let target = editor.single.as_ref().unwrap();
    assert!(!target.drafts.has_drafts());
    assert!(target.completed.is_empty());
}
