//! Real pointer input against the disconnected tiles prototype and existing views.

use super::{PanelTab, PipeWireAoApp, tests::example_config};
use egui::accesskit::{Role, Toggled};
use egui_kittest::{
    Harness,
    kittest::{NodeT as _, Queryable as _},
};

#[test]
fn native_graph_renders_without_connecting_or_preview_data() {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1500.0, 900.0))
        .build_eframe(|_| {
            let mut app = PipeWireAoApp::new(example_config(), None, false);
            app.rtc_auto_select = false;
            app.reveal_panel(PanelTab::Graph);
            app
        });
    harness.run_steps(4);
    assert!(
        harness
            .get_all_by_label("Select a running session to view its graph.")
            .next()
            .is_some()
    );
    assert!(harness.state().tiles_workspace.is_some());
    assert!(!harness.state().panel_preview);
    assert!(harness.state().adapter.is_none() && harness.state().rtc_session.active.is_none());
    assert!(harness.state().client_model.snapshot().nodes.is_empty());
    harness.state_mut().reveal_panel(PanelTab::RtcSession);
    harness.run_steps(4);
    assert_eq!(
        harness.state().active_settings_target(),
        Some(PanelTab::RtcSession)
    );
    harness.state_mut().reveal_panel(PanelTab::Graph);
    harness.run_steps(4);
    assert_eq!(
        harness.state().active_settings_target(),
        Some(PanelTab::Graph)
    );
}

#[test]
fn event_log_shows_errors_in_a_table() {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1500.0, 900.0))
        .build_eframe(|_| {
            let mut app = PipeWireAoApp::new(example_config(), None, false);
            app.rtc_auto_select = false;
            app.event_log.error("RTC", "Owner unavailable");
            app.reveal_panel(PanelTab::EventLog);
            app
        });
    harness.run_steps(4);

    let timestamp = harness.get_by_label("Time (UTC)").rect();
    let message = harness.get_by_label("Message").rect();
    let error = harness.get_by_label("Owner unavailable").rect();
    assert!(timestamp.right() < message.left());
    assert!(message.bottom() < error.top());
}

fn preview_app() -> PipeWireAoApp {
    let mut app = PipeWireAoApp::new(example_config(), None, true);
    app.enable_tiles_preview();
    app
}

fn harness() -> Harness<'static, PipeWireAoApp> {
    // Enough width to exercise both groups and their actual tab controls without
    // substituting programmatic activation for pointer input.
    Harness::builder()
        .with_size(egui::vec2(3000.0, 1400.0))
        .build_eframe(|_| preview_app())
}

fn assert_inert(app: &PipeWireAoApp) {
    assert!(app.panel_preview);
    assert!(app.tiles_workspace.is_some());
    assert!(app.adapter.is_none());
    assert!(app.rtc_session.active.is_none());
    assert_eq!(app.rtc_model.snapshot(), Default::default());
}

fn calibrated() -> PanelTab {
    PanelTab::View("calibrated-pixels".into())
}

fn select_calibrated(harness: &mut Harness<'_, PipeWireAoApp>) {
    harness.get_by_label("Search panels and bindings").click();
    harness.run_steps(2);
    harness.event(egui::Event::Text("high-order".into()));
    harness.run_steps(4);
    assert_eq!(harness.state().navigation.search, "high-order");
    // The navigation row precedes the two identically titled configured tabs.
    harness
        .get_all_by_role_and_label(Role::Button, "Calibrated pixels")
        .min_by(|left, right| left.rect().left().total_cmp(&right.rect().left()))
        .expect("Calibrated pixels Workspace row")
        .click();
    harness.run_steps(4);
    assert_eq!(harness.state().active_settings_target(), Some(calibrated()));
    assert_inert(harness.state());
}

fn calibrated_tab<'a>(harness: &'a Harness<'_, PipeWireAoApp>) -> egui_kittest::Node<'a> {
    // The Workspace is at most 360 points wide. Of the two configured tabs with
    // this title, the high-order view precedes the Pyramid WFS view in its group.
    harness
        .get_all_by_role_and_label(Role::Tab, "Calibrated pixels")
        .filter(|node| node.rect().left() > 360.0)
        .min_by(|left, right| left.rect().left().total_cmp(&right.rect().left()))
        .expect("high-order Calibrated pixels tab")
}

fn canonical_dock(app: &PipeWireAoApp) -> serde_json::Value {
    let mut dock = serde_json::to_value(app.tiles_workspace.as_ref().unwrap().capture())
        .expect("serialize production tiles");
    // egui_tiles stores invisible IDs in a hash set. Only that collection
    // is unordered. Tab and container child order must still match exactly.
    dock["tree"]["tiles"]["invisible"]
        .as_array_mut()
        .expect("invisible tile IDs")
        .sort_by_key(serde_json::Value::as_u64);
    dock
}

fn drag_pointer(harness: &mut Harness<'_, PipeWireAoApp>, from: egui::Pos2, to: egui::Pos2) {
    harness.hover_at(from);
    harness.run_steps(2);
    harness.drag_at(from);
    harness.run_steps(1);
    harness.hover_at(from.lerp(to, 0.25));
    harness.run_steps(2);
    harness.hover_at(to);
    harness.run_steps(2);
    harness.drop_at(to);
    harness.run_steps(4);
}

#[test]
fn tiles_pointer_resize_and_tab_move_preserve_hidden_panels_and_settings() {
    let mut harness = harness();
    harness.run_steps(4);
    select_calibrated(&mut harness);
    harness.get_by_label("Subaperture flux").click();
    harness.run_steps(4);

    let demanded = PanelTab::View("deformable-mirror".into());
    let title = demanded.title(&harness.state().views);
    let before = harness.get_by_role_and_label(Role::Tab, &title).rect();
    // The first tab in the right grid column starts at its column edge. The
    // one-point grid gap centers the resize target half a point to its left.
    let divider = egui::pos2(before.left() - 0.5, before.bottom() + 120.0);
    // The splitter's grab region extends into the neighboring DM pane. Clicking
    // there belongs to the splitter, including its double-click reset gesture.
    let grab_margin = divider + egui::vec2(2.0, 0.0);
    harness.hover_at(grab_margin);
    harness.run_steps(2);
    for click in 1..=2 {
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos: grab_margin,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        harness.run_steps(2);
        assert_eq!(
            harness.state().active_settings_target(),
            Some(calibrated()),
            "splitter click {click} retargeted Settings to the neighboring pane"
        );
    }
    drag_pointer(&mut harness, divider, divider + egui::vec2(120.0, 0.0));
    let resized = harness.get_by_role_and_label(Role::Tab, &title).rect();
    assert!(
        resized.left() > before.left() + 60.0,
        "grid divider did not resize"
    );
    assert_eq!(
        harness
            .get_by_label("Subaperture flux")
            .accesskit_node()
            .toggled(),
        Some(Toggled::True)
    );

    harness.get_by_label("Show Calibrated pixels").click();
    harness.run_steps(4);
    assert!(
        !harness
            .state()
            .tiles_workspace
            .as_ref()
            .unwrap()
            .visible(&calibrated())
    );
    assert_ne!(harness.state().active_settings_target(), Some(calibrated()));
    let visible_before: Vec<_> = harness
        .state()
        .panel_choices()
        .into_iter()
        .map(|(tab, _)| {
            let visible = harness
                .state()
                .tiles_workspace
                .as_ref()
                .unwrap()
                .visible(&tab);
            (tab, visible)
        })
        .collect();

    // Move the actual DM tab into the other tab group while that group also
    // contains a hidden SHWFS pane. No tree/model setter participates.
    let from = harness
        .get_by_role_and_label(Role::Tab, &title)
        .rect()
        .center();
    let graph = harness
        .get_by_role_and_label(Role::Tab, "PipeWire graph")
        .rect();
    let destination = egui::pos2(graph.left() + 2.0, graph.center().y);
    drag_pointer(&mut harness, from, destination);
    let moved = harness.get_by_role_and_label(Role::Tab, &title).rect();
    assert!(
        moved.center().x < resized.left() - 100.0,
        "DM tab did not move to the left group"
    );
    for (tab, visible) in visible_before {
        assert_eq!(
            harness
                .state()
                .tiles_workspace
                .as_ref()
                .unwrap()
                .visible(&tab),
            visible,
            "tab move changed visibility for {tab:?}"
        );
    }
    harness.get_by_role_and_label(Role::Tab, &title).click();
    harness.run_steps(4);
    assert_eq!(harness.state().active_settings_target(), Some(demanded));

    harness.get_by_label("Show Calibrated pixels").click();
    harness.run_steps(4);
    // The remembered pane remains reachable through the same Workspace row.
    harness
        .get_all_by_role_and_label(Role::Button, "Calibrated pixels")
        .min_by(|left, right| left.rect().left().total_cmp(&right.rect().left()))
        .expect("restored Calibrated pixels Workspace row")
        .click();
    harness.run_steps(4);
    assert_eq!(harness.state().active_settings_target(), Some(calibrated()));
    assert_eq!(
        harness
            .get_by_label("Subaperture flux")
            .accesskit_node()
            .toggled(),
        Some(Toggled::True)
    );
    assert_inert(harness.state());
}

#[test]
fn tiles_input_toggles_shwfs_layer_visibility_and_main_maximization() {
    let mut harness = harness();
    harness.run_steps(4);
    select_calibrated(&mut harness);
    let dock_before = canonical_dock(harness.state());

    assert_eq!(
        harness
            .get_by_label("Subaperture flux")
            .accesskit_node()
            .toggled(),
        Some(Toggled::False)
    );
    harness.get_by_label("Subaperture flux").click();
    harness.run_steps(4);
    assert_eq!(
        harness
            .get_by_label("Subaperture flux")
            .accesskit_node()
            .toggled(),
        Some(Toggled::True)
    );

    harness.get_by_label("Show Calibrated pixels").click();
    harness.run_steps(4);
    assert!(
        !harness
            .state()
            .tiles_workspace
            .as_ref()
            .unwrap()
            .visible(&calibrated())
    );
    assert_ne!(harness.state().active_settings_target(), Some(calibrated()));
    harness.get_by_label("Show Calibrated pixels").click();
    harness.run_steps(4);
    assert!(
        harness
            .state()
            .tiles_workspace
            .as_ref()
            .unwrap()
            .visible(&calibrated())
    );
    // Visibility alone does not select Settings; select the existing tab by input.
    calibrated_tab(&harness).click();
    harness.run_steps(4);
    assert_eq!(harness.state().active_settings_target(), Some(calibrated()));
    assert_eq!(
        harness
            .get_by_label("Subaperture flux")
            .accesskit_node()
            .toggled(),
        Some(Toggled::True)
    );

    harness
        .get_all_by_label("Maximize panel")
        .min_by(|left, right| left.rect().left().total_cmp(&right.rect().left()))
        .expect("pixel panel maximize")
        .click();
    harness.run_steps(4);
    assert_eq!(harness.state().active_settings_target(), Some(calibrated()));
    harness.get_by_label("Restore panels").click();
    harness.run_steps(4);
    assert_eq!(harness.state().active_settings_target(), Some(calibrated()));
    assert_eq!(canonical_dock(harness.state()), dock_before);
    assert_inert(harness.state());
}

#[test]
fn tiles_input_detaches_real_shwfs_controls_and_preserves_main_settings() {
    let mut harness = harness();
    harness.run_steps(4);
    select_calibrated(&mut harness);
    let demanded = PanelTab::View("deformable-mirror".into());
    let title = demanded.title(&harness.state().views);
    harness.get_by_role_and_label(Role::Tab, &title).click();
    harness.run_steps(4);
    assert_eq!(
        harness.state().active_settings_target(),
        Some(demanded.clone())
    );

    calibrated_tab(&harness).hover();
    harness.run_steps(2);
    assert_eq!(
        harness.state().active_settings_target(),
        Some(demanded.clone())
    );
    let tab_rect = calibrated_tab(&harness).rect();
    // Docked controls share the active tab bar.
    harness
        .get_all_by_label("Undock")
        .filter(|node| {
            node.rect().left() >= tab_rect.left()
                && (node.rect().center().y - tab_rect.center().y).abs() < 2.0
        })
        .min_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
        .expect("calibrated panel Undock action")
        .click();
    harness.run_steps(4);
    // Select the docked DM to check that detached edits preserve its Settings.
    let demanded_title = demanded.title(&harness.state().views);
    harness
        .get_all_by_role_and_label(Role::Tab, &demanded_title)
        .filter(|node| node.rect().left() > 200.0)
        .min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .expect("docked demanded tab")
        .click();
    harness.run_steps(4);
    assert_eq!(
        harness.state().active_settings_target(),
        Some(demanded.clone())
    );
    assert!(
        !harness
            .state()
            .tiles_workspace
            .as_ref()
            .unwrap()
            .docked_visible()
            .contains(&calibrated())
    );

    // These are the production SHWFS settings inside the detached window. The
    // main Settings target remains the DM even after a deliberate local edit.
    harness
        .get_by_role_and_label(Role::Window, "Calibrated pixels")
        .get_by_label("Subaperture flux")
        .click();
    harness.run_steps(4);
    assert_eq!(
        harness.state().active_settings_target(),
        Some(demanded.clone())
    );
    assert_eq!(
        harness
            .get_by_role_and_label(Role::Window, "Calibrated pixels")
            .get_by_label("Subaperture flux")
            .accesskit_node()
            .toggled(),
        Some(Toggled::True)
    );
    assert_inert(harness.state());

    harness
        .get_by_role_and_label(Role::Window, "Calibrated pixels")
        .get_by_label("Maximize panel")
        .click();
    harness.run_steps(4);
    assert_eq!(harness.state().active_settings_target(), Some(calibrated()));
    assert!(
        harness
            .query_by_role_and_label(Role::Window, "Calibrated pixels")
            .is_none()
    );
    assert!(
        harness
            .state()
            .tiles_workspace
            .as_ref()
            .unwrap()
            .docked_visible()
            .contains(&calibrated())
    );
    harness.get_by_label("Restore panels").click();
    harness.run_steps(4);
    assert_eq!(
        harness.state().active_settings_target(),
        Some(demanded.clone())
    );

    let dock_rect = harness
        .get_by_role_and_label(Role::Window, "Calibrated pixels")
        .get_by_label("Dock")
        .rect();
    for action in ["Help", "Hide panel", "Maximize panel"] {
        let rect = harness
            .get_by_role_and_label(Role::Window, "Calibrated pixels")
            .get_by_label(action)
            .rect();
        assert!(
            (dock_rect.center().y - rect.center().y).abs() < 1.0,
            "Dock must share the panel action row with {action}"
        );
        if action == "Maximize panel" {
            assert!(dock_rect.right() < rect.left());
        } else {
            assert!(dock_rect.left() > rect.right());
        }
    }
    let window_rect = harness
        .get_by_role_and_label(Role::Window, "Calibrated pixels")
        .rect();
    harness
        .get_by_role_and_label(Role::Window, "Calibrated pixels")
        .get_by_label("Close window")
        .click();
    harness.run_steps(4);
    assert!(
        !harness
            .state()
            .tiles_workspace
            .as_ref()
            .unwrap()
            .visible(&calibrated())
    );
    assert!(
        harness
            .query_by_role_and_label(Role::Window, "Calibrated pixels")
            .is_none()
    );
    assert_eq!(
        harness.state().active_settings_target(),
        Some(demanded.clone())
    );
    harness.get_by_label("Show Calibrated pixels").click();
    harness.run_steps(4);
    let restored_rect = harness
        .get_by_role_and_label(Role::Window, "Calibrated pixels")
        .rect();
    assert!(restored_rect.min.distance(window_rect.min) < 1.0);
    assert!(restored_rect.max.distance(window_rect.max) < 1.0);
    assert_eq!(harness.state().active_settings_target(), Some(demanded));

    harness
        .get_by_role_and_label(Role::Window, "Calibrated pixels")
        .get_by_label("Dock")
        .click();
    harness.run_steps(4);
    assert!(
        harness
            .query_by_role_and_label(Role::Window, "Calibrated pixels")
            .is_none()
    );
    assert!(
        harness
            .state()
            .tiles_workspace
            .as_ref()
            .unwrap()
            .docked_visible()
            .contains(&calibrated())
    );
    assert_eq!(harness.state().active_settings_target(), Some(calibrated()));
    assert_eq!(
        harness
            .get_by_label("Subaperture flux")
            .accesskit_node()
            .toggled(),
        Some(Toggled::True)
    );
    assert_inert(harness.state());
}

#[test]
fn tiles_preview_png_is_written_only_when_requested() {
    let Some(output_dir) = std::env::var_os("RTC_GUI_SNAPSHOTS") else {
        return;
    };
    let output_dir = std::path::PathBuf::from(output_dir);
    std::fs::create_dir_all(&output_dir).expect("create native screenshot output directory");
    let mut harness = Harness::builder()
        .with_size(egui::vec2(2000.0, 1200.0))
        .wgpu()
        .build_eframe(|_| preview_app());
    harness.run_steps(4);
    assert_inert(harness.state());
    harness
        .render()
        .expect("render tiles preview")
        .save(output_dir.join(format!(
            "pipewireao-tiles-preview-{}.png",
            std::process::id()
        )))
        .expect("save tiles preview PNG");
}

#[test]
fn narrow_tab_bar_exposes_panel_actions_in_a_menu() {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(530.0, 900.0))
        .build_eframe(|_| preview_app());
    harness.run_steps(4);
    harness
        .get_all_by_label("Panel actions")
        .next()
        .expect("overflow")
        .click();
    harness.run_steps(4);
    for label in ["Help", "Hide panel", "Undock", "Maximize panel"] {
        assert!(harness.get_all_by_label(label).next().is_some(), "{label}");
    }
    assert_inert(harness.state());
}

#[test]
fn toolbar_toggles_docking_and_preserves_identity_through_maximization() {
    let mut harness = harness();
    harness.run_steps(4);
    select_calibrated(&mut harness);
    let tab = calibrated();
    let before = canonical_dock(harness.state());
    let undock = harness
        .get_all_by_label("Undock")
        .min_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
        .unwrap();
    assert!(
        (undock.rect().center().y - calibrated_tab(&harness).rect().center().y).abs() < 2.0,
        "docked controls must share the tab row"
    );
    undock.click();
    harness.run_steps(4);
    let window = harness.get_by_role_and_label(Role::Window, "Calibrated pixels");
    let labels = ["Help", "Hide panel", "Dock", "Maximize panel"];
    let rects = labels.map(|label| window.get_by_label(label).rect());
    for pair in rects.windows(2) {
        assert!(pair[0].right() < pair[1].left());
        assert_eq!(pair[0].center().y, pair[1].center().y);
        assert_eq!(pair[0].size(), egui::vec2(24.0, 24.0));
    }
    window.get_by_label("Maximize panel").click();
    harness.run_steps(4);
    // A maximized detached panel still offers Dock, not Undock.
    harness.get_by_label("Dock").click();
    harness.run_steps(4);
    assert!(
        harness
            .query_by_role_and_label(Role::Window, "Calibrated pixels")
            .is_none()
    );
    assert_eq!(harness.state().active_settings_target(), Some(tab));
    let after = canonical_dock(harness.state());
    assert_eq!(after["tree"], before["tree"]);
    // First detachment records window geometry; subsequent toggles retain it.
    let before = after;
    harness
        .get_all_by_label("Maximize panel")
        .min_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
        .unwrap()
        .click();
    harness.run_steps(4);
    harness.get_by_label("Undock").click();
    harness.run_steps(4);
    harness
        .get_by_role_and_label(Role::Window, "Calibrated pixels")
        .get_by_label("Dock")
        .click();
    harness.run_steps(4);
    assert_eq!(canonical_dock(harness.state()), before);
    assert_inert(harness.state());
}

#[test]
fn right_click_panel_tabs_opens_their_full_settings_without_transport() {
    for target in [
        calibrated(),
        PanelTab::View("deformable-mirror".into()),
        PanelTab::DmControl("deformable-mirror".into()),
        PanelTab::Graph,
        PanelTab::RtcSession,
        PanelTab::RtcTransaction,
        PanelTab::FitsInspection,
    ] {
        let mut harness = harness();
        harness.state_mut().reveal_panel(target.clone());
        harness.run_steps(4);
        let title = target.title(&harness.state().views);
        harness
            .get_all_by_role_and_label(Role::Tab, &title)
            .filter(|node| node.rect().left() > 200.0)
            .min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
            .unwrap_or_else(|| panic!("tab {title}"))
            .click_secondary();
        harness.run_steps(4);
        assert_eq!(
            harness
                .state()
                .settings_popup
                .as_ref()
                .map(|popup| &popup.target),
            target.has_settings().then_some(&target)
        );
        if !target.has_settings() {
            assert_inert(harness.state());
            continue;
        }
        assert!(harness.get_all_by_label("Settings").next().is_some());
        assert_inert(harness.state());
        harness.event(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(4);
        assert!(harness.state().settings_popup.is_none());
    }
}

#[test]
fn right_click_panel_body_opens_settings_and_outside_click_dismisses() {
    let mut harness = harness();
    select_calibrated(&mut harness);
    let position = calibrated_tab(&harness).rect().center() + egui::vec2(0.0, 130.0);
    harness.event(egui::Event::PointerMoved(position));
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(1);
    }
    harness.run_steps(4);
    assert_eq!(
        harness
            .state()
            .settings_popup
            .as_ref()
            .map(|popup| &popup.target),
        Some(&calibrated())
    );
    assert!(
        harness.get_all_by_label("Layers").count() >= 2,
        "drawer and popup reuse the full settings"
    );
    harness
        .get_all_by_label("Colour scale")
        .min_by(|a, b| {
            a.rect()
                .center()
                .distance_sq(position)
                .total_cmp(&b.rect().center().distance_sq(position))
        })
        .expect("popup Colour scale")
        .click();
    harness.run_steps(4);
    harness
        .get_all_by_role(Role::ComboBox)
        .filter(|node| node.accesskit_node().value().as_deref() == Some("Linear"))
        .min_by(|a, b| {
            a.rect()
                .center()
                .distance_sq(position)
                .total_cmp(&b.rect().center().distance_sq(position))
        })
        .expect("popup scale dropdown")
        .click();
    harness.run_steps(4);
    assert!(
        harness.state().settings_popup.is_some(),
        "opening a dropdown must retain Settings"
    );
    harness.get_by_role_and_label(Role::Button, "Log").click();
    harness.run_steps(4);
    assert!(
        harness.state().settings_popup.is_some(),
        "choosing a dropdown option must retain Settings"
    );
    assert!(
        harness.get_all_by_role(Role::ComboBox).any(|node| node
            .accesskit_node()
            .value()
            .as_deref()
            == Some("Log"))
    );

    harness.event(egui::Event::PointerMoved(egui::pos2(5.0, 5.0)));
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: egui::pos2(5.0, 5.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(1);
    }
    harness.run_steps(4);
    assert!(harness.state().settings_popup.is_none());
    assert_inert(harness.state());
}

#[test]
fn right_click_detached_panel_uses_its_settings_and_closes_when_hidden() {
    let mut harness = harness();
    let target = calibrated();
    harness
        .state_mut()
        .tiles_workspace
        .as_mut()
        .unwrap()
        .detach(&target);
    harness.state_mut().reveal_panel(target.clone());
    harness.run_steps(4);
    let position = harness
        .get_by_role_and_label(Role::Window, "Calibrated pixels")
        .rect()
        .min
        + egui::vec2(100.0, 100.0);
    harness.event(egui::Event::PointerMoved(position));
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(1);
    }
    harness.run_steps(4);
    assert_eq!(
        harness
            .state()
            .settings_popup
            .as_ref()
            .map(|popup| &popup.target),
        Some(&target)
    );
    harness
        .state_mut()
        .tiles_workspace
        .as_mut()
        .unwrap()
        .set_visible(target, false);
    harness.run_steps(4);
    assert!(harness.state().settings_popup.is_none());
    assert_inert(harness.state());
}
