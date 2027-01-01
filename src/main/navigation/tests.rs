use super::*;
use crate::test_ui::HeadlessContext as _;
use pipewireao_gui::workspace_navigation::Panel;

fn app() -> PipeWireAoApp {
    PipeWireAoApp::new(crate::tests::example_config(), None, false)
}

fn panel_row<'a>(groups: &'a [Group<PanelTab>], tab: &PanelTab) -> Option<&'a Panel<PanelTab>> {
    groups.iter().find_map(|group| {
        group
            .panels
            .iter()
            .find(|row| &row.id == tab)
            .or_else(|| panel_row(&group.groups, tab))
    })
}

fn contains_panel(groups: &[Group<PanelTab>], tab: &PanelTab) -> bool {
    groups.iter().any(|group| {
        group.panels.iter().any(|panel| &panel.id == tab) || contains_panel(&group.groups, tab)
    })
}

#[test]
fn pyramid_and_configured_sensor_views_share_scientific_navigation() {
    let mut app = app();
    app.set_panel_preview(true);
    let groups = app.navigation_groups();
    let sensors = groups
        .iter()
        .find(|group| group.title == "Wavefront sensors")
        .unwrap();
    let high_order = sensors
        .groups
        .iter()
        .find(|group| group.title == "High-order WFS")
        .unwrap();
    assert_eq!(
        high_order
            .panels
            .iter()
            .map(|panel| panel.label.as_str())
            .collect::<Vec<_>>(),
        ["Detector image", "Calibrated pixels"]
    );
    let pyramid = sensors
        .groups
        .iter()
        .find(|group| group.title == "Pyramid WFS")
        .unwrap();
    assert_eq!(
        pyramid
            .panels
            .iter()
            .map(|panel| panel.id.clone())
            .collect::<Vec<_>>(),
        [
            PanelTab::View("pyramid-detector-image".into()),
            PanelTab::View("pyramid-calibrated-pixels".into()),
        ]
    );
    assert!(!contains_panel(
        &groups,
        &PanelTab::PyramidDifferentialSignalPreview
    ));
    assert!(!groups.iter().any(|group| group.title.contains("preview")));
    assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
}

#[test]
fn differential_study_is_not_synthesized_without_configured_pyramid_pixels() {
    let mut app = app();
    app.views.retain(|view| {
        !matches!(
            view.overlay_spec(),
            Some(pipewireao_gui::operator_view::OverlaySpec::PyramidWavefrontSensor(_))
        )
    });
    app.set_panel_preview(true);
    let groups = app.navigation_groups();
    assert!(!contains_panel(
        &groups,
        &PanelTab::PyramidDifferentialSignalPreview
    ));
    assert!(
        app.panel_choices()
            .iter()
            .all(|(tab, _)| tab != &PanelTab::PyramidDifferentialSignalPreview)
    );
    assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
}

#[test]
fn yaml_can_add_another_sensor_and_mirror_without_rust_panel_definitions() {
    let mut input: serde_json::Value =
        serde_yaml_ng::from_str(include_str!("../../../config/operator-views.example.yaml"))
            .unwrap();
    let mut sensor = input["view"].as_array().unwrap()[0].clone();
    sensor["id"] = "low-order-wavefront-sensor".into();
    sensor["title"] = "Detector image".into();
    sensor["group"] = "low-order-wfs".into();
    let mut mirror = input["view"].as_array().unwrap()[2].clone();
    mirror["id"] = "second-deformable-mirror".into();
    mirror["title"] = "Second DM".into();
    input["view"]
        .as_array_mut()
        .unwrap()
        .extend([sensor, mirror]);
    input["group"].as_array_mut().unwrap().push(
        serde_yaml_ng::from_str(
            "id: 'low-order-wfs'\ntitle: 'Low-order WFS'\nparent: 'wavefront-sensors'",
        )
        .unwrap(),
    );
    let document = pipewireao_gui::operator_view::parse_and_validate(
        &serde_yaml_ng::to_string(&input).unwrap(),
        pipewireao_gui::operator_view::ConfigLimits {
            max_views: std::num::NonZeroUsize::new(64).unwrap(),
            max_identifier_bytes: std::num::NonZeroUsize::new(96).unwrap(),
            max_title_bytes: std::num::NonZeroUsize::new(160).unwrap(),
        },
    )
    .unwrap();
    let app = PipeWireAoApp::new(
        crate::view_config::ViewConfig {
            document,
            source: "test YAML".into(),
            error: None,
        },
        None,
        true,
    );
    let groups = app.navigation_groups();
    let sensors = groups
        .iter()
        .find(|group| group.title == "Wavefront sensors")
        .unwrap();
    let low_order = sensors
        .groups
        .iter()
        .find(|group| group.title == "Low-order WFS")
        .unwrap();
    assert_eq!(
        low_order.panels[0].id,
        PanelTab::View("low-order-wavefront-sensor".into())
    );
    let mirrors = groups
        .iter()
        .find(|group| group.title == "Deformable mirrors")
        .unwrap();
    assert_eq!(mirrors.groups.len(), 2);
    for mirror in &mirrors.groups {
        assert_eq!(
            mirror
                .panels
                .iter()
                .map(|panel| panel.label.as_str())
                .collect::<Vec<_>>(),
            ["Demanded", "Applied", "Offset", "Shape control"]
        );
    }
    let first = PanelTab::View("wavefront-sensor-image".into());
    let second = PanelTab::View("low-order-wavefront-sensor".into());
    assert_ne!(
        panel_row(&groups, &first).unwrap().id,
        panel_row(&groups, &second).unwrap().id
    );
    assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
    assert!(app.client_model.snapshot().observations.is_empty());
}

#[test]
fn navigation_labels_use_group_context_and_preserve_configured_titles() {
    let app = app();
    let groups = app.navigation_groups();
    let rtc = groups.iter().find(|group| group.id == "rtc").unwrap();
    assert_eq!(rtc.panels[0].label, "Session");
    assert_eq!(rtc.panels[0].title, "RTC session");
    assert_eq!(rtc.panels[1].label, "Transaction");
    assert_eq!(rtc.panels[1].title, "RTC transaction");
    assert_eq!(rtc.panels.len(), 3);
    assert_eq!(rtc.panels[2].id, PanelTab::RequestHistory);
    assert_eq!(rtc.panels[2].label, "Request history");
    let graph = groups.iter().find(|group| group.id == "graph").unwrap();
    assert_eq!(graph.title, "PipeWire");
    assert_eq!(graph.panels[0].label, "Graph");
    assert_eq!(graph.panels[0].title, "PipeWire graph");
    assert!(!groups.iter().any(|group| group.title == "Views"));
    assert!(
        groups
            .iter()
            .any(|group| group.title == "Wavefront sensors")
    );
    for view in app.views.iter().filter(|view| !view.has_dm_panels()) {
        let row = panel_row(&groups, &PanelTab::View(view.id().into())).unwrap();
        assert_eq!(row.label, view.title());
        assert_eq!(row.title, view.title());
    }
}

#[test]
fn retired_layout_is_not_registered_or_revealed_by_navigation() {
    for tiled in [false, true] {
        let mut app = if tiled {
            PipeWireAoApp::new(crate::tests::example_config(), None, false)
        } else {
            app()
        };
        let tab = PanelTab::ActuatorLayoutStudy;
        let before_client = app.client_model.snapshot().clone();
        let before_rtc = app.rtc_model.snapshot();
        assert!(app.panel_choices().iter().all(|(known, _)| known != &tab));
        assert!(!contains_panel(&app.navigation_groups(), &tab));
        app.process_navigation_actions(vec![
            Action::Reveal(tab.clone()),
            Action::SetVisibility(tab.clone(), true),
        ]);
        assert!(!app.panel_visible(&tab));
        assert!(!contains_panel(&app.navigation_groups(), &tab));
        assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
        assert_eq!(app.client_model.snapshot().revision, before_client.revision);
        assert_eq!(
            app.client_model.snapshot().observations,
            before_client.observations
        );
        assert_eq!(app.client_model.snapshot().controls, before_client.controls);
        assert_eq!(
            app.client_model.snapshot().source_command_requests,
            before_client.source_command_requests
        );
        assert_eq!(app.rtc_model.snapshot(), before_rtc);
    }
}

#[test]
fn workstation_settings_show_display_rate_and_interaction() {
    let mut app = app();
    let context = egui::Context::default();
    let _ = context.run_test_ui(Default::default(), |ui| {
        pipewireao_gui::workstation_menu::show_settings(
            ui,
            pipewireao_gui::workstation_menu::Settings {
                show_source_control_tooltips: &mut app.show_source_control_tooltips,
                display_period: &mut app.update_rate,
                can_change_rate: true,
            },
        );
    });
    let output = context.run_test_ui(Default::default(), |ui| {
        pipewireao_gui::workstation_menu::show_settings(
            ui,
            pipewireao_gui::workstation_menu::Settings {
                show_source_control_tooltips: &mut app.show_source_control_tooltips,
                display_period: &mut app.update_rate,
                can_change_rate: true,
            },
        );
    });
    let labels = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(labels.contains(&"Display rate"));
    assert!(labels.contains(&"30 Hz"));
    assert!(!labels.contains(&"Update rate"));
    assert!(!labels.contains(&"Access"));
    assert!(!labels.contains(&"Enable direct PipeWire controls"));
    assert!(!app.direct_engineering_access);
}

fn pointer_click(pos: egui::Pos2) -> egui::RawInput {
    egui::RawInput {
        events: vec![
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
        ],
        ..Default::default()
    }
}

#[test]
fn dock_tab_click_updates_tree_selection_without_rtc_requests() {
    let mut app = app();
    app.reveal_panel(PanelTab::RtcSession);
    app.reveal_panel(PanelTab::Graph);
    app.navigation.select(PanelTab::Graph);
    let context = egui::Context::default();
    let _ = context.run_test_ui(Default::default(), |ui| app.show_dock_area(ui));
    let output = context.run_test_ui(Default::default(), |ui| app.show_dock_area(ui));
    let position = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "RTC session" => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            _ => None,
        })
        .expect("dock tab title is rendered");
    let before_rtc = app.rtc_model.snapshot();
    let _ = context.run_test_ui(pointer_click(position), |ui| app.show_dock_area(ui));
    assert_eq!(app.navigation.selected(), Some(&PanelTab::RtcSession));
    assert_eq!(app.rtc_model.snapshot(), before_rtc);
    assert!(app.rtc_session.active.is_none());
}

#[test]
fn search_matches_title_identity_and_declared_bindings() {
    let app = app();
    let view_id = app
        .views
        .iter()
        .find(|view| view.kind() == "video_source")
        .unwrap()
        .id();
    let tab = PanelTab::View(view_id.into());
    let title = app
        .panel_choices()
        .into_iter()
        .find(|(id, _)| id == &tab)
        .unwrap()
        .1;
    let groups = app.navigation_groups();
    let details = &panel_row(&groups, &tab).unwrap().details;
    assert!(matches_search("", &title, details));
    assert!(matches_search(view_id, &title, details));
    let binding = app
        .views
        .iter()
        .find(|view| view.id() == view_id)
        .unwrap()
        .source_binding()
        .unwrap();
    assert!(matches_search(
        &format!("{} {}", binding.node_name, binding.media_name).to_lowercase(),
        &title,
        details
    ));
    assert!(!matches_search("no-such-binding", &title, details));
}

#[test]
fn component_status_search_includes_its_declared_target_component() {
    let app = app();
    let view = app
        .views
        .iter()
        .find(|view| view.kind() == "component_status")
        .expect("example config declares a component-status placeholder");
    let tab = PanelTab::View(view.id().to_owned());
    let title = app
        .panel_choices()
        .into_iter()
        .find(|(id, _)| id == &tab)
        .unwrap()
        .1;
    let groups = app.navigation_groups();
    let details = &panel_row(&groups, &tab).unwrap().details;

    assert_eq!(view.target_component(), Some("correction-controller"));
    assert!(matches_search("correction-controller", &title, details));
}

#[test]
fn navigation_choices_follow_configuration_replacement() {
    let mut app = app();
    let removed_id = app
        .views
        .iter()
        .find(|view| view.kind() == "video_source")
        .unwrap()
        .id()
        .to_owned();
    let removed = PanelTab::View(removed_id.clone());
    assert!(app.panel_choices().iter().any(|(tab, _)| tab == &removed));
    let config = crate::tests::example_config();
    let next = config
        .document
        .views()
        .iter()
        .filter(|view| view.id() != removed_id)
        .cloned()
        .map(pipewireao_gui::view_panel::ViewPanel::new)
        .collect();
    crate::workspace::replace_view_panels(&mut app.views, next);
    assert!(!app.panel_choices().iter().any(|(tab, _)| tab == &removed));
}

#[test]
fn hierarchy_preserves_configured_dm_products_and_exact_panel_identities() {
    let app = app();
    let groups = app.navigation_groups();
    let mirrors = groups
        .iter()
        .find(|group| group.title == "Deformable mirrors")
        .unwrap();
    for view in app.views.iter().filter(|view| view.has_dm_panels()) {
        let group = mirrors
            .groups
            .iter()
            .find(|group| group.id == format!("view.{}", view.id()))
            .unwrap();
        assert_eq!(group.title, view.title());
        assert_eq!(
            group
                .panels
                .iter()
                .map(|panel| (&panel.id, panel.label.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (&PanelTab::View(view.id().into()), "Demanded"),
                (&PanelTab::DmApplied(view.id().into()), "Applied"),
                (&PanelTab::DmOffset(view.id().into()), "Offset"),
                (&PanelTab::DmControl(view.id().into()), "Shape control"),
            ]
        );
        assert_eq!(
            group.panels[0].title,
            format!("{} · Demanded", view.title())
        );
    }
    fn collect(groups: &[Group<PanelTab>], ids: &mut Vec<PanelTab>) {
        for group in groups {
            ids.extend(group.panels.iter().map(|panel| panel.id.clone()));
            collect(&group.groups, ids);
        }
    }
    let mut ids = Vec::new();
    collect(&groups, &mut ids);
    let choices = app.panel_choices();
    assert_eq!(ids.len(), choices.len());
    for (tab, _) in choices {
        assert_eq!(ids.iter().filter(|id| **id == tab).count(), 1);
    }
}

#[test]
fn workspace_actions_preserve_pending_rtc_and_view_state() {
    let mut app = app();
    app.rtc_model.connect();
    app.rtc_model
        .request(pipewireao_gui::rtc::RtcCommand::Status)
        .unwrap();
    let before_rtc = app.rtc_model.snapshot();
    let before_presentations = app
        .views
        .iter()
        .map(|view| view.presentation())
        .collect::<Vec<_>>();
    let tab = PanelTab::RtcSession;
    app.navigation.select(tab.clone());
    app.process_navigation_actions(vec![Action::Reveal(tab.clone())]);
    app.set_panel_visibility(tab.clone(), false);
    assert_eq!(app.navigation.selected(), Some(&tab));
    assert_eq!(app.rtc_model.snapshot(), before_rtc);
    assert_eq!(
        app.views
            .iter()
            .map(|view| view.presentation())
            .collect::<Vec<_>>(),
        before_presentations
    );
    assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
}

#[test]
fn selected_removed_view_is_cleared_even_when_tree_is_hidden() {
    let mut app = app();
    let tab = PanelTab::View(app.views[0].id().into());
    app.navigation.select(tab);
    crate::workspace::replace_view_panels(&mut app.views, Vec::new());
    app.workspace_layout.set_open(false);
    let context = egui::Context::default();
    let _ = context.run_test_ui(Default::default(), |ui| app.show_workspace(ui));
    assert_eq!(app.navigation.selected(), None);
}

#[test]
fn runtime_chart_creation_registers_a_removable_tile_and_retains_the_configured_views() {
    use pipewireao_gui::client::{
        AdapterEvent, ConnectionGeneration, GraphSnapshot, NodeIdentity, NodeSnapshot,
    };
    let mut app = app();
    let before = app.views.len();
    let generation = ConnectionGeneration(1);
    app.client_model.reduce_event(AdapterEvent::Graph {
        generation,
        revision: 1,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                identity: Some(NodeIdentity::new(generation, 10)),
                name: "test-source".into(),
                media_name: "signal".into(),
                media_class: "Data/Source".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
    });
    let ctx = egui::Context::default();
    let mut selected = None;
    let mut draw = |input| {
        let mut origin = egui::Pos2::ZERO;
        let output = ctx.run_test_ui(input, |ui| {
            origin = ui.next_widget_position();
            if let Some(AddChoice::Chart(kind, source)) =
                add_menu(ui, app.client_model.snapshot(), None, None, &app.views)
            {
                selected = Some((kind, *source));
            }
        });
        (origin, output)
    };
    let (origin, _) = draw(Default::default());
    draw(pointer_click(origin + egui::vec2(10., 10.)));
    let label = |output: egui::FullOutput, name: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(t) if t.galley.text() == name => {
                    Some(t.pos + t.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("picker did not show {name}"))
    };
    let root = draw(Default::default()).1;
    assert!(!root.shapes.iter().any(|s| matches!(&s.shape,
        egui::Shape::Text(t) if t.galley.text().contains("test-source"))));
    let xy = label(root, "X–Y…");
    draw(pointer_click(xy));
    draw(Default::default());
    let back = label(draw(Default::default()).1, "Back");
    draw(pointer_click(back));
    let xy = label(draw(Default::default()).1, "X–Y…");
    draw(pointer_click(xy));
    draw(Default::default());
    let signal = label(draw(Default::default()).1, "signal");
    draw(pointer_click(signal));
    let (kind, source) = selected.unwrap();
    assert_eq!(kind, ChartKind::Xy);
    app.create_chart(kind, source);
    let tab = PanelTab::View("runtime-chart-1".into());
    assert_eq!(app.navigation.selected(), Some(&tab));
    assert!(app.tiles_workspace.as_ref().unwrap().displayed(&tab));
    let groups = app.navigation_groups();
    let row = panel_row(&groups, &tab).unwrap();
    assert!(row.removable);
    assert_eq!(row.title, "X–Y 1 · signal");
    assert!(row.details.contains("test-source"));
    app.process_navigation_actions(vec![Action::Rename(tab.clone(), "Spot motion".into())]);
    let groups = app.navigation_groups();
    let row = panel_row(&groups, &tab).unwrap();
    assert_eq!(row.label, "Spot motion");
    assert!(row.details.contains("test-source"));
    app.process_navigation_actions(vec![Action::Rename(tab.clone(), "X".repeat(161))]);
    assert!(app.workspace_notice.as_ref().unwrap().contains("160 bytes"));
    assert_eq!(
        panel_row(&app.navigation_groups(), &tab).unwrap().title,
        "Spot motion"
    );
    app.process_navigation_actions(vec![Action::Rename(tab.clone(), String::new())]);
    assert_eq!(
        panel_row(&app.navigation_groups(), &tab).unwrap().title,
        "X–Y 1 · signal"
    );
    let configured = pipewireao_gui::view_panel::ViewPanel::from_document(&app.view_document);
    crate::workspace::replace_view_panels(&mut app.views, configured);
    assert!(contains_panel(&app.navigation_groups(), &tab));
    app.edit_workspace_view(&tab, true);
    assert_eq!(app.views.len(), before);
    assert!(!contains_panel(&app.navigation_groups(), &tab));
    assert!(!app.tiles_workspace.as_ref().unwrap().displayed(&tab));
}

#[test]
fn navigator_click_opens_without_connecting_or_mutating_models() {
    let mut app = app();
    let tab = PanelTab::RtcSession;
    let context = egui::Context::default();
    let before_client = app.client_model.snapshot().clone();
    let before_rtc = app.rtc_model.snapshot();
    let mut output = None;
    for _ in 0..2 {
        output = Some(context.run_test_ui(egui::RawInput::default(), |ui| {
            app.show_panel_navigation(ui)
        }));
    }
    let position = output
        .unwrap()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Session" => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            _ => None,
        })
        .expect("navigator renders the existing panel title");
    let _ = context.run_test_ui(pointer_click(position), |ui| app.show_panel_navigation(ui));
    assert_eq!(app.navigation.selected(), Some(&tab));
    assert!(app.panel_visible(&tab));
    assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
    assert_eq!(app.client_model.snapshot().revision, before_client.revision);
    assert_eq!(
        app.client_model.snapshot().observations,
        before_client.observations
    );
    assert_eq!(app.client_model.snapshot().controls, before_client.controls);
    assert_eq!(
        app.client_model.snapshot().source_command_requests,
        before_client.source_command_requests
    );
    assert_eq!(app.rtc_model.snapshot(), before_rtc);
    assert!(!app.direct_engineering_access);
}

#[test]
fn long_panel_titles_truncate_and_remain_clickable_at_narrow_widths() {
    for width in [160.0, 220.0] {
        for visuals in [egui::Visuals::light(), egui::Visuals::dark()] {
            for zoom in [1.0, 1.35] {
                let mut app = app();
                let mut spec = crate::tests::example_config()
                    .document
                    .views()
                    .iter()
                    .find(|view| {
                        matches!(
                            view,
                            pipewireao_gui::operator_view::OperatorViewSpec::VideoSource(_)
                        )
                    })
                    .unwrap()
                    .clone();
                if let pipewireao_gui::operator_view::OperatorViewSpec::VideoSource(view) =
                    &mut spec
                {
                    view.title = "High-order Shack-Hartmann Wavefront Sensor Detector".into();
                }
                let index = app
                    .views
                    .iter()
                    .position(|view| view.kind() == "video_source")
                    .unwrap();
                app.views[index] = pipewireao_gui::view_panel::ViewPanel::new(spec);
                let view = app
                    .views
                    .iter()
                    .find(|view| view.kind() == "video_source")
                    .expect("configured long Shack-Hartmann title");
                let tab = PanelTab::View(view.id().to_owned());
                let title = app
                    .panel_choices()
                    .into_iter()
                    .find(|(candidate, _)| candidate == &tab)
                    .unwrap()
                    .1;
                app.navigation.search = view.id().to_owned();
                app.set_panel_visibility(tab.clone(), false);

                let context = egui::Context::default();
                context.set_visuals(visuals.clone());
                context.set_zoom_factor(zoom);
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 900.0),
                    )),
                    ..Default::default()
                };
                let _ = context.run_test_ui(input.clone(), |ui| {
                    ui.set_width(width);
                    app.show_panel_navigation(ui);
                });
                let output = context.run_test_ui(input, |ui| {
                    ui.set_width(width);
                    app.show_panel_navigation(ui);
                });
                let title_shape = output
                    .shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) if text.galley.text() == title => {
                            Some((clipped.clip_rect, text.pos, text.galley.size()))
                        }
                        _ => None,
                    })
                    .expect("complete panel title is retained in the truncated galley");
                let (sidebar_clip, title_position, title_size) = title_shape;
                let title_rect = egui::Rect::from_min_size(title_position, title_size);
                assert!(
                    sidebar_clip.contains_rect(title_rect),
                    "title bounds {title_rect:?} exceed {width}px sidebar clip {sidebar_clip:?} at zoom {zoom}"
                );

                let before_client = app.client_model.snapshot().clone();
                let before_rtc = app.rtc_model.snapshot();
                let click = title_position + title_size * 0.5;
                let _ = context.run_test_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 900.0),
                        )),
                        ..pointer_click(click)
                    },
                    |ui| {
                        ui.set_width(width);
                        app.show_panel_navigation(ui);
                    },
                );

                assert_eq!(app.navigation.selected(), Some(&tab));
                assert!(app.panel_visible(&tab));
                let _ = context.run_test_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 900.0),
                        )),
                        ..pointer_click(click)
                    },
                    |ui| {
                        ui.set_width(width);
                        app.show_panel_navigation(ui);
                    },
                );
                assert_eq!(app.active_settings_target(), Some(tab.clone()));
                assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
                assert_eq!(app.client_model.snapshot().revision, before_client.revision);
                assert_eq!(
                    app.client_model.snapshot().observations,
                    before_client.observations
                );
                assert_eq!(app.client_model.snapshot().controls, before_client.controls);
                assert_eq!(
                    app.client_model.snapshot().source_command_requests,
                    before_client.source_command_requests
                );
                assert_eq!(app.rtc_model.snapshot(), before_rtc);
            }
        }
    }
}

#[test]
fn rtc_navigation_exposes_transaction_and_ignores_retired_controls_actions() {
    let mut app = app();
    let groups = app.navigation_groups();
    let rtc = groups.iter().find(|group| group.id == "rtc").unwrap();
    assert_eq!(rtc.panels.len(), 3);
    assert_eq!(rtc.panels[2].id, PanelTab::RequestHistory);
    assert_eq!(rtc.panels[2].label, "Request history");
    assert_eq!(rtc.panels[0].id, PanelTab::RtcSession);
    assert_eq!(rtc.panels[1].id, PanelTab::RtcTransaction);
    assert_eq!(rtc.panels[1].label, "Transaction");
    assert!(!rtc.panels[1].visible);
    assert!(contains_panel(&groups, &PanelTab::RtcTransaction));
    assert!(
        app.panel_choices()
            .iter()
            .any(|(tab, _)| *tab == PanelTab::RtcTransaction)
    );
    assert!(
        app.panel_choices()
            .iter()
            .all(|(tab, _)| *tab != PanelTab::RtcGraphControls)
    );
    let before = serde_json::to_value(app.tiles_workspace.as_ref().unwrap().capture()).unwrap();
    app.process_navigation_actions(vec![
        Action::Reveal(PanelTab::RtcGraphControls),
        Action::SetVisibility(PanelTab::RtcGraphControls, true),
    ]);
    assert_eq!(
        serde_json::to_value(app.tiles_workspace.as_ref().unwrap().capture()).unwrap(),
        before
    );
    assert!(!app.panel_visible(&PanelTab::RtcGraphControls));
}

#[test]
fn profiling_is_searchable_without_opening_the_graph() {
    use pipewireao_gui::profiling::ProfileView;
    let app = app();
    let groups = app.navigation_groups();
    let group = groups.iter().find(|g| g.title == "Profiling").unwrap();
    assert_eq!(group.panels.len(), ProfileView::ALL.len());
    for view in ProfileView::ALL {
        let entry = panel_row(&groups, &PanelTab::Profiling(view)).unwrap();
        assert!(!entry.visible);
        assert!(entry.matches(view.title(), "Profiling"));
    }
    assert!(
        panel_row(&groups, &PanelTab::Profiling(ProfileView::Controller))
            .unwrap()
            .matches("cuda", "")
    );
}
