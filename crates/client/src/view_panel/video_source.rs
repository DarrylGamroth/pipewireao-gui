//! `Video/Source` selection, display, and generic advertised controls.

use super::{
    PanelContent, PixelPanelContext, VideoSourcePanel,
    layout::{PanelArea, show_panel_content, show_settings_grid},
    request_observation_intent, resolve_source_match, stop_observation_intent,
};
use crate::settings_search::Section;
use crate::{
    array_display::{ArrayDisplay, ScalarFrame},
    client::{
        ClientIntent, ClientSnapshot, NodeIdentity, NodeSnapshot, ObservationKind,
        SourceMatchCriteria, ViewBinding,
    },
    operator_view::{ScalarColormap, SourceBinding},
    property_editor::PropertyEditor,
};

#[derive(Clone, Copy)]
pub(super) struct VideoSourcePanelOptions {
    pub(super) preserve_square_pixels: bool,
    pub(super) show_tooltips: bool,
    pub(super) direct_engineering_access: bool,
    pub(super) content: PanelContent,
}

impl VideoSourcePanel {
    pub(super) fn new(binding: SourceBinding, colormap: ScalarColormap) -> Self {
        Self {
            overlay: None,
            binding,
            source_match_criteria: None,
            selected_source: None,
            controls_match_criteria: None,
            control_source: None,
            display: ArrayDisplay::new(colormap),
            property_editor: PropertyEditor::default(),
            error: None,
        }
    }

    pub(super) fn update_observation(&mut self, snapshot: &ClientSnapshot, view_id: &str) {
        self.update(snapshot);
        if let Some(overlay) = &mut self.overlay {
            let declared = snapshot
                .resolve_video_source(&self.binding)
                .and_then(|node| node.identity);
            overlay.update(
                snapshot,
                view_id,
                self.selected_source
                    .filter(|source| Some(*source) == declared),
            );
        }
    }

    pub(super) fn request_observations(&self, view_id: &str, intents: &mut Vec<ClientIntent>) {
        intents.push(match self.selected_source {
            Some(source) => request_observation_intent(
                view_id,
                ViewBinding::Source,
                ObservationKind::Video,
                source,
            ),
            None => stop_observation_intent(view_id, ViewBinding::Source, ObservationKind::Video),
        });
        if let Some(overlay) = &self.overlay {
            overlay.request_observations(view_id, intents);
        }
    }

    pub(super) fn hide_observations(
        &mut self,
        view_id: &str,
        preview: bool,
        intents: &mut Vec<ClientIntent>,
    ) {
        self.display.invalidate_source_frame();
        if !preview {
            if let Some(overlay) = &mut self.overlay {
                overlay.hide(view_id, intents);
            }
            intents.push(stop_observation_intent(
                view_id,
                ViewBinding::Source,
                ObservationKind::Video,
            ));
        }
    }

    fn bind_selected_source(&mut self, source: Option<NodeIdentity>, reset_presentation: bool) {
        if source != self.selected_source {
            self.selected_source = source;
            if reset_presentation {
                self.display.reset_for_source_change();
            } else {
                self.display.invalidate_source_frame();
            }
            self.bind_control_source(None);
            self.error = None;
        }
    }

    pub(super) fn select_source(
        &mut self,
        source: Option<NodeIdentity>,
        snapshot: &ClientSnapshot,
    ) {
        let selection = source.and_then(|source| {
            snapshot
                .nodes
                .iter()
                .find(|node| node.identity == Some(source) && node.is_video_source())
                .map(SourceMatchCriteria::from_node)
        });
        if selection != self.source_match_criteria || source != self.selected_source {
            self.source_match_criteria = selection;
            self.controls_match_criteria = None;
            self.bind_selected_source(source, true);
        }
    }

    fn bind_control_source(&mut self, source: Option<NodeIdentity>) {
        if source != self.control_source {
            self.control_source = source;
            self.property_editor.clear();
        }
    }

    fn select_control_source(&mut self, source: Option<NodeIdentity>, snapshot: &ClientSnapshot) {
        self.controls_match_criteria = source.and_then(|source| {
            snapshot
                .nodes
                .iter()
                .find(|node| node.identity == Some(source) && node.has_controls)
                .map(SourceMatchCriteria::from_node)
        });
        self.bind_control_source(source);
    }

    pub(super) fn update(&mut self, snapshot: &ClientSnapshot) {
        if self.selected_source.is_some_and(|selected| {
            !snapshot
                .nodes
                .iter()
                .any(|node| node.identity == Some(selected) && node.is_video_source())
        }) {
            self.bind_selected_source(None, false);
        }
        if self.selected_source.is_none() {
            let preferred = self.source_match_criteria.as_ref().map_or_else(
                || snapshot.resolve_video_source(&self.binding),
                |selection| {
                    resolve_source_match(snapshot, selection, NodeSnapshot::is_video_source)
                },
            );
            if let Some(preferred) = preferred {
                self.bind_selected_source(preferred.identity, false);
            }
        }
        if self.control_source.is_some_and(|selected| {
            !snapshot
                .nodes
                .iter()
                .any(|node| node.identity == Some(selected) && node.has_controls)
        }) {
            self.bind_control_source(None);
        }
        if self.control_source.is_none() {
            let selected = self.controls_match_criteria.as_ref().map_or_else(
                || {
                    self.selected(snapshot)
                        .and_then(|selected| snapshot.control_source_for(selected.identity?))
                },
                |selection| resolve_source_match(snapshot, selection, |node| node.has_controls),
            );
            if let Some(selected) = selected {
                self.bind_control_source(selected.identity);
            }
        }
    }

    fn selected<'a>(&self, snapshot: &'a ClientSnapshot) -> Option<&'a NodeSnapshot> {
        self.selected_source.and_then(|source| {
            snapshot
                .nodes
                .iter()
                .find(|node| node.identity == Some(source))
        })
    }

    fn selected_control_source<'a>(
        &self,
        snapshot: &'a ClientSnapshot,
    ) -> Option<&'a NodeSnapshot> {
        self.control_source.and_then(|source| {
            snapshot
                .nodes
                .iter()
                .find(|node| node.identity == Some(source) && node.has_controls)
        })
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        view_id: &str,
        snapshot: &ClientSnapshot,
        options: VideoSourcePanelOptions,
        intents: &mut Vec<ClientIntent>,
        context: PixelPanelContext<'_>,
    ) {
        let preview_frame_available = self
            .overlay
            .as_deref()
            .is_some_and(|overlay| overlay.frame(false).is_some());
        let sources = snapshot
            .nodes
            .iter()
            .filter(|node| node.is_video_source() && node.identity.is_some())
            .collect::<Vec<_>>();
        let mut selected = self.selected_source;
        let selected_text = self.selected(snapshot).map(|node| node.name.as_str());
        let source_choices = sources
            .into_iter()
            .filter_map(|node| {
                let source = node.identity?;
                let label = if node.device_api.is_empty() {
                    node.name.clone()
                } else {
                    format!("{} · {}", node.name, node.device_api)
                };
                Some((source, label))
            })
            .collect::<Vec<_>>();
        let control_choices = snapshot
            .nodes
            .iter()
            .filter_map(|node| {
                node.has_controls
                    .then_some((node.identity?, node.name.clone()))
            })
            .collect::<Vec<_>>();

        let native_frame = self
            .selected_source
            .and_then(|source| snapshot.video_frame(source));
        let mut control = self.control_source;
        show_panel_content(
            ui,
            egui::vec2(640.0, 480.0),
            options.content,
            context.panel_id,
            |area, ui| match area {
                PanelArea::Display => {
                    let preview_frame = self
                        .overlay
                        .as_deref()
                        .and_then(|overlay| overlay.frame(false));
                    let frame =
                        preview_frame.or(native_frame.map(|frame| frame as &dyn ScalarFrame));
                    if let Some(frame) = frame {
                        self.error = context
                            .show_display(
                                ui,
                                &mut self.display,
                                self.overlay.as_deref(),
                                frame,
                                options.preserve_square_pixels,
                            )
                            .err();
                    } else {
                        let status = if self.selected_source.is_some() {
                            super::AWAITING_DATA
                        } else {
                            super::DATA_UNAVAILABLE
                        };
                        self.display.show_waiting(ui, status);
                    }
                }
                PanelArea::Settings => {
                    egui::ScrollArea::vertical()
                        .id_salt(("video-source-settings-scroll", view_id))
                        .show(ui, |ui| {
                            if !preview_frame_available {
                                Section::new("Source")
                                    .keywords("Video source Controls source Select a Video/Source")
                                    .matching_child(crate::settings_search::matches_any(
                                        ui,
                                        source_choices
                                            .iter()
                                            .chain(&control_choices)
                                            .map(|(_, label)| label.as_str()),
                                    ))
                                    .id_salt(("video-source-settings", view_id))
                                    .default_open(true)
                                    .show(ui, |ui| {
                                        show_settings_grid(ui, "video-source-grid", |ui| {
                                            ui.label("Video source");
                                            egui::ComboBox::from_id_salt((
                                                "video-source-selection",
                                                view_id,
                                            ))
                                            .truncate()
                                            .selected_text(
                                                selected_text.unwrap_or("Select a Video/Source"),
                                            )
                                            .show_ui(
                                                ui,
                                                |ui| {
                                                    for (source, label) in &source_choices {
                                                        ui.selectable_value(
                                                            &mut selected,
                                                            Some(*source),
                                                            label,
                                                        );
                                                    }
                                                },
                                            );
                                            ui.end_row();
                                            if !control_choices.is_empty() {
                                                let control_text = self
                                                    .selected_control_source(snapshot)
                                                    .map_or("Select a controls source", |node| {
                                                        node.name.as_str()
                                                    });
                                                ui.label("Controls source");
                                                egui::ComboBox::from_id_salt((
                                                    "controls-source-selection",
                                                    view_id,
                                                ))
                                                .truncate()
                                                .selected_text(control_text)
                                                .show_ui(ui, |ui| {
                                                    for (source, label) in &control_choices {
                                                        ui.selectable_value(
                                                            &mut control,
                                                            Some(*source),
                                                            label,
                                                        );
                                                    }
                                                });
                                                ui.end_row();
                                            }
                                        });
                                    });
                            }
                            if let Some(overlay) = self.overlay.as_deref_mut() {
                                overlay.show_settings(ui, snapshot, view_id);
                            }
                            let frame = self
                                .overlay
                                .as_deref()
                                .and_then(|overlay| overlay.frame(false))
                                .or(native_frame.map(|frame| frame as &dyn ScalarFrame));
                            self.display.show_display_settings(ui, frame);
                            let matching_measurement = self
                                .overlay
                                .as_deref()
                                .is_some_and(|overlay| overlay.matches_measurements(ui));
                            self.display
                                .show_measurements(ui, matching_measurement, |ui| {
                                    if let Some(overlay) = self.overlay.as_deref_mut() {
                                        overlay.show_measurement_settings(ui);
                                    }
                                });
                            let frame = self
                                .overlay
                                .as_deref()
                                .and_then(|overlay| overlay.frame(false))
                                .or(native_frame.map(|frame| frame as &dyn ScalarFrame));
                            self.display.show_export_settings(ui, frame);
                            self.display.show_metadata(ui, frame, None);
                            if !preview_frame_available {
                                self.property_editor.show(
                                    ui,
                                    view_id,
                                    self.control_source
                                        .and_then(|source| snapshot.controls_for(source)),
                                    options.show_tooltips,
                                    options.direct_engineering_access,
                                    intents,
                                );
                                if control != self.control_source {
                                    self.select_control_source(control, snapshot);
                                }
                            }
                            context.details.show(ui);
                        });
                }
            },
        );
        if selected != self.selected_source {
            self.select_source(selected, snapshot);
            self.update(snapshot);
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }
}
