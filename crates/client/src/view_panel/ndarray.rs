//! Owned ndarray source selection and named-plane scalar display.

use std::convert::Infallible;

use serde::{Deserialize, Serialize};

use super::{
    NdArrayPanel, PanelContent, PixelPanelContext,
    layout::{PanelArea, settings_value, show_panel_content, show_settings_grid},
    request_observation_intent, resolve_source_match, stop_observation_intent,
    wfs_overlay::WfsOverlay,
};
use crate::settings_search::Section;
use crate::{
    array_display::{ArrayDisplay, ArrayPresentation, NdArrayPlane, ScalarFrame},
    client::{
        ClientIntent, ClientSnapshot, NdArraySelection, NodeIdentity, NodeSnapshot, ObservationId,
        ObservationKind, PortObservation, SourceMatchCriteria, ViewBinding,
    },
    operator_view::{ScalarColormap, SourceBinding},
    panel::{Panel, PanelPresentation},
};

pub(super) struct NdArrayInput<'a> {
    pub view_id: &'a str,
    pub snapshot: &'a ClientSnapshot,
    pub preserve_square_elements: bool,
    pub context: PixelPanelContext<'a>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct NdArrayPresentation {
    pub configured_source: SourceBinding,
    pub selected_source: Option<SourceMatchCriteria>,
    pub configured_plane_name: Option<String>,
    pub expected_schema: Option<String>,
    pub plane_name: Option<String>,
    pub show_pixel_outline: bool,
    pub display: ArrayPresentation,
}

/// Cold metadata cache bound to the graph and exact observed native format.
pub(super) struct PlaneCatalogKey {
    graph_revision: u64,
    source: NodeIdentity,
    schema: String,
    shape: Vec<u32>,
    rank: u32,
    dimensions: [u32; 2],
    element_type: crate::client::NdArrayElementType,
    layout: crate::client::NdArrayLayout,
}

impl PlaneCatalogKey {
    fn new(snapshot: &ClientSnapshot, frame: &crate::client::NdArrayFrameSnapshot) -> Self {
        Self {
            graph_revision: snapshot.graph_revision,
            source: frame.source,
            schema: frame.schema.clone(),
            shape: frame.native_shape.clone(),
            rank: frame.native_rank,
            dimensions: [frame.rows, frame.columns],
            element_type: frame.element_type,
            layout: frame.layout,
        }
    }

    fn matches(
        &self,
        snapshot: &ClientSnapshot,
        frame: &crate::client::NdArrayFrameSnapshot,
    ) -> bool {
        snapshot.connection_status == crate::client::ConnectionStatus::Connected
            && snapshot.connection_generation == Some(frame.source.connection_generation)
            && self.graph_revision == snapshot.graph_revision
            && self.source == frame.source
            && self.schema == frame.schema
            && self.shape == frame.native_shape
            && self.rank == frame.native_rank
            && self.dimensions == [frame.rows, frame.columns]
            && self.element_type == frame.element_type
            && self.layout == frame.layout
    }
}

impl NdArrayPanel {
    pub(super) fn new(
        binding: SourceBinding,
        colormap: ScalarColormap,
        plane_name: Option<String>,
        expected_schema: Option<String>,
    ) -> Self {
        Self {
            focal_plane: None,
            metadata_indicator: None,
            indicator_source: None,
            pixel_outline: None,
            show_pixel_outline: false,
            overlay: None,
            binding,
            port_observation: None,
            configured_source_locked: false,
            configured_detector: Default::default(),
            source_match_criteria: None,
            selected_source: None,
            configured_plane_name: plane_name.clone(),
            expected_schema,
            plane_name,
            plane_catalog: None,
            plane_catalog_key: None,
            plane_catalog_error: None,
            display: ArrayDisplay::new(colormap),
            error: None,
            last_displayed_sample: None,
        }
    }

    pub(super) fn update_observation(&mut self, snapshot: &ClientSnapshot, view_id: &str) {
        self.update(snapshot);
        if let Some(overlay) = &mut self.focal_plane {
            overlay.update(snapshot, self.selected_source);
        }
        self.indicator_source = self.metadata_indicator.as_ref().and_then(|indicator| {
            let configured_source = snapshot.resolve_ndarray_source(&self.binding)?.identity?;
            if self.selected_source != Some(configured_source) {
                return None;
            }
            snapshot.resolve_ndarray_source(&indicator.source)?.identity
        });
        if let Some(overlay) = &mut self.overlay {
            let declared = snapshot
                .resolve_ndarray_source(&self.binding)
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
        let selection = NdArraySelection::from_binding(&self.binding);
        intents.push(match self.selected_source {
            Some(source) if !selection.is_raw() && self.overlay.is_none() => {
                ClientIntent::RequestSelectedObservation {
                    observation: ObservationId::new(view_id, ViewBinding::Source),
                    source,
                    selection,
                    port: self.port_observation.clone().map(Box::new),
                }
            }
            Some(_) if self.port_observation.is_some() => ClientIntent::RequestPortObservation {
                observation: ObservationId::new(view_id, ViewBinding::Source),
                port: Box::new(
                    self.port_observation
                        .as_ref()
                        .expect("pinned observation")
                        .clone(),
                ),
            },
            Some(source) => request_observation_intent(
                view_id,
                ViewBinding::Source,
                ObservationKind::NdArray,
                source,
            ),
            None => stop_observation_intent(view_id, ViewBinding::Source, ObservationKind::NdArray),
        });
        if let Some(overlay) = &self.focal_plane {
            overlay.request(view_id, intents, true);
        }
        if self.metadata_indicator.is_some() {
            intents.push(self.indicator_source.map_or_else(
                || {
                    stop_observation_intent(
                        view_id,
                        ViewBinding::Indicator,
                        ObservationKind::NdArray,
                    )
                },
                |source| {
                    request_observation_intent(
                        view_id,
                        ViewBinding::Indicator,
                        ObservationKind::NdArray,
                        source,
                    )
                },
            ));
        }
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
        self.last_displayed_sample = None;
        if !preview {
            if let Some(overlay) = &self.focal_plane {
                overlay.request(view_id, intents, false);
            }
            if self.metadata_indicator.is_some() {
                intents.push(stop_observation_intent(
                    view_id,
                    ViewBinding::Indicator,
                    ObservationKind::NdArray,
                ));
            }
            if let Some(overlay) = &mut self.overlay {
                overlay.hide(view_id, intents);
            }
            intents.push(stop_observation_intent(
                view_id,
                ViewBinding::Source,
                ObservationKind::NdArray,
            ));
        }
    }

    fn indicator_value<'a>(
        indicator: &'a crate::operator_view::NdArrayMetadataIndicator,
        source: Option<NodeIdentity>,
        snapshot: &ClientSnapshot,
        image: Option<&crate::client::NdArrayFrameSnapshot>,
    ) -> Option<&'a str> {
        let image = image?;
        let acquisition = image.acquisition?;
        let fact = snapshot.ndarray_frame(source?)?;
        if snapshot.connection_status != crate::client::ConnectionStatus::Connected
            || snapshot.connection_generation != Some(image.source.connection_generation)
            || fact.source.connection_generation != image.source.connection_generation
            || fact.schema != indicator.expected_schema
            || fact.acquisition != Some(acquisition)
            || image.header.is_none_or(|header| header.corrupted)
            || fact.header.is_none_or(|header| header.corrupted)
        {
            return None;
        }
        match super::time_series::binary_indicator_value(fact, fact.validate().ok()?).ok()? {
            0 => Some(&indicator.zero),
            1 => Some(&indicator.one),
            _ => None,
        }
    }

    pub(super) fn set_overlay(&mut self, overlay: WfsOverlay) {
        self.configured_source_locked =
            overlay.spec().has_native_layout() || overlay.spec().instrument().is_some();
        self.overlay = Some(Box::new(overlay));
    }

    pub(super) fn set_port_observation(
        &mut self,
        port: PortObservation,
        snapshot: &ClientSnapshot,
        declares_overlay: bool,
    ) -> bool {
        if declares_overlay || self.configured_source_locked || !port.is_current(snapshot) {
            return false;
        }
        self.port_observation = Some(port);
        self.update(snapshot);
        true
    }

    fn bind_selected_source(&mut self, source: Option<NodeIdentity>, reset_presentation: bool) {
        if source != self.selected_source {
            self.selected_source = source;
            self.plane_catalog_key = None;
            self.plane_catalog_error = None;
            if self.plane_catalog.take().is_some() {
                self.display.reset_for_source_change();
            }
            if reset_presentation {
                self.display.reset_for_source_change();
            } else {
                self.display.invalidate_source_frame();
            }
            self.error = None;
            self.last_displayed_sample = None;
        }
    }

    fn update_detector_scale(&mut self, snapshot: Option<&ClientSnapshot>) {
        let fallback = if self.port_observation.is_none()
            && (self.configured_source_locked || self.source_match_criteria.is_none())
        {
            self.configured_detector
        } else {
            Default::default()
        };
        let published =
            snapshot.and_then(|snapshot| snapshot.detector_max_adu(self.selected_source?));
        self.display.set_detector(fallback.with_source(published));
    }

    fn select_source(&mut self, source: Option<NodeIdentity>, snapshot: &ClientSnapshot) {
        if self.configured_source_locked || self.port_observation.is_some() {
            self.update(snapshot);
            return;
        }
        let selection = source.and_then(|source| {
            snapshot
                .nodes
                .iter()
                .find(|node| node.identity == Some(source) && node.is_ndarray_source())
                .map(SourceMatchCriteria::from_node)
        });
        if selection != self.source_match_criteria || source != self.selected_source {
            self.source_match_criteria = selection;
            self.bind_selected_source(source, true);
            self.update_detector_scale(Some(snapshot));
        }
    }

    pub(super) fn update(&mut self, snapshot: &ClientSnapshot) {
        self.update_binding(snapshot);
        self.update_detector_scale(Some(snapshot));
    }

    fn update_binding(&mut self, snapshot: &ClientSnapshot) {
        if let Some(port) = &self.port_observation {
            let source = port.is_current(snapshot).then_some(port.source);
            self.source_match_criteria = None;
            self.bind_selected_source(source, false);
            return;
        }
        if self.configured_source_locked {
            // A registered layout belongs to its exact configured detector.
            // Discard persisted source overrides before observations or rendering.
            self.source_match_criteria = None;
            let source = snapshot
                .resolve_ndarray_source(&self.binding)
                .and_then(|node| node.identity);
            self.bind_selected_source(source, false);
            return;
        }
        if self.selected_source.is_some_and(|selected| {
            !snapshot
                .nodes
                .iter()
                .any(|node| node.identity == Some(selected) && node.is_ndarray_source())
        }) {
            self.bind_selected_source(None, false);
        }
        if self.selected_source.is_none() {
            let preferred = self.source_match_criteria.as_ref().map_or_else(
                || snapshot.resolve_ndarray_source(&self.binding),
                |selection| {
                    resolve_source_match(snapshot, selection, NodeSnapshot::is_ndarray_source)
                },
            );
            if let Some(preferred) = preferred {
                self.bind_selected_source(preferred.identity, false);
            }
        }
    }

    fn select_plane(&mut self, name: Option<String>) {
        if self.plane_name != name {
            self.plane_name = name;
            self.display.reset_for_source_change();
            self.last_displayed_sample = None;
            self.error = None;
        }
    }

    fn resolve_plane(
        &mut self,
        snapshot: &ClientSnapshot,
    ) -> Result<Option<crate::client::ChannelDescription>, String> {
        let Some(name) = self.plane_name.as_deref() else {
            return Ok(None);
        };
        let Some(source) = self.selected_source else {
            return Ok(None);
        };
        let Some(frame) = snapshot.ndarray_frame(source) else {
            return Ok(None);
        };
        if !self
            .plane_catalog_key
            .as_ref()
            .is_some_and(|key| key.matches(snapshot, frame))
        {
            let catalog = if self.expected_schema.as_deref() != Some(frame.schema.as_str()) {
                Err("named plane source differs from its expected schema".into())
            } else {
                snapshot.ndarray_planes(source)
            };
            let admitted = catalog.as_ref().ok().and_then(|catalog| catalog.as_ref());
            if self.plane_catalog.as_ref() != admitted {
                if self.plane_catalog.is_some() {
                    self.display.reset_for_source_change();
                    self.last_displayed_sample = None;
                }
                self.plane_catalog = admitted.cloned();
            }
            self.plane_catalog_error = match catalog {
                Ok(Some(_)) => None,
                Ok(None) => Some("source has no named plane descriptions".into()),
                Err(error) => Some(error),
            };
            self.plane_catalog_key = Some(PlaneCatalogKey::new(snapshot, frame));
        }
        if let Some(error) = &self.plane_catalog_error {
            return Err(error.clone());
        }
        self.plane_catalog
            .as_ref()
            .and_then(|catalog| catalog.planes.iter().find(|plane| plane.name == name))
            .cloned()
            .map(Some)
            .ok_or_else(|| format!("source does not declare plane {name:?}"))
    }

    fn selected<'a>(&self, snapshot: &'a ClientSnapshot) -> Option<&'a NodeSnapshot> {
        self.selected_source.and_then(|source| {
            snapshot
                .nodes
                .iter()
                .find(|node| node.identity == Some(source))
        })
    }
}

impl PanelPresentation for NdArrayPanel {
    type Presentation = NdArrayPresentation;

    fn presentation(&self) -> Self::Presentation {
        NdArrayPresentation {
            configured_source: self.binding.clone(),
            selected_source: self.source_match_criteria.clone(),
            configured_plane_name: self.configured_plane_name.clone(),
            expected_schema: self.expected_schema.clone(),
            plane_name: self.plane_name.clone(),
            show_pixel_outline: self.show_pixel_outline,
            display: self.display.presentation(),
        }
    }

    fn restore_presentation(&mut self, saved: &Self::Presentation) -> bool {
        if saved.configured_source != self.binding
            || saved.configured_plane_name != self.configured_plane_name
            || saved.expected_schema != self.expected_schema
            || saved.plane_name.is_some() != self.configured_plane_name.is_some()
        {
            return false;
        }
        self.source_match_criteria = saved
            .selected_source
            .clone()
            .filter(SourceMatchCriteria::is_ndarray_source);
        self.selected_source = None;
        self.plane_name = saved.plane_name.clone();
        self.show_pixel_outline = saved.show_pixel_outline && self.pixel_outline.is_some();
        self.plane_catalog = None;
        self.plane_catalog_key = None;
        self.plane_catalog_error = None;
        self.error = None;
        self.update_detector_scale(None);
        self.display.restore_presentation(&saved.display);
        true
    }
}

impl Panel for NdArrayPanel {
    type Input<'a> = NdArrayInput<'a>;
    type Action = Infallible;

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        input: Self::Input<'_>,
        content: PanelContent,
    ) -> Vec<Self::Action> {
        let NdArrayInput {
            view_id,
            snapshot,
            preserve_square_elements,
            context,
        } = input;
        if self.configured_source_locked || self.port_observation.is_some() {
            self.update(snapshot);
        }
        let preview_frame_available = self
            .overlay
            .as_deref()
            .is_some_and(|overlay| overlay.frame(true).is_some());
        let choices = snapshot
            .nodes
            .iter()
            .filter_map(|node| {
                (node.is_ndarray_source()).then_some((node.identity?, node.name.clone()))
            })
            .collect::<Vec<_>>();
        let mut selected = self.selected_source;
        let mut plane_name = self.plane_name.clone();
        let plane_resolution = self.resolve_plane(snapshot);
        let selected_plane = plane_resolution
            .as_ref()
            .ok()
            .and_then(|plane| plane.as_ref());
        let mut plane_error = plane_resolution.as_ref().err().cloned();
        let group_mode = self.overlay.is_some() && snapshot.uses_ndarray_observation_group(view_id);
        let admitted_group_frame = snapshot
            .ndarray_observation_group(view_id)
            .and_then(|group| self.overlay.as_deref()?.admitted_group_frame(group));
        // A missing coherent group makes its dynamic products unavailable, but
        // does not invalidate the independently owned detector pixels. The
        // overlay clears its product caches at this boundary, so raw pixels
        // cannot acquire measurements from a previous group or acquisition.
        let latest_native_frame =
            if group_mode && snapshot.ndarray_observation_group(view_id).is_some() {
                admitted_group_frame
                    .as_deref()
                    .filter(|frame| Some(frame.source) == self.selected_source)
                    .or_else(|| {
                        self.overlay
                            .as_deref()
                            .filter(|overlay| overlay.has_native_pyramid_flux())
                            .and_then(|_| {
                                self.selected_source.and_then(|source| {
                                    snapshot.ndarray_frame_for_binding(source, &self.binding)
                                })
                            })
                    })
            } else {
                self.selected_source
                    .and_then(|source| snapshot.ndarray_frame_for_binding(source, &self.binding))
            };
        let retained_frame = latest_native_frame
            .filter(|_| !group_mode)
            .and_then(|frame| {
                self.overlay
                    .as_deref()?
                    .retained_native_frame(frame, web_time::Instant::now())
            });
        let native_frame = retained_frame.as_deref().or(latest_native_frame);
        let projected = native_frame
            .zip(selected_plane)
            .map(|(frame, plane)| NdArrayPlane::new(frame, plane.index, plane.units.as_deref()))
            .transpose();
        if let Err(error) = &projected {
            plane_error = Some(error.clone());
        }
        let projected = projected.ok().flatten();
        let scalar_native_frame = if self.configured_plane_name.is_some() {
            projected.as_ref().map(|frame| frame as &dyn ScalarFrame)
        } else {
            native_frame.map(|frame| frame as &dyn ScalarFrame)
        };
        self.error = plane_error.clone();
        show_panel_content(
            ui,
            egui::vec2(640.0, 480.0),
            content,
            context.panel_id,
            |area, ui| match area {
                _ if self.focal_plane.as_ref().is_some_and(|o| o.analysis) => {
                    if let Some(overlay) = &self.focal_plane {
                        match area {
                            PanelArea::Display => overlay.show_table(ui, snapshot, native_frame),
                            PanelArea::Settings => {
                                ui.label(&self.binding.node_name);
                                ui.weak("Coordinates and RMS widths in detector pixels");
                            }
                        }
                    }
                }
                PanelArea::Display => {
                    self.last_displayed_sample = None;
                    let preview_frame = self
                        .overlay
                        .as_deref()
                        .and_then(|overlay| overlay.frame(true));
                    let frame = preview_frame.or(scalar_native_frame);
                    if let Some(frame) = frame {
                        self.last_displayed_sample =
                            frame.node_identity().zip(frame.sample_header());
                        match context.show_display(
                            ui,
                            &mut self.display,
                            self.overlay.as_deref(),
                            frame,
                            preserve_square_elements,
                        ) {
                            Ok(image) => {
                                if let (Some(overlay), Some(image)) = (&self.focal_plane, &image) {
                                    overlay.paint(
                                        ui,
                                        image,
                                        self.display.spot_layers,
                                        snapshot,
                                        native_frame,
                                    );
                                }
                                if self.show_pixel_outline
                                    && self.source_match_criteria.is_none()
                                    && let (Some(image), Some(outline)) =
                                        (image, &self.pixel_outline)
                                {
                                    paint_pixel_outline(ui, &image, outline);
                                }
                            }
                            Err(error) => self.error = Some(error),
                        }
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
                        .id_salt(("ndarray-settings", view_id))
                        .show(ui, |ui| {
                            if !preview_frame_available {
                                Section::new("Source")
                                    .keywords("Ndarray source Select a source Detector Observation Plane Native shape Units")
                                    .matching_child(crate::settings_search::matches_any(ui, choices.iter().map(|(_, label)| label.as_str()))
                                        || self.plane_catalog.as_ref().is_some_and(|catalog| crate::settings_search::matches_any(ui, catalog.planes.iter().map(|plane| plane.title.as_str()))))
                                    .id_salt(("ndarray-source-settings", view_id))
                                    .default_open(true)
                                    .show(ui, |ui| {
                                        show_settings_grid(ui, "ndarray-source-grid", |ui| {
                                            ui.label(if self.configured_source_locked {
                                                "Detector"
                                            } else {
                                                "Ndarray source"
                                            });
                                            if self.configured_source_locked
                                                || self.port_observation.is_some()
                                            {
                                                settings_value(
                                                    ui,
                                                    self.selected(snapshot).map_or(
                                                        self.binding.node_name.as_str(),
                                                        |node| node.name.as_str(),
                                                    ),
                                                );
                                            } else {
                                                egui::ComboBox::from_id_salt((
                                                    "ndarray-source",
                                                    view_id,
                                                ))
                                                .truncate()
                                                .selected_text(
                                                    self.selected(snapshot)
                                                        .map_or("Select a source", |node| {
                                                            node.name.as_str()
                                                        }),
                                                )
                                                .show_ui(ui, |ui| {
                                                    for (source, label) in &choices {
                                                        ui.selectable_value(
                                                            &mut selected,
                                                            Some(*source),
                                                            label,
                                                        );
                                                    }
                                                });
                                            }
                                            ui.end_row();
                                        });
                                        if self.configured_plane_name.is_some() {
                                            show_settings_grid(ui, "ndarray-plane-grid", |ui| {
                                                ui.label("Plane");
                                                egui::ComboBox::from_id_salt((
                                                    "ndarray-plane",
                                                    view_id,
                                                ))
                                                .selected_text(selected_plane.map_or_else(
                                                    || {
                                                        plane_name
                                                            .as_deref()
                                                            .unwrap_or("Unavailable")
                                                    },
                                                    |plane| plane.title.as_str(),
                                                ))
                                                .show_ui(ui, |ui| {
                                                    if let Some(catalog) = &self.plane_catalog {
                                                        for plane in &catalog.planes {
                                                            ui.selectable_value(
                                                                &mut plane_name,
                                                                Some(plane.name.clone()),
                                                                &plane.title,
                                                            );
                                                        }
                                                    }
                                                });
                                                ui.end_row();
                                                if let Some(frame) = native_frame {
                                                    ui.label("Native shape");
                                                    settings_value(
                                                        ui,
                                                        &format!("{:?}", frame.native_shape),
                                                    );
                                                    ui.end_row();
                                                }
                                                ui.label("Units");
                                                settings_value(
                                                    ui,
                                                    selected_plane
                                                        .and_then(|plane| plane.units.as_deref())
                                                        .map(crate::units::display_units)
                                                        .map(crate::units::compact_units)
                                                        .unwrap_or("Unknown"),
                                                );
                                                ui.end_row();
                                            });
                                        }
                                    });
                            }
                            if let Some(overlay) = self.overlay.as_deref_mut() {
                                overlay.show_settings(ui, snapshot, view_id);
                            }
                            if let Some(overlay) = &self.focal_plane {
                                overlay.settings(ui, &mut self.display.spot_layers, snapshot, native_frame);
                            }
                            if let Some(outline) = &self.pixel_outline {
                                Section::new("Overlay")
                                    .keywords(&outline.label)
                                    .show(ui, |ui| {
                                        ui.add_enabled(
                                            self.source_match_criteria.is_none(),
                                            egui::Checkbox::new(&mut self.show_pixel_outline, &outline.label)
                                        );
                                    });
                            }
                            let frame = self.overlay
                                .as_deref()
                                .and_then(|overlay| overlay.frame(true))
                                .or(scalar_native_frame);
                            self.display.show_display_settings(ui, frame);
                            let matching_measurement = self.overlay.as_deref()
                                .is_some_and(|overlay| overlay.matches_measurements(ui));
                            self.display.show_measurements(ui, matching_measurement, |ui| {
                                if let Some(overlay) = self.overlay.as_deref_mut() {
                                    overlay.show_measurement_settings(ui);
                                }
                            });
                            let frame = self.overlay
                                .as_deref()
                                .and_then(|overlay| overlay.frame(true))
                                .or(scalar_native_frame);
                            self.display.show_histogram_settings(ui, frame);
                            self.display.show_export_settings(ui, frame);
                            let metadata_row = self.metadata_indicator.as_ref().map(|indicator| {
                                (indicator.label.as_str(), Self::indicator_value(indicator, self.indicator_source, snapshot, native_frame).unwrap_or("—"))
                            });
                            self.display.show_metadata(ui, frame, metadata_row);
                            context.details.show(ui);
                        });
                }
            },
        );
        self.select_plane(plane_name);
        if selected != self.selected_source {
            self.select_source(selected, snapshot);
            self.update(snapshot);
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        Vec::new()
    }

    fn show_help(&self, ui: &mut egui::Ui) {
        self.display.show_controls_help(ui);
    }
}

fn paint_pixel_outline(
    ui: &egui::Ui,
    image: &crate::array_display::DisplayedImage,
    outline: &crate::operator_view::PixelOutline,
) {
    if outline.dimensions != image.dimensions {
        return;
    }
    let [width, height] = outline.dimensions;
    let transform =
        egui::emath::RectTransform::from_to(image.viewport.uv_rect(), image.response.rect);
    let points: Vec<_> = outline
        .vertices
        .iter()
        .map(|&[x, y]| {
            transform.transform_pos(egui::pos2(
                x as f32 / width as f32,
                y as f32 / height as f32,
            ))
        })
        .collect();
    let painter = ui.painter().with_clip_rect(image.response.rect);
    painter.add(egui::Shape::closed_line(
        points.clone(),
        (3.0, egui::Color32::BLACK),
    ));
    painter.add(egui::Shape::closed_line(
        points,
        (1.5, egui::Color32::WHITE),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{
        ConnectionGeneration, NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout, SampleBytes,
    };
    use crate::test_ui::HeadlessContext as _;
    use crate::view_panel::{ViewPanel, ViewPanelOptions, ViewPresentation};

    fn views() -> Vec<ViewPanel> {
        let document = crate::operator_view::parse_and_validate(
            r#"
schema_version: 11
overlay:
- id: "registered"
  kind: "shack_hartmann_wavefront_sensor"
  native_layout:
    expected_schema: "shared-detector/1"
    detector_shape: [4, 4]
    subaperture_shape: [2, 2]
    subaperture_origins: [[0, 0]]
view:
- id: "wfs"
  kind: "ndarray"
  title: "WFS"
  overlay: "registered"
  source:
    node_name: "detector-a"
    media_name: "pixels"
- id: "generic"
  kind: "ndarray"
  title: "Array"
  source:
    node_name: "detector-a"
    media_name: "pixels"
"#,
            crate::operator_view::ConfigLimits {
                max_views: std::num::NonZeroUsize::new(16).unwrap(),
                max_identifier_bytes: std::num::NonZeroUsize::new(96).unwrap(),
                max_title_bytes: std::num::NonZeroUsize::new(160).unwrap(),
            },
        )
        .unwrap();
        ViewPanel::from_document(&document)
    }

    fn snapshot() -> ClientSnapshot {
        let mut snapshot = ClientSnapshot::default();
        for (id, name) in [(1, "detector-a"), (2, "detector-b")] {
            let source = NodeIdentity::new(ConnectionGeneration(1), id);
            snapshot.nodes.push(NodeSnapshot {
                identity: Some(source),
                name: name.into(),
                media_name: "pixels".into(),
                media_class: "Data/Source".into(),
                ..Default::default()
            });
            snapshot.ndarray_frames.insert(
                source,
                NdArrayFrameSnapshot {
                    metadata_records: Vec::new(),
                    trigger_classification: None,
                    optical_classification: None,
                    acquisition: None,
                    source,
                    sample_revision: 1,
                    header: None,
                    native_shape: vec![4, 4],
                    native_rank: 2,
                    rows: 4,
                    columns: 4,
                    element_type: NdArrayElementType::U16Le,
                    layout: NdArrayLayout::RowMajor,
                    schema: "shared-detector/1".into(),
                    bytes: std::sync::Arc::new(SampleBytes::new(vec![0; 32])),
                },
            );
        }
        snapshot
    }

    #[test]
    fn metadata_indicator_requires_the_displayed_acquisition_and_stops_when_hidden() {
        use crate::client::{ConnectionStatus, SampleAcquisition, SampleHeader};
        use crate::operator_view::NdArrayMetadataIndicator;

        let mut view = views().remove(1);
        let details = view.details();
        let panel = view.ndarray_mut();
        let mut snapshot = snapshot();
        let generation = ConnectionGeneration(1);
        let source = NodeIdentity::new(generation, 1);
        let fact_source = NodeIdentity::new(generation, 2);
        panel.metadata_indicator = Some(Box::new(NdArrayMetadataIndicator {
            source: SourceBinding {
                node_name: "detector-b".into(),
                media_name: "pixels".into(),
                optical_classification: None,
                trigger_state: None,
            },
            expected_schema: "binary-flag/1".into(),
            label: "Pair status".into(),
            zero: "Priming".into(),
            one: "Complete".into(),
        }));
        snapshot.connection_status = ConnectionStatus::Connected;
        snapshot.connection_generation = Some(generation);
        let acquisition = SampleAcquisition {
            domain: [7; 16],
            generation: u64::MAX - 1,
            sequence: u64::MAX,
        };
        let header = SampleHeader {
            sequence: 12,
            flags: 0,
            offset: 0,
            timestamp_nanoseconds: Some(1),
            discontinuity: false,
            corrupted: false,
        };
        let image = snapshot.ndarray_frames.get_mut(&source).unwrap();
        image.acquisition = Some(acquisition);
        image.header = Some(header);

        let fact = snapshot.ndarray_frames.get_mut(&fact_source).unwrap();
        fact.acquisition = Some(acquisition);
        fact.header = Some(SampleHeader {
            sequence: 3,
            ..header
        });
        fact.native_shape = vec![1];
        fact.native_rank = 1;
        fact.rows = 1;
        fact.columns = 1;
        fact.element_type = NdArrayElementType::U8;
        fact.schema = "binary-flag/1".into();
        fact.bytes = std::sync::Arc::new(SampleBytes::new(vec![1]));
        panel.update_observation(&snapshot, "generic");

        let value = |snapshot: &ClientSnapshot| {
            NdArrayPanel::indicator_value(
                panel.metadata_indicator.as_deref().unwrap(),
                panel.indicator_source,
                snapshot,
                snapshot.ndarray_frame(source),
            )
        };
        assert_eq!(value(&snapshot), Some("Complete"));
        snapshot.ndarray_frames.get_mut(&fact_source).unwrap().bytes =
            std::sync::Arc::new(SampleBytes::new(vec![0]));
        assert_eq!(value(&snapshot), Some("Priming"));
        snapshot.ndarray_frames.get_mut(&fact_source).unwrap().bytes =
            std::sync::Arc::new(SampleBytes::new(vec![2]));
        assert_eq!(value(&snapshot), None);
        let fact = snapshot.ndarray_frames.get_mut(&fact_source).unwrap();
        fact.bytes = std::sync::Arc::new(SampleBytes::new(vec![1]));
        fact.acquisition = Some(SampleAcquisition {
            sequence: u64::MAX - 1,
            ..acquisition
        });
        assert_eq!(value(&snapshot), None);
        snapshot
            .ndarray_frames
            .get_mut(&fact_source)
            .unwrap()
            .acquisition = Some(acquisition);
        snapshot.connection_status = ConnectionStatus::Disconnected;
        assert_eq!(value(&snapshot), None);

        snapshot.connection_status = ConnectionStatus::Connected;
        let context = egui::Context::default();
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 500.0),
                )),
                ..Default::default()
            },
            |ui| {
                let search = ui.make_persistent_id(("settings-search", "paired-image"));
                ui.data_mut(|data| data.insert_temp(search, "pair status".to_owned()));
                crate::settings_search::show(ui, "paired-image", |ui| {
                    crate::panel::show_read_only(
                        panel,
                        ui,
                        NdArrayInput {
                            view_id: "generic",
                            snapshot: &snapshot,
                            preserve_square_elements: true,
                            context: PixelPanelContext {
                                panel_id: egui::Id::unique("pair-metadata"),
                                details: &details,
                            },
                        },
                        PanelContent::Settings,
                    );
                });
            },
        );
        let label = position(&output, "Pair status").unwrap();
        let status = position(&output, "Complete").unwrap();
        assert!(status.x > label.x && (status.y - label.y).abs() < 2.0);
        assert!(position(&output, "Stale").is_none());

        let mut intents = Vec::new();
        panel.request_observations("generic", &mut intents);
        let observation = ObservationId::new("generic", ViewBinding::Indicator);
        assert!(
            intents
                .iter()
                .any(|intent| matches!(intent, ClientIntent::RequestObservation {
            observation: id, kind: ObservationKind::NdArray, source,
        } if id == &observation && *source == fact_source))
        );
        intents.clear();
        panel.hide_observations("generic", false, &mut intents);
        assert!(
            intents
                .iter()
                .any(|intent| matches!(intent, ClientIntent::StopObservation {
            observation: id, kind: ObservationKind::NdArray,
        } if id == &observation))
        );
    }

    fn position(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            _ => None,
        })
    }

    #[test]
    fn detector_range_follows_the_bound_camera_for_registered_and_generic_images() {
        use crate::array_display::DetectorScale;
        let mut snapshot = snapshot();
        snapshot.connection_generation = Some(ConnectionGeneration(1));
        snapshot.connection_status = crate::client::ConnectionStatus::Connected;
        let max = std::num::NonZeroU16::new(4095).unwrap();
        for mut view in views() {
            let panel = view.ndarray_mut();
            let props = std::collections::BTreeMap::from([(
                "pipewireao.detector.max-adu".into(),
                "4095".into(),
            )]);
            snapshot.nodes[0].info_properties = props.into();
            panel.update(&snapshot);
            assert_eq!(panel.display.detector, DetectorScale::Published(max));
            snapshot.nodes[0].info_properties = Default::default();
            panel.update(&snapshot);
            assert_eq!(panel.display.detector, panel.configured_detector);
        }
    }

    #[test]
    fn compiled_panel_renders_each_content_mode_and_help() {
        let mut view = views().remove(1);
        let details = view.details();
        let panel = view.ndarray_mut();
        let snapshot = ClientSnapshot::default();
        let context = egui::Context::default();
        for content in [
            PanelContent::Display,
            PanelContent::Settings,
            PanelContent::Combined,
        ] {
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1100.0, 900.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    crate::panel::show_read_only(
                        panel,
                        ui,
                        NdArrayInput {
                            view_id: "generic",
                            snapshot: &snapshot,
                            preserve_square_elements: true,
                            context: PixelPanelContext {
                                panel_id: egui::Id::unique("interface-array"),
                                details: &details,
                            },
                        },
                        content,
                    );
                },
            );
            assert_eq!(
                position(&output, "Source").is_some(),
                content != PanelContent::Display
            );
            assert_eq!(
                position(&output, "Data unavailable").is_some(),
                content != PanelContent::Settings
            );
        }
        let output = context.run_test_ui(Default::default(), |ui| Panel::show_help(panel, ui));
        assert!(position(&output, "Zoom").is_some());
    }

    #[test]
    fn typed_presentation_round_trip_is_independent_and_checks_source_before_mutation() {
        let mut view = views().remove(1);
        let panel = view.ndarray_mut();
        let snapshot = snapshot();
        panel.select_source(snapshot.nodes[1].identity, &snapshot);
        let mut saved = panel.presentation();
        saved.display.colormap = ScalarColormap::Grayscale;
        assert!(PanelPresentation::restore_presentation(panel, &saved));
        let encoded = serde_json::to_string(&panel.presentation()).unwrap();
        let decoded: <NdArrayPanel as PanelPresentation>::Presentation =
            serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, saved);

        let mut second =
            NdArrayPanel::new(panel.binding.clone(), ScalarColormap::Viridis, None, None);
        assert!(second.restore_presentation(&decoded));
        let before = second.presentation();
        saved.configured_source.node_name = "another-detector".into();
        saved.display.colormap = ScalarColormap::Viridis;
        second.selected_source = snapshot.nodes[0].identity;
        second.error = Some("retained error".into());
        assert!(!second.restore_presentation(&saved));
        assert_eq!(second.presentation(), before);
        assert_eq!(second.selected_source, snapshot.nodes[0].identity);
        assert_eq!(second.error.as_deref(), Some("retained error"));
        assert_eq!(panel.presentation(), decoded);
    }

    #[test]
    fn typed_restore_filters_media_class_and_clears_runtime_identity() {
        let mut view = views().remove(1);
        let panel = view.ndarray_mut();
        let snapshot = snapshot();
        panel.select_source(snapshot.nodes[1].identity, &snapshot);
        let mut saved = panel.presentation();
        saved.selected_source.as_mut().unwrap().media_class = "Video/Source".into();
        panel.error = Some("old error".into());
        assert!(panel.restore_presentation(&saved));
        assert_eq!(panel.source_match_criteria, None);
        assert_eq!(panel.selected_source, None);
        assert_eq!(panel.error, None);
        assert_eq!(panel.display.presentation(), saved.display);
    }

    fn settings(
        context: &egui::Context,
        panel: &mut ViewPanel,
        snapshot: &ClientSnapshot,
        click: Option<egui::Pos2>,
    ) -> egui::FullOutput {
        let mut events = Vec::new();
        if let Some(pos) = click {
            events.push(egui::Event::PointerMoved(pos));
            events.extend([true, false].map(|pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }));
        }
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 1200.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                panel.show_content(
                    ui,
                    snapshot,
                    ViewPanelOptions {
                        show_tooltips: true,
                        direct_engineering_access: false,
                        content: PanelContent::Settings,
                    },
                    &mut Vec::new(),
                )
            },
        )
    }

    #[test]
    fn registered_shwfs_source_is_read_only_while_same_schema_generic_array_is_selectable() {
        let snapshot = snapshot();
        for mut panel in views() {
            let registered = panel.id() == "wfs";
            assert_eq!(panel.ndarray().configured_source_locked, registered);
            panel.update(&snapshot);
            let context = egui::Context::default();
            context.global_style_mut(|style| style.animation_time = 0.0);
            settings(&context, &mut panel, &snapshot, None);
            let output = settings(&context, &mut panel, &snapshot, None);
            for layer in [
                "Subapertures",
                "Slope vectors",
                "Subaperture flux",
                "Validity",
            ] {
                assert_eq!(position(&output, layer).is_some(), registered);
            }
            let selected = position(&output, "detector-a").unwrap();
            settings(&context, &mut panel, &snapshot, Some(selected));
            let output = settings(&context, &mut panel, &snapshot, None);
            if registered {
                assert!(position(&output, "detector-b").is_none());
            } else {
                let alternative = position(&output, "detector-b").expect("generic source choice");
                settings(&context, &mut panel, &snapshot, Some(alternative));
                assert_eq!(panel.ndarray().selected_source, snapshot.nodes[1].identity);
            }
        }
    }

    #[test]
    fn registered_shwfs_discards_restored_override_and_never_falls_back_to_another_detector() {
        let mut panel = views().remove(0);
        let mut snapshot = snapshot();
        let mut saved = panel.presentation().unwrap();
        let ViewPresentation::NdArray {
            selected_source, ..
        } = &mut saved
        else {
            unreachable!()
        };
        *selected_source = Some(SourceMatchCriteria::from_node(&snapshot.nodes[1]));
        assert!(panel.restore_presentation(&saved));
        panel.update(&snapshot);
        assert_eq!(panel.ndarray().selected_source, snapshot.nodes[0].identity);
        assert!(panel.ndarray().source_match_criteria.is_none());
        panel
            .ndarray_mut()
            .select_source(snapshot.nodes[1].identity, &snapshot);
        assert_eq!(panel.ndarray().selected_source, snapshot.nodes[0].identity);
        snapshot.nodes.remove(0);
        panel.update(&snapshot);
        assert!(panel.ndarray().selected_source.is_none());
        let mut intents = Vec::new();
        panel.request_observations(&mut intents);
        assert!(intents.iter().any(|intent| matches!(intent,
            crate::client::ClientIntent::StopObservation { observation, .. }
            if observation.binding == crate::client::ViewBinding::Source
        )));
        assert!(intents.iter().all(|intent| !matches!(intent,
            crate::client::ClientIntent::RequestObservation { source, .. }
            if Some(*source) == snapshot.nodes[0].identity
        )));
    }

    fn named_plane_fixture() -> (NdArrayPanel, ClientSnapshot) {
        use crate::client::{
            ConnectionStatus, NDARRAY_CHANNELS_PROPERTY, PortDirection, PortSnapshot,
        };
        let source = NodeIdentity::with_object_serial(ConnectionGeneration(1), 10, Some(100));
        let catalog = serde_json::json!({"version":2,"outputs":[{
        "port":"pupil", "schema":"test/planes/1", "element_type":18,
        "layout":1,"shape":[2,2,3],"planes":[
            {"name":"first","index":0,"title":"First owner plane","units":"m"},
            {"name":"second","index":1,"title":"Second owner plane","units":null}
        ]}]});
        let mut snapshot = ClientSnapshot {
            connection_generation: Some(ConnectionGeneration(1)),
            connection_status: ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                identity: Some(source),
                name: "pupil-source".into(),
                media_class: "Stream/Output/Application".into(),
                media_name: "pupil".into(),
                info_properties: std::sync::Arc::new(std::collections::BTreeMap::from([(
                    NDARRAY_CHANNELS_PROPERTY.into(),
                    catalog.to_string(),
                )])),
                ..Default::default()
            }],
            ports: vec![PortSnapshot {
                id: 20,
                node_id: 10,
                name: "pupil".into(),
                direction: PortDirection::Output,
                object_serial: Some(200),
            }],
            ..Default::default()
        };
        snapshot.ndarray_frames.insert(
            source,
            NdArrayFrameSnapshot {
                metadata_records: Vec::new(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                source,
                sample_revision: 1,
                header: None,
                native_shape: vec![2, 2, 3],
                native_rank: 3,
                rows: 2,
                columns: 3,
                element_type: NdArrayElementType::F32Le,
                layout: NdArrayLayout::RowMajor,
                schema: "test/planes/1".into(),
                bytes: std::sync::Arc::new(SampleBytes::new(
                    [1f32, 2., 3., 4., 5., 6., 101., 102., 103., 104., 105., 106.]
                        .into_iter()
                        .flat_map(f32::to_le_bytes)
                        .collect(),
                )),
            },
        );
        let mut panel = NdArrayPanel::new(
            SourceBinding {
                optical_classification: None,
                trigger_state: None,
                node_name: "pupil-source".into(),
                media_name: "pupil".into(),
            },
            ScalarColormap::Viridis,
            Some("first".into()),
            Some("test/planes/1".into()),
        );
        panel.update(&snapshot);
        (panel, snapshot)
    }

    fn draw_named_plane(
        panel: &mut NdArrayPanel,
        snapshot: &ClientSnapshot,
        context: &egui::Context,
    ) -> (egui::FullOutput, bool) {
        let selected = panel.resolve_plane(snapshot).unwrap().unwrap();
        let frame = snapshot
            .ndarray_frame(panel.selected_source.unwrap())
            .unwrap();
        let plane = NdArrayPlane::new(frame, selected.index, selected.units.as_deref()).unwrap();
        let mut output = context.run_ui(Default::default(), |ui| {
            panel.display.show(ui, &plane, true).unwrap();
        });
        let texture_updated = !output.textures_delta.set.is_empty();
        output.textures_delta.clear();
        (output, texture_updated)
    }

    #[test]
    fn named_plane_switch_refreshes_same_sample_texture_statistics_and_levels() {
        let (mut panel, snapshot) = named_plane_fixture();
        let mut saved = panel.display.presentation();
        saved.measurements.selected = vec![crate::array_display::RegionStatistic::Mean];
        panel.display.restore_presentation(&saved);
        let context = egui::Context::default();
        let (first, _) = draw_named_plane(&mut panel, &snapshot, &context);
        assert!(position(&first, "3.5000e0").is_some());
        assert!(panel.display.presentation().levels.unwrap().white < 100.);
        panel.select_plane(Some("second".into()));
        assert!(panel.display.presentation().levels.is_none());
        let (second, texture_updated) = draw_named_plane(&mut panel, &snapshot, &context);
        assert!(position(&second, "1.0350e2").is_some());
        assert!(texture_updated);
        assert!(panel.display.presentation().levels.unwrap().black >= 100.);
        assert_eq!(
            snapshot
                .ndarray_frame(panel.selected_source.unwrap())
                .unwrap()
                .sample_revision,
            1
        );
    }

    #[test]
    fn named_plane_revalidates_catalog_and_persists_only_selection_preferences() {
        let (mut panel, mut snapshot) = named_plane_fixture();
        let first = panel.resolve_plane(&snapshot).unwrap().unwrap();
        assert_eq!(
            (first.title.as_str(), first.units.as_deref()),
            ("First owner plane", Some("m"))
        );
        let context = egui::Context::default();
        draw_named_plane(&mut panel, &snapshot, &context);
        panel.select_source(panel.selected_source, &snapshot);
        let saved = panel.presentation();
        assert_eq!(
            saved.selected_source.as_ref().unwrap().media_class,
            "Stream/Output/Application"
        );
        let encoded = serde_json::to_string(&saved).unwrap();
        assert!(!encoded.contains("First owner plane"));
        assert!(!encoded.contains("index"));
        assert!(!encoded.contains("units"));
        let (mut restored, _) = named_plane_fixture();
        assert!(restored.restore_presentation(&saved));
        assert!(restored.plane_catalog.is_none());
        restored.update(&snapshot);
        assert_eq!(restored.selected_source, panel.selected_source);
        restored.expected_schema = Some("different/schema/1".into());
        assert!(!restored.restore_presentation(&saved));

        snapshot.ports[0].object_serial = Some(201);
        snapshot.graph_revision += 1;
        panel.resolve_plane(&snapshot).unwrap();
        assert!(panel.display.presentation().levels.is_none());
        draw_named_plane(&mut panel, &snapshot, &context);
        let source = panel.selected_source.unwrap();
        snapshot
            .ndarray_frames
            .get_mut(&source)
            .unwrap()
            .native_shape = vec![3, 2, 2];
        assert!(panel.resolve_plane(&snapshot).is_err());
        assert!(panel.display.presentation().levels.is_none());
        snapshot
            .ndarray_frames
            .get_mut(&source)
            .unwrap()
            .native_shape = vec![2, 2, 3];
        draw_named_plane(&mut panel, &snapshot, &context);
        snapshot.nodes[0].info_properties = Default::default();
        snapshot.graph_revision += 1;
        assert!(panel.resolve_plane(&snapshot).is_err());
        assert!(panel.plane_catalog.is_none());
        assert!(panel.display.presentation().levels.is_none());
        panel.select_plane(Some("missing".into()));
        assert!(panel.resolve_plane(&snapshot).is_err());
    }
}
