use crate::{
    DEFAULT_UPDATE_RATE,
    workspace::{PanelTab, WORKSPACE_STORAGE_KEY, WorkspaceState},
};
use pipewireao_gui::view_panel::ViewPanel;
use std::time::Duration;

#[test]
fn current_tiles_restore_hidden_detached_and_selected_panels_with_preferences() {
    let mut app = crate::PipeWireAoApp::new(crate::tests::example_config(), None, false);
    let selected = PanelTab::RtcSession;
    let detached = PanelTab::FitsInspection;
    let hidden = PanelTab::View("calibrated-pixels".into());
    app.reveal_panel(detached.clone());
    app.tiles_workspace.as_mut().unwrap().detach(&detached);
    app.reveal_panel(selected.clone());
    app.set_panel_visibility(hidden.clone(), false);
    app.update_rate = Duration::from_millis(125);
    app.show_source_control_tooltips = false;
    let mut fits_presentation = app.fits_inspection.presentation();
    fits_presentation.scale = pipewireao_gui::array_display::Scale::Asinh;
    fits_presentation.show_overview = false;
    assert!(app.fits_inspection.restore_presentation(&fits_presentation));
    fn geometry(tiles: &crate::workspace::tiles::TileWorkspace) -> serde_json::Value {
        let mut value = serde_json::to_value(tiles.capture()).unwrap();
        // Upstream serializes a HashSet as an array; its order is not layout state.
        value["tree"]["tiles"]["invisible"]
            .as_array_mut()
            .unwrap()
            .sort_by_key(|id| id.as_u64().unwrap());
        value
    }
    let before = geometry(app.tiles_workspace.as_ref().unwrap());
    let presentations: Vec<_> = app.views.iter().map(ViewPanel::presentation).collect();
    let mut storage = crate::tests::TestStorage::default();
    eframe::App::save(&mut app, &mut storage);
    assert!(
        !eframe::Storage::get_string(&storage, WORKSPACE_STORAGE_KEY)
            .unwrap()
            .contains("dock_state")
    );
    let restored = crate::PipeWireAoApp::new(crate::tests::example_config(), Some(&storage), false);
    assert_eq!(geometry(restored.tiles_workspace.as_ref().unwrap()), before);
    assert_eq!(restored.active_settings_target(), Some(selected));
    assert!(!restored.panel_visible(&hidden));
    assert!(restored.panel_visible(&detached));
    assert!(
        !restored
            .tiles_workspace
            .as_ref()
            .unwrap()
            .docked_visible()
            .contains(&detached)
    );
    assert_eq!(restored.update_rate, Duration::from_millis(125));
    assert!(!restored.show_source_control_tooltips);
    assert_eq!(
        restored
            .views
            .iter()
            .map(ViewPanel::presentation)
            .collect::<Vec<_>>(),
        presentations
    );
    assert_eq!(restored.fits_inspection.presentation(), fits_presentation);
    assert!(restored.workspace_notice.is_none());
    assert!(restored.adapter.is_none() && restored.rtc_session.active.is_none());
    assert!(!restored.direct_engineering_access);
}

#[test]
fn schema_seven_without_tiles_resets_only_layout_and_reports_it() {
    let mut app = crate::PipeWireAoApp::new(crate::tests::example_config(), None, false);
    app.update_rate = Duration::from_millis(125);
    app.show_source_control_tooltips = false;
    app.settings_layout = serde_json::from_str(r#"{"preferred_width":475.0}"#).unwrap();
    let mut saved = WorkspaceState::capture(
        &app.views,
        app.tiles_workspace.as_ref().unwrap(),
        app.update_rate,
        false,
        &app.settings_layout,
    );
    saved.tiles = None;
    let mut storage = crate::tests::TestStorage::default();
    eframe::set_value(&mut storage, WORKSPACE_STORAGE_KEY, &saved);
    // Unknown obsolete fields are skipped; no dock model or schema migration is retained.
    let serialized = eframe::Storage::get_string(&storage, WORKSPACE_STORAGE_KEY).unwrap();
    eframe::Storage::set_string(&mut storage, WORKSPACE_STORAGE_KEY, serialized.replacen("(", "(dock_state: (surfaces: [Main((nodes: [Empty], focused_node: None))], focused_surface: Some((0))),", 1));
    let restored = crate::PipeWireAoApp::new(crate::tests::example_config(), Some(&storage), false);
    assert!(
        restored
            .workspace_notice
            .as_deref()
            .unwrap()
            .contains("default panel layout")
    );
    assert!(restored.panel_visible(&PanelTab::Graph));
    assert_eq!(restored.update_rate, app.update_rate);
    assert!(!restored.show_source_control_tooltips);
    assert_eq!(restored.settings_layout, app.settings_layout);
    assert_eq!(
        restored
            .views
            .iter()
            .map(ViewPanel::presentation)
            .collect::<Vec<_>>(),
        app.views
            .iter()
            .map(ViewPanel::presentation)
            .collect::<Vec<_>>()
    );
    assert!(restored.adapter.is_none() && restored.rtc_session.active.is_none());
}

#[test]
fn unsupported_workspace_schema_keeps_safe_defaults() {
    let app = crate::PipeWireAoApp::new(crate::tests::example_config(), None, false);
    let mut saved = WorkspaceState::capture(
        &app.views,
        app.tiles_workspace.as_ref().unwrap(),
        Duration::from_millis(125),
        false,
        &app.settings_layout,
    );
    saved.schema_version -= 1;
    let mut storage = crate::tests::TestStorage::default();
    eframe::set_value(&mut storage, WORKSPACE_STORAGE_KEY, &saved);
    let restored = crate::PipeWireAoApp::new(crate::tests::example_config(), Some(&storage), false);
    assert_eq!(restored.update_rate, DEFAULT_UPDATE_RATE);
    assert!(restored.show_source_control_tooltips);
    assert!(restored.panel_visible(&PanelTab::Graph));
    assert!(restored.workspace_notice.is_none());
}

#[test]
fn named_arrange_catalog_restores_without_overwriting_later_manual_dock_edits() {
    use crate::workspace::arrange::{Layout, LayoutPanel, Template};
    let mut app = crate::PipeWireAoApp::new(crate::tests::example_config(), None, true);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("layouts.json");
    app.restore_layouts(path.clone(), None);
    let layout = Layout {
        template: Template::MainAndSidebar,
        panels: vec![
            LayoutPanel::Tab(PanelTab::RtcSession),
            LayoutPanel::Tab(PanelTab::Graph),
        ],
    };
    app.arrange_ui
        .save_named("Session layout", &layout)
        .unwrap();
    app.arrange_ui.saved.current = Some(layout.clone());
    app.tiles_workspace
        .as_mut()
        .unwrap()
        .apply_arrange_layout(&layout);
    // Exact dock edits made after applying a template remain authoritative at startup.
    app.set_panel_visibility(PanelTab::Graph, false);
    app.tiles_workspace
        .as_mut()
        .unwrap()
        .detach(&PanelTab::RtcSession);
    let mut storage = crate::tests::TestStorage::default();
    eframe::App::save(&mut app, &mut storage);
    let mut restored =
        crate::PipeWireAoApp::new(crate::tests::example_config(), Some(&storage), true);
    restored.restore_layouts(path, Some(&storage));
    assert_eq!(restored.arrange_ui.saved.named["Session layout"], layout);
    assert!(!restored.panel_visible(&PanelTab::Graph));
    assert!(
        restored
            .tiles_workspace
            .as_ref()
            .unwrap()
            .selected_target()
            .is_none()
    );
    let exact = serde_json::to_value(restored.tiles_workspace.as_ref().unwrap().capture()).unwrap();
    assert!(
        exact["panels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|panel| panel["tab"] == "RtcSession" && panel["detached"] == true)
    );
}

#[test]
fn named_layouts_merge_across_desktop_instances_and_migrate_legacy_names() {
    use crate::workspace::arrange::{Layout, LayoutPanel, STORAGE_KEY, SavedLayouts};
    use eframe::Storage;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("layouts.json");
    let mut layout = Layout {
        panels: vec![LayoutPanel::Tab(PanelTab::RtcSession)],
        ..Default::default()
    };
    let mut legacy = SavedLayouts::default();
    legacy.save("Legacy", &layout).unwrap();
    let open = || {
        let mut storage = crate::tests::TestStorage::default();
        storage.set_string(STORAGE_KEY, serde_json::to_string(&legacy).unwrap());
        let mut app =
            crate::PipeWireAoApp::new(crate::tests::example_config(), Some(&storage), true);
        app.restore_layouts(path.clone(), Some(&storage));
        (app, storage)
    };
    let (mut first, mut cache_a) = open();
    let (mut second, mut cache_b) = open();
    assert_eq!(first.arrange_ui.saved, legacy);
    first.arrange_ui.save_named("Session", &layout).unwrap();
    eframe::App::save(&mut first, &mut cache_a);
    layout.panels.push(LayoutPanel::Tab(PanelTab::Graph));
    second.arrange_ui.save_named("Both", &layout).unwrap();
    eframe::App::save(&mut second, &mut cache_b);
    assert!(!second.arrange_ui.has_changes());
    assert_eq!(second.arrange_ui.saved.named.len(), 3);
    // A later untouched autosave has an older in-memory catalog.
    eframe::App::save(&mut first, &mut cache_a);
    let (reopened, _) = open();
    assert_eq!(reopened.arrange_ui.saved, second.arrange_ui.saved);
    assert_eq!(reopened.arrange_ui.saved.named["Both"], layout);
    assert_eq!(
        reopened.arrange_ui.saved.named["Session"],
        legacy.named["Legacy"]
    );
}

#[test]
fn busy_or_invalid_layout_store_retains_edits_until_a_successful_retry() {
    use crate::workspace::arrange::{Layout, LayoutPanel};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("layouts.json");
    let mut app = crate::PipeWireAoApp::new(crate::tests::example_config(), None, true);
    let mut storage = crate::tests::TestStorage::default();
    app.restore_layouts(path.clone(), None);
    let layout = Layout {
        panels: vec![LayoutPanel::Tab(PanelTab::Graph)],
        ..Default::default()
    };
    app.arrange_ui.save_named("Retry", &layout).unwrap();

    let other = std::fs::File::create(path.with_added_extension("lock")).unwrap();
    other.lock().unwrap();
    eframe::App::save(&mut app, &mut storage);
    assert!(!path.exists() && app.arrange_ui.has_changes());
    assert!(
        app.workspace_notice
            .as_deref()
            .unwrap()
            .contains("Layout save failed")
    );
    drop(other);

    std::fs::write(&path, b"invalid").unwrap();
    assert!(app.persist_arrange(&storage).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"invalid");
    assert!(app.arrange_ui.has_changes());
    std::fs::remove_file(&path).unwrap();
    app.persist_arrange(&storage).unwrap();
    assert!(app.workspace_notice.is_none());
    assert!(!app.arrange_ui.has_changes());
    assert_eq!(
        crate::layout_store::load(&path, None).unwrap().named["Retry"],
        layout
    );
}

#[test]
fn removing_a_middle_view_keeps_other_tiles_and_layout_references_together() {
    use pipewireao_gui::workspace::arrange::{Layout, LayoutPanel};
    let mut app = crate::PipeWireAoApp::new(crate::tests::example_config(), None, false);
    let original = PanelTab::View("calibrated-pixels".into());
    let copy = |i| PanelTab::Instance("calibrated-pixels".into(), i);
    app.edit_workspace_view(&original, true);
    app.edit_workspace_view(&original, false);
    app.edit_workspace_view(&copy(1), false);
    app.edit_workspace_view(&copy(2), false);
    app.set_panel_visibility(copy(1), false);
    let layout = Layout {
        panels: [
            copy(3),
            PanelTab::RtcSession,
            copy(2),
            original.clone(),
            copy(1),
        ]
        .map(LayoutPanel::Tab)
        .into(),
        ..Default::default()
    };
    app.arrange_ui.save_named("Optics", &layout).unwrap();
    app.arrange_ui.saved.current = Some(layout);
    app.edit_workspace_view(&copy(2), true);
    let merged = app.arrange_ui.prepare_save(None).unwrap().unwrap();
    let expected = [copy(2), PanelTab::RtcSession, original.clone(), copy(1)].map(LayoutPanel::Tab);
    assert_eq!(merged.named["Optics"].panels, expected);
    assert_eq!(merged.current.unwrap().panels, expected);
    assert_eq!(app.active_settings_target(), Some(copy(2)));
    assert!(!app.panel_visible(&copy(1)));
    let mut storage = crate::tests::TestStorage::default();
    eframe::App::save(&mut app, &mut storage);
    let mut restored =
        crate::PipeWireAoApp::new(crate::tests::example_config(), Some(&storage), false);
    assert_eq!(restored.active_settings_target(), Some(copy(2)));
    assert!(!restored.panel_visible(&copy(1)));
    assert!(!restored.panel_visible(&copy(3)));
    restored.edit_workspace_view(&original, false);
    assert_eq!(restored.active_settings_target(), Some(copy(3)));
}

#[test]
fn workspace_header_save_is_immediate_and_retries_after_missing_storage() {
    let ctx = egui::Context::default();
    let mut app = crate::PipeWireAoApp::new(crate::tests::example_config(), None, false);
    let mut storage = crate::tests::TestStorage::default();
    let tab = PanelTab::View("calibrated-pixels".into());
    app.set_panel_visibility(tab.clone(), false);
    app.update_rate = Duration::from_millis(350);
    app.navigation.request_save();
    app.save_if_requested(&ctx, None);
    assert_eq!(
        app.navigation.save_error(),
        Some("Workspace storage is unavailable")
    );
    app.navigation.request_save();
    app.save_if_requested(&ctx, Some(&mut storage));
    assert!(app.navigation.save_error().is_none());
    app.update_rate = Duration::from_millis(700);
    app.save_if_requested(&ctx, Some(&mut storage));
    let restored = crate::PipeWireAoApp::new(crate::tests::example_config(), Some(&storage), false);
    assert!(!restored.panel_visible(&tab));
    assert_eq!(restored.update_rate, Duration::from_millis(350));
}
