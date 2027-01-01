use super::*;

#[test]
fn restored_split_tab_names_visible_panels_without_changing_layout() {
    use crate::workspace::{panel_routing::PanelRenderer, show_dock};
    use crate::workspace_navigation::Navigation;

    let (mut workspace, mut views) = fixture();
    crate::workspace::configure_preview_panels(&mut views, true);
    workspace.set_visible(PanelTab::FitsInspection, false);
    workspace.detach(&PanelTab::RtcSession);
    workspace.reveal(&PanelTab::Graph);
    workspace.reveal(&PanelTab::DmApplied("deformable-mirror".into()));

    // A split group can itself be a tab after a drag. It also survives the
    // workspace save/restore path; the upstream default calls this "Vertical".
    let split = workspace.tree.root().unwrap();
    let Some(Tile::Container(container)) = workspace.tree.tiles.get_mut(split) else {
        panic!("initial workspace root is a container");
    };
    container.set_kind(egui_tiles::ContainerKind::Vertical);
    let children = container.children_vec();
    let expected_title = children
        .iter()
        .filter_map(|id| active_panel(&workspace.tree.tiles, *id))
        .map(|tab| tab.title(&views))
        .collect::<Vec<_>>()
        .join(" + ");
    assert!(expected_title.contains(" + "));
    workspace.tree.root = Some(workspace.tree.tiles.insert_tab_tile(vec![split]));
    let encoded = serde_json::to_string(&workspace.capture()).unwrap();
    workspace.restore(serde_json::from_str(&encoded).unwrap(), |_| true);
    let topology_before = topology(&workspace);
    let selected_before = workspace.selected_target();

    let mut navigation = Navigation::default();
    let mut fits_inspection = crate::fits_inspection::FitsInspectionPanel::default();
    let mut graph_panel = crate::graph_panel::GraphPanel::default();
    let mut rtc_panel = crate::view_panel::RtcPanel::default();
    let mut rtc_graph_controls_panel = crate::view_panel::RtcGraphControlsPanel::default();
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1800.0, 1200.0))
        .build_ui_state(
            |ui, workspace| {
                show_dock(
                    ui,
                    workspace,
                    &mut navigation,
                    &mut None,
                    PanelRenderer {
                        event_log: &Default::default(),
                        fits_inspection: &mut fits_inspection,
                        inspection_actions: &mut Vec::new(),
                        graph_panel: &mut graph_panel,
                        views: &mut views,
                        snapshot: &crate::client::ClientSnapshot::default(),
                        intents: &mut Vec::new(),
                        show_source_control_tooltips: true,
                        direct_engineering_access: false,
                        panel_preview: true,
                        rtc_panel: &mut rtc_panel,
                        rtc_graph_controls_panel: &mut rtc_graph_controls_panel,
                        rtc_snapshot: &crate::rtc::RtcSnapshot::default(),
                        session_matches: false,
                        graph_session_matches: false,
                        rtc_graphs: &[],
                        rtc_actions: &mut Vec::new(),
                    },
                );
            },
            workspace,
        );
    harness.run_steps(4);
    fn painted_text(shape: &egui::Shape, text: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(shape) => text.push(shape.galley.job.text.clone()),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    painted_text(shape, text);
                }
            }
            _ => {}
        }
    }
    let mut text = Vec::new();
    for shape in &harness.output().shapes {
        painted_text(&shape.shape, &mut text);
    }
    assert!(!text.iter().any(|text| text == "Vertical"));
    assert!(text.contains(&expected_title), "missing {expected_title:?}");
    let workspace = harness.state();
    assert_eq!(topology(workspace), topology_before);
    assert_eq!(workspace.selected_target(), selected_before);
    assert!(!workspace.visible(&PanelTab::FitsInspection));
    assert!(
        workspace
            .panels
            .iter()
            .any(|panel| { panel.tab == PanelTab::RtcSession && panel.detached && panel.visible })
    );
    assert_unique_ownership(workspace);
}

#[test]
fn saved_tiles_round_trip_hidden_detached_and_selected_panels() {
    let (mut workspace, _) = fixture();
    let hidden = PanelTab::Graph;
    let detached = PanelTab::DmApplied("deformable-mirror".into());
    let selected = PanelTab::View("calibrated-pixels".into());
    workspace.set_visible(hidden.clone(), false);
    workspace.detach(&detached);
    let rect = egui::Rect::from_min_size(egui::pos2(80.0, 120.0), egui::vec2(700.0, 500.0));
    workspace
        .panels
        .iter_mut()
        .find(|panel| panel.tab == detached)
        .unwrap()
        .window_rect = Some(rect);
    workspace.reveal(&selected);
    let topology_before = topology(&workspace);
    let encoded = serde_json::to_string(&workspace.capture()).unwrap();
    let saved = serde_json::from_str(&encoded).unwrap();
    let (mut restored, _) = fixture();
    restored.restore(saved, |_| true);
    assert_eq!(topology(&restored), topology_before);
    assert!(!restored.visible(&hidden));
    let location = restored
        .panels
        .iter()
        .find(|panel| panel.tab == detached)
        .unwrap();
    assert!(location.detached && location.visible);
    assert_eq!(location.window_rect, Some(rect));
    assert_eq!(restored.selected_target(), Some(selected));
    assert_unique_ownership(&restored);
}

#[test]
fn queued_hide_immediately_gates_native_controls_without_retargeting_settings() {
    let (mut workspace, _) = fixture();
    let tab = PanelTab::DmControl("deformable-mirror".into());
    workspace.reveal(&tab);
    assert_eq!(workspace.selected_target(), Some(tab.clone()));
    assert!(workspace.admits(&tab));
    workspace.queue(PanelAction::Hide(tab.clone()));
    assert!(workspace.visible(&tab), "paint commit remains deferred");
    assert!(
        !workspace.admits(&tab),
        "an unsent native edit must already be rejected"
    );
    assert!(workspace.selected_target().is_none());
    workspace.finish_frame();
    assert!(!workspace.visible(&tab));
}

#[test]
fn restore_reconciles_removed_and_changed_kinds_without_reusing_old_focus() {
    let (mut workspace, views) = fixture();
    let replaced = PanelTab::View("calibrated-pixels".into());
    workspace.reveal(&replaced);
    workspace.detach(&replaced);
    workspace.selected = Some(replaced.clone());
    let removed = PanelTab::Graph;
    let choices: Vec<_> = crate::workspace::panel_choices(&views)
        .into_iter()
        .filter(|(tab, _)| *tab != removed)
        .collect();
    let mut restored = TileWorkspace::new(&choices, &views);
    restored.restore(workspace.capture(), |tab| *tab != replaced);
    assert!(!restored.visible(&removed));
    assert!(restored.tree.tiles.find_pane(&removed).is_none());
    assert!(
        !restored
            .panels
            .iter()
            .find(|panel| panel.tab == replaced)
            .unwrap()
            .detached
    );
    assert!(restored.selected_target().is_none());
    assert_unique_ownership(&restored);
}

#[test]
fn invalid_saved_tree_and_nonfinite_window_geometry_keep_safe_defaults() {
    let (workspace, _) = fixture();
    let mut cycle = workspace.capture();
    let root = cycle.tree.root().unwrap();
    if let Some(Tile::Container(container)) = cycle.tree.tiles.get_mut(root) {
        container.add_child(root);
    }
    let mut invalid_rect = workspace.capture();
    invalid_rect.panels[0].window_rect = Some(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(f32::INFINITY, 5.0),
    ));
    for saved in [cycle, invalid_rect] {
        let (mut restored, _) = fixture();
        let before = restored.tree.clone();
        restored.restore(saved, |_| true);
        assert_eq!(restored.tree, before);
        assert_unique_ownership(&restored);
    }
}

fn example_views() -> crate::operator_view::OperatorViewDocument {
    use crate::operator_view::{ConfigLimits, parse_and_validate};
    use std::num::NonZeroUsize;

    parse_and_validate(
        include_str!("../../../../../config/operator-views.example.yaml"),
        ConfigLimits {
            max_views: NonZeroUsize::new(64).unwrap(),
            max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
            max_title_bytes: NonZeroUsize::new(160).unwrap(),
        },
    )
    .unwrap()
}

fn fixture() -> (TileWorkspace, Vec<ViewPanel>) {
    let views = ViewPanel::from_document(&example_views());
    let choices = crate::workspace::panel_choices(&views);
    (TileWorkspace::new(&choices, &views), views)
}

fn topology(workspace: &TileWorkspace) -> Vec<(TileId, Option<TileId>)> {
    let mut nodes: Vec<_> = workspace
        .tree
        .tiles
        .tile_ids()
        .map(|id| (id, workspace.tree.tiles.parent_of(id)))
        .collect();
    nodes.sort_by_key(|(id, _)| id.0);
    nodes
}

fn assert_unique_ownership(workspace: &TileWorkspace) {
    for panel in &workspace.panels {
        let ids: Vec<_> = workspace
            .tree
            .tiles
            .iter()
            .filter_map(|(id, tile)| {
                matches!(tile, Tile::Pane(tab) if *tab == panel.tab).then_some(*id)
            })
            .collect();
        assert_eq!(ids.len(), 1, "one retained pane for {:?}", panel.tab);
        let in_tree = workspace.tree.is_visible(ids[0]);
        let in_window = panel.detached && panel.visible;
        assert_eq!(
            usize::from(in_tree) + usize::from(in_window),
            usize::from(panel.visible)
        );
    }
}

#[test]
fn initial_grid_hosts_existing_pixel_and_dm_renderers_in_separate_tab_groups() {
    let (workspace, views) = fixture();
    let root = workspace.tree.root().unwrap();
    let Some(Tile::Container(egui_tiles::Container::Grid(grid))) = workspace.tree.tiles.get(root)
    else {
        panic!("initial workspace is a grid");
    };
    assert_eq!(grid.num_children(), 2);
    let first_pixel = views
        .iter()
        .find(|view| matches!(view.kind(), "video_source" | "ndarray"))
        .unwrap();
    let first_dm = views.iter().find(|view| view.has_dm_panels()).unwrap();
    let pixel = PanelTab::View(first_pixel.id().into());
    let dm = PanelTab::View(first_dm.id().into());
    let active = workspace.tree.active_tiles();
    assert!(active.contains(&workspace.tree.tiles.find_pane(&pixel).unwrap()));
    assert!(active.contains(&workspace.tree.tiles.find_pane(&dm).unwrap()));
    assert_eq!(workspace.selected_target(), Some(pixel));
    assert_unique_ownership(&workspace);
}

#[test]
fn hide_show_keeps_every_tile_and_parent_even_with_all_panels_hidden() {
    let (mut workspace, _) = fixture();
    let topology_before = topology(&workspace);
    let panels: Vec<_> = workspace
        .panels
        .iter()
        .map(|panel| panel.tab.clone())
        .collect();
    for panel in &panels {
        workspace.set_visible(panel.clone(), false);
        workspace.tree.simplify(&SIMPLIFICATION);
        assert_eq!(topology(&workspace), topology_before);
        assert_unique_ownership(&workspace);
    }
    assert!(workspace.tree.active_tiles().is_empty());
    assert!(workspace.selected_target().is_none());
    for panel in panels {
        workspace.set_visible(panel, true);
    }
    assert_eq!(topology(&workspace), topology_before);
    assert_unique_ownership(&workspace);
    // Merely showing a panel does not select its Settings.
    assert!(workspace.selected_target().is_none());
}

#[test]
fn every_panel_identity_has_one_generic_host_and_unknown_visibility_is_inert() {
    let tabs = [
        PanelTab::Graph,
        PanelTab::RtcSession,
        PanelTab::FitsInspection,
        PanelTab::View("view".into()),
        PanelTab::DmControl("dm".into()),
        PanelTab::DmApplied("dm".into()),
        PanelTab::DmOffset("dm".into()),
        PanelTab::DmResidual("dm".into()),
    ];
    let choices: Vec<_> = tabs
        .iter()
        .map(|tab| (tab.clone(), tab.title(&[])))
        .collect();
    let mut workspace = TileWorkspace::new(&choices, &[]);
    for tab in tabs {
        assert!(workspace.visible(&tab));
        workspace.detach(&tab);
        assert_unique_ownership(&workspace);
        workspace.set_visible(tab.clone(), false);
        workspace.set_visible(tab.clone(), true);
        workspace.dock(&tab);
        assert_unique_ownership(&workspace);
    }
    let before = workspace.tree.clone();
    workspace.set_visible(PanelTab::View("unregistered".into()), true);
    assert_eq!(workspace.tree, before);
}

#[test]
fn detached_hide_show_keeps_geometry_location_and_main_placeholder() {
    let (mut workspace, _) = fixture();
    let tab = PanelTab::RtcSession;
    let pane = workspace.tree.tiles.find_pane(&tab).unwrap();
    let parent = workspace.tree.tiles.parent_of(pane);
    let topology_before = topology(&workspace);
    workspace.detach(&tab);
    let rect = egui::Rect::from_min_size(egui::pos2(50.0, 70.0), egui::vec2(700.0, 500.0));
    workspace
        .panels
        .iter_mut()
        .find(|panel| panel.tab == tab)
        .unwrap()
        .window_rect = Some(rect);
    workspace.set_visible(tab.clone(), false);
    workspace.set_visible(tab.clone(), true);
    workspace.set_visible(tab.clone(), true);
    let panel = workspace
        .panels
        .iter()
        .find(|panel| panel.tab == tab)
        .unwrap();
    assert!(panel.detached && panel.visible);
    assert_eq!(panel.window_rect, Some(rect));
    assert!(!workspace.docked_visible().contains(&tab));
    assert_eq!(workspace.tree.tiles.find_pane(&tab), Some(pane));
    assert_eq!(workspace.tree.tiles.parent_of(pane), parent);
    assert_eq!(topology(&workspace), topology_before);
    assert_unique_ownership(&workspace);
    workspace.dock(&tab);
    assert_eq!(workspace.tree.tiles.parent_of(pane), parent);
    assert!(workspace.docked_visible().contains(&tab));
    assert_unique_ownership(&workspace);
    workspace.detach(&tab);
    assert_eq!(
        workspace
            .panels
            .iter()
            .find(|panel| panel.tab == tab)
            .unwrap()
            .window_rect,
        Some(rect)
    );
}

#[test]
fn maximization_preserves_tree_window_ownership_and_main_selection() {
    let (mut workspace, _) = fixture();
    let main = PanelTab::Graph;
    let detached = PanelTab::RtcSession;
    workspace.reveal(&main);
    workspace.detach(&detached);
    workspace.reveal(&detached);
    assert_eq!(workspace.selected_target(), Some(main.clone()));
    let tree = workspace.tree.clone();
    let locations = workspace.panels.clone();
    for tab in [main.clone(), detached.clone()] {
        workspace.apply(PanelAction::Maximize(tab.clone()));
        assert_eq!(workspace.selected_target(), Some(tab.clone()));
        assert!(workspace.docked_visible().contains(&tab));
        assert_eq!(workspace.tree, tree);
        assert_eq!(workspace.panels, locations);
        workspace.apply(PanelAction::Restore);
        assert_eq!(workspace.selected_target(), Some(main.clone()));
        assert_eq!(workspace.tree, tree);
        assert_eq!(workspace.panels, locations);
        assert!(!workspace.docked_visible().contains(&detached));
    }
}

#[test]
fn hidden_or_inactive_selected_panel_cannot_leave_stale_settings() {
    let (mut workspace, _) = fixture();
    let first = PanelTab::Graph;
    let second = PanelTab::RtcSession;
    workspace.reveal(&first);
    assert_eq!(workspace.selected_target(), Some(first.clone()));
    // egui_tiles may activate a tab during a drag hover; that does not select it.
    workspace.activate(&second);
    assert!(workspace.selected_target().is_none());
    workspace.reveal(&second);
    assert_eq!(workspace.selected_target(), Some(second.clone()));
    workspace.apply(PanelAction::Maximize(second.clone()));
    workspace.apply(PanelAction::Hide(second));
    assert!(workspace.selected_target().is_none());
    assert!(workspace.maximized.is_none());
}

#[test]
fn detached_maximization_changes_settings_only_after_the_frame_finishes() {
    let (mut workspace, _) = fixture();
    let main = PanelTab::Graph;
    let detached = PanelTab::RtcSession;
    workspace.reveal(&main);
    workspace.detach(&detached);
    workspace.queue(PanelAction::Maximize(detached.clone()));
    assert_eq!(workspace.selected_target(), Some(main.clone()));
    assert!(!workspace.docked_visible().contains(&detached));
    workspace.finish_frame();
    assert_eq!(workspace.selected_target(), Some(detached.clone()));
    assert!(workspace.docked_visible().contains(&detached));
    workspace.queue(PanelAction::Restore);
    assert_eq!(workspace.selected_target(), Some(detached));
    workspace.finish_frame();
    assert_eq!(workspace.selected_target(), Some(main));
}

#[test]
fn restoring_tiles_prunes_the_removed_differential_without_resetting_known_panels() {
    let retained = PanelTab::Graph;
    let legacy = PanelTab::PyramidDifferentialSignalPreview;
    let old_choices = vec![
        (retained.clone(), retained.title(&[])),
        (legacy.clone(), legacy.title(&[])),
    ];
    let mut old = TileWorkspace::new(&old_choices, &[]);
    old.detach(&retained);
    let saved = old.capture();
    let serialized = serde_json::to_string(&saved).unwrap();
    assert!(serialized.contains("PyramidDifferentialSignalPreview"));
    let saved: SavedTileWorkspace = serde_json::from_str(&serialized).unwrap();
    let mut restored = TileWorkspace::new(&[(retained.clone(), retained.title(&[]))], &[]);
    restored.restore(saved, |_| true);
    assert!(
        restored
            .panels
            .iter()
            .any(|panel| panel.tab == retained && panel.detached)
    );
    assert!(!restored.visible(&legacy));
    assert!(restored.tree.tiles.find_pane(&legacy).is_none());
    assert_unique_ownership(&restored);
}

#[test]
fn restoring_tiles_prunes_retired_layout_in_all_presentations() {
    let retained = PanelTab::Graph;
    let legacy = PanelTab::ActuatorLayoutStudy;
    let choices = vec![
        (retained.clone(), retained.title(&[])),
        (legacy.clone(), legacy.title(&[])),
    ];
    for presentation in ["docked", "detached", "hidden"] {
        let mut old = TileWorkspace::new(&choices, &[]);
        old.detach(&retained);
        old.set_visible(retained.clone(), false);
        match presentation {
            "detached" => old.detach(&legacy),
            "hidden" => old.set_visible(legacy.clone(), false),
            _ => old.reveal(&legacy),
        }
        let retained_state = old
            .panels
            .iter()
            .find(|panel| panel.tab == retained)
            .unwrap()
            .clone();
        let serialized = serde_json::to_string(&old.capture()).unwrap();
        assert!(serialized.contains("ActuatorLayoutStudy"));
        let saved: SavedTileWorkspace = serde_json::from_str(&serialized).unwrap();
        let mut restored = TileWorkspace::new(&[(retained.clone(), retained.title(&[]))], &[]);
        restored.restore(saved, |_| true);
        assert!(!restored.visible(&legacy));
        assert!(restored.panels.iter().all(|panel| panel.tab != legacy));
        assert!(restored.tree.tiles.find_pane(&legacy).is_none());
        assert_eq!(
            restored
                .panels
                .iter()
                .find(|panel| panel.tab == retained)
                .unwrap(),
            &retained_state
        );
        assert!(restored.selected_target().is_none());
        assert_unique_ownership(&restored);
    }
}

#[test]
fn pre_upgrade_tiles_015_layout_restores_exact_ids_geometry_and_detached_state() {
    // Legacy workspace fixture using schema 7.
    // It contains a manually arranged nested split/grid with hidden panels.
    const SAVED: &str = include_str!("../../../../../tests/fixtures/tiles-0.15-schema-7.ron");
    let document = example_views();
    let mut specs = Vec::new();
    for (kind, id) in [
        ("video_source", "detector-image"),
        ("deformable_mirror_actuator_map", "dm-command"),
        ("ndarray", "focal-image"),
    ] {
        let mut spec = document
            .views()
            .iter()
            .find(|spec| ViewPanel::new((*spec).clone()).kind() == kind)
            .unwrap()
            .clone();
        match &mut spec {
            crate::operator_view::OperatorViewSpec::VideoSource(view) => {
                view.id = id.into();
                view.overlay = None;
            }
            crate::operator_view::OperatorViewSpec::NdArray(view) => {
                view.id = id.into();
                view.overlay = None;
            }
            crate::operator_view::OperatorViewSpec::DeformableMirrorActuatorMap(view) => {
                view.id = id.into()
            }
            _ => unreachable!(),
        }
        specs.push(ViewPanel::new(spec));
    }
    // Exercise the old-format geometry without adding newly registered panels.
    let choices: Vec<_> = crate::workspace::panel_choices(&specs)
        .into_iter()
        .filter(|(tab, _)| {
            !matches!(
                tab,
                PanelTab::RtcTransaction
                    | PanelTab::RequestHistory
                    | PanelTab::EventLog
                    | PanelTab::Profiling(_)
            )
        })
        .collect();
    // The second record uses the same pre-upgrade serialization with its existing
    // detached-window fields populated; no new egui_tiles data is generated here.
    let detached = SAVED.replace("(tab:RtcGraphControls,visible:false,detached:false,window_rect:None)", "(tab:RtcGraphControls,visible:true,detached:true,window_rect:Some((min:(x:80.0,y:120.0),max:(x:780.0,y:620.0))))");
    assert_ne!(detached, SAVED);
    for input in [SAVED, detached.as_str()] {
        let saved: SavedTileWorkspace =
            ron::from_str(input).expect("egui_tiles 0.15 RON still decodes");
        let mut expected = saved.clone();
        expected
            .panels
            .retain(|panel| panel.tab != PanelTab::RtcGraphControls);
        if let Some(id) = expected.tree.tiles.find_pane(&PanelTab::RtcGraphControls) {
            expected.tree.remove_recursively(id);
        }
        let panels = expected.panels;
        let selected = expected.selected;
        let old_tree = serde_json::to_value(&expected.tree).unwrap();
        let mut workspace = TileWorkspace::new(&choices, &specs);
        workspace.restore(saved, |_| true);
        let restored_tree = serde_json::to_value(&workspace.tree).unwrap();
        for field in ["id", "root", "width", "height"] {
            assert_eq!(restored_tree[field], old_tree[field], "{field}");
        }
        assert_eq!(
            restored_tree["tiles"]["tiles"], old_tree["tiles"]["tiles"],
            "retained tile IDs, pane ownership, child order and split/grid shares"
        );
        assert_eq!(
            workspace.panels, panels,
            "visibility, detachment and window rectangles"
        );
        assert_eq!(workspace.selected_target(), selected);
        assert_eq!(selected, Some(PanelTab::RtcSession));
        assert_unique_ownership(&workspace);
    }
}

#[test]
fn restoring_selected_legacy_controls_focuses_session_and_preserves_other_geometry() {
    let (_, views) = fixture();
    let mut choices = crate::workspace::panel_choices(&views);
    choices.push((PanelTab::RtcGraphControls, "RTC controls".into()));
    for session_detached in [false, true] {
        let mut old = TileWorkspace::new(&choices, &views);
        let session_rect =
            egui::Rect::from_min_size(egui::pos2(20.0, 40.0), egui::vec2(700.0, 500.0));
        old.panels
            .iter_mut()
            .find(|panel| panel.tab == PanelTab::RtcSession)
            .unwrap()
            .window_rect = Some(session_rect);
        if session_detached {
            old.detach(&PanelTab::RtcSession);
        }
        old.set_visible(PanelTab::RtcSession, false);
        let unrelated = PanelTab::DmApplied("deformable-mirror".into());
        old.detach(&unrelated);
        old.panels
            .iter_mut()
            .find(|panel| panel.tab == unrelated)
            .unwrap()
            .window_rect = Some(session_rect.translate(egui::vec2(80.0, 90.0)));
        old.reveal(&PanelTab::RtcGraphControls);
        let unrelated_location = old
            .panels
            .iter()
            .find(|panel| panel.tab == unrelated)
            .unwrap()
            .clone();
        let unrelated_pane = old.tree.tiles.find_pane(&unrelated).unwrap();
        let unrelated_parent = old.tree.tiles.parent_of(unrelated_pane);
        let encoded = serde_json::to_string(&old.capture()).unwrap();
        assert!(encoded.contains("RtcGraphControls"));
        let (mut restored, _) = fixture();
        restored.restore(serde_json::from_str(&encoded).unwrap(), |_| true);
        assert_eq!(restored.selected_target(), Some(PanelTab::RtcSession));
        assert!(!restored.visible(&PanelTab::RtcGraphControls));
        assert!(
            restored
                .tree
                .tiles
                .find_pane(&PanelTab::RtcGraphControls)
                .is_none()
        );
        let session = restored
            .panels
            .iter()
            .find(|panel| panel.tab == PanelTab::RtcSession)
            .unwrap();
        assert!(session.visible && !session.detached);
        assert_eq!(session.window_rect, Some(session_rect));
        assert_eq!(
            restored.panels.iter().find(|panel| panel.tab == unrelated),
            Some(&unrelated_location)
        );
        assert_eq!(
            restored.tree.tiles.find_pane(&unrelated),
            Some(unrelated_pane)
        );
        assert_eq!(
            restored.tree.tiles.parent_of(unrelated_pane),
            unrelated_parent
        );
        assert_unique_ownership(&restored);
    }
}

#[test]
fn restoring_unselected_legacy_controls_preserves_session_presentation_and_focus() {
    let (_, views) = fixture();
    let mut choices = crate::workspace::panel_choices(&views);
    choices.push((PanelTab::RtcGraphControls, "RTC controls".into()));
    let mut old = TileWorkspace::new(&choices, &views);
    old.detach(&PanelTab::RtcSession);
    old.set_visible(PanelTab::RtcSession, false);
    old.reveal(&PanelTab::Graph);
    let session = old
        .panels
        .iter()
        .find(|panel| panel.tab == PanelTab::RtcSession)
        .unwrap()
        .clone();
    let (mut restored, _) = fixture();
    restored.restore(old.capture(), |_| true);
    assert_eq!(restored.selected_target(), Some(PanelTab::Graph));
    assert_eq!(
        restored
            .panels
            .iter()
            .find(|panel| panel.tab == PanelTab::RtcSession),
        Some(&session)
    );
    assert!(
        restored
            .tree
            .tiles
            .find_pane(&PanelTab::RtcGraphControls)
            .is_none()
    );
}

#[test]
fn transaction_opens_on_demand_and_restores_detached_window() {
    let (mut workspace, views) = fixture();
    let tab = PanelTab::RtcTransaction;
    assert!(!workspace.visible(&tab));
    assert_eq!(tab.title(&views), "RTC transaction");
    workspace.reveal(&tab);
    assert!(workspace.visible(&tab));
    assert_eq!(workspace.selected_target(), Some(tab.clone()));
    workspace.detach(&tab);
    let rect = egui::Rect::from_min_size(egui::pos2(80.0, 120.0), egui::vec2(900.0, 700.0));
    workspace
        .panels
        .iter_mut()
        .find(|panel| panel.tab == tab)
        .unwrap()
        .window_rect = Some(rect);
    let saved =
        serde_json::from_str(&serde_json::to_string(&workspace.capture()).unwrap()).unwrap();
    let (mut restored, _) = fixture();
    restored.restore(saved, |_| true);
    let location = restored
        .panels
        .iter()
        .find(|panel| panel.tab == tab)
        .unwrap();
    assert!(location.visible && location.detached);
    assert_eq!(location.window_rect, Some(rect));
    restored.reveal(&tab);
    assert!(
        restored
            .panels
            .iter()
            .find(|panel| panel.tab == tab)
            .unwrap()
            .detached
    );
    assert_unique_ownership(&restored);
}

#[test]
fn older_workspace_adds_hidden_transaction_without_changing_existing_panels() {
    let (_, views) = fixture();
    let old_choices: Vec<_> = crate::workspace::panel_choices(&views)
        .into_iter()
        .filter(|(tab, _)| *tab != PanelTab::RtcTransaction)
        .collect();
    let old = TileWorkspace::new(&old_choices, &views);
    let old_panels = old.panels.clone();
    let old_selected = old.selected_target();
    let (mut restored, _) = fixture();
    restored.restore(old.capture(), |_| true);
    assert!(!restored.visible(&PanelTab::RtcTransaction));
    assert_eq!(restored.selected_target(), old_selected);
    for panel in old_panels {
        assert_eq!(
            restored
                .panels
                .iter()
                .find(|current| current.tab == panel.tab),
            Some(&panel)
        );
    }
    restored.reveal(&PanelTab::RtcTransaction);
    assert_eq!(restored.selected_target(), Some(PanelTab::RtcTransaction));
    assert_unique_ownership(&restored);
}

#[test]
fn displayed_tracks_active_tabs_detached_windows_and_maximization() {
    let a = PanelTab::View("image-a".into());
    let b = PanelTab::View("image-b".into());
    let dm = PanelTab::DmApplied("dm".into());
    let choices = vec![
        (a.clone(), "A".into()),
        (b.clone(), "B".into()),
        (dm.clone(), "DM".into()),
    ];
    let mut workspace = TileWorkspace::new(&choices, &[]);
    workspace.activate(&a);
    assert!(workspace.displayed(&a));
    assert!(!workspace.displayed(&b));
    assert!(workspace.displayed(&dm));
    workspace.activate(&b);
    assert!(!workspace.displayed(&a));
    assert!(workspace.displayed(&b));
    workspace.apply(PanelAction::Detach(a.clone()));
    assert!(workspace.displayed(&a));
    workspace.apply(PanelAction::Maximize(b.clone()));
    assert!(workspace.displayed(&b));
    assert!(!workspace.displayed(&a));
    assert!(!workspace.displayed(&dm));
    workspace.apply(PanelAction::Restore);
    assert!(workspace.displayed(&a));
    workspace.queue(PanelAction::Hide(a.clone()));
    assert!(!workspace.displayed(&a));
    workspace.finish_frame();
    workspace.reveal(&a);
    assert!(workspace.displayed(&a));
}

#[test]
fn arranged_templates_roundtrip_exact_tiles_and_follow_current_tree_order() {
    use crate::workspace::arrange::{Layout, LayoutPanel, Template};
    let (mut workspace, _) = fixture();
    let registered = workspace.panels.len();
    let panels = vec![
        LayoutPanel::Tab(PanelTab::RtcSession),
        LayoutPanel::Tab(PanelTab::Graph),
        LayoutPanel::Tab(PanelTab::FitsInspection),
    ];
    for template in Template::ALL {
        let layout = Layout {
            template,
            panels: panels.clone(),
        };
        workspace.apply_arrange_layout(&layout);
        assert_eq!(workspace.arrange_layout().panels, panels);
        assert_eq!(workspace.panels.len(), registered);
        assert_unique_ownership(&workspace);
        let root = workspace.tree.root().unwrap();
        if template == Template::MainAndSidebar {
            let Some(Tile::Container(egui_tiles::Container::Linear(main))) =
                workspace.tree.tiles.get(root)
            else {
                panic!("main and sidebar split");
            };
            assert_eq!(main.dir, egui_tiles::LinearDir::Horizontal);
            assert_eq!(
                active_panel(&workspace.tree.tiles, main.children[0]),
                Some(PanelTab::RtcSession)
            );
            let Some(Tile::Container(egui_tiles::Container::Linear(sidebar))) =
                workspace.tree.tiles.get(main.children[1])
            else {
                panic!("vertical sidebar");
            };
            assert_eq!(sidebar.dir, egui_tiles::LinearDir::Vertical);
            assert_eq!(sidebar.children.len(), 2);
        }
        let json = serde_json::to_string(&workspace.capture()).unwrap();
        let (mut restored, _) = fixture();
        restored.restore(serde_json::from_str(&json).unwrap(), |_| true);
        assert_eq!(restored.arrange_layout().panels, panels);
        assert_eq!(topology(&restored), topology(&workspace));
        assert_unique_ownership(&restored);
    }
}

#[test]
fn profiling_tiles_are_independent_and_restore_beside_wiring() {
    use crate::{
        profiling::ProfileView,
        workspace::{
            arrange::{Layout, LayoutPanel, Template},
            default_workspace,
        },
    };
    let mut workspace = default_workspace(&[]);
    let mut tabs = vec![PanelTab::Graph];
    for view in ProfileView::ALL {
        let tab = PanelTab::Profiling(view);
        assert!(!workspace.visible(&tab));
        assert!(tab.has_settings());
        assert_eq!(tab.title(&[]), view.title());
        tabs.push(tab);
    }
    workspace.apply_arrange_layout(&Layout {
        template: Template::ThreeColumns,
        panels: tabs.iter().cloned().map(LayoutPanel::Tab).collect(),
    });
    assert!(tabs.iter().all(|t| workspace.displayed(t)));
    workspace.detach(&PanelTab::Profiling(ProfileView::Trace));
    let encoded = ron::to_string(&workspace.capture()).unwrap();
    let mut restored = default_workspace(&[]);
    restored.restore(ron::from_str(&encoded).unwrap(), |_| true);
    assert_eq!(restored.panels, workspace.panels);
    assert_unique_ownership(&restored);
    restored.set_visible(PanelTab::Profiling(ProfileView::Histogram), false);
    assert!(restored.visible(&PanelTab::Profiling(ProfileView::Overview)));
    assert!(restored.visible(&PanelTab::Graph));
}
