use super::*;
use crate::test_ui::HeadlessContext as _;
use std::{collections::HashMap, num::NonZeroUsize};

use pipewireao_gui::{
    array_display::{ArrayPresentation, DisplayLevels, QueryRegion, Viewport},
    operator_view::{ConfigLimits, ScalarColormap, parse_and_validate},
    rtc::RtcCommand,
    view_panel::{RtcPanelAction, ViewPresentation},
};

#[test]
fn idle_workspace_only_polls_for_scheduled_discovery_or_pending_work() {
    let mut app = PipeWireAoApp::new(example_config(), None, false);
    let now = Instant::now();
    app.rtc_auto_select = false;
    assert_eq!(app.next_poll_delay(now), None);

    app.rtc_auto_select = true;
    app.rtc_discovery_after = now + Duration::from_secs(2);
    assert_eq!(app.next_poll_delay(now), Some(Duration::from_secs(2)));

    app.rtc_discovery = Some(rtc_adapter::RtcDiscovery::pending_test_discovery());
    assert_eq!(app.next_poll_delay(now), Some(Duration::from_millis(50)));
}

#[test]
fn wayland_wheel_zoom_does_not_leave_tooltips_suppressed() {
    for unit in [egui::MouseWheelUnit::Point, egui::MouseWheelUnit::Line] {
        let mut app = PipeWireAoApp::new(example_config(), None, false);
        app.wayland = true;
        let context = egui::Context::default();
        context.global_style_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.animation_time = 0.0;
        });
        let mut hover_position = egui::Pos2::ZERO;
        {
            let mut render = |time, events| {
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 480.0),
                    )),
                    time: Some(time),
                    events,
                    ..Default::default()
                };
                eframe::App::raw_input_hook(&mut app, &context, &mut input);
                context.run_test_ui(input, |ui| {
                    let response = ui.label("Another panel");
                    hover_position = response.rect.center();
                    response.on_hover_text("Tooltip recovered");
                })
            };
            let _ = render(0.0, vec![]);
            // Wayland pixel-axis events may start a gesture without sending End.
            for (time, phase) in [
                (0.1, egui::TouchPhase::Start),
                (0.2, egui::TouchPhase::Move),
            ] {
                let _ = render(
                    time,
                    vec![egui::Event::MouseWheel {
                        source: egui::MouseWheelSource::Wheel,
                        unit,
                        phase,
                        delta: egui::vec2(0.0, 20.0),
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
            }
            for tick in 3..120 {
                let _ = render(tick as f64 / 30.0, vec![]);
            }
            assert!(
                !context.input(|input| input.is_scrolling()),
                "scroll gesture stayed active after the last wheel event: {unit:?}"
            );
        }
        let mut output = None;
        for tick in 120..125 {
            output = Some(context.run_test_ui(
                egui::RawInput {
                    time: Some(tick as f64 / 30.0),
                    events: vec![egui::Event::PointerMoved(hover_position)],
                    ..Default::default()
                },
                |ui| {
                    ui.label("Another panel").on_hover_text("Tooltip recovered");
                },
            ));
        }
        fn has_tooltip(shape: &egui::epaint::Shape) -> bool {
            match shape {
                egui::epaint::Shape::Text(text) => text.galley.text() == "Tooltip recovered",
                egui::epaint::Shape::Vec(shapes) => shapes.iter().any(has_tooltip),
                _ => false,
            }
        }
        assert!(
            output
                .unwrap()
                .shapes
                .iter()
                .any(|shape| has_tooltip(&shape.shape))
        );
    }
}

#[test]
fn wayland_scroll_normalization_preserves_deltas_modifiers_and_end_events() {
    let context = egui::Context::default();
    let mut app = PipeWireAoApp::new(example_config(), None, false);
    for wayland in [false, true] {
        app.wayland = wayland;
        let events: Vec<_> = [
            egui::TouchPhase::Start,
            egui::TouchPhase::Move,
            egui::TouchPhase::End,
            egui::TouchPhase::Cancel,
        ]
        .into_iter()
        .map(|phase| egui::Event::MouseWheel {
            source: egui::MouseWheelSource::Wheel,
            unit: egui::MouseWheelUnit::Point,
            phase,
            delta: egui::vec2(2.0, -12.0),
            modifiers: egui::Modifiers::CTRL,
        })
        .chain([egui::Event::Zoom(1.5)])
        .collect();
        let mut input = egui::RawInput {
            events: events.clone(),
            ..Default::default()
        };
        eframe::App::raw_input_hook(&mut app, &context, &mut input);
        let mut expected = events;
        if wayland {
            let egui::Event::MouseWheel { phase, .. } = &mut expected[0] else {
                unreachable!()
            };
            *phase = egui::TouchPhase::Move;
        }
        assert_eq!(input.events, expected);
    }
}

#[derive(Default)]
pub(super) struct TestStorage {
    values: HashMap<String, String>,
}

impl eframe::Storage for TestStorage {
    fn get_string(&self, key: &str) -> Option<String> {
        self.values.get(key).cloned()
    }

    fn set_string(&mut self, key: &str, value: String) {
        self.values.insert(key.to_owned(), value);
    }

    fn remove_string(&mut self, key: &str) {
        self.values.remove(key);
    }
    fn flush(&mut self) {}
}

#[test]
fn workspace_shelf_migrates_legacy_visibility_and_saves_independently() {
    for open in [false, true] {
        let mut storage = TestStorage::default();
        eframe::set_value(&mut storage, NAVIGATION_STORAGE_KEY, &open);
        let mut app = PipeWireAoApp::new(example_config(), Some(&storage), false);
        assert_eq!(app.workspace_layout.is_open(), open);
        app.workspace_layout =
            serde_yaml_ng::from_str("preferred_width: 287.5\ncollapsed: true").unwrap();
        app.settings_layout =
            serde_yaml_ng::from_str("preferred_width: 418.0\ncollapsed: false").unwrap();
        eframe::App::save(&mut app, &mut storage);
        let restored = PipeWireAoApp::new(example_config(), Some(&storage), false);
        assert_eq!(restored.workspace_layout, app.workspace_layout);
        assert_eq!(restored.settings_layout, app.settings_layout);
        assert!(!restored.workspace_layout.is_open());
        assert!(restored.settings_layout.is_open());
    }
}

pub(super) fn example_config() -> view_config::ViewConfig {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("config/operator-views.example.yaml");
    view_config::load_file(&path).unwrap()
}

fn same_source_config() -> view_config::ViewConfig {
    let document = parse_and_validate(
        r#"
schema_version: 11

view:
- id: "shared-source-primary"
  kind: "video_source"
  title: "Primary image"
  source:
    node_name: "shared-video-source"
    media_name: "image"
  egui:
    open_on_start: true
    colormap: "grayscale"
    preserve_square_pixels: true

- id: "shared-source-secondary"
  kind: "video_source"
  title: "Secondary image"
  source:
    node_name: "shared-video-source"
    media_name: "image"
  egui:
    open_on_start: false
    colormap: "viridis"
    preserve_square_pixels: false
"#,
        ConfigLimits {
            max_views: NonZeroUsize::new(64).unwrap(),
            max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
            max_title_bytes: NonZeroUsize::new(160).unwrap(),
        },
    )
    .unwrap();
    view_config::ViewConfig {
        document,
        source: "same-source test configuration".to_owned(),
        error: None,
    }
}

#[test]
fn startup_waits_for_the_operator_to_connect() {
    let app = PipeWireAoApp::new(example_config(), None, false);

    assert!(app.adapter.is_none());
    assert_eq!(
        app.client_model.snapshot().connection_status,
        ConnectionStatus::Disconnected
    );
    assert!(app.client_model.snapshot().nodes.is_empty());
    assert!(app.client_model.snapshot().diagnostic.is_none());
    assert!(!app.direct_engineering_access);
    assert!(!app.panel_preview);
}

#[test]
fn reconnect_preserves_native_workspace_presentation() {
    let mut app = PipeWireAoApp::new(same_source_config(), None, false);
    let open = PanelTab::View("shared-source-primary".into());
    let closed = PanelTab::View("shared-source-secondary".into());
    assert!(app.panel_visible(&open));
    assert!(!app.panel_visible(&closed));

    let directory = tempfile::tempdir().unwrap();
    app.remote = directory.path().join("private-core").display().to_string();
    let context = egui::Context::default();
    app.connect(&context);
    app.reveal_panel(PanelTab::FitsInspection);
    app.tiles_workspace
        .as_mut()
        .unwrap()
        .detach(&PanelTab::FitsInspection);
    app.set_panel_visibility(open, false);
    // Paint the detached window so the comparison includes its placement.
    let _ = context.run_test_ui(Default::default(), |ui| app.show_dock_area(ui));
    let capture = |app: &PipeWireAoApp| {
        serde_json::to_value(app.tiles_workspace.as_ref().unwrap().capture()).unwrap()
    };
    let before = capture(&app);
    let detached = before["panels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|panel| panel["tab"] == "FitsInspection")
        .unwrap();
    assert_eq!(detached["detached"], true);
    assert!(detached["window_rect"].is_object());

    app.disconnect();
    app.connect(&context);

    assert!(app.adapter.is_some());
    assert_eq!(capture(&app), before);
    app.disconnect();
}

#[test]
fn fresh_preview_focuses_a_configured_view_and_restored_focus_is_preserved() {
    let mut app = PipeWireAoApp::new(example_config(), None, true);
    assert_eq!(
        app.active_settings_target(),
        Some(PanelTab::View(app.views[0].id().to_owned()))
    );
    assert_eq!(
        app.navigation.selected(),
        app.active_settings_target().as_ref()
    );
    let selected = PanelTab::DmApplied("deformable-mirror".into());
    app.reveal_panel(selected.clone());
    let mut storage = TestStorage::default();
    eframe::App::save(&mut app, &mut storage);
    let restored = PipeWireAoApp::new(example_config(), Some(&storage), true);
    assert_eq!(restored.active_settings_target(), Some(selected));
}

#[test]
fn preview_cannot_connect_or_submit_rtc_controls() {
    let mut app = PipeWireAoApp::new(example_config(), None, true);
    app.process_rtc_actions(vec![
        RtcPanelAction::Connect("/tmp/not-an-rtc-service".into()),
        RtcPanelAction::Command(RtcCommand::SessionStart),
    ]);
    assert!(app.rtc_session.active.is_none());
    assert!(!app.rtc_model.snapshot().connected);
    assert!(app.rtc_model.snapshot().pending.is_none());
}

#[test]
fn native_tiles_are_default_and_survive_leaving_preview_without_connecting() {
    let mut app = PipeWireAoApp::new(example_config(), None, true);
    assert!(app.tiles_workspace.is_some());
    app.set_panel_visibility(PanelTab::RtcSession, false);
    let mut storage = TestStorage::default();
    eframe::App::save(&mut app, &mut storage);
    let saved: WorkspaceState = eframe::get_value(&storage, WORKSPACE_STORAGE_KEY).unwrap();
    assert!(saved.tiles.is_some());
    app.set_panel_preview(false);
    assert!(app.tiles_workspace.is_some());
    assert!(!app.panel_visible(&PanelTab::RtcSession));
    assert!(!app.panel_preview);
    assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
    let restored = PipeWireAoApp::new(example_config(), Some(&storage), false);
    assert!(restored.tiles_workspace.is_some());
    assert!(!restored.panel_visible(&PanelTab::RtcSession));
    assert!(restored.adapter.is_none() && restored.rtc_session.active.is_none());
}

#[test]
fn tiled_config_reload_preserves_hidden_panels_settings_and_exact_focus() {
    let mut app = PipeWireAoApp::new(example_config(), None, false);
    app.set_panel_visibility(PanelTab::Graph, false);
    app.reveal_panel(PanelTab::RtcSession);
    let layout = app.settings_layout.clone();
    app.load_view_config(std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/config/operator-views.example.yaml"
    )));
    assert!(app.config_error.is_none());
    assert!(app.tiles_workspace.is_some());
    assert!(!app.panel_visible(&PanelTab::Graph));
    assert_eq!(app.active_settings_target(), Some(PanelTab::RtcSession));
    assert_eq!(app.settings_layout, layout);
    assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
    assert!(!app.panel_preview);
}

#[test]
fn tiled_workspace_restores_navigation_selection_with_its_settings_focus() {
    let mut app = PipeWireAoApp::new(example_config(), None, false);
    app.reveal_panel(PanelTab::RtcSession);
    let mut storage = TestStorage::default();
    eframe::App::save(&mut app, &mut storage);
    let restored = PipeWireAoApp::new(example_config(), Some(&storage), false);
    assert_eq!(
        restored.active_settings_target(),
        Some(PanelTab::RtcSession)
    );
    assert_eq!(
        restored.navigation.selected(),
        restored.active_settings_target().as_ref()
    );
}

#[test]
fn rtc_panel_visibility_does_not_change_pending_requests() {
    let mut app = PipeWireAoApp::new(example_config(), None, false);
    // This test owns a synthetic connection; discovering a real session would
    // legitimately replace it and make the visibility assertion host-dependent.
    app.rtc_auto_select = false;
    app.rtc_model.connect();
    let request = app.rtc_model.request(RtcCommand::Status).unwrap();
    let before = app.rtc_model.snapshot();
    app.reveal_panel(PanelTab::RtcSession);
    app.tiles_workspace
        .as_mut()
        .unwrap()
        .detach(&PanelTab::RtcSession);
    app.set_panel_visibility(PanelTab::RtcSession, false);
    app.poll_rtc(&egui::Context::default());
    assert_eq!(app.rtc_model.snapshot(), before);
    assert_eq!(app.rtc_model.snapshot().pending, Some(request));
}

#[test]
fn rtc_session_panel_is_inert_in_preview() {
    let mut app = PipeWireAoApp::new(example_config(), None, true);
    app.set_panel_visibility(PanelTab::RtcSession, true);
    let context = egui::Context::default();
    let _ = context.run_test_ui(Default::default(), |ui| app.show_dock_area(ui));
    assert!(app.rtc_session.active.is_none());
    assert_eq!(app.rtc_model.snapshot(), Default::default());
}

#[test]
fn disconnect_restores_read_only_observation() {
    let mut app = PipeWireAoApp::new(example_config(), None, false);
    app.direct_engineering_access = true;

    app.disconnect();

    assert!(!app.direct_engineering_access);
}

#[test]
fn same_source_views_keep_display_and_workspace_state_independent() {
    let mut app = PipeWireAoApp::new(same_source_config(), None, false);
    let binding = match app.views[0].presentation().unwrap() {
        ViewPresentation::VideoSource {
            configured_source, ..
        } => configured_source,
        _ => unreachable!(),
    };
    let primary = ViewPresentation::VideoSource {
        overlay: None,
        configured_source: binding.clone(),
        selected_source: None,
        selected_controls_source: None,
        display: ArrayPresentation {
            range: pipewireao_gui::array_display::DisplayRange::Hold,
            percentile: pipewireao_gui::array_display::DEFAULT_SCALE_PERCENTILE,
            measurements: pipewireao_gui::array_display::Measurements {
                scope: pipewireao_gui::array_display::MeasurementScope::QueryRegion,
                selected: vec![pipewireao_gui::array_display::RegionStatistic::Minimum],
            },
            scale: pipewireao_gui::array_display::Scale::Linear,
            linear_threshold: None,
            power_exponent: 0.5,
            show_overview: true,
            spot_layers: Default::default(),
            colormap: ScalarColormap::Grayscale,
            levels: Some(DisplayLevels {
                black: 1.0,
                white: 12.0,
            }),
            query_region: Some(QueryRegion {
                min_x: 1,
                min_y: 1,
                max_x: 5,
                max_y: 5,
            }),
            show_query_statistics: true,
            histogram_scope: None,
            histogram_log_scale: false,
            histogram_bins: None,
            viewport: Viewport::FULL,
            viewport_dimensions: Some([16, 16]),
        },
    };
    let secondary = ViewPresentation::VideoSource {
        overlay: None,
        configured_source: binding,
        selected_source: None,
        selected_controls_source: None,
        display: ArrayPresentation {
            range: pipewireao_gui::array_display::DisplayRange::Hold,
            percentile: pipewireao_gui::array_display::DEFAULT_SCALE_PERCENTILE,
            measurements: pipewireao_gui::array_display::Measurements {
                scope: pipewireao_gui::array_display::MeasurementScope::WholeImage,
                selected: Vec::new(),
            },
            scale: pipewireao_gui::array_display::Scale::Linear,
            linear_threshold: None,
            power_exponent: 0.5,
            show_overview: true,
            spot_layers: Default::default(),
            colormap: ScalarColormap::Viridis,
            levels: Some(DisplayLevels {
                black: 2.0,
                white: 24.0,
            }),
            query_region: Some(QueryRegion {
                min_x: 2,
                min_y: 2,
                max_x: 8,
                max_y: 8,
            }),
            show_query_statistics: false,
            histogram_scope: None,
            histogram_log_scale: false,
            histogram_bins: None,
            viewport: Viewport::FULL,
            viewport_dimensions: Some([16, 16]),
        },
    };
    assert!(app.views[0].restore_presentation(&primary));
    assert!(app.views[1].restore_presentation(&secondary));
    assert_ne!(app.views[0].presentation(), app.views[1].presentation());

    let workspace = app.tiles_workspace.as_mut().unwrap();
    let primary_tab = PanelTab::View("shared-source-primary".to_owned());
    let secondary_tab = PanelTab::View("shared-source-secondary".to_owned());
    workspace.detach(&primary_tab);
    workspace.set_visible(secondary_tab.clone(), false);
    let workspace = WorkspaceState::capture(
        &app.views,
        app.tiles_workspace.as_ref().unwrap(),
        DEFAULT_UPDATE_RATE,
        true,
        &app.settings_layout,
    );
    let mut storage = TestStorage::default();
    eframe::set_value(&mut storage, WORKSPACE_STORAGE_KEY, &workspace);

    let restored = PipeWireAoApp::new(same_source_config(), Some(&storage), false);

    assert_eq!(restored.views[0].presentation(), Some(primary));
    assert_eq!(restored.views[1].presentation(), Some(secondary));
    assert!(restored.panel_visible(&primary_tab));
    assert!(
        !restored
            .tiles_workspace
            .as_ref()
            .unwrap()
            .docked_visible()
            .contains(&primary_tab)
    );
    assert!(!restored.panel_visible(&secondary_tab));
}

#[test]
fn invalid_standalone_remote_startup_never_auto_selects_an_rtc_session() {
    for args in [
        vec!["gui", "--pipewire-remote"],
        vec!["gui", "--pipewire-remote", ""],
        vec![
            "gui",
            "--pipewire-remote",
            "camera",
            "--pipewire-remote",
            "other",
        ],
    ] {
        let Startup::Run {
            config,
            pipewire_remote,
            ..
        } = load(args.into_iter().map(std::ffi::OsString::from))
        else {
            panic!("invalid startup should display its error");
        };
        assert!(config.error.is_some());
        assert!(pipewire_remote.is_none());
        let app = PipeWireAoApp::new(*config, None, false);
        assert!(!app.rtc_auto_select);
        assert!(!app.direct_engineering_access);
        assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
    }
}

#[test]
fn session_label_startup_keeps_native_auto_selection_and_verification() {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
        file.path(),
        "schema_version: 11\nsession:\n  label: Bench\n  instrument: bench\n  graphs: [controller]\nview: []\n",
    )
    .unwrap();
    let Startup::Run {
        config,
        pipewire_remote,
        ..
    } = load([
        std::ffi::OsString::from("gui"),
        std::ffi::OsString::from("--view-config"),
        file.path().as_os_str().to_owned(),
        std::ffi::OsString::from("--session-label"),
        std::ffi::OsString::from("bench-session"),
    ])
    else {
        panic!("configured startup must run the GUI");
    };
    assert!(pipewire_remote.is_none());
    let app = PipeWireAoApp::new(*config, None, false);
    assert!(app.rtc_auto_select);
    assert_eq!(app.session_binding.as_ref().unwrap().label, "bench-session");
    assert_eq!(
        app.session_binding.as_ref().unwrap().instrument.as_deref(),
        Some("bench")
    );
    assert!(!app.rtc_selected_status_fresh);
    assert!(!app.direct_engineering_access);
    assert!(app.rtc_selected_session.is_none());
    assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
}
