use super::*;
use crate::client::{ConnectionGeneration, ConnectionStatus};
use crate::test_ui::HeadlessContext as _;

fn configured_panel(id: &str) -> ViewPanel {
    let document = crate::operator_view::parse_and_validate(
        include_str!("../../../../config/operator-views.example.yaml"),
        crate::operator_view::ConfigLimits {
            max_views: std::num::NonZeroUsize::new(64).unwrap(),
            max_identifier_bytes: std::num::NonZeroUsize::new(96).unwrap(),
            max_title_bytes: std::num::NonZeroUsize::new(160).unwrap(),
        },
    )
    .unwrap();
    ViewPanel::from_document(&document)
        .into_iter()
        .find(|panel| panel.id() == id)
        .unwrap()
}

mod details;

fn text_position(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
    match shape {
        egui::Shape::Text(text) if text.galley.text() == label => {
            Some(text.pos + text.galley.rect.center().to_vec2())
        }
        egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| text_position(shape, label)),
        _ => None,
    }
}

fn label_position(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
    output
        .shapes
        .iter()
        .find_map(|shape| text_position(&shape.shape, label))
}

fn click(position: egui::Pos2) -> Vec<egui::Event> {
    let mut events = vec![egui::Event::PointerMoved(position)];
    events.extend([true, false].map(|pressed| egui::Event::PointerButton {
        pos: position,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }));
    events
}

fn render(
    context: &egui::Context,
    panel: &mut ViewPanel,
    snapshot: &ClientSnapshot,
    content: PanelContent,
    parent: &str,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, Vec<ClientIntent>) {
    let mut intents = Vec::new();
    let output = context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100.0, 1400.0),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            ui.push_id(parent, |ui| {
                panel.show_content(
                    ui,
                    snapshot,
                    ViewPanelOptions {
                        show_tooltips: true,
                        direct_engineering_access: true,
                        content,
                    },
                    &mut intents,
                );
            });
        },
    );
    (output, intents)
}

#[test]
fn pixel_display_and_settings_share_preview_state_without_duplicate_controls() {
    for id in ["wavefront-sensor-image", "calibrated-pixels"] {
        let context = egui::Context::default();
        let mut panel = configured_panel(id);
        panel.set_panel_preview(true);
        let snapshot = ClientSnapshot::default();
        render(
            &context,
            &mut panel,
            &snapshot,
            PanelContent::Combined,
            "dock",
            vec![],
        );
        let before = panel.presentation();
        for content in [
            PanelContent::Display,
            PanelContent::Settings,
            PanelContent::Combined,
        ] {
            let (output, intents) =
                render(&context, &mut panel, &snapshot, content, "dock", vec![]);
            assert!(intents.is_empty());
            for label in ["Layers", "Metadata", "Details"] {
                assert_eq!(
                    label_position(&output, label).is_some(),
                    content != PanelContent::Display
                );
            }
            assert_eq!(
                label_position(&output, "Preview").is_some(),
                content != PanelContent::Settings,
            );
            assert_eq!(panel.presentation(), before);
        }
    }
}

#[test]
fn pixel_and_dm_panels_do_not_offer_background_history() {
    for id in [
        "wavefront-sensor-image",
        "calibrated-pixels",
        "deformable-mirror",
    ] {
        let context = egui::Context::default();
        let mut panel = configured_panel(id);
        panel.set_panel_preview(true);
        assert!(!panel.background_history_enabled());
        for _ in 0..2 {
            let (output, intents) = render(
                &context,
                &mut panel,
                &ClientSnapshot::default(),
                PanelContent::Settings,
                "workspace-settings",
                vec![],
            );
            assert!(intents.is_empty());
            assert!(label_position(&output, "Keep history in background").is_none());
        }
    }
}

#[test]
fn settings_category_state_survives_content_and_parent_changes() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut panel = configured_panel("wavefront-sensor-image");
    panel.set_panel_preview(true);
    let snapshot = ClientSnapshot::default();
    render(
        &context,
        &mut panel,
        &snapshot,
        PanelContent::Combined,
        "dock",
        vec![],
    );
    let (output, _) = render(
        &context,
        &mut panel,
        &snapshot,
        PanelContent::Combined,
        "dock",
        vec![],
    );
    assert!(label_position(&output, "Overlay opacity").is_some());
    let position = label_position(&output, "Layers").unwrap();
    render(
        &context,
        &mut panel,
        &snapshot,
        PanelContent::Combined,
        "dock",
        vec![egui::Event::PointerMoved(position)],
    );
    render(
        &context,
        &mut panel,
        &snapshot,
        PanelContent::Combined,
        "dock",
        click(position),
    );
    let (closed, _) = render(
        &context,
        &mut panel,
        &snapshot,
        PanelContent::Combined,
        "dock",
        vec![],
    );
    assert!(
        label_position(&closed, "Overlay opacity").is_none(),
        "the initial Layers click did not close the category"
    );
    render(
        &context,
        &mut panel,
        &snapshot,
        PanelContent::Display,
        "detached",
        vec![],
    );
    for (content, parent) in [
        (PanelContent::Settings, "workspace-settings"),
        (PanelContent::Combined, "detached"),
    ] {
        let (output, _) = render(&context, &mut panel, &snapshot, content, parent, vec![]);
        assert!(label_position(&output, "Layers").is_some());
        assert!(
            label_position(&output, "Overlay opacity").is_none(),
            "category state reset for {content:?}"
        );
    }
}

#[test]
fn simultaneous_display_and_settings_have_distinct_containers_and_stable_controls() {
    for id in [
        "wavefront-sensor-image",
        "calibrated-pixels",
        "deformable-mirror",
    ] {
        let context = egui::Context::default();
        let mut panel = configured_panel(id);
        panel.set_panel_preview(true);
        let root = if panel.has_dm_panels() {
            egui::Id::unique((
                "operator-view-content",
                id,
                DeformableMirrorValues::Demanded,
            ))
        } else {
            egui::Id::unique(("operator-view-content", id))
        };
        render(
            &context,
            &mut panel,
            &ClientSnapshot::default(),
            PanelContent::Display,
            "warm",
            vec![],
        );
        let before = panel.presentation();
        for _ in 0..2 {
            let _ = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 1000.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    for (content, x, width) in [
                        (PanelContent::Display, 0.0, 850.0),
                        (PanelContent::Settings, 900.0, 450.0),
                    ] {
                        let rect = egui::Rect::from_min_size(
                            egui::pos2(x, 0.0),
                            egui::vec2(width, 1000.0),
                        );
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                        child.set_clip_rect(rect);
                        panel.show_content(
                            &mut child,
                            &ClientSnapshot::default(),
                            ViewPanelOptions {
                                content,
                                show_tooltips: true,
                                direct_engineering_access: false,
                            },
                            &mut vec![],
                        );
                    }
                    // Query while this pass is active: end_pass swaps the widget registries.
                    let display = context
                        .read_response(root.with(PanelContent::Display as u8).with(ui.layer_id()))
                        .unwrap();
                    let settings = context
                        .read_response(root.with(PanelContent::Settings as u8).with(ui.layer_id()))
                        .unwrap();
                    assert!(
                        display.interact_rect.right() <= settings.interact_rect.left(),
                        "split root containers overwrote one another: {id} display {:?}, settings {:?}",
                        display.interact_rect,
                        settings.interact_rect
                    );
                },
            );
        }
        assert_eq!(panel.presentation(), before);
    }
}

#[test]
fn painting_never_requests_or_stops_native_observation() {
    for id in ["wavefront-sensor-image", "calibrated-pixels"] {
        let context = egui::Context::default();
        let mut panel = configured_panel(id);
        let binding = panel.source_binding().unwrap().clone();
        let source = NodeIdentity::new(ConnectionGeneration(1), 10);
        let snapshot = ClientSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                identity: Some(source),
                name: binding.node_name,
                media_name: binding.media_name,
                media_class: if matches!(panel.state, super::ViewState::VideoSource { .. }) {
                    "Video/Source"
                } else {
                    "Data/Source"
                }
                .into(),
                has_controls: matches!(panel.state, super::ViewState::VideoSource { .. }),
                ..Default::default()
            }],
            ..Default::default()
        };
        panel.update(&snapshot);
        let (settings, intents) = render(
            &context,
            &mut panel,
            &snapshot,
            PanelContent::Settings,
            "settings",
            vec![],
        );
        assert!(intents.is_empty());
        assert!(label_position(&settings, "Source").is_some());
        for content in [PanelContent::Display, PanelContent::Combined] {
            let (_, intents) = render(&context, &mut panel, &snapshot, content, "dock", vec![]);
            assert!(intents.is_empty(), "painting must not request observations");
        }
        let mut intents = Vec::new();
        panel.request_observations(&mut intents);
        assert!(
            matches!(intents.as_slice(), [ClientIntent::RequestObservation { source: requested, .. }] if *requested == source)
        );
        panel.update(&ClientSnapshot::default());
        let (_, intents) = render(
            &context,
            &mut panel,
            &ClientSnapshot::default(),
            PanelContent::Settings,
            "settings",
            vec![],
        );
        assert!(intents.is_empty());
    }
}

#[test]
fn dm_values_and_shape_control_keep_state_across_split_content() {
    let context = egui::Context::default();
    let mut panel = configured_panel("deformable-mirror");
    panel.set_panel_preview(true);
    let mut presentation = panel.presentation().unwrap();
    let ViewPresentation::DeformableMirrorActuatorMap {
        applied_presentation,
        offset_presentation,
        ..
    } = &mut presentation
    else {
        unreachable!()
    };
    applied_presentation.as_mut().unwrap().smooth = true;
    offset_presentation.as_mut().unwrap().remove_piston = true;
    assert!(panel.restore_presentation(&presentation));
    for (values, summary) in [
        (DeformableMirrorValues::Demanded, "Demanded values"),
        (DeformableMirrorValues::Applied, "Applied values"),
        (DeformableMirrorValues::EngineeringOffset, "Offset values"),
    ] {
        for content in [PanelContent::Display, PanelContent::Settings] {
            let output = context.run_test_ui(egui::RawInput::default(), |ui| {
                panel.show_dm_values_content(ui, values, content)
            });
            assert_eq!(
                label_position(&output, "Display").is_some(),
                content == PanelContent::Settings
            );
            assert_eq!(
                label_position(&output, summary).is_some(),
                content == PanelContent::Display
            );
        }
    }
    assert_eq!(panel.presentation(), Some(presentation.clone()));
    for content in [PanelContent::Display, PanelContent::Settings] {
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            panel.show_dm_control_content(ui, content)
        });
        assert_eq!(
            label_position(&output, "Offset values").is_some(),
            content == PanelContent::Display
        );
        assert_eq!(
            label_position(&output, "Shape contributions").is_some(),
            content == PanelContent::Settings
        );
    }
    assert_eq!(panel.presentation(), Some(presentation));
    let output = context.run_test_ui(egui::RawInput::default(), |ui| panel.show_dm_control(ui));
    assert!(label_position(&output, "Offset values").is_some());
    assert!(label_position(&output, "Shape contributions").is_some());
}

#[test]
fn shape_control_search_reveals_both_fourier_cycle_fields() {
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut panel = configured_panel("deformable-mirror");
    panel.set_panel_preview(true);
    let mut render = |query: &str| {
        context.run_test_ui(egui::RawInput::default(), |ui| {
            let id = ui.make_persistent_id(("settings-search", "shape-control"));
            ui.data_mut(|data| data.insert_temp(id, query.to_owned()));
            crate::settings_search::show(ui, "shape-control", |ui| {
                panel.show_dm_control_content(ui, PanelContent::Settings);
            });
        })
    };
    assert!(label_position(&render(""), "X cycles").is_none());
    for query in ["CyClEs", "x cyc", "y cyc", "phase", "amplit"] {
        let output = render(query);
        assert!(label_position(&output, "X cycles").is_some());
        assert!(label_position(&output, "Y cycles").is_some());
    }
    assert!(label_position(&render("select act"), "Manual actuator offsets").is_some());
    assert!(label_position(&render("coarse adj"), "Coarse adjustment").is_some());
    assert!(label_position(&render(""), "X cycles").is_none());
}
