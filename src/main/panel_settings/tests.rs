use super::*;
use crate::test_ui::HeadlessContext as _;

fn app() -> PipeWireAoApp {
    PipeWireAoApp::new(crate::tests::example_config(), None, true)
}

fn render(
    app: &mut PipeWireAoApp,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    ctx.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1800.0, 1100.0),
            )),
            events,
            ..Default::default()
        },
        |ui| app.show_workspace(ui),
    )
}

fn click(pos: egui::Pos2) -> Vec<egui::Event> {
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

fn has_text(output: &egui::FullOutput, label: &str) -> bool {
    output
        .shapes
        .iter()
        .any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label))
}

#[test]
fn panel_settings_follow_the_inspection_order() {
    let mut app = app();
    for path in [
        "config/time-series.example.yaml",
        "config/xy-plot.example.yaml",
    ] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
        let config = crate::view_config::load_file(&path).unwrap();
        app.views
            .extend(pipewireao_gui::view_panel::ViewPanel::from_document(
                &config.document,
            ));
    }
    let cases: &[(PanelTab, &[&str])] = &[
        (
            PanelTab::FitsInspection,
            &[
                "Source",
                "Viewport",
                "Colour scale",
                "Colormap",
                "Query region",
                "Measurements",
                "Histogram",
                "Export",
                "Metadata",
            ],
        ),
        (
            PanelTab::View("wavefront-sensor-image".into()),
            &[
                "Layers",
                "Viewport",
                "Colour scale",
                "Colormap",
                "Query region",
                "Measurements",
                "Export",
                "Metadata",
                "Details",
            ],
        ),
        (
            PanelTab::View("calibrated-pixels".into()),
            &[
                "Layers",
                "Viewport",
                "Colour scale",
                "Colormap",
                "Query region",
                "Measurements",
                "Histogram",
                "Export",
                "Metadata",
                "Details",
            ],
        ),
        (
            PanelTab::DmControl("deformable-mirror".into()),
            &[
                "Shape contributions",
                "Display",
                "Colour scale",
                "Measurements",
                "Export",
                "Metadata",
                "Details",
            ],
        ),
        (
            PanelTab::View("wavefront-rms".into()),
            &["Source", "Channels", "History", "Metadata", "Details"],
        ),
        (
            PanelTab::View("mean-slopes".into()),
            &[
                "Source",
                "Plot range",
                "Equal axis scale",
                "History",
                "Metadata",
                "Details",
            ],
        ),
        (PanelTab::Graph, &["Display", "Node details"]),
    ];
    for (target, sections) in cases {
        app.panel_preview = *target != PanelTab::Graph;
        let ctx = egui::Context::default();
        let mut render_settings = || {
            ctx.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(380.0, 1100.0),
                    )),
                    ..Default::default()
                },
                |ui| app.show_panel_settings(ui, target),
            )
        };
        render_settings();
        let output = render_settings();
        let mut prev_y = f32::NEG_INFINITY;
        for label in *sections {
            let y = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == *label => Some(text.pos.y),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{target:?} is missing {label}"));
            assert!(y > prev_y, "{target:?} has {label} out of order");
            prev_y = y;
        }
    }
}

#[test]
fn tile_tab_click_retargets_settings_in_the_same_frame_but_hover_does_not() {
    let mut app = app();
    let ctx = egui::Context::default();
    let raw = PanelTab::View("wavefront-sensor-image".into());
    let calibrated = PanelTab::View("calibrated-pixels".into());
    let tiles = app.tiles_workspace.as_mut().unwrap();
    tiles.set_visible(PanelTab::RtcSession, false);
    tiles.set_visible(PanelTab::FitsInspection, false);
    app.reveal_panel(raw.clone());
    render(&mut app, &ctx, vec![]);
    let output = render(&mut app, &ctx, vec![]);
    let pos = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.text() == "Calibrated pixels"
                    && text.pos.x > 230.0
                    && text.pos.y < 180.0 =>
            {
                Some(text.pos + text.galley.size() * 0.5)
            }
            _ => None,
        })
        .expect("actual tiles tab");
    render(&mut app, &ctx, vec![egui::Event::PointerMoved(pos)]);
    assert_eq!(app.active_settings_target(), Some(raw));
    let output = render(&mut app, &ctx, click(pos));
    assert_eq!(app.active_settings_target(), Some(calibrated));
    assert!(has_text(&output, "Layers"));
    assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
    assert!(app.client_model.snapshot().observations.is_empty());
}

#[test]
fn detached_shape_control_keeps_its_local_editor_and_docked_settings_target() {
    let mut app = app();
    let control = PanelTab::DmControl("deformable-mirror".into());
    let raw = PanelTab::View("wavefront-sensor-image".into());
    app.tiles_workspace.as_mut().unwrap().detach(&control);
    app.reveal_panel(raw.clone());
    app.reveal_panel(control);
    assert_eq!(app.active_settings_target(), Some(raw));
    let ctx = egui::Context::default();
    render(&mut app, &ctx, vec![]);
    let output = render(&mut app, &ctx, vec![]);
    assert!(has_text(&output, "Shape contributions"));
    assert!(has_text(&output, "Layers"));
    assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
}

#[test]
fn settings_geometry_and_exact_focus_restore_without_connection_or_access() {
    let mut app = app();
    app.settings_layout = serde_json::from_str(r#"{"preferred_width":475.0}"#).unwrap();
    let before = app.settings_layout.clone();
    let ctx = egui::Context::default();
    for id in [
        "wavefront-sensor-image",
        "calibrated-pixels",
        "pyramid-detector-image",
    ] {
        app.reveal_panel(PanelTab::View(id.into()));
        render(&mut app, &ctx, vec![]);
        assert_eq!(app.settings_layout, before);
    }
    let mut storage = crate::tests::TestStorage::default();
    eframe::App::save(&mut app, &mut storage);
    let restored = PipeWireAoApp::new(crate::tests::example_config(), Some(&storage), true);
    assert_eq!(restored.settings_layout, before);
    assert_eq!(
        restored.active_settings_target(),
        app.active_settings_target()
    );
    assert!(restored.adapter.is_none() && restored.rtc_session.active.is_none());
    assert!(!restored.direct_engineering_access);
}

#[test]
fn rtc_session_uses_the_shared_settings_shelf_at_its_persisted_width() {
    let mut app = app();
    app.settings_layout = serde_json::from_str(r#"{"preferred_width":475.0}"#).unwrap();
    let before = app.settings_layout.clone();
    let context = egui::Context::default();
    app.reveal_panel(PanelTab::RtcSession);
    render(&mut app, &context, vec![]);
    let output = render(&mut app, &context, vec![]);
    assert_eq!(app.active_settings_target(), Some(PanelTab::RtcSession));
    assert_eq!(app.settings_layout, before);
    let settings_heading = output
        .shapes
        .iter()
        .filter_map(|paint| match &paint.shape {
            egui::Shape::Text(text) if text.galley.text() == "Settings" => Some(text.pos),
            _ => None,
        })
        .max_by(|left, right| left.x.total_cmp(&right.x))
        .expect("Settings shelf heading");
    // The 1800-pixel workspace keeps the saved 475-pixel trailing shelf.
    // Allow its frame and resize-handle margins without fixing widget internals.
    assert!(
        (1300.0..1350.0).contains(&settings_heading.x),
        "{settings_heading:?}"
    );
    let controls_message = output
        .shapes
        .iter()
        .find_map(|paint| match &paint.shape {
            egui::Shape::Text(text)
                if text.galley.text()
                    == "Connect to an existing session to inspect its controls." =>
            {
                Some(text.pos)
            }
            _ => None,
        })
        .expect("Session controls explanation is in Settings during preview");
    assert!(controls_message.x >= settings_heading.x);
    assert!(controls_message.y > settings_heading.y);
    assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
    assert_eq!(app.rtc_model.snapshot(), Default::default());
}

#[test]
fn shape_settings_popup_stays_at_its_target_width() {
    let mut app = app();
    let ctx = egui::Context::default();
    let target = PanelTab::DmControl("deformable-mirror".into());
    app.reveal_panel(target.clone());
    app.settings_popup = Some(SettingsPopup {
        target,
        position: egui::pos2(650.3, 150.0),
        layer: egui::LayerId::background(),
    });

    let mut widths = Vec::new();
    let mut has_slider = false;
    let screen_widths = [1800.0; 8].into_iter().chain([320.0; 8]).chain([1800.0; 8]);
    for (frame, screen_width) in screen_widths.enumerate() {
        // Move the anchor through fractional positions as the window resizes.
        app.settings_popup.as_mut().unwrap().position.x = 650.0 + 0.3 * frame as f32;
        let output = ctx.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(screen_width, 1100.0),
                )),
                ..Default::default()
            },
            |_| app.show_panel_settings_popup(&ctx),
        );
        has_slider |= has_text(&output, "M1  Piston");
        let width = ctx.memory(|memory| memory.area_rect(popup_id()).unwrap().width());
        widths.push((screen_width, width));
    }
    assert!(has_slider, "the modal slider rows must be visible");
    assert!(
        widths
            .iter()
            .all(|&(screen, width)| (width - screen.min(380.0)).abs() <= 2.0),
        "Settings popup widths over successive frames: {widths:?}"
    );
}

#[test]
fn settings_popup_grows_again_after_collapsing_a_section() {
    let mut app = app();
    let ctx = egui::Context::default();
    ctx.global_style_mut(|style| style.animation_time = 0.0);
    let target = PanelTab::View("deformable-mirror".into());
    app.reveal_panel(target.clone());
    app.settings_popup = Some(SettingsPopup {
        target,
        position: egui::pos2(650.0, 150.0),
        layer: egui::LayerId::background(),
    });

    let mut render_popup = |events, height| {
        ctx.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1800.0, height),
                )),
                events,
                ..Default::default()
            },
            |_| app.show_panel_settings_popup(&ctx),
        )
    };
    let popup = || ctx.memory(|memory| memory.area_rect(popup_id()).unwrap());
    let display_header = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Display" => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
            .expect("DM Display settings header")
    };

    render_popup(vec![], 1100.0);
    let open = render_popup(vec![], 1100.0);
    let expanded = popup();
    render_popup(click(display_header(&open)), 1100.0);
    let closed = render_popup(vec![], 1100.0);
    let collapsed = popup();
    assert!(collapsed.height() < expanded.height());

    render_popup(click(display_header(&closed)), 1100.0);
    render_popup(vec![], 1100.0);
    let reopened = popup();
    assert!(
        (reopened.height() - expanded.height()).abs() <= 2.0,
        "popup height after expanding: {reopened:?}, originally {expanded:?}",
    );
    assert!((reopened.width() - collapsed.width()).abs() <= 2.0);

    render_popup(vec![], 110.0);
    render_popup(vec![], 110.0);
    assert!(popup().height() <= 112.0);
}

#[test]
fn transaction_reclaims_the_shelf_and_session_restores_its_width() {
    fn tab_right(output: &egui::FullOutput) -> f32 {
        output
            .shapes
            .iter()
            .find_map(|paint| match &paint.shape {
                egui::Shape::Text(text)
                    if text.galley.text() == "RTC session"
                        && (230.0..500.0).contains(&text.pos.x)
                        && text.pos.y < 180.0 =>
                {
                    Some(paint.clip_rect.right())
                }
                _ => None,
            })
            .expect("visible RTC session tab")
    }

    for open in [false, true] {
        let mut app = app();
        let context = egui::Context::default();
        app.settings_layout.set_open(open);
        app.reveal_panel(PanelTab::RtcTransaction);
        app.reveal_panel(PanelTab::RtcSession);
        render(&mut app, &context, vec![]);
        let session = render(&mut app, &context, vec![]);
        let before = app.settings_layout.clone();
        app.reveal_panel(PanelTab::RtcTransaction);
        render(&mut app, &context, vec![]);
        let transaction = render(&mut app, &context, vec![]);

        if open {
            assert!(tab_right(&transaction) > tab_right(&session));
        } else {
            assert!(tab_right(&transaction) >= tab_right(&session));
        }
        assert_eq!(app.settings_layout, before);
        assert!(!has_text(&transaction, "This panel has no settings."));
        app.reveal_panel(PanelTab::RtcSession);
        let session_again = render(&mut app, &context, vec![]);
        assert_eq!(tab_right(&session), tab_right(&session_again));
    }
}

#[test]
fn workspace_reveal_and_resize_keep_the_active_tab_title_visible() {
    let mut app = app();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("config/xy-plot.example.yaml");
    let config = crate::view_config::load_file(&path).unwrap();
    app.views
        .extend(pipewireao_gui::view_panel::ViewPanel::from_document(
            &config.document,
        ));
    app.enable_tiles_preview();
    let tab = PanelTab::View("mean-slopes".into());
    let ctx = egui::Context::default();
    let render_at = |app: &mut PipeWireAoApp, width| {
        ctx.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 650.0),
                )),
                ..Default::default()
            },
            |ui| app.show_workspace(ui),
        )
    };
    let title_visible = |output: &egui::FullOutput| {
        output.shapes.iter().any(|paint| {
            matches!(&paint.shape, egui::Shape::Text(text)
            if text.galley.text() == "Mean X/Y slopes" && text.pos.y < 120.0
                && paint.clip_rect.contains(text.pos + egui::vec2(3.0, 5.0))
                && paint.clip_rect.width() > text.galley.size().x)
        })
    };
    for open in [false, true] {
        app.workspace_layout.set_open(open);
        app.settings_layout.set_open(open);
        app.reveal_panel(tab.clone());
        for width in [1500.0, 900.0, 800.0] {
            for _ in 0..4 {
                render_at(&mut app, width);
            }
            assert!(
                title_visible(&render_at(&mut app, width)),
                "active chart at {width} points with shelves open = {open}"
            );
        }
        app.reveal_panel(PanelTab::RtcSession);
        for _ in 0..4 {
            render_at(&mut app, 800.0);
        }
        app.reveal_panel(tab.clone());
        for _ in 0..4 {
            render_at(&mut app, 800.0);
        }
        assert!(title_visible(&render_at(&mut app, 800.0)));
        assert_eq!(app.active_settings_target(), Some(tab.clone()));
    }
}
