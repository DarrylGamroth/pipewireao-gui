//! Native UI interaction tests using egui's AccessKit-based test harness.
//!
//! These tests exercise the existing preview app. They never create native
//! PipeWire or RTC adapters. Set `RTC_GUI_SNAPSHOTS` to an output directory to
//! write an optional PNG of the preview window using egui_kittest's wgpu test
//! renderer.

use super::{PanelTab, PipeWireAoApp, tests::example_config};
use egui::accesskit::Toggled;
use egui_kittest::{
    Harness,
    kittest::{NodeT as _, Queryable as _},
};

fn preview_harness() -> Harness<'static, PipeWireAoApp> {
    Harness::builder()
        .with_size(egui::vec2(1500.0, 1000.0))
        .build_eframe(|_| PipeWireAoApp::new(example_config(), None, true))
}

fn screenshot_harness() -> Harness<'static, PipeWireAoApp> {
    Harness::builder()
        .with_size(egui::vec2(1500.0, 1000.0))
        .wgpu()
        .build_eframe(|_| PipeWireAoApp::new(example_config(), None, true))
}

fn select_shwfs(harness: &mut Harness<'_, PipeWireAoApp>) {
    harness.get_by_label("Search panels and bindings").click();
    harness.run_steps(2);
    harness.event(egui::Event::Text("high-order".into()));
    harness.run_steps(4);
    assert_eq!(harness.state().navigation.search, "high-order");
    harness
        .get_all_by_label("Calibrated pixels")
        .min_by(|left, right| left.rect().left().total_cmp(&right.rect().left()))
        .unwrap()
        .click();
    harness.run_steps(4);
}

fn assert_preview_is_inert(app: &PipeWireAoApp) {
    assert!(app.panel_preview);
    assert!(app.adapter.is_none());
    assert!(app.rtc_session.active.is_none());
    assert_eq!(app.rtc_model.snapshot(), Default::default());
}

#[test]
fn native_workspace_tree_selects_a_real_shwfs_view_and_toggles_its_layer() {
    let mut harness = preview_harness();
    harness.run_steps(4);
    assert_preview_is_inert(harness.state());

    // Select the second configured detector view through the visible workspace
    // tree (the view tab may expose the same label as a second query result).
    select_shwfs(&mut harness);
    assert!(matches!(
        harness.state().navigation.selected(),
        Some(PanelTab::View(id)) if id == "calibrated-pixels"
    ));
    assert_preview_is_inert(harness.state());

    let flux_layer = harness.get_by_label("Subaperture flux");
    assert_eq!(flux_layer.accesskit_node().toggled(), Some(Toggled::False));
    flux_layer.click();
    harness.run_steps(4);

    assert_eq!(
        harness
            .get_by_label("Subaperture flux")
            .accesskit_node()
            .toggled(),
        Some(Toggled::True)
    );
    assert_preview_is_inert(harness.state());
}

#[test]
fn native_preview_png_is_written_only_when_requested() {
    let Some(output_dir) = std::env::var_os("RTC_GUI_SNAPSHOTS") else {
        return;
    };

    let output_dir = std::path::PathBuf::from(output_dir);
    std::fs::create_dir_all(&output_dir).expect("create native screenshot output directory");

    let mut harness = screenshot_harness();
    harness.run_steps(4);
    assert_preview_is_inert(harness.state());
    let screenshot = harness.render().expect("render native preview UI");
    let output_path = output_dir.join(format!(
        "pipewireao-native-preview-{}.png",
        std::process::id()
    ));
    screenshot
        .save(&output_path)
        .expect("save native preview PNG");
}

#[test]
fn workspace_manages_extra_views_without_removing_the_configured_panel() {
    let mut harness = preview_harness();
    harness.run_steps(4);
    select_shwfs(&mut harness);
    let original = PanelTab::View("calibrated-pixels".into());
    let copy = PanelTab::Instance("calibrated-pixels".into(), 1);
    let original_name = original.title(&harness.state().views);
    assert_eq!(
        harness
            .query_all_by_label(&format!("Remove view {original_name}"))
            .count(),
        0
    );
    harness.get_by_label("Add").click();
    harness.run_steps(4);
    harness
        .get_by_label(&format!("Another view · {original_name}"))
        .click();
    harness.run_steps(5);
    assert_eq!(harness.state().navigation.selected(), Some(&copy));
    assert!(harness.state().panel_visible(&original));
    assert!(harness.state().panel_visible(&copy));
    let name = copy.title(&harness.state().views);
    let remove = format!("Remove view {name}");
    let visibility = format!("Show {name}");
    let checkbox = harness.get_by_label(&visibility);
    assert_eq!(
        checkbox.accesskit_node().role(),
        egui::accesskit::Role::CheckBox
    );
    assert_eq!(checkbox.accesskit_node().toggled(), Some(Toggled::True));
    assert!(harness.get_by_label(&remove).rect().right() < checkbox.rect().left());
    checkbox.click();
    harness.run_steps(4);
    assert_eq!(
        harness.get_by_label(&visibility).accesskit_node().toggled(),
        Some(Toggled::False)
    );
    assert!(!harness.state().panel_visible(&copy));
    assert!(harness.state().panel_visible(&original));
    harness.get_by_label(&remove).click();
    harness.run_steps(5);
    assert!(harness.state().panel_visible(&original));
    assert!(!harness.state().panel_visible(&copy));
    assert_eq!(harness.query_all_by_label(&remove).count(), 0);
    assert_eq!(harness.state().navigation.selected(), Some(&original));
    assert_preview_is_inert(harness.state());
}
