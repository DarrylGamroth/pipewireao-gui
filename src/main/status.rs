use crate::PipeWireAoApp;
use eframe::egui;

impl PipeWireAoApp {
    pub(super) fn update_event_log(&mut self) {
        self.event_log
            .observe_pipewire(self.client_model.snapshot());
        self.event_log.observe_rtc(
            self.rtc_model.snapshot_ref(),
            self.rtc_selected_session.as_ref(),
        );
        self.event_log.observe_messages(
            self.workspace_notice.as_deref(),
            [
                self.config_error.as_deref(),
                self.connection_error.as_deref(),
            ],
        );
    }

    pub(super) fn apply_rtc_event(&mut self, event: pipewireao_gui::rtc::RtcEvent) {
        self.event_log.apply_rtc(
            &mut self.rtc_model,
            event,
            self.rtc_selected_session.as_ref(),
        );
    }

    pub(super) fn show_workspace_status(&self, ui: &mut egui::Ui) {
        pipewireao_gui::workstation_menu::show_status_bar(ui, |ui| {
            if self.panel_preview {
                ui.colored_label(ui.visuals().warn_fg_color, "Renderer study · disconnected");
            } else {
                self.show_connection_status(ui);
            }
            ui.separator();
            ui.weak("Views");
            let source = std::path::Path::new(&self.config_source)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(&self.config_source);
            ui.add(egui::Label::new(source).truncate())
                .on_hover_text(&self.config_source);
            if self.direct_engineering_access {
                ui.colored_label(ui.visuals().warn_fg_color, "Direct PipeWire controls");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::{PanelTab, PipeWireAoApp, test_ui::HeadlessContext as _};
    use eframe::egui;
    use pipewireao_gui::client::{AdapterEvent, ConnectionGeneration, GraphSnapshot};

    fn set_diagnostic(app: &mut PipeWireAoApp, diagnostic: Option<String>, revision: u64) {
        app.client_model.reduce_event(AdapterEvent::Graph {
            generation: ConnectionGeneration(1),
            revision,
            snapshot: GraphSnapshot {
                diagnostic,
                ..Default::default()
            },
        });
    }

    fn render(
        context: &egui::Context,
        app: &PipeWireAoApp,
        width: f32,
        time: f64,
    ) -> (egui::Pos2, egui::FullOutput) {
        let mut workspace_origin = egui::Pos2::ZERO;
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 600.0),
                )),
                time: Some(time),
                ..Default::default()
            },
            |ui| {
                app.show_workspace_status(ui);
                ui.separator();
                workspace_origin = ui.next_widget_position();
                ui.label("Workspace origin");
            },
        );
        (workspace_origin, output)
    }

    fn click(position: egui::Pos2) -> Vec<egui::Event> {
        let button = |pressed| egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![
            egui::Event::PointerMoved(position),
            button(true),
            button(false),
        ]
    }

    #[test]
    fn transient_notices_never_move_the_workspace_at_wide_or_narrow_widths() {
        for width in [1000.0, 240.0, 80.0] {
            let context = egui::Context::default();
            let mut app = PipeWireAoApp::new(crate::tests::example_config(), None, false);
            let (origin, _) = render(&context, &app, width, 0.0);
            assert!(origin.y < 80.0, "status row displaced workspace at {width}");
            for (index, message) in [
                "ndarray panel requires a fixed native ndarray format".to_owned(),
                "A very long diagnostic with details\nsecond line\r\nthird line ".repeat(100),
            ]
            .into_iter()
            .enumerate()
            {
                set_diagnostic(&mut app, Some(message), index as u64 + 1);
                let (with_error, _) = render(&context, &app, width, 1.0);
                assert_eq!(
                    with_error, origin,
                    "diagnostic changed workspace at {width}"
                );
            }
            app.workspace_notice = Some("Restored compatible display preferences".into());
            app.config_error = Some("Configuration error".into());
            app.connection_error = Some("Connection error".into());
            let (with_all, _) = render(&context, &app, width, 2.0);
            assert_eq!(with_all, origin, "concurrent notices changed workspace");
            app.workspace_notice = None;
            app.config_error = None;
            app.connection_error = None;
            set_diagnostic(&mut app, None, 3);
            let (cleared, _) = render(&context, &app, width, 3.0);
            assert_eq!(cleared, origin, "clearing notices changed workspace");
            assert!(app.adapter.is_none() && app.rtc_session.active.is_none());
        }
    }

    #[test]
    fn workspace_opens_a_docked_log_and_retains_cleared_errors() {
        let context = egui::Context::default();
        pipewireao_gui::export::set_available(&context);
        let mut app = PipeWireAoApp::new(crate::tests::example_config(), None, false);
        app.workspace_notice = Some("Restore notice".into());
        app.config_error = Some("Configuration error\nwith its second line".into());
        app.connection_error = Some("Connection error with full endpoint detail".into());
        set_diagnostic(
            &mut app,
            Some("ndarray panel requires a fixed native ndarray format".into()),
            1,
        );
        app.update_event_log();
        let (_, output) = render(&context, &app, 1000.0, 0.0);
        let expected = [
            "Restore notice",
            "Configuration error\nwith its second line",
            "Connection error with full endpoint detail",
            "ndarray panel requires a fixed native ndarray format",
        ];
        assert!(!output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text().starts_with("Messages"))
        }));
        for message in expected {
            assert!(!output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == message)
            }));
        }
        app.config_error = None;
        app.connection_error = None;
        set_diagnostic(&mut app, None, 2);
        app.update_event_log();
        assert!(!app.panel_visible(&PanelTab::EventLog));
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 720.0),
            )),
            time: Some(2.0),
            ..Default::default()
        };
        let navigation = context.run_test_ui(input.clone(), |ui| app.show_panel_navigation(ui));
        let event_log = navigation
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Event log" => {
                    let center = text.pos + text.galley.rect.center().to_vec2();
                    assert!(
                        shape.clip_rect.contains(center),
                        "Event log row at {center:?} must be inside the Workspace clip {:?}",
                        shape.clip_rect
                    );
                    Some(center)
                }
                _ => None,
            })
            .expect("event log in the workspace tree");
        let _ = context.run_test_ui(
            egui::RawInput {
                events: click(event_log),
                time: Some(3.0),
                ..input.clone()
            },
            |ui| app.show_panel_navigation(ui),
        );
        assert!(app.panel_visible(&PanelTab::EventLog));
        assert_eq!(
            app.tiles_workspace.as_ref().unwrap().selected_target(),
            Some(PanelTab::EventLog)
        );
        let output = context.run_test_ui(
            egui::RawInput {
                time: Some(4.0),
                ..input.clone()
            },
            |ui| app.show_dock_area(ui),
        );
        for message in expected {
            assert!(
                output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == message)
                }),
                "event log omitted {message}"
            );
        }
        let export = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Export log…" => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .expect("export button");
        let _ = context.run_test_ui(
            egui::RawInput {
                events: click(export),
                time: Some(5.0),
                ..input
            },
            |ui| app.show_dock_area(ui),
        );
        let text = pipewireao_gui::export::take_event_log(&context).expect("queued log");
        assert!(text.contains(r"ERROR [GUI] Configuration error\nwith its second line"));
    }
}
