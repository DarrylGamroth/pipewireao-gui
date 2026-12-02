use crate::PipeWireAoApp;
use eframe::egui;

impl PipeWireAoApp {
    pub(super) fn show_workspace_status(&self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if self.panel_preview {
                ui.colored_label(ui.visuals().warn_fg_color, "Renderer study · disconnected");
            } else if self.direct_engineering_access {
                ui.colored_label(ui.visuals().warn_fg_color, "direct PipeWire controls");
            }
            if !self.panel_preview {
                self.show_connection_status(ui);
            }
            ui.separator();
            let source = std::path::Path::new(&self.config_source)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(&self.config_source);
            ui.weak(format!("Views: {source}"))
                .on_hover_text(&self.config_source);
        });
        let errors = [
            self.config_error.as_deref(),
            self.connection_error.as_deref(),
            self.client_model.snapshot().diagnostic.as_deref(),
        ];
        let messages = self
            .workspace_notice
            .as_deref()
            .into_iter()
            .chain(errors.into_iter().flatten())
            .collect::<Vec<_>>();
        let details = messages.join("\n\n");
        let summary = messages
            .iter()
            .map(|message| message.replace(['\r', '\n'], " "))
            .collect::<Vec<_>>()
            .join(" · ");
        let color = if errors.into_iter().any(|error| error.is_some()) {
            ui.visuals().error_fg_color
        } else {
            ui.visuals().text_color()
        };
        // Match the browser status row: reserve its height even when empty,
        // and retain every simultaneous notice in the full hover text.
        ui.allocate_ui(
            egui::vec2(
                ui.available_width(),
                ui.text_style_height(&egui::TextStyle::Body),
            ),
            |ui| {
                ui.add(egui::Label::new(egui::RichText::new(summary).color(color)).truncate())
                    .on_hover_text(details);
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
    fn long_notices_are_one_line_with_every_full_message_available_on_hover() {
        let context = egui::Context::default();
        context.all_styles_mut(|style| style.interaction.tooltip_delay = 0.0);
        let mut app = PipeWireAoApp::new(crate::tests::example_config(), None, false);
        app.workspace_notice = Some("Restore notice".into());
        app.config_error = Some("Configuration error\nwith its second line".into());
        app.connection_error = Some("Connection error with full endpoint detail".into());
        set_diagnostic(
            &mut app,
            Some("ndarray panel requires a fixed native ndarray format".into()),
            1,
        );
        let expected = [
            app.workspace_notice.as_deref().unwrap(),
            app.config_error.as_deref().unwrap(),
            app.connection_error.as_deref().unwrap(),
            app.client_model.snapshot().diagnostic.as_deref().unwrap(),
        ]
        .join("\n\n");
        let (origin, output) = render(&context, &app, 240.0, 0.0, vec![]);
        let text = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text().starts_with("Restore notice") => {
                    Some(text)
                }
                _ => None,
            })
            .expect("notice summary");
        assert_eq!(text.galley.rows.len(), 1);
        assert!(text.galley.elided, "long summary was not truncated");
        assert!(text.galley.size().x <= 240.0);
        let hover = text.pos + text.galley.rect.center().to_vec2();
        let mut output = output;
        for tick in 1..5 {
            let (hover_origin, next) = render(
                &context,
                &app,
                240.0,
                tick as f64,
                vec![egui::Event::PointerMoved(hover)],
            );
            assert_eq!(hover_origin, origin);
            output = next;
        }
        assert!(
            output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == expected)
            }),
            "tooltip omitted simultaneous notices or their original line breaks"
        );
    }
}
