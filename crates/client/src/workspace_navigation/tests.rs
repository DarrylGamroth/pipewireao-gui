use super::*;
use crate::test_ui::HeadlessContext as _;

fn groups() -> Vec<Group<u32>> {
    vec![Group {
        id: "configured".into(),
        title: "Configured views".into(),
        panels: Vec::new(),
        groups: vec![Group {
            id: "camera".into(),
            title: "Video/Source".into(),
            groups: Vec::new(),
            panels: vec![
                Panel {
                    id: 7,
                    label: "Detector".into(),
                    title: "WFS detector image".into(),
                    status: "PipeWire offline".into(),
                    details: "source: wfs / image".into(),
                    visible: true,
                    chart: false,
                    removable: false,
                },
                Panel {
                    id: 8,
                    label: "Detector detail".into(),
                    title: "Detector detail".into(),
                    status: "PipeWire offline".into(),
                    details: "source: wfs / image".into(),
                    visible: true,
                    chart: false,
                    removable: false,
                },
            ],
        }],
    }]
}

#[test]
fn rename_shortcut_targets_only_the_selected_chart() {
    let mut groups = groups();
    let context = egui::Context::default();
    let mut navigation = Navigation::default();
    navigation.select(7);
    let mut actions = Vec::new();
    let key = |key| egui::RawInput {
        events: vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let _ = context.run_test_ui(key(egui::Key::F3), |ui| {
        actions.extend(navigation.show(ui, &groups))
    });
    assert!(navigation.rename.is_none());
    groups[0].groups[0].panels[0].chart = true;
    let _ = context.run_test_ui(key(egui::Key::F3), |ui| {
        actions.extend(navigation.show(ui, &groups))
    });
    assert_eq!(navigation.rename, Some((7, "WFS detector image".into())));
    navigation.rename.as_mut().unwrap().1 = "New plot".into();
    let _ = context.run_test_ui(key(egui::Key::Enter), |ui| {
        actions.extend(navigation.show(ui, &groups))
    });
    assert_eq!(actions, vec![Action::Rename(7, "New plot".into())]);
    assert!(navigation.rename.is_none());
}

#[test]
fn visibility_checkbox_requests_only_a_visibility_change() {
    let context = egui::Context::default();
    let mut navigation = Navigation::default();
    navigation.select(8);
    let panel = Panel {
        id: 7,
        label: "Detector".into(),
        title: "WFS detector image".into(),
        status: "PipeWire offline".into(),
        details: "source: wfs / image".into(),
        visible: true,
        chart: false,
        removable: false,
    };
    let mut icon_rect = egui::Rect::NOTHING;
    let mut actions = Vec::new();
    let _ = context.run_test_ui(Default::default(), |ui| {
        icon_rect = navigation.show_panel(ui, &panel, ui.max_rect().right(), &mut actions);
    });

    let _ = context.run_test_ui(click(icon_rect.center(), 1.0), |ui| {
        navigation.show_panel(ui, &panel, ui.max_rect().right(), &mut actions);
    });

    assert_eq!(navigation.selected(), Some(&8));
    assert_eq!(actions, vec![Action::SetVisibility(7, false)]);
}

#[test]
fn hidden_panels_remain_searchable_and_revealable() {
    let context = egui::Context::default();
    let mut groups = groups();
    groups[0].groups[0].panels[0].visible = false;
    let mut navigation = Navigation {
        search: "detector".into(),
        ..Default::default()
    };
    let output = context.run_test_ui(Default::default(), |ui| {
        navigation.show(ui, &groups);
    });
    let position = text_position(&output, "Detector");
    let mut actions = Vec::new();
    let _ = context.run_test_ui(click(position, 1.0), |ui| {
        actions = navigation.show(ui, &groups);
    });
    assert_eq!(navigation.selected(), Some(&7));
    assert_eq!(actions, vec![Action::Reveal(7)]);
}

fn text_position(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            _ => None,
        })
        .expect("expected UI text is rendered")
}

fn click(pos: egui::Pos2, time: f64) -> egui::RawInput {
    egui::RawInput {
        time: Some(time),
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
fn clicking_panel_selects_and_reveals_on_each_click() {
    let context = egui::Context::default();
    let groups = groups();
    let mut navigation = Navigation::default();
    let _ = context.run_test_ui(Default::default(), |ui| {
        navigation.show(ui, &groups);
    });
    let output = context.run_test_ui(Default::default(), |ui| {
        navigation.show(ui, &groups);
    });
    let pos = text_position(&output, "Detector");
    let mut actions = Vec::new();
    let _ = context.run_test_ui(click(pos, 1.0), |ui| {
        actions = navigation.show(ui, &groups);
    });
    assert_eq!(navigation.selected(), Some(&7));
    assert_eq!(actions, vec![Action::Reveal(7)]);
    let _ = context.run_test_ui(click(pos, 2.0), |ui| {
        actions = navigation.show(ui, &groups);
    });
    assert_eq!(actions, vec![Action::Reveal(7)]);
}

#[test]
fn panel_labels_share_a_left_edge_regardless_of_selection_or_width() {
    for width in [200.0, 360.0] {
        for selected in [None, Some(7), Some(8)] {
            let context = egui::Context::default();
            let mut groups = groups();
            let label = "Detector detail with a long wrapped panel title";
            groups[0].groups[0].panels[1].label = label.into();
            let mut navigation = Navigation {
                selected,
                ..Default::default()
            };
            let input = || egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 480.0),
                )),
                ..Default::default()
            };
            let _ = context.run_test_ui(input(), |ui| {
                navigation.show(ui, &groups);
            });
            let output = context.run_test_ui(input(), |ui| {
                navigation.show(ui, &groups);
            });
            let left = |label| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            Some(text.pos.x + text.galley.rect.left())
                        }
                        _ => None,
                    })
                    .expect("panel label is rendered")
            };
            assert!(
                (left("Detector") - left(label)).abs() < 0.5,
                "same-depth panel labels must share a left edge at width {width}"
            );
        }
    }
}

#[test]
fn visibility_checkboxes_share_a_column_across_nested_groups_and_long_titles() {
    for width in [200.0, 360.0] {
        let panel = |id, label: &str| Panel {
            id,
            label: label.into(),
            title: label.into(),
            status: String::new(),
            details: String::new(),
            visible: id != 4,
            chart: false,
            removable: id == 2 || id == 4,
        };
        let groups = vec![
            Group {
                id: "rtc".into(),
                title: "RTC".into(),
                panels: vec![panel(1, "Session")],
                groups: Vec::new(),
            },
            Group {
                id: "scc".into(),
                title: "SCC".into(),
                panels: vec![panel(
                    2,
                    "SCC image with a very long label that must be clipped",
                )],
                groups: Vec::new(),
            },
            Group {
                id: "llowfs".into(),
                title: "LLOWFS".into(),
                panels: vec![panel(3, "LLOWFS image")],
                groups: Vec::new(),
            },
            Group {
                id: "dm".into(),
                title: "DM".into(),
                panels: Vec::new(),
                groups: vec![Group {
                    id: "commands".into(),
                    title: "A very long mirror heading which must not move the visibility column"
                        .into(),
                    panels: vec![panel(4, "Demanded"), panel(5, "Shape control")],
                    groups: Vec::new(),
                }],
            },
        ];
        let context = egui::Context::default();
        context.enable_accesskit();
        let mut navigation = Navigation::default();
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 480.0),
            )),
            ..Default::default()
        };
        let mut output = context.run_test_ui(input(), |ui| {
            navigation.show(ui, &groups);
        });
        for _ in 0..2 {
            output = context.run_test_ui(input(), |ui| {
                navigation.show(ui, &groups);
            });
        }
        let tree = output.platform_output.accesskit_update.as_ref().unwrap();
        let boxes: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::CheckBox)
            .map(|(_, node)| node.bounds().unwrap())
            .collect();
        assert_eq!(boxes.len(), 5);
        for rect in &boxes {
            assert!(
                (rect.x0 - boxes[0].x0).abs() < 0.5,
                "misaligned at {width}: {boxes:?}"
            );
            assert!(rect.width() >= 24. && rect.height() >= 24., "{rect:?}");
            assert!(rect.x1 <= f64::from(width), "checkbox outside the sidebar");
        }
        assert!(
            text_position(&output, "Demanded").x > text_position(&output, "Session").x,
            "nested labels retain their indentation"
        );
    }
}

#[test]
fn selection_survives_filtering_but_not_registry_removal() {
    let context = egui::Context::default();
    let mut groups = groups();
    let mut navigation = Navigation::default();
    navigation.select(7);
    navigation.search = "no matching source".into();
    let _ = context.run_test_ui(Default::default(), |ui| {
        navigation.show(ui, &groups);
    });
    assert_eq!(navigation.selected(), Some(&7));
    groups[0].groups[0].panels.remove(0);
    navigation.reconcile(&groups);
    assert_eq!(navigation.selected(), None);
}

#[test]
fn search_keeps_ancestors_and_matches_bindings_case_insensitively() {
    let context = egui::Context::default();
    let groups = groups();
    let mut navigation = Navigation {
        search: "WFS image".into(),
        ..Default::default()
    };
    let _ = context.run_test_ui(Default::default(), |ui| {
        navigation.show(ui, &groups);
    });
    let output = context.run_test_ui(Default::default(), |ui| {
        navigation.show(ui, &groups);
    });
    for title in [
        "Configured views",
        "Video/Source",
        "Detector",
        "Detector detail",
    ] {
        text_position(&output, title);
    }
    assert!(matches_search(
        "WFS IMAGE",
        "Detector",
        "source: wfs / image"
    ));
    assert!(!matches_search(
        "WFS flux",
        "Detector",
        "source: wfs / image"
    ));
    navigation.search = "Video/Source wfs".into();
    let output = context.run_test_ui(Default::default(), |ui| {
        navigation.show(ui, &groups);
    });
    text_position(&output, "Detector");
}

#[test]
fn hover_shows_full_title_status_and_binding_metadata() {
    let context = egui::Context::default();
    let groups = groups();
    let mut navigation = Navigation::default();
    let _ = context.run_test_ui(Default::default(), |ui| {
        navigation.show(ui, &groups);
    });
    let output = context.run_test_ui(Default::default(), |ui| {
        navigation.show(ui, &groups);
    });
    let position = text_position(&output, "Detector");
    let _ = context.run_test_ui(
        egui::RawInput {
            time: Some(1.0),
            events: vec![egui::Event::PointerMoved(position)],
            ..Default::default()
        },
        |ui| {
            navigation.show(ui, &groups);
        },
    );
    // A PointerMoved event restarts egui's tooltip delay even at the same point.
    let hover = |time| egui::RawInput {
        time: Some(time),
        ..Default::default()
    };
    let _ = context.run_test_ui(hover(2.0), |ui| {
        navigation.show(ui, &groups);
    });
    // The first tooltip pass sizes its floating area before painting it.
    let tooltip = context.run_test_ui(hover(3.0), |ui| {
        navigation.show(ui, &groups);
    });
    let tooltip_text = tooltip
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text().contains("WFS detector image") => {
                Some(text.galley.text())
            }
            _ => None,
        })
        .expect("panel hover tooltip is rendered");
    assert!(tooltip_text.contains("WFS detector image"));
    assert!(tooltip_text.contains("PipeWire offline"));
    assert!(tooltip_text.contains("source: wfs / image"));
}
