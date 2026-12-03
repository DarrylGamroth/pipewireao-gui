use crate::PipeWireAoApp;
use eframe::egui;

impl PipeWireAoApp {
    pub(super) fn show_workspace_status(&self, ui: &mut egui::Ui) {
        let errors = [
            self.config_error.as_deref(),
            self.connection_error.as_deref(),
            self.client_model.snapshot().diagnostic.as_deref(),
        ];
        pipewireao_gui::workstation_menu::show_status_bar(
            ui,
            self.workspace_notice.as_deref(),
            errors,
            |ui| {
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
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::{PipeWireAoApp, test_ui::HeadlessContext as _};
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
        events: Vec<egui::Event>,
    ) -> (egui::Pos2, egui::FullOutput) {
        let mut workspace_origin = egui::Pos2::ZERO;
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 600.0),
                )),
                time: Some(time),
                events,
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

    #[test]
    fn transient_notices_never_move_the_workspace_at_wide_or_narrow_widths() {
        for width in [1000.0, 240.0, 80.0] {
            let context = egui::Context::default();
            let mut app = PipeWireAoApp::new(crate::tests::example_config(), None, false);
            let (origin, _) = render(&context, &app, width, 0.0, vec![]);
            assert!(origin.y < 80.0, "status row displaced workspace at {width}");
            for (index, message) in [
                "ndarray panel requires a fixed native ndarray format".to_owned(),
                "A very long diagnostic with details\nsecond line\r\nthird line ".repeat(100),
            ]
            .into_iter()
            .enumerate()
            {
                set_diagnostic(&mut app, Some(message), index as u64 + 1);
                let (with_error, _) = render(&context, &app, width, 1.0, vec![]);
                assert_eq!(
                    with_error, origin,
                    "diagnostic changed workspace at {width}"
                );
            }
            app.workspace_notice = Some("Restored compatible display preferences".into());
            app.config_error = Some("Configuration error".into());
            app.connection_error = Some("Connection error".into());
            let (with_all, _) = render(&context, &app, width, 2.0, vec![]);
            assert_eq!(with_all, origin, "concurrent notices changed workspace");
            app.workspace_notice = None;
            app.config_error = None;
            app.connection_error = None;
            set_diagnostic(&mut app, None, 3);
            let (cleared, _) = render(&context, &app, width, 3.0, vec![]);
            assert_eq!(cleared, origin, "clearing notices changed workspace");
            assert!(app.adapter.is_none() && app.rtc_adapter.is_none());
        }
    }

    #[test]
    fn messages_are_readable_without_displacing_the_workspace() {
        let context = egui::Context::default();
        let mut app = PipeWireAoApp::new(crate::tests::example_config(), None, false);
        app.workspace_notice = Some("Restore notice".into());
        app.config_error = Some("Configuration error\nwith its second line".into());
        app.connection_error = Some("Connection error with full endpoint detail".into());
        set_diagnostic(
            &mut app,
            Some("ndarray panel requires a fixed native ndarray format".into()),
            1,
        );
        let (origin, output) = render(&context, &app, 360.0, 0.0, vec![]);
        let expected = [
            app.workspace_notice.as_deref().unwrap(),
            app.config_error.as_deref().unwrap(),
            app.connection_error.as_deref().unwrap(),
            app.client_model.snapshot().diagnostic.as_deref().unwrap(),
        ];
        let position = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Messages (4)" => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .expect("messages button");
        for message in expected {
            assert!(!output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == message)
            }));
        }
        let (with_popup, _) = render(
            &context,
            &app,
            360.0,
            1.0,
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert_eq!(with_popup, origin);
        let (with_popup, output) = render(&context, &app, 360.0, 2.0, vec![]);
        assert_eq!(with_popup, origin);
        for message in expected {
            assert!(
                output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == message)
                }),
                "popup omitted {message}"
            );
        }
    }
}
