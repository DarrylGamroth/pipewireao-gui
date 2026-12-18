//! Configured panel status and expandable binding details.

use super::{
    DeformableMirrorValues, ViewPanel, ViewState,
    layout::{
        AWAITING_DATA, DATA_AVAILABLE, DATA_INCOMPATIBLE, DATA_STALE, DATA_UNAVAILABLE,
        settings_value, show_settings_grid,
    },
};
use crate::settings_search::Section;
use crate::{
    client::{
        ClientSnapshot, ConnectionStatus, ObservationId, ObservationKind, ObservationState,
        ViewBinding,
    },
    operator_view::{OverlaySpec, PreviewBinding, SourceBinding},
};

impl ViewPanel {
    /// Configured component-status target, not a discovered RTC endpoint.
    pub fn target_component(&self) -> Option<&str> {
        match &self.state {
            ViewState::ComponentStatus(view) => Some(&view.component),
            _ => None,
        }
    }

    /// Native source selector, not an established observation or RTC identity.
    pub fn source_binding(&self) -> Option<&SourceBinding> {
        match &self.state {
            ViewState::VideoSource { spec: view, .. } => Some(&view.source),
            ViewState::NdArray { spec: view, .. } => Some(&view.source),
            ViewState::TimeSeries { spec: view, .. } => Some(&view.source),
            ViewState::NodeProperties { spec: view, .. } => Some(&view.source),
            ViewState::DeformableMirror { spec: view, .. } => view
                .native_demanded
                .as_ref()
                .or(view.native_applied.as_ref())
                .or(view.native_engineering_offset.as_ref())
                .or(view.native_residual.as_ref())
                .map(|native| &native.source),
            _ => None,
        }
    }

    /// Exact configured source selector, including before instrument verification.
    pub fn dm_product_source_binding(
        &self,
        product: DeformableMirrorValues,
    ) -> Option<&SourceBinding> {
        let ViewState::DeformableMirror { spec: view, .. } = &self.state else {
            return None;
        };
        let binding = match product {
            DeformableMirrorValues::Demanded => &view.native_demanded,
            DeformableMirrorValues::Applied => &view.native_applied,
            DeformableMirrorValues::EngineeringOffset => &view.native_engineering_offset,
            DeformableMirrorValues::Residual => &view.native_residual,
        };
        binding.as_ref().map(|binding| &binding.source).or_else(|| {
            let bindings = view.instrument_bindings.as_ref()?;
            let binding = match product {
                DeformableMirrorValues::Demanded => &bindings.native_demanded,
                DeformableMirrorValues::Applied => &bindings.native_applied,
                DeformableMirrorValues::EngineeringOffset => &bindings.native_engineering_offset,
                DeformableMirrorValues::Residual => &bindings.native_residual,
            };
            binding.as_ref().map(|binding| &binding.source)
        })
    }

    /// Observation status for one product, preserving current connection evidence.
    pub fn dm_product_status(
        &self,
        product: DeformableMirrorValues,
        snapshot: &ClientSnapshot,
    ) -> &'static str {
        if self.has_native_dm_product(product) {
            match snapshot.connection_status {
                ConnectionStatus::Disconnected => "PipeWire disconnected",
                ConnectionStatus::Connecting => "PipeWire connecting",
                ConnectionStatus::Connected => self
                    .native_dm_status(product)
                    .unwrap_or("DM observation unavailable"),
            }
        } else if !self.panel_preview || product == DeformableMirrorValues::Residual {
            DATA_UNAVAILABLE
        } else {
            self.status(snapshot)
        }
    }

    /// Preview-only declarations; no native scientific projection is selected.
    pub fn preview_bindings(&self) -> Vec<(ViewBinding, &PreviewBinding)> {
        match &self.state {
            ViewState::DeformableMirror { spec: view, .. } => vec![
                (ViewBinding::Layout, view.layout.as_ref()),
                (ViewBinding::Demanded, view.demanded.as_ref()),
                (ViewBinding::Applied, view.applied.as_ref()),
                (
                    ViewBinding::EngineeringOffset,
                    view.engineering_offset.as_ref(),
                ),
            ]
            .into_iter()
            .filter_map(|(role, binding)| binding.map(|binding| (role, binding)))
            .collect::<Vec<_>>(),
            _ => vec![],
        }
        .into_iter()
        .chain(self.overlay().into_iter().flat_map(|overlay| {
            match overlay.spec() {
                crate::operator_view::OverlaySpec::ShackHartmannWavefrontSensor(spec) => vec![
                    (ViewBinding::Layout, spec.layout.as_ref()),
                    (ViewBinding::Slopes, spec.slopes.as_ref()),
                    (ViewBinding::Flux, spec.flux.as_ref()),
                    (ViewBinding::Validity, spec.validity.as_ref()),
                ]
                .into_iter()
                .filter_map(|(role, binding)| binding.map(|binding| (role, binding)))
                .collect::<Vec<_>>(),
                crate::operator_view::OverlaySpec::PyramidWavefrontSensor(spec) => vec![
                    (ViewBinding::Layout, spec.regions.as_ref()),
                    (ViewBinding::Flux, spec.flux.as_ref()),
                ]
                .into_iter()
                .filter_map(|(role, binding)| binding.map(|binding| (role, binding)))
                .collect::<Vec<_>>(),
            }
        }))
        .collect()
    }

    /// Presentation status from owned observations; never inferred RTC lifecycle.
    pub fn status(&self, snapshot: &ClientSnapshot) -> &'static str {
        if let ViewState::TimeSeries { spec, panel } = &self.state {
            if spec.indicator().is_some() {
                return match panel.indicator_state(spec, snapshot, web_time::Instant::now()) {
                    Some(super::time_series::IndicatorState::Current { .. }) => DATA_AVAILABLE,
                    _ => DATA_UNAVAILABLE,
                };
            }
            return panel.status();
        }
        if let ViewState::NodeProperties {
            spec: view, panel, ..
        } = &self.state
        {
            return if panel.node(snapshot, &view.source).is_some() {
                "Observed node properties"
            } else {
                "Node properties unavailable"
            };
        }
        if self.has_native_dm_products()
            && let Some(panel) = self.dm()
        {
            return match snapshot.connection_status {
                ConnectionStatus::Disconnected => "PipeWire disconnected",
                ConnectionStatus::Connecting => "PipeWire connecting",
                ConnectionStatus::Connected => panel
                    .native_values_status(DeformableMirrorValues::Demanded)
                    .or_else(|| panel.native_values_status(DeformableMirrorValues::Applied))
                    .or_else(|| {
                        panel.native_values_status(DeformableMirrorValues::EngineeringOffset)
                    })
                    .or_else(|| panel.native_values_status(DeformableMirrorValues::Residual))
                    .unwrap_or(AWAITING_DATA),
            };
        }
        if self.has_dm_panels() || (self.panel_preview && self.overlay().is_some()) {
            return self.fixture_status();
        }
        let kind = match &self.state {
            ViewState::VideoSource { .. } => ObservationKind::Video,
            ViewState::NdArray { .. } => ObservationKind::NdArray,
            _ => return "Component status view unimplemented",
        };
        if self.panel_preview {
            return "native observation unavailable in preview";
        }
        match snapshot.connection_status {
            ConnectionStatus::Disconnected => return "PipeWire disconnected",
            ConnectionStatus::Connecting => return "PipeWire connecting",
            ConnectionStatus::Connected => {}
        }
        if self
            .health
            .get(&ViewBinding::Source)
            .is_some_and(super::SourceHealth::stale)
        {
            return DATA_STALE;
        }
        snapshot
            .observation(&ObservationId::new(self.id(), ViewBinding::Source), kind)
            .map_or(AWAITING_DATA, |observation| match observation.state {
                ObservationState::Requested => AWAITING_DATA,
                ObservationState::Established => DATA_AVAILABLE,
                ObservationState::Stale => DATA_STALE,
            })
    }

    pub(super) fn fixture_status(&self) -> &'static str {
        if self.panel_preview {
            "Preview data"
        } else {
            DATA_UNAVAILABLE
        }
    }

    pub(super) fn show_header(&self, ui: &mut egui::Ui, status: &str, engineering_access: bool) {
        if let Some(h) = self.health.get(&ViewBinding::Source) {
            h.schedule(ui);
        }
        let label = if matches!(
            status,
            AWAITING_DATA
                | DATA_AVAILABLE
                | DATA_UNAVAILABLE
                | DATA_INCOMPATIBLE
                | "Disconnected"
                | "PipeWire disconnected"
                | "PipeWire connecting"
                | "native observation unavailable in preview"
        ) || (status == DATA_STALE
            && matches!(self.state, ViewState::TimeSeries { .. }))
        {
            ""
        } else if self.panel_preview && status == self.fixture_status() {
            "Preview"
        } else {
            status
        };
        super::layout::show_panel_header(ui, label, |ui| {
            if engineering_access && matches!(self.state, ViewState::VideoSource { .. }) {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Direct engineering access · not RTC control",
                )
                .on_hover_text("Direct engineering access is separate from RTC control.");
            }
        })
        .on_hover_text(status);
    }

    pub(super) fn details(&self) -> PanelDetails {
        PanelDetails {
            device: self
                .health
                .iter()
                .filter(|(_, h)| !h.fields().is_empty())
                .map(|(r, h)| (*r, h.fields().to_vec()))
                .collect(),
            id: self.id().to_owned(),
            kind: self.kind(),
            source: if self.has_dm_panels() {
                None
            } else {
                self.source_binding().cloned()
            },
            source_metadata: match &self.state {
                ViewState::TimeSeries { spec: view, .. } if view.indicator().is_some() => {
                    vec![("Expected schema", view.expected_schema.clone())]
                }
                ViewState::TimeSeries { spec: view, .. } => vec![
                    ("Expected schema", view.expected_schema.clone()),
                    ("Units", crate::units::compact_units(&view.units).to_owned()),
                    (
                        "Time basis",
                        view.sample_period_seconds.map_or_else(
                            || "SPA Header timestamp".into(),
                            |period| format!("SPA Header sequence × {period} s"),
                        ),
                    ),
                ],
                _ => Vec::new(),
            },
            native_bindings: match &self.state {
                ViewState::DeformableMirror { spec: view, .. } => [
                    (ViewBinding::Demanded, &view.native_demanded),
                    (ViewBinding::Applied, &view.native_applied),
                    (ViewBinding::Residual, &view.native_residual),
                    (
                        ViewBinding::EngineeringOffset,
                        &view.native_engineering_offset,
                    ),
                ]
                .into_iter()
                .filter_map(|(role, binding)| {
                    binding.as_ref().map(|binding| (role, (**binding).clone()))
                })
                .chain(view.native_feedback.iter().flat_map(|feedback| {
                    let demanded = view
                        .native_demanded
                        .as_ref()
                        .expect("validated feedback demand");
                    [
                        (
                            ViewBinding::CorrectionRole,
                            crate::operator_view::NativeDeformableMirrorDemand {
                                source: feedback.correction_role.source.clone(),
                                expected_schema: feedback.correction_role.expected_schema.clone(),
                                units: "Owner role code".into(),
                                layout: demanded.layout.clone(),
                                pupil_coordinates: demanded.pupil_coordinates.clone(),
                                pupil_registration: demanded.pupil_registration,
                                pupil: demanded.pupil,
                                clear_aperture: demanded.clear_aperture,
                                limiter: None,
                            },
                        ),
                        (
                            ViewBinding::ConstraintFeedback,
                            crate::operator_view::NativeDeformableMirrorDemand {
                                source: feedback.constraint_feedback.source.clone(),
                                expected_schema: feedback
                                    .constraint_feedback
                                    .expected_schema
                                    .clone(),
                                units: feedback.units.clone(),
                                layout: demanded.layout.clone(),
                                pupil_coordinates: demanded.pupil_coordinates.clone(),
                                pupil_registration: demanded.pupil_registration,
                                pupil: demanded.pupil,
                                clear_aperture: demanded.clear_aperture,
                                limiter: None,
                            },
                        ),
                    ]
                }))
                .collect::<Vec<_>>(),
                _ => Vec::new(),
            },
            bindings: self
                .preview_bindings()
                .into_iter()
                .map(|(role, binding)| (role, binding.clone()))
                .collect::<Vec<_>>(),
            configured_overlay: self.overlay().map(|overlay| overlay.spec().clone()),
            target_component: self.target_component().map(str::to_owned),
            live_view_help: match &self.state {
                ViewState::DeformableMirror { spec: view, .. }
                    if view.native_demanded.is_none()
                        && view.native_applied.is_none()
                        && view.native_engineering_offset.is_none()
                        && view.native_residual.is_none() =>
                {
                    Some(
                        "Native layout, correction assignment, device health, influence-model, and value projection remain unimplemented. Configured bindings do not establish a live attachment.",
                    )
                }
                ViewState::ComponentStatus(_) => Some(
                    "Component status projection is unimplemented. No component-to-RTC or component-to-PipeWire mapping is declared. PipeWire object and stream state are not session lifecycle state.",
                ),
                _ => None,
            },
        }
    }
}

pub(super) struct PanelDetails {
    device: std::collections::BTreeMap<ViewBinding, Vec<(&'static str, String)>>,
    id: String,
    kind: &'static str,
    source: Option<SourceBinding>,
    source_metadata: Vec<(&'static str, String)>,
    bindings: Vec<(ViewBinding, PreviewBinding)>,
    native_bindings: Vec<(
        ViewBinding,
        crate::operator_view::NativeDeformableMirrorDemand,
    )>,
    configured_overlay: Option<OverlaySpec>,
    target_component: Option<String>,
    live_view_help: Option<&'static str>,
}

impl PanelDetails {
    /// Limit presentation to the selected product without changing configured observations.
    pub(super) fn with_bindings(mut self, roles: &[ViewBinding]) -> Self {
        self.bindings.retain(|(binding, _)| roles.contains(binding));
        self.native_bindings
            .retain(|(binding, _)| roles.contains(binding));
        self
    }

    pub(super) fn show(&self, ui: &mut egui::Ui) {
        Section::new("Details").keywords("View ID View type Configured component Live view Configured sources Node name Media name Layout Pixel Source Schema Units")
        .id_salt(("view-details", &self.id))
        .show(ui, |ui| {
            show_settings_grid(ui, ("view-details-fields", &self.id), |ui| {
                ui.label("View ID");
                settings_value(ui, &self.id);
                ui.end_row();
                ui.label("View type");
                settings_value(ui, self.kind);
                ui.end_row();
                if let Some(component) = &self.target_component {
                    ui.label("Configured component");
                    settings_value(ui, component);
                    ui.end_row();
                }
                if let Some(help) = self.live_view_help {
                    ui.label("Live view");
                    settings_value(ui, "Unimplemented").on_hover_text(help);
                    ui.end_row();
                }
            });
            self.show_sources(ui);
        });
    }

    fn show_device(&self, ui: &mut egui::Ui, role: ViewBinding) {
        if let Some(fields) = self.device.get(&role) {
            for (label, value) in fields {
                ui.label(*label);
                settings_value(ui, value);
                ui.end_row();
            }
        }
    }
    fn show_sources(&self, ui: &mut egui::Ui) {
        if self.source.is_none()
            && self.bindings.is_empty()
            && self.native_bindings.is_empty()
            && !self.has_native_shwfs_configuration()
        {
            return;
        }
        egui::CollapsingHeader::new("Configured sources")
            .id_salt(("view-sources", &self.id))
            .default_open(true)
            .show(ui, |ui| {
                if let Some(source) = &self.source {
                    egui::CollapsingHeader::new(if self.kind == "node_properties" { "Node" } else if self.kind == "time_series" { "Measurements" } else { "Pixels" })
                        .id_salt(("view-source", &self.id))
                        .default_open(true)
                        .show(ui, |ui| {
                            show_settings_grid(ui, ("view-source-fields", &self.id), |ui| {
                                show_source_fields(ui, source);self.show_device(ui,ViewBinding::Source);
                                for (label, value) in &self.source_metadata {
                                    ui.label(*label); settings_value(ui, value); ui.end_row();
                                }
                            });
                        });
                }
                for (role, binding) in &self.native_bindings {
                    egui::CollapsingHeader::new(role.label())
                        .id_salt(("view-native-binding", &self.id, role))
                        .default_open(true)
                        .show(ui, |ui| {
                            show_settings_grid(ui, ("view-native-binding-fields", &self.id, role), |ui| {
                                show_source_fields(ui, &binding.source); self.show_device(ui,*role);
                                for (label, value) in [
                                    ("Expected schema", binding.expected_schema.as_str()),
                                    ("Units", crate::units::compact_units(&binding.units)),
                                    ("Layout", binding.layout.name()),
                                    (if *role == ViewBinding::Residual { "Source order" } else { "Command order" }, binding.layout.command_order()),
                                ] {
                                    ui.label(label);
                                    settings_value(ui, value);
                                    ui.end_row();
                                }
                            });
                        });
                }
                self.show_native_shwfs_configuration(ui);
                for (role, binding) in &self.bindings {
                    let mut clicked = false;
                    let mut header = egui::collapsing_header::CollapsingState::load_with_default_open(
                        ui.ctx(),
                        ui.make_persistent_id(("view-binding", &self.id, role)),
                        true,
                    )
                    .show_header(ui, |ui| {
                        let label = ui.add(egui::Label::new(role.label()).sense(egui::Sense::click()));
                        let badge = ui.add(egui::Label::new(egui::RichText::new("Preview data").weak()).sense(egui::Sense::click())).on_hover_text(
                            "GUI-only component/product declarations. They do not select fixture content, resolve native sources, or establish scientific registration or sample coherence. Live projection remains unimplemented.",
                        );
                        clicked = label.clicked() || badge.clicked();
                    });
                    if clicked {
                        header.toggle();
                    }
                    header.body(|ui| {
                        show_settings_grid(ui, ("view-binding-fields", &self.id, role), |ui| {
                            ui.label("Component");
                            settings_value(ui, &binding.component);
                            ui.end_row();
                            ui.label("Product");
                            settings_value(ui, &binding.product);
                            ui.end_row();
                        });
                    });
                }
            });
    }

    fn has_native_shwfs_configuration(&self) -> bool {
        matches!(
            &self.configured_overlay,
            Some(OverlaySpec::ShackHartmannWavefrontSensor(spec))
                if spec.native_layout.is_some() || spec.native_products.is_some()
        )
    }

    fn show_native_shwfs_configuration(&self, ui: &mut egui::Ui) {
        let Some(OverlaySpec::ShackHartmannWavefrontSensor(spec)) = &self.configured_overlay else {
            return;
        };

        if let Some(layout) = &spec.native_layout {
            egui::CollapsingHeader::new("Layout")
                .id_salt(("view-native-shwfs-layout", &self.id))
                .default_open(true)
                .show(ui, |ui| {
                    show_settings_grid(ui, ("view-native-shwfs-layout-fields", &self.id), |ui| {
                        for (label, value) in [
                            ("Subapertures", layout.subaperture_origins.len().to_string()),
                            (
                                "Detector dimensions",
                                format!(
                                    "{} × {} px",
                                    layout.detector_shape[1], layout.detector_shape[0]
                                ),
                            ),
                            (
                                "Subaperture dimensions",
                                format!(
                                    "{} × {} px",
                                    layout.subaperture_shape[1], layout.subaperture_shape[0]
                                ),
                            ),
                            ("Expected schema", layout.expected_schema.clone()),
                        ] {
                            ui.label(label);
                            settings_value(ui, &value);
                            ui.end_row();
                        }
                    });
                });
        }

        if let Some(products) = &spec.native_products {
            for (role, product, units) in [
                (
                    "Slopes",
                    &products.slopes,
                    Some(products.slope_units.as_str()),
                ),
                ("Flux", &products.flux, Some(products.flux_units.as_str())),
                ("Validity", &products.validity, None),
            ]
            .into_iter()
            .chain(
                products
                    .summary
                    .as_ref()
                    .map(|summary| ("Summary", summary, None)),
            ) {
                egui::CollapsingHeader::new(role)
                    .id_salt(("view-native-shwfs-product", &self.id, role))
                    .default_open(true)
                    .show(ui, |ui| {
                        show_settings_grid(
                            ui,
                            ("view-native-shwfs-product-fields", &self.id, role),
                            |ui| {
                                show_source_fields(ui, &product.source);
                                ui.label("Expected schema");
                                settings_value(ui, &product.expected_schema);
                                ui.end_row();
                                if let Some(units) = units {
                                    ui.label("Units");
                                    settings_value(ui, crate::units::compact_units(units));
                                    ui.end_row();
                                }
                            },
                        );
                    });
            }
        }
    }
}

fn show_source_fields(ui: &mut egui::Ui, source: &SourceBinding) {
    for (label, value) in [
        ("Node name", &source.node_name),
        ("Media name", &source.media_name),
    ] {
        ui.label(label);
        settings_value(ui, value);
        ui.end_row();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;

    #[test]
    fn native_dm_details_show_only_the_selected_owner_product() {
        let panel = crate::view_panel::tests::native_dm_panel("dm");
        for (role, owner) in [
            (ViewBinding::Demanded, "demanded-owner"),
            (ViewBinding::Applied, "applied-owner"),
            (ViewBinding::EngineeringOffset, "offset-owner"),
            (ViewBinding::Residual, "residual-owner"),
        ] {
            let details = panel.details().with_bindings(&[ViewBinding::Layout, role]);
            assert!(details.source.is_none());
            assert!(details.bindings.is_empty());
            assert_eq!(details.native_bindings.len(), 1);
            assert_eq!(details.native_bindings[0].0, role);
            assert_eq!(details.native_bindings[0].1.source.node_name, owner);
            assert!(details.live_view_help.is_none());
        }
    }

    #[test]
    fn native_shwfs_configuration_is_rendered_under_configured_sources() {
        use crate::operator_view::{
            NativeShackHartmannLayout, NativeShackHartmannProduct, NativeShackHartmannProducts,
            ShackHartmannWavefrontSensorOverlay,
        };

        let product = |name: &str| NativeShackHartmannProduct {
            source: SourceBinding {
                optical_classification: None,
                trigger_state: None,
                node_name: format!("wfs-{name}"),
                media_name: format!("{name} stream"),
            },
            expected_schema: format!("{name}/1"),
        };
        let details = PanelDetails {
            device: Default::default(),
            id: "wfs".into(),
            kind: "ndarray",
            source: Some(SourceBinding {
                optical_classification: None,
                trigger_state: None,
                node_name: "detector".into(),
                media_name: "raw pixels".into(),
            }),
            source_metadata: Vec::new(),
            bindings: Vec::new(),
            native_bindings: Vec::new(),
            configured_overlay: Some(OverlaySpec::ShackHartmannWavefrontSensor(
                ShackHartmannWavefrontSensorOverlay {
                    instrument: None,
                    id: "overlay".into(),
                    native_layout: Some(NativeShackHartmannLayout {
                        expected_schema: "pixels/1".into(),
                        detector_shape: [352, 352],
                        subaperture_shape: [22, 22],
                        subaperture_origins: vec![[0, 0], [22, 22]],
                    }),
                    native_products: Some(Box::new(NativeShackHartmannProducts {
                        source_group: "sensor".into(),
                        frame_association:
                            crate::operator_view::NativeFrameAssociation::SpaHeaderSequence,
                        slope_to_image: [1.0, 1.0],
                        slope_units: "radians".into(),
                        flux_display_scale: 1.0,
                        flux_units: "counts".into(),
                        slopes: product("slopes"),
                        flux: product("flux"),
                        validity: product("validity"),
                        summary: None,
                    })),
                    layout: None,
                    slopes: None,
                    flux: None,
                    validity: None,
                    egui: None,
                },
            )),
            target_component: None,
            live_view_help: None,
        };

        let context = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 900.0),
            )),
            ..Default::default()
        };
        let _ = context.run_test_ui(input.clone(), |ui| details.show_sources(ui));
        let output = context.run_test_ui(input, |ui| details.show_sources(ui));
        let text = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");

        for expected in [
            "Configured sources",
            "Pixels",
            "Layout",
            "Subapertures",
            "2",
            "Detector dimensions",
            "352 × 352 px",
            "Subaperture dimensions",
            "22 × 22 px",
            "Expected schema",
            "pixels/1",
            "Slopes",
            "wfs-slopes",
            "slopes stream",
            "Expected schema",
            "slopes/1",
            "radians",
            "Flux",
            "counts",
            "Validity",
            "wfs-validity",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in {text}");
        }
        assert!(!text.contains("Provenance"));
        assert!(!text.contains("Registration"));
        assert!(!text.contains("Origin"));
    }
}
