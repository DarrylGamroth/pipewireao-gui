//! Fixture-only browser review. No transport, control endpoint or deployment owner.
//!
//! Uses the shared client workspace and the same navigation and Settings shell
//! as the production hosts.
#![allow(dead_code)] // Persistence helpers in the reused workspace are not exercised here.

use std::{collections::BTreeMap, time::Duration};

use eframe::egui;
use pipewireao_gui::{
    client::{ClientIntent, ClientModel},
    graph_panel::GraphPanel,
    operator_view::{ConfigLimits, GroupSpec, SessionBinding, parse_and_validate},
    rtc::RtcModel,
    view_panel::{
        PanelArea, RtcGraphControlsPanel, RtcPanel, SettingsLayout, ShelfArea, ShelfLayout,
        ShelfOptions, ShelfOrientation, ShelfSide, ViewPanel,
    },
    workspace_navigation::Navigation,
};
use wasm_bindgen::prelude::*;

#[path = "../../../src/main/navigation.rs"]
mod navigation;
#[path = "../../../src/main/panel_settings.rs"]
mod panel_settings;
use pipewireao_gui::workspace::{self, panel_lifecycle, panel_routing, tiles};
use workspace::PanelTab;

mod graph_fixture;

struct PipeWireAoApp {
    client_model: ClientModel,
    rtc_model: RtcModel,
    session_binding: Option<SessionBinding>,
    views: Vec<ViewPanel>,
    view_groups: Vec<GroupSpec>,
    view_group_ids: BTreeMap<String, String>,
    tiles_workspace: Option<tiles::TileWorkspace>,
    navigation: Navigation<PanelTab>,
    arrange_ui: workspace::arrange_ui::ArrangeUi,
    workspace_layout: ShelfLayout,
    workspace_notice: Option<String>,
    settings_layout: SettingsLayout,
    settings_popup: Option<workspace::SettingsPopup>,
    event_log: pipewireao_gui::event_log::EventLog,
    fits_inspection: pipewireao_gui::fits_inspection::FitsInspectionPanel,
    inspection_actions: Vec<pipewireao_gui::fits_inspection::InspectionAction>,
    graph_panel: GraphPanel,
    rtc_panel: RtcPanel,
    rtc_graph_controls_panel: RtcGraphControlsPanel,
    panel_preview: bool,
    show_source_control_tooltips: bool,
    direct_engineering_access: bool,
    science: bool,
}

impl PipeWireAoApp {
    fn new() -> Self {
        let mut app = Self {
            client_model: ClientModel::default(),
            rtc_model: RtcModel::default(),
            session_binding: None,
            views: Vec::new(),
            view_groups: Vec::new(),
            view_group_ids: BTreeMap::new(),
            tiles_workspace: None,
            navigation: Navigation::default(),
            arrange_ui: workspace::arrange_ui::ArrangeUi::default(),
            workspace_layout: ShelfLayout::new(220.0),
            workspace_notice: None,
            settings_layout: SettingsLayout::default(),
            settings_popup: None,
            event_log: Default::default(),
            fits_inspection: pipewireao_gui::fits_inspection::FitsInspectionPanel::default(),
            inspection_actions: Vec::new(),
            graph_panel: GraphPanel::default(),
            rtc_panel: RtcPanel::default(),
            rtc_graph_controls_panel: RtcGraphControlsPanel::default(),
            panel_preview: true,
            show_source_control_tooltips: true,
            direct_engineering_access: false,
            science: false,
        };
        assert!(
            app.client_model
                .reduce_event(graph_fixture::event())
                .is_empty()
        );
        app.configure(false);
        app
    }

    fn configure(&mut self, science: bool) {
        self.panel_preview = true;
        let text = if science {
            include_str!("../../../config/science-camera.example.yaml")
        } else {
            include_str!("../../../config/operator-views.example.yaml")
        };
        let document = parse_and_validate(text, ConfigLimits::DEFAULT)
            .expect("maintained review configuration");
        self.arrange_ui.set_presets(document.layout_presets());
        self.view_groups = document.groups().to_vec();
        self.view_group_ids = document
            .views()
            .iter()
            .filter_map(|view| {
                view.group()
                    .map(|group| (view.id().to_owned(), group.to_owned()))
            })
            .collect();
        self.graph_panel.set_colormaps(document.colormaps());
        self.views = ViewPanel::from_document(&document);
        self.fits_inspection
            .set_colormaps(document.colormaps().clone());
        workspace::configure_preview_panels(&mut self.views, true);
        self.tiles_workspace = Some(tiles::TileWorkspace::with_visibility(
            &self.panel_choices(),
            &self.views,
            |tab| !matches!(tab, PanelTab::RtcTransaction | PanelTab::RequestHistory),
        ));
        self.navigation = Navigation::default();
        self.workspace_notice = None;
        if let Some(target) = self.active_settings_target() {
            self.navigation.select(target);
        }
        // Target-neutral inspection fixture; no browser filesystem or RTC I/O.
        let dataset = pipewireao_gui::fits_inspection::InspectionDataset {
            index: 0,
            name: "Matrix".into(),
            shape: vec![3, 2, 2],
            units: Some("fixture units".into()),
            source_type: "F64".into(),
            attributes: Default::default(),
            header: vec![
                "OBJECT  = 'Cube fixture'".into(),
                "HISTORY created for display testing".into(),
            ],
        };
        self.fits_inspection
            .set_datasets("inspection-fixture.fits".into(), vec![dataset.clone()]);
        self.fits_inspection.begin_loading(0);
        self.fits_inspection
            .adopt_array(
                pipewireao_gui::fits_inspection::InspectionArray::new(
                    dataset,
                    vec![
                        -3.0,
                        -1.0,
                        0.0,
                        1.0,
                        3.0,
                        f64::NAN,
                        -6.0,
                        -2.0,
                        0.0,
                        2.0,
                        6.0,
                        f64::INFINITY,
                    ],
                )
                .expect("bounded inspection fixture"),
            )
            .expect("fixture HDU");
        self.science = science;
    }

    fn panel_choices(&self) -> Vec<(PanelTab, String)> {
        workspace::panel_choices(&self.views)
    }

    fn process_intents(&mut self, intents: Vec<ClientIntent>) {
        assert!(
            intents.is_empty(),
            "browser review must never emit native intents"
        );
    }

    fn native_shape_session_matches(&self) -> bool {
        false
    }

    fn graph_session_matches(&self) -> bool {
        false // Browser fixtures never verify or attach a native RTC session.
    }

    fn process_rtc_actions(&mut self, actions: Vec<pipewireao_gui::view_panel::RtcPanelAction>) {
        assert!(
            actions.is_empty(),
            "browser review must never emit RTC actions"
        );
    }

    fn show_dock_area(&mut self, ui: &mut egui::Ui) {
        let mut intents = Vec::new();
        let mut rtc_actions = Vec::new();
        let rtc_snapshot = self.rtc_model.snapshot();
        workspace::show_dock(
            ui,
            self.tiles_workspace.as_mut().expect("tiles workspace"),
            &mut self.navigation,
            &mut self.settings_popup,
            panel_routing::PanelRenderer {
                event_log: &self.event_log,
                fits_inspection: &mut self.fits_inspection,
                inspection_actions: &mut self.inspection_actions,
                graph_panel: &mut self.graph_panel,
                views: &mut self.views,
                snapshot: self.client_model.snapshot(),
                intents: &mut intents,
                show_source_control_tooltips: true,
                direct_engineering_access: false,
                panel_preview: self.panel_preview,
                rtc_panel: &mut self.rtc_panel,
                rtc_graph_controls_panel: &mut self.rtc_graph_controls_panel,
                rtc_snapshot: &rtc_snapshot,
                session_matches: false,
                graph_session_matches: false,
                rtc_graphs: &[],
                rtc_actions: &mut rtc_actions,
            },
        );
        assert!(
            intents.is_empty() && rtc_actions.is_empty(),
            "fixture cannot request transport"
        );
    }
}

impl eframe::App for PipeWireAoApp {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        self.event_log
            .observe_messages(self.workspace_notice.as_deref(), [None, None]);
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Browser review · Fixture graph · no live PipeWire");
                if ui
                    .button(if self.science {
                        "AO example"
                    } else {
                        "Science example"
                    })
                    .clicked()
                {
                    self.configure(!self.science);
                }
                if ui.button("Graph fixture").clicked() {
                    self.panel_preview = false;
                }
                let mut dark = ui.visuals().dark_mode;
                if ui.checkbox(&mut dark, "Dark theme").changed() {
                    ui.ctx().set_theme(if dark {
                        egui::ThemePreference::Dark
                    } else {
                        egui::ThemePreference::Light
                    });
                }
            });
            ui.separator();
            if !self.workspace_layout.is_open() {
                self.navigation.reconcile(&self.navigation_groups());
            }
            let mut workspace_layout = std::mem::take(&mut self.workspace_layout);
            workspace_layout.show_shelf(
                ui,
                egui::vec2(1100.0, 650.0),
                ShelfOptions {
                    id: ui.scope_id().with("workspace-areas"),
                    content_id: Some(ui.scope_id()),
                    shelf_content_id: Some(
                        ui.scope_id()
                            .with(egui::Id::unique("workspace-navigation"))
                            .with("child"),
                    ),
                    name: "workspace",
                    side: ShelfSide::Leading,
                    orientation: ShelfOrientation::Vertical,
                    extent_range: 160.0..=360.0,
                    minimum_content_extent: 200.0,
                },
                |area, ui| match area {
                    ShelfArea::Shelf => self.show_panel_navigation(ui),
                    ShelfArea::Content => {
                        let mut layout = std::mem::take(&mut self.settings_layout);
                        layout.show(ui, egui::vec2(1100.0, 650.0), |area, ui| match area {
                            PanelArea::Display => self.show_dock_area(ui),
                            PanelArea::Settings => self.show_active_panel_settings(ui),
                        });
                        self.settings_layout = layout;
                    }
                },
            );
            self.workspace_layout = workspace_layout;
            self.show_arrange_layout(ui.ctx());
            self.show_panel_settings_popup(ui.ctx());
            if let Some(tiles) = &mut self.tiles_workspace {
                tiles.finish_frame();
            }
        });
        // Test-only read-only paint evidence: coordinates are actual rendered glyph
        // bounds. Playwright still uses real pointer/keyboard events on the canvas.
        // No test hook changes panel state or substitutes for rendered output.
        let texts = ui.ctx().graphics(|graphics| {
            let mut copy = graphics.clone();
            copy.drain(&[], &Default::default())
                .into_iter()
                .filter_map(|entry| {
                    if let egui::epaint::Shape::Text(text) = entry.shape {
                        let rect = text.galley.rect.translate(text.pos.to_vec2());
                        entry.clip_rect.intersects(rect).then(|| serde_json::json!({
                        "text": text.galley.job.text, "x": rect.center().x, "y": rect.center().y,
                        "left": rect.left(), "right": rect.right(),
                        "top": rect.top(), "bottom": rect.bottom(),
                        "clip_left": entry.clip_rect.left(), "clip_right": entry.clip_rect.right(),
                        "clip_top": entry.clip_rect.top(), "clip_bottom": entry.clip_rect.bottom(),
                    }))
                    } else {
                        None
                    }
                })
                .take(2000)
                .collect::<Vec<_>>()
        });
        let document = web_sys::window().unwrap().document().unwrap();
        if let Some(evidence) = document.get_element_by_id("paint-evidence") {
            evidence.set_text_content(Some(&serde_json::to_string(&texts).unwrap()));
        }
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    wasm_bindgen_futures::spawn_local(async {
        let document = web_sys::window().unwrap().document().unwrap();
        let evidence = document.create_element("script").unwrap();
        evidence.set_id("paint-evidence");
        evidence.set_attribute("type", "application/json").unwrap();
        document.body().unwrap().append_child(&evidence).unwrap();
        let canvas = document
            .get_element_by_id("review")
            .unwrap()
            .dyn_into()
            .unwrap();
        eframe::WebRunner::new()
            .start(
                canvas,
                eframe::WebOptions::default(),
                Box::new(|cc| {
                    cc.egui_ctx.set_theme(egui::ThemePreference::Dark);
                    Ok(Box::new(PipeWireAoApp::new()))
                }),
            )
            .await
            .expect("browser renderer");
    });
}

fn main() {}
