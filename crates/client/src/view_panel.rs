//! Target-neutral egui panels selected by the closed operator-view configuration.

mod deformable_mirror;
pub mod focal_plane;
pub use focal_plane::SpotLayers;
mod header;
pub(crate) mod help;
pub(crate) mod hover;
mod image_region;
mod instances;
pub use instances::SavedDisplay;
mod health;
pub(crate) mod layout;
pub use health::SourceHealth;
pub(crate) mod metadata;
pub(crate) mod meters;
mod ndarray;
mod node_properties;
pub use node_properties::simulator::SimulatorSummary;
mod readout_envelope;
mod rtc;
pub(crate) mod rtc_graph_controls;
pub(crate) mod rtc_history;
mod rtc_session_picker;
mod shack_hartmann;
mod time_series;
mod video_source;
mod wfs_overlay;

pub use deformable_mirror::{
    ActuatorCorrectionRole, ActuatorFeedback, ClipSide, DeformableMirrorColourRange,
    DeformableMirrorPresentation, DeformableMirrorSample, DeformableMirrorValues,
    OBSERVED_OFFSET_LABEL,
};
pub use layout::{
    AWAITING_DATA, DATA_STALE, DATA_UNAVAILABLE, PanelArea, PanelContent, SettingsLayout,
    ShelfArea, ShelfLayout, ShelfOptions, ShelfOrientation, ShelfSide,
};
pub use meters::{Level as MeterLevel, MirrorMeters, ShackHartmannMeters};
pub use rtc::{RtcPanel, RtcPanelAction, show_connection_status};
pub use rtc_graph_controls::RtcGraphControlsPanel;
pub use rtc_session_picker::{RtcSessionPicker, RtcSessionPickerAction, RtcSessionPickerView};
pub use shack_hartmann::ShackHartmannFluxScale;
pub use shack_hartmann::ShackHartmannPresentation;
pub use time_series::{
    AnalysisGraph, ChartKind, ChartSetting, ChartSettings, ChartSource, MeasurementAxes,
    MeasurementPlot, Operation, SpectrumPlot, SpectrumSettings, Statistics, TimeSeriesPresentation,
    TrailBand, channel_color, measurement_grid, measurement_tick_label, series_color,
    spectrum_tick,
};
pub use wfs_overlay::WfsOverlayPresentation;
pub use wfs_overlay::readout::{
    SubapertureMeasurement, WfsDetector, WfsReadout, WfsSamples, pupil_color,
    pupil_flux_percentages,
};

use std::{cell::OnceCell, collections::BTreeMap, rc::Rc};

use egui;
use serde::{Deserialize, Serialize};

use crate::{
    array_display::{ArrayDisplay, ArrayPresentation},
    client::{
        ClientIntent, ClientSnapshot, NodeIdentity, NodeSnapshot, ObservationId, ObservationKind,
        SourceMatchCriteria, ViewBinding,
    },
    operator_view::{
        ComponentStatusView, DeformableMirrorActuatorMapView, NdArrayView, NodePropertiesView,
        OperatorViewDocument, OperatorViewSpec, OverlaySpec, PreviewBinding, ScalarColormap,
        SourceBinding, TimeSeriesView, VideoSourceView,
    },
    panel::{PanelPresentation, show_read_only},
    property_editor::PropertyEditor,
};
use video_source::VideoSourcePanelOptions;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ViewPresentation {
    TimeSeries {
        configured: Box<crate::operator_view::TimeSeriesView>,
        display: TimeSeriesPresentation,
    },
    VideoSource {
        configured_source: SourceBinding,
        selected_source: Option<SourceMatchCriteria>,
        selected_controls_source: Option<SourceMatchCriteria>,
        display: ArrayPresentation,
        overlay: Option<PixelOverlayPresentation>,
    },
    NdArray {
        configured_source: SourceBinding,
        selected_source: Option<SourceMatchCriteria>,
        #[serde(default)]
        configured_plane_name: Option<String>,
        #[serde(default)]
        expected_schema: Option<String>,
        #[serde(default)]
        plane_name: Option<String>,
        #[serde(default)]
        show_pixel_outline: bool,
        display: ArrayPresentation,
        overlay: Option<PixelOverlayPresentation>,
    },
    DeformableMirrorActuatorMap {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        configured_instrument: Option<(
            String,
            Box<crate::operator_view::instrument::InstrumentDmBindings>,
        )>,
        #[serde(default)]
        configured_native_demanded: Option<Box<crate::operator_view::NativeDeformableMirrorDemand>>,
        #[serde(default)]
        configured_native_applied: Option<Box<crate::operator_view::NativeDeformableMirrorDemand>>,
        #[serde(default)]
        configured_native_residual: Option<Box<crate::operator_view::NativeDeformableMirrorDemand>>,
        #[serde(default)]
        configured_native_engineering_offset:
            Option<Box<crate::operator_view::NativeDeformableMirrorDemand>>,
        #[serde(default)]
        configured_native_shape_control: Option<Box<crate::dm_control::ShapeControlBinding>>,
        #[serde(default)]
        configured_native_feedback:
            Option<Box<crate::operator_view::NativeDeformableMirrorFeedback>>,
        configured_layout: Option<PreviewBinding>,
        configured_demanded: Option<PreviewBinding>,
        configured_applied: Option<PreviewBinding>,
        configured_engineering_offset: Option<PreviewBinding>,
        presentation: DeformableMirrorPresentation,
        #[serde(default)]
        applied_presentation: Option<DeformableMirrorPresentation>,
        #[serde(default)]
        offset_presentation: Option<DeformableMirrorPresentation>,
        #[serde(default)]
        residual_presentation: Option<DeformableMirrorPresentation>,
        #[serde(default)]
        control_presentation: Option<DeformableMirrorPresentation>,
    },
}

/// Layer choices belong to one pixel panel and its exact overlay bindings.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PixelOverlayPresentation {
    #[serde(default)]
    mode: crate::workspace::WfsDisplay,
    spec: crate::operator_view::OverlaySpec,
    presentation: WfsOverlayPresentation,
}

struct PixelPanelContext<'a> {
    panel_id: egui::Id,
    details: &'a header::PanelDetails,
}

impl PixelPanelContext<'_> {
    fn show_display(
        &self,
        ui: &mut egui::Ui,
        display: &mut ArrayDisplay,
        overlay: Option<&wfs_overlay::WfsOverlay>,
        frame: &dyn crate::array_display::ScalarFrame,
        square_pixels: bool,
    ) -> Result<Option<crate::array_display::DisplayedImage>, String> {
        let image = if let Some(overlay) = overlay {
            display.show_with_readouts(
                ui,
                frame,
                square_pixels,
                |ui, width| overlay.summary_size(ui, width),
                overlay.flux_colorbar(frame),
                |ui, strip| overlay.show_summary(ui, frame, strip),
            )?
        } else {
            display.show(ui, frame, square_pixels)?
        };
        if let Some(image) = &image {
            let aperture_hover = overlay.is_some_and(|overlay| {
                overlay.paint(ui, &image.response, image.viewport, image.dimensions, frame)
            });
            if !aperture_hover {
                display.show_image_hover(image, frame);
            }
        }
        Ok(image)
    }
}

pub struct ViewPanel {
    health: BTreeMap<ViewBinding, SourceHealth>,
    state: ViewState,
    copies: Vec<instances::DisplayCopy>,
    panel_preview: bool,
    instrument_error: Option<String>,
}

enum ViewState {
    VideoSource {
        spec: VideoSourceView,
        panel: Box<VideoSourcePanel>,
    },
    NdArray {
        spec: NdArrayView,
        panel: Box<NdArrayPanel>,
    },
    DeformableMirror {
        spec: DeformableMirrorActuatorMapView,
        panel: Box<deformable_mirror::DeformableMirrorPanel>,
    },
    ComponentStatus(ComponentStatusView),
    NodeProperties {
        spec: NodePropertiesView,
        panel: node_properties::NodePropertiesPanel,
        simulator_settings: Option<Box<crate::simulator_settings::SimulatorSettings>>,
    },
    TimeSeries {
        spec: TimeSeriesView,
        panel: Box<time_series::TimeSeriesPanel>,
    },
}

/// Rendering choices for one surface over the configured view's shared state.
#[derive(Clone, Copy, Debug)]
pub struct ViewPanelOptions {
    pub show_tooltips: bool,
    pub direct_engineering_access: bool,
    pub content: PanelContent,
}

struct VideoSourcePanel {
    overlay: Option<Box<wfs_overlay::WfsOverlay>>,
    binding: SourceBinding,
    source_match_criteria: Option<SourceMatchCriteria>,
    selected_source: Option<NodeIdentity>,
    controls_match_criteria: Option<SourceMatchCriteria>,
    control_source: Option<NodeIdentity>,
    display: ArrayDisplay,
    property_editor: PropertyEditor,
    error: Option<String>,
}

struct NdArrayPanel {
    focal_plane: Option<Box<focal_plane::Overlay>>,
    metadata_indicator: Option<Box<crate::operator_view::NdArrayMetadataIndicator>>,
    indicator_source: Option<NodeIdentity>,
    pixel_outline: Option<crate::operator_view::PixelOutline>,
    show_pixel_outline: bool,
    overlay: Option<Box<wfs_overlay::WfsOverlay>>,
    binding: SourceBinding,
    port_observation: Option<crate::client::PortObservation>,
    configured_source_locked: bool,
    configured_detector: crate::array_display::DetectorScale,
    source_match_criteria: Option<SourceMatchCriteria>,
    selected_source: Option<NodeIdentity>,
    configured_plane_name: Option<String>,
    expected_schema: Option<String>,
    plane_name: Option<String>,
    plane_catalog: Option<crate::client::NdArrayPlanes>,
    plane_catalog_key: Option<ndarray::PlaneCatalogKey>,
    plane_catalog_error: Option<String>,
    display: ArrayDisplay,
    error: Option<String>,
    last_displayed_sample: Option<(NodeIdentity, crate::client::SampleHeader)>,
}

#[cfg(test)]
impl ViewPanel {
    fn ndarray(&self) -> &NdArrayPanel {
        let ViewState::NdArray { panel, .. } = &self.state else {
            panic!("expected ndarray view")
        };
        panel
    }

    fn ndarray_mut(&mut self) -> &mut NdArrayPanel {
        let ViewState::NdArray { panel, .. } = &mut self.state else {
            panic!("expected ndarray view")
        };
        panel
    }

    fn video_source(&self) -> &VideoSourcePanel {
        let ViewState::VideoSource { panel, .. } = &self.state else {
            panic!("expected video view")
        };
        panel
    }

    fn video_source_mut(&mut self) -> &mut VideoSourcePanel {
        let ViewState::VideoSource { panel, .. } = &mut self.state else {
            panic!("expected video view")
        };
        panel
    }

    fn time_series(&self) -> &time_series::TimeSeriesPanel {
        let ViewState::TimeSeries { panel, .. } = &self.state else {
            panic!("expected time series view")
        };
        panel
    }

    fn time_series_mut(&mut self) -> &mut time_series::TimeSeriesPanel {
        let ViewState::TimeSeries { panel, .. } = &mut self.state else {
            panic!("expected time series view")
        };
        panel
    }
}

impl ViewPanel {
    /// Pin a generic ndarray viewer to one exact selected-port observation export.
    pub fn set_port_observation(
        &mut self,
        port: crate::client::PortObservation,
        snapshot: &ClientSnapshot,
    ) -> bool {
        let ViewState::NdArray { spec, panel, .. } = &mut self.state else {
            return false;
        };
        panel.set_port_observation(port, snapshot, spec.overlay.is_some())
    }

    pub fn port_observation(&self) -> Option<&crate::client::PortObservation> {
        match &self.state {
            ViewState::NdArray { panel, .. } => panel.port_observation.as_ref(),
            _ => None,
        }
    }

    pub fn set_colormaps(
        &mut self,
        catalog: std::sync::Arc<crate::operator_view::ColormapCatalog>,
    ) {
        if let Some(overlay) = self.overlay_mut() {
            overlay.catalog = catalog.clone();
        }
        match &mut self.state {
            ViewState::DeformableMirror { panel, .. } => panel.set_colormaps(catalog),
            ViewState::VideoSource { panel, .. } => panel.display.set_colormaps(catalog),
            ViewState::NdArray { panel, .. } => panel.display.set_colormaps(catalog),
            _ => {}
        }
    }

    /// Construct from an admitted operator-view specification.
    pub fn new(spec: OperatorViewSpec) -> Self {
        let state = match spec {
            OperatorViewSpec::VideoSource(spec) => {
                let mut panel = VideoSourcePanel::new(
                    spec.source.clone(),
                    spec.egui
                        .as_ref()
                        .map_or(ScalarColormap::Grayscale, |egui| egui.colormap.clone()),
                );
                if let Some(defaults) = &spec.egui {
                    let mut saved = panel.display.presentation();
                    saved.measurements = defaults.measurements.clone();
                    panel.display.restore_presentation(&saved);
                }
                ViewState::VideoSource {
                    spec,
                    panel: Box::new(panel),
                }
            }
            OperatorViewSpec::NdArray(spec) => {
                let mut panel = NdArrayPanel::new(
                    spec.source.clone(),
                    spec.egui
                        .as_ref()
                        .map_or(ScalarColormap::Grayscale, |egui| egui.colormap.clone()),
                    spec.plane_name.clone(),
                    spec.expected_schema.clone(),
                );
                panel.configured_detector = crate::array_display::DetectorScale::from_view(&spec);
                panel.display.detector = panel.configured_detector;
                if let Some(defaults) = &spec.egui {
                    if let Some(spec) = defaults.focal_plane.as_deref() {
                        panel.configured_source_locked = true;
                        panel.focal_plane = Some(Box::new(focal_plane::Overlay::new(spec.clone())));
                    }
                    panel.pixel_outline = defaults.pixel_outline.clone();
                    panel.metadata_indicator = defaults.metadata_indicator.clone();
                    let mut saved = panel.display.presentation();
                    saved.measurements = defaults.measurements.clone();
                    panel.display.restore_presentation(&saved);
                }
                ViewState::NdArray {
                    spec,
                    panel: Box::new(panel),
                }
            }
            OperatorViewSpec::DeformableMirrorActuatorMap(view) => {
                let mut panel = deformable_mirror::DeformableMirrorPanel::new(&view.id);
                if let Some(egui) = &view.egui {
                    panel.set_initial_colormap(&egui.colormap);
                }
                if let Some(binding) = &view.native_demanded {
                    panel.configure_native((**binding).clone());
                }
                for (product, binding) in [
                    (DeformableMirrorValues::Applied, &view.native_applied),
                    (DeformableMirrorValues::Residual, &view.native_residual),
                    (
                        DeformableMirrorValues::EngineeringOffset,
                        &view.native_engineering_offset,
                    ),
                ] {
                    if let Some(binding) = binding {
                        panel.configure_native_product(product, (**binding).clone());
                    }
                }
                if let Some(binding) = &view.native_feedback {
                    panel.configure_native_feedback((**binding).clone());
                }
                if let Some(binding) = &view.native_shape_control {
                    panel
                        .configure_native_control((**binding).clone())
                        .expect("validated native shape-control binding");
                    if let Some(presentation) = view
                        .instrument_bindings
                        .as_deref()
                        .and_then(|bindings| bindings.native_shape_control.as_ref())
                        .and_then(|binding| binding.modal_controls.as_ref())
                    {
                        panel.configure_modal_presentation(presentation.bases.clone());
                    }
                }
                ViewState::DeformableMirror {
                    spec: view,
                    panel: Box::new(panel),
                }
            }
            OperatorViewSpec::ComponentStatus(spec) => ViewState::ComponentStatus(spec),
            OperatorViewSpec::NodeProperties(spec) => ViewState::NodeProperties {
                simulator_settings: (spec.simulator_settings && !spec.is_simulator())
                    .then(Box::default),
                panel: node_properties::NodePropertiesPanel::default(),
                spec,
            },
            OperatorViewSpec::TimeSeries(spec) => ViewState::TimeSeries {
                panel: Box::new(time_series::TimeSeriesPanel::new(&spec)),
                spec,
            },
        };
        Self {
            state,
            copies: Vec::new(),
            health: BTreeMap::new(),
            panel_preview: false,
            instrument_error: None,
        }
    }

    /// Compose configured panels with shared immutable preview data when declared.
    ///
    /// Panics if a document bypassed validation and contains an unknown overlay reference.
    pub fn from_document(document: &OperatorViewDocument) -> Vec<Self> {
        let models: BTreeMap<_, _> = document
            .overlays()
            .iter()
            .map(|overlay| (overlay.id(), (overlay, Rc::new(OnceCell::new()))))
            .collect();
        document
            .views()
            .iter()
            .cloned()
            .map(|spec| (spec, false))
            .chain(
                document
                    .focal_analyses()
                    .map(|spec| (OperatorViewSpec::NdArray(spec), true)),
            )
            .map(|(spec, analysis)| {
                let overlay = spec.overlay().map(|id| {
                    let (overlay, model) = models.get(id).expect("validated overlay reference");
                    wfs_overlay::WfsOverlay::new((*overlay).clone(), Rc::clone(model))
                });
                let mut panel = Self::new(spec);
                if analysis
                    && let ViewState::NdArray { panel: image, .. } = &mut panel.state
                    && let Some(overlay) = image.focal_plane.as_mut()
                {
                    overlay.analysis = true;
                }
                if let ViewState::NodeProperties { spec, panel, .. } = &mut panel.state {
                    panel.configure_progress(document, spec);
                }
                if let Some(overlay) = overlay {
                    panel.set_overlay(overlay);
                }
                panel.set_colormaps(document.colormaps().clone());
                panel
            })
            .collect()
    }

    fn overlay(&self) -> Option<&wfs_overlay::WfsOverlay> {
        match &self.state {
            ViewState::VideoSource { panel, .. } => panel.overlay.as_deref(),
            ViewState::NdArray { panel, .. } => panel.overlay.as_deref(),
            _ => None,
        }
    }

    fn overlay_mut(&mut self) -> Option<&mut wfs_overlay::WfsOverlay> {
        match &mut self.state {
            ViewState::VideoSource { panel, .. } => panel.overlay.as_deref_mut(),
            ViewState::NdArray { panel, .. } => panel.overlay.as_deref_mut(),
            _ => None,
        }
    }

    fn set_overlay(&mut self, overlay: wfs_overlay::WfsOverlay) {
        match &mut self.state {
            ViewState::VideoSource { panel, .. } => panel.overlay = Some(Box::new(overlay)),
            ViewState::NdArray { panel, .. } => panel.set_overlay(overlay),
            _ => unreachable!("only pixel views can declare an overlay"),
        }
    }

    fn dm(&self) -> Option<&deformable_mirror::DeformableMirrorPanel> {
        match &self.state {
            ViewState::DeformableMirror { panel, .. } => Some(panel),
            _ => None,
        }
    }

    fn dm_mut(&mut self) -> Option<&mut deformable_mirror::DeformableMirrorPanel> {
        match &mut self.state {
            ViewState::DeformableMirror { panel, .. } => Some(panel),
            _ => None,
        }
    }

    fn overlay_presentation(&self) -> Option<PixelOverlayPresentation> {
        let overlay = self.overlay()?;
        Some(PixelOverlayPresentation {
            mode: overlay.mode,
            spec: persistence_overlay(overlay.spec()),
            presentation: overlay.presentation(),
        })
    }

    /// Declared display layers, not established scientific observations.
    pub fn wfs_readout(&self) -> Option<&WfsReadout> {
        self.overlay()?.readout.as_ref()
    }

    pub fn overlay_spec(&self) -> Option<&crate::operator_view::OverlaySpec> {
        self.overlay().map(wfs_overlay::WfsOverlay::spec)
    }

    pub fn id(&self) -> &str {
        match &self.state {
            ViewState::VideoSource { spec, .. } => &spec.id,
            ViewState::NdArray { spec, .. } => &spec.id,
            ViewState::DeformableMirror { spec, .. } => &spec.id,
            ViewState::ComponentStatus(spec) => &spec.id,
            ViewState::NodeProperties { spec, .. } => &spec.id,
            ViewState::TimeSeries { spec, .. } => &spec.id,
        }
    }

    /// Native source and copied Header used by the most recent ndarray draw.
    pub fn displayed_ndarray_sample(&self) -> Option<(NodeIdentity, crate::client::SampleHeader)> {
        match &self.state {
            ViewState::NdArray { panel, .. } => panel.last_displayed_sample,
            _ => None,
        }
    }

    pub(crate) fn can_rename_chart(&self) -> bool {
        matches!(&self.state,ViewState::TimeSeries{spec,..} if spec.indicator().is_none())
    }
    pub(crate) fn chart_name(&self) -> Option<&str> {
        let ViewState::TimeSeries { panel, .. } = &self.state else {
            return None;
        };
        let name = panel.presentation.name.trim();
        (!name.is_empty()).then_some(name)
    }

    pub fn title(&self) -> &str {
        match &self.state {
            ViewState::VideoSource { spec, .. } => &spec.title,
            ViewState::NdArray { spec, .. } => &spec.title,
            ViewState::DeformableMirror { spec, .. } => {
                let title = spec
                    .title
                    .split_once(" · ")
                    .filter(|(_, units)| matches!(*units, "µm OPD" | "nm OPD" | "m OPD"))
                    .map_or(spec.title.as_str(), |(name, _)| name);
                if (title == "DM" || title.ends_with(" DM"))
                    && let Some(key) = spec.instrument.as_deref()
                {
                    return spec
                        .native_demanded
                        .as_ref()
                        .map(|d| d.layout.name())
                        .filter(|n| !n.is_empty())
                        .unwrap_or(key);
                }
                title
            }
            ViewState::ComponentStatus(spec) => &spec.title,
            ViewState::NodeProperties { spec, .. } => &spec.title,
            ViewState::TimeSeries { spec, panel } => self
                .chart_name()
                .unwrap_or_else(|| panel.runtime_title.as_deref().unwrap_or(&spec.title)),
        }
    }

    pub fn open_on_start(&self) -> bool {
        match &self.state {
            ViewState::VideoSource { spec: view, .. } => {
                view.egui.as_ref().is_none_or(|egui| egui.open_on_start)
            }
            ViewState::NdArray { spec: view, .. } => {
                view.egui.as_ref().is_none_or(|egui| egui.open_on_start)
            }
            ViewState::DeformableMirror { spec: view, .. } => {
                view.egui.as_ref().is_none_or(|egui| egui.open_on_start)
            }
            ViewState::ComponentStatus(_) => true,
            ViewState::NodeProperties { spec: view, .. } => {
                view.egui.as_ref().is_none_or(|egui| egui.open_on_start)
            }
            ViewState::TimeSeries { spec: view, .. } => {
                view.egui.as_ref().is_none_or(|egui| egui.open_on_start)
            }
        }
    }

    /// Whether this view has a deterministic renderer fixture.
    pub fn supports_preview(&self) -> bool {
        if self.has_native_dm_products() {
            return false;
        }
        matches!(self.state, ViewState::DeformableMirror { .. })
            || self.overlay().is_some_and(|overlay| match overlay.spec() {
                OverlaySpec::ShackHartmannWavefrontSensor(spec) => spec.native_layout.is_none(),
                OverlaySpec::PyramidWavefrontSensor(_) => true,
            })
    }

    /// Whether this view observes a read-only native demanded vector.
    pub fn has_native_dm_demand(&self) -> bool {
        matches!(&self.state, ViewState::DeformableMirror { spec: view, .. } if view.native_demanded.is_some())
    }

    /// Whether at least one native DM product is declared.
    pub fn has_native_dm_products(&self) -> bool {
        matches!(&self.state, ViewState::DeformableMirror { spec: view, .. }
            if view.native_demanded.is_some() || view.native_applied.is_some() || view.native_engineering_offset.is_some() || view.native_residual.is_some())
    }

    /// Whether this product has an explicit native owner declaration.
    pub fn has_native_dm_product(&self, product: DeformableMirrorValues) -> bool {
        let ViewState::DeformableMirror { spec: view, .. } = &self.state else {
            return false;
        };
        match product {
            DeformableMirrorValues::Demanded => view.native_demanded.is_some(),
            DeformableMirrorValues::Applied => view.native_applied.is_some(),
            DeformableMirrorValues::EngineeringOffset => view.native_engineering_offset.is_some(),
            DeformableMirrorValues::Residual => view.native_residual.is_some(),
        }
    }

    /// Product status from its independent owned observation.
    pub fn native_dm_status(&self, product: DeformableMirrorValues) -> Option<&'static str> {
        if self
            .product_health(product)
            .is_some_and(SourceHealth::stale)
        {
            return Some(layout::DATA_STALE);
        }
        self.dm()?.native_values_status(product)
    }

    pub fn dm_mirror_limit(&self, product: DeformableMirrorValues) -> Option<f32> {
        self.dm()?.native_mirror_limit(product)
    }

    /// Declared units of an owned mirror product, even before its first sample.
    pub fn native_dm_units(&self, product: DeformableMirrorValues) -> Option<&str> {
        self.dm()?.native_product_units(product)
    }

    /// The selected zero-based command index shared by this mirror's products.
    pub fn selected_dm_actuator(&self) -> Option<usize> {
        self.dm()?.selected_actuator
    }

    /// Select a command index from this mirror's map or actuator control.
    pub fn select_dm_actuator(&mut self, index: usize) {
        if let Some(mirror) = self.dm_mut() {
            mirror.selected_actuator = Some(index);
        }
    }

    /// Return the validated vector displayed by the mirror product.
    pub fn native_dm_sample(
        &self,
        product: DeformableMirrorValues,
    ) -> Option<DeformableMirrorSample<'_>> {
        self.dm()?.native_sample(product)
    }

    /// Advance the demanded mirror's clipping markers for a host without egui repaint scheduling.
    /// Returns whether the animation still needs frames.
    pub fn update_dm_clipping(&mut self, time_seconds: f64) -> bool {
        self.dm_mut()
            .is_some_and(|mirror| mirror.update_native_clipping(time_seconds))
    }

    /// Whether this product has a configured tab, even before an instrument resolves.
    pub fn has_dm_product_panel(&self, product: DeformableMirrorValues) -> bool {
        let ViewState::DeformableMirror { spec, .. } = &self.state else {
            return false;
        };
        self.has_native_dm_product(product)
            || spec
                .instrument_bindings
                .as_ref()
                .is_some_and(|bindings| match product {
                    DeformableMirrorValues::Demanded => bindings.native_demanded.is_some(),
                    DeformableMirrorValues::Applied => bindings.native_applied.is_some(),
                    DeformableMirrorValues::EngineeringOffset => {
                        bindings.native_engineering_offset.is_some()
                    }
                    DeformableMirrorValues::Residual => bindings.native_residual.is_some(),
                })
            || (product != DeformableMirrorValues::Residual
                && spec.instrument.is_none()
                && self.supports_preview())
    }

    /// Whether the owner declares a shape editor or this is a local mirror fixture.
    pub fn has_dm_shape_control_panel(&self) -> bool {
        let ViewState::DeformableMirror { spec, .. } = &self.state else {
            return false;
        };
        spec.native_shape_control.is_some()
            || spec
                .instrument_bindings
                .as_ref()
                .is_some_and(|bindings| bindings.native_shape_control.is_some())
            || (spec.instrument.is_none() && self.supports_preview())
    }

    /// Whether the configured mirror declares a residual, including while disconnected.
    pub fn has_dm_residual_panel(&self) -> bool {
        self.has_dm_product_panel(DeformableMirrorValues::Residual)
    }

    /// Whether this panel depends on a verified instrument component.
    pub fn requires_instrument(&self) -> bool {
        matches!(&self.state, ViewState::DeformableMirror { spec: v, .. } if v.instrument.is_some())
            || self
                .overlay()
                .is_some_and(|o| o.spec().instrument().is_some())
    }

    /// Display an owner-resolution failure without substituting fixture geometry.
    pub fn set_instrument_error(&mut self, error: Option<String>) {
        self.instrument_error = error;
    }

    fn show_instrument_unavailable(&self, ui: &mut egui::Ui, content: PanelContent) -> bool {
        let unresolved = matches!(&self.state, ViewState::DeformableMirror { spec: v, .. } if v.instrument.is_some() && !self.has_native_dm_products())
            || self
                .overlay()
                .is_some_and(|o| o.spec().instrument().is_some() && !o.spec().has_native_layout());
        if unresolved {
            let diagnostic = format!(
                "Instrument definition unavailable: {}",
                self.instrument_error.as_deref().unwrap_or(
                    "Select and verify the configured RTC session to resolve scientific geometry."
                )
            );
            deformable_mirror::show_unavailable_content(
                ui,
                Some(&diagnostic),
                &self.details(),
                content,
                egui::Id::unique(("instrument-unavailable", self.id())),
            );
        }
        unresolved
    }

    pub fn has_dm_panels(&self) -> bool {
        matches!(self.state, ViewState::DeformableMirror { .. })
    }

    /// Connection-local startup draft for explicitly marked simulator views.
    pub fn simulator_settings_mut(
        &mut self,
    ) -> Option<&mut crate::simulator_settings::SimulatorSettings> {
        match &mut self.state {
            ViewState::NodeProperties {
                simulator_settings, ..
            } => simulator_settings.as_deref_mut(),
            _ => None,
        }
    }

    /// Whether this time-series or X–Y chart opts into history in an inactive open tab.
    ///
    /// The workspace must still exclude explicitly hidden and closed panels.
    pub fn record_hidden(&self) -> bool {
        matches!(&self.state, ViewState::TimeSeries {panel,..} if panel.presentation.record_hidden)
    }
    pub fn background_history_enabled(&self) -> bool {
        matches!(&self.state, ViewState::TimeSeries { panel, .. } if panel.background_history_enabled())
    }

    /// Ingest newly owned chart measurements without painting.
    ///
    /// Call for displayed charts or inactive open charts that enable background history.
    pub fn update_time_series(&mut self, snapshot: &ClientSnapshot) {
        if let ViewState::TimeSeries { spec, panel } = &mut self.state {
            panel.update(snapshot, spec);
        }
    }

    /// Borrow admitted samples with the same axes and trailing window as egui.
    pub fn measurement_plot(&self) -> Option<MeasurementPlot<'_>> {
        let ViewState::TimeSeries { spec, panel } = &self.state else {
            return None;
        };
        panel.measurement_plot(spec)
    }

    /// Tick the shared source deadline even when the adapter has no events.
    /// Returns true once when a spectrum display needs repainting.
    pub fn expire_spectrum(&mut self, now: web_time::Instant) -> bool {
        match &mut self.state {
            ViewState::TimeSeries { panel, .. } => {
                panel.expire_spectrum(now) | panel.expire_history(now)
            }
            _ => false,
        }
    }

    /// Current spectrum or warm-up status for a compatible measurement view.
    pub fn spectrum_plot(&self) -> Option<SpectrumPlot> {
        let ViewState::TimeSeries { spec, panel } = &self.state else {
            return None;
        };
        panel.spectrum_plot(spec)
    }

    /// Describe the current chart observation using the same labels as egui.
    pub fn measurement_status(&self) -> &'static str {
        match &self.state {
            ViewState::TimeSeries { panel, .. } => panel.status(),
            _ => DATA_UNAVAILABLE,
        }
    }

    pub fn chart_settings(&mut self) -> Option<ChartSettings<'_>> {
        match &mut self.state {
            ViewState::TimeSeries { spec, panel } if spec.indicator().is_none() => {
                Some(ChartSettings { spec, panel })
            }
            _ => None,
        }
    }

    pub fn update(&mut self, snapshot: &ClientSnapshot) {
        self.update_time_series(snapshot);
        self.update_sources(snapshot);
    }

    /// Refresh source and control state without ingesting chart measurements.
    ///
    /// Hosts gate chart ingestion separately by displayed state and background-history opt-in.
    pub fn update_sources(&mut self, snapshot: &ClientSnapshot) {
        self.update_sources_at(snapshot, web_time::Instant::now());
    }

    /// Use one receive time for all simulator views in an observation poll.
    pub fn update_sources_at(&mut self, snapshot: &ClientSnapshot, received: web_time::Instant) {
        self.refresh_health(snapshot, received);
        match &mut self.state {
            ViewState::NodeProperties { spec, panel, .. } => {
                panel.update(snapshot, &spec.source);
                if spec.is_simulator() {
                    panel.observe_progress(snapshot, spec, received);
                }
            }
            ViewState::VideoSource { spec, panel } => panel.update_observation(snapshot, &spec.id),
            ViewState::NdArray { spec, panel } => panel.update_observation(snapshot, &spec.id),
            ViewState::DeformableMirror { spec, panel } => panel.update_native(snapshot, &spec.id),
            _ => {}
        }
    }

    /// Retire DM feedback after a raw ndarray invalidation admitted by the model.
    pub fn invalidate_dm_feedback(&mut self, source: NodeIdentity) {
        if let Some(panel) = self.dm_mut() {
            panel.invalidate_native_feedback(source);
        }
    }

    pub fn presentation(&self) -> Option<ViewPresentation> {
        match &self.state {
            ViewState::TimeSeries { spec: view, panel } => Some(ViewPresentation::TimeSeries {
                configured: Box::new(view.clone()),
                display: panel.presentation(),
            }),
            ViewState::VideoSource { panel, .. } => Some(ViewPresentation::VideoSource {
                configured_source: panel.binding.clone(),
                selected_source: panel.source_match_criteria.clone(),
                selected_controls_source: panel.controls_match_criteria.clone(),
                display: panel.display.presentation(),
                overlay: self.overlay_presentation(),
            }),
            ViewState::NdArray { panel, .. } => {
                let saved = panel.presentation();
                Some(ViewPresentation::NdArray {
                    configured_source: saved.configured_source,
                    selected_source: saved.selected_source,
                    configured_plane_name: saved.configured_plane_name,
                    expected_schema: saved.expected_schema,
                    plane_name: saved.plane_name,
                    show_pixel_outline: saved.show_pixel_outline,
                    display: saved.display,
                    overlay: self.overlay_presentation(),
                })
            }
            ViewState::DeformableMirror { spec: view, panel } => {
                Some(ViewPresentation::DeformableMirrorActuatorMap {
                    configured_instrument: view
                        .instrument
                        .clone()
                        .zip(view.instrument_bindings.clone()),
                    configured_native_demanded: view
                        .instrument
                        .is_none()
                        .then(|| view.native_demanded.clone())
                        .flatten(),
                    configured_native_applied: view
                        .instrument
                        .is_none()
                        .then(|| view.native_applied.clone())
                        .flatten(),
                    configured_native_residual: view
                        .instrument
                        .is_none()
                        .then(|| view.native_residual.clone())
                        .flatten(),
                    configured_native_engineering_offset: view
                        .instrument
                        .is_none()
                        .then(|| view.native_engineering_offset.clone())
                        .flatten(),
                    configured_native_shape_control: view
                        .instrument
                        .is_none()
                        .then(|| view.native_shape_control.clone())
                        .flatten(),
                    configured_native_feedback: view
                        .instrument
                        .is_none()
                        .then(|| view.native_feedback.clone())
                        .flatten(),
                    configured_layout: view.layout.clone(),
                    configured_demanded: view.demanded.clone(),
                    configured_applied: view.applied.clone(),
                    configured_engineering_offset: view.engineering_offset.clone(),
                    presentation: panel.presentation(),
                    applied_presentation: Some(
                        panel.values_presentation(DeformableMirrorValues::Applied),
                    ),
                    offset_presentation: Some(
                        panel.values_presentation(DeformableMirrorValues::EngineeringOffset),
                    ),
                    residual_presentation: Some(
                        panel.values_presentation(DeformableMirrorValues::Residual),
                    ),
                    control_presentation: Some(panel.control_presentation()),
                })
            }
            ViewState::ComponentStatus(_) | ViewState::NodeProperties { .. } => None,
        }
    }

    pub fn restore_presentation(&mut self, presentation: &ViewPresentation) -> bool {
        let restored = match (&mut self.state, presentation) {
            (
                ViewState::TimeSeries { spec, panel },
                ViewPresentation::TimeSeries {
                    configured,
                    display,
                },
            ) => configured.as_ref() == spec && panel.restore(display, spec),
            (
                ViewState::VideoSource { panel, .. },
                ViewPresentation::VideoSource {
                    configured_source,
                    selected_source,
                    selected_controls_source,
                    display,
                    ..
                },
            ) if configured_source == &panel.binding => {
                panel.source_match_criteria = selected_source
                    .clone()
                    .filter(|selection| selection.media_class == "Video/Source");
                panel.controls_match_criteria = selected_controls_source.clone();
                panel.selected_source = None;
                panel.control_source = None;
                panel.property_editor.clear();
                panel.error = None;
                panel.display.restore_presentation(display);
                true
            }
            (
                ViewState::NdArray { panel, .. },
                ViewPresentation::NdArray {
                    configured_source,
                    selected_source,
                    configured_plane_name,
                    expected_schema,
                    plane_name,
                    show_pixel_outline,
                    display,
                    ..
                },
            ) => panel.restore_presentation(&ndarray::NdArrayPresentation {
                configured_source: configured_source.clone(),
                selected_source: selected_source.clone(),
                configured_plane_name: configured_plane_name.clone(),
                expected_schema: expected_schema.clone(),
                plane_name: plane_name.clone(),
                show_pixel_outline: *show_pixel_outline,
                display: display.clone(),
            }),
            (
                ViewState::DeformableMirror { spec: view, panel },
                ViewPresentation::DeformableMirrorActuatorMap {
                    configured_instrument,
                    configured_native_demanded,
                    configured_native_applied,
                    configured_native_residual,
                    configured_native_engineering_offset,
                    configured_native_shape_control,
                    configured_native_feedback,
                    configured_layout,
                    configured_demanded,
                    configured_applied,
                    configured_engineering_offset,
                    presentation,
                    applied_presentation,
                    offset_presentation,
                    residual_presentation,
                    control_presentation,
                },
            ) if ((view.instrument.is_some()
                && configured_instrument
                    == &view
                        .instrument
                        .clone()
                        .zip(view.instrument_bindings.clone()))
                || (configured_instrument.is_none()
                    && view.instrument.is_none()
                    && same_dm_binding(
                        configured_native_demanded.as_deref(),
                        view.native_demanded.as_deref(),
                    )
                    && same_dm_binding(
                        configured_native_applied.as_deref(),
                        view.native_applied.as_deref(),
                    )
                    && same_dm_binding(
                        configured_native_residual.as_deref(),
                        view.native_residual.as_deref(),
                    )
                    && same_dm_binding(
                        configured_native_engineering_offset.as_deref(),
                        view.native_engineering_offset.as_deref(),
                    )
                    && configured_native_shape_control == &view.native_shape_control
                    && configured_native_feedback == &view.native_feedback))
                && configured_layout == &view.layout
                && configured_demanded == &view.demanded
                && configured_applied == &view.applied
                && configured_engineering_offset == &view.engineering_offset =>
            {
                panel.restore_presentations(
                    presentation,
                    applied_presentation.as_ref(),
                    offset_presentation.as_ref(),
                    control_presentation.as_ref(),
                );
                panel.restore_residual_presentation(residual_presentation.as_ref());
                true
            }
            _ => false,
        };
        if restored {
            self.restore_overlay(presentation);
        }
        restored
    }

    fn restore_overlay(&mut self, presentation: &ViewPresentation) {
        let saved = match presentation {
            ViewPresentation::VideoSource { overlay, .. }
            | ViewPresentation::NdArray { overlay, .. } => overlay.as_ref(),
            _ => None,
        };
        if let (Some(overlay), Some(saved)) = (self.overlay_mut(), saved)
            && saved.spec == persistence_overlay(overlay.spec())
        {
            overlay.restore(&saved.presentation);
            overlay.mode = saved.mode;
        }
    }

    /// Enables or removes deterministic local data for target-neutral panel preview.
    pub fn set_panel_preview(&mut self, enabled: bool) {
        self.panel_preview = enabled
            && !matches!(
                self.state,
                ViewState::NodeProperties { .. } | ViewState::TimeSeries { .. }
            )
            && !self.has_native_dm_products()
            && !matches!(&self.state, ViewState::DeformableMirror { spec: view, .. } if view.instrument.is_some())
            && !self.overlay().is_some_and(|overlay| {
                overlay.spec().has_native_layout() || overlay.spec().instrument().is_some()
            });
        let preview = self.panel_preview;
        if let Some(overlay) = self.overlay_mut() {
            overlay.set_preview(preview);
        }
        if let Some(panel) = self.dm_mut() {
            panel.set_preview(preview);
        }
    }

    /// Request only the independently visible DM product.
    pub fn request_dm_observation(
        &self,
        product: DeformableMirrorValues,
        intents: &mut Vec<ClientIntent>,
    ) {
        if let ViewState::DeformableMirror { spec, panel } = &self.state
            && !self.panel_preview
        {
            panel.request_observation(&spec.id, product, intents);
        }
    }

    /// Release only this product's observation and owned sample.
    pub fn hide_dm_values(
        &mut self,
        product: DeformableMirrorValues,
        intents: &mut Vec<ClientIntent>,
    ) {
        if let ViewState::DeformableMirror { spec, panel } = &mut self.state {
            panel.hide_observation(&spec.id, product, intents);
        }
    }

    /// Keep displayed mirror products and any readback owed to an admitted edit.
    pub fn release_dm_observations(
        &mut self,
        displayed: impl Fn(DeformableMirrorValues) -> bool,
        control_displayed: bool,
        intents: &mut Vec<ClientIntent>,
    ) {
        if let ViewState::DeformableMirror { spec, panel } = &mut self.state {
            panel.release_observations(&spec.id, displayed, control_displayed, intents);
        }
    }

    /// Request only the observations consumed by the primary display.
    pub fn request_primary_observations(&self, intents: &mut Vec<ClientIntent>) {
        if self.has_dm_panels() {
            self.request_dm_observation(DeformableMirrorValues::Demanded, intents);
        } else {
            self.request_observations(intents);
        }
    }

    pub fn request_observations(&self, intents: &mut Vec<ClientIntent>) {
        if let ViewState::NodeProperties { panel, .. } = &self.state
            && !self.panel_preview
        {
            panel.request_progress(self.id(), intents);
        }
        if let ViewState::TimeSeries { spec, panel } = &self.state {
            intents.push(match panel.source {
                Some(source) => request_observation_intent(
                    self.id(),
                    chart_binding(spec),
                    ObservationKind::NdArray,
                    source,
                ),
                None => stop_observation_intent(
                    self.id(),
                    chart_binding(spec),
                    ObservationKind::NdArray,
                ),
            });
        }
        if self.panel_preview {
            return;
        }
        match &self.state {
            ViewState::DeformableMirror { spec, panel } => {
                panel.request_observations(&spec.id, intents)
            }
            ViewState::VideoSource { spec, panel } => panel.request_observations(&spec.id, intents),
            ViewState::NdArray { spec, panel } => panel.request_observations(&spec.id, intents),
            _ => {}
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &ClientSnapshot,
        show_tooltips: bool,
        direct_engineering_access: bool,
        intents: &mut Vec<ClientIntent>,
    ) {
        self.show_content(
            ui,
            snapshot,
            ViewPanelOptions {
                show_tooltips,
                direct_engineering_access,
                content: PanelContent::Combined,
            },
            intents,
        );
    }

    /// Shows the selected content without duplicating view or editor state.
    pub fn show_content(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &ClientSnapshot,
        options: ViewPanelOptions,
        intents: &mut Vec<ClientIntent>,
    ) {
        let id = if matches!(self.state, ViewState::DeformableMirror { .. }) {
            egui::Id::unique((
                "operator-view-content",
                self.id(),
                DeformableMirrorValues::Demanded,
            ))
        } else {
            egui::Id::unique(("operator-view-content", self.id()))
        };
        self.show_content_at(ui, snapshot, options, id, intents);
    }

    fn show_content_at(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &ClientSnapshot,
        options: ViewPanelOptions,
        id: egui::Id,
        intents: &mut Vec<ClientIntent>,
    ) {
        ui.scope_builder(
            egui::UiBuilder::new().scope_id(id.with(options.content as u8).with(ui.layer_id())),
            |ui| {
                self.show_content_inner(ui, snapshot, options, id, intents);
            },
        );
    }

    fn show_content_inner(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &ClientSnapshot,
        options: ViewPanelOptions,
        panel_id: egui::Id,
        intents: &mut Vec<ClientIntent>,
    ) {
        if self.show_instrument_unavailable(ui, options.content) {
            return;
        }
        if options.content != PanelContent::Settings && !self.is_simulator() {
            self.show_header(ui, self.status(snapshot), options.direct_engineering_access);
        }
        let details = self.details();

        match &mut self.state {
            ViewState::TimeSeries { spec: view, panel } => {
                panel.show(ui, view, snapshot, &details, options.content, panel_id);
            }
            ViewState::VideoSource { spec: view, panel } => {
                panel.show(
                    ui,
                    &view.id,
                    snapshot,
                    VideoSourcePanelOptions {
                        preserve_square_pixels: view
                            .egui
                            .as_ref()
                            .is_none_or(|egui| egui.preserve_square_pixels),
                        show_tooltips: options.show_tooltips,
                        direct_engineering_access: options.direct_engineering_access,
                        content: options.content,
                    },
                    intents,
                    PixelPanelContext {
                        panel_id,
                        details: &details,
                    },
                );
            }
            ViewState::NdArray { spec: view, panel } => {
                show_read_only(
                    panel.as_mut(),
                    ui,
                    ndarray::NdArrayInput {
                        view_id: &view.id,
                        snapshot,
                        preserve_square_elements: view
                            .egui
                            .as_ref()
                            .is_none_or(|egui| egui.preserve_square_elements),
                        context: PixelPanelContext {
                            panel_id,
                            details: &details,
                        },
                    },
                    options.content,
                );
            }
            ViewState::DeformableMirror { panel, .. } => {
                let details = details.with_bindings(&[
                    ViewBinding::Layout,
                    ViewBinding::Demanded,
                    ViewBinding::CorrectionRole,
                    ViewBinding::ConstraintFeedback,
                ]);
                if options.content == PanelContent::Combined {
                    panel.show_surface(ui, &details);
                } else {
                    panel.show_values_content(
                        ui,
                        DeformableMirrorValues::Demanded,
                        &details,
                        options.content,
                    );
                }
            }
            ViewState::NodeProperties {
                spec: view,
                panel,
                simulator_settings,
            } => {
                panel.show(
                    ui,
                    snapshot,
                    view,
                    options.content,
                    &details,
                    simulator_settings.as_deref_mut(),
                );
            }
            ViewState::ComponentStatus(view) => {
                layout::show_panel_content(
                    ui,
                    egui::vec2(640.0, 480.0),
                    options.content,
                    panel_id,
                    |area, ui| match area {
                        layout::PanelArea::Display => {
                            ui.label(format!("Configured component · {}", view.component));
                            ui.label(
                                "Component status projection is unimplemented. PipeWire object and stream state are not runner lifecycle state.",
                            );
                        }
                        layout::PanelArea::Settings => details.show(ui),
                    },
                );
            }
        }
    }

    /// Shows the independently dockable DM engineering-shape control panel.
    pub fn show_dm_control(&mut self, ui: &mut egui::Ui) {
        self.show_dm_control_content(ui, PanelContent::Combined);
    }

    /// Reconciles offset outcomes even while the editor is hidden.
    pub fn update_dm_control(&mut self, rtc: &crate::rtc::RtcSnapshot) {
        if let Some(panel) = self.dm_mut() {
            panel.update_control(rtc);
        }
    }

    /// Reconcile hidden controls and their adoption deadline with egui's input time.
    pub fn update_dm_control_at(&mut self, rtc: &crate::rtc::RtcSnapshot, now: f64) {
        if let Some(panel) = self.dm_mut() {
            panel.update_control_at(rtc, now);
        }
    }

    pub fn sync_dm_settings(&mut self, graph: &crate::client::ClientSnapshot) {
        if let Some(control) = self
            .dm_mut()
            .and_then(|panel| panel.native_control.as_mut())
        {
            control.sync_settings(graph);
        }
    }

    /// Read-only shared shape-control state for host admission and inspection.
    pub fn dm_control_state(&self) -> Option<&crate::dm_control::ShapeControl> {
        self.dm().and_then(|panel| panel.control_state())
    }

    /// Apply an explicit contribution edit to the shared shape editor.
    pub fn edit_dm_control(
        &mut self,
        rtc: &crate::rtc::RtcSnapshot,
        session_matches: bool,
        edit: impl FnOnce(crate::dm_control::ShapeEdit<'_>) -> bool,
    ) {
        if let Some(panel) = self.dm_mut() {
            panel.edit_control(rtc, session_matches, edit);
        }
    }

    pub fn dm_actuator_range(&self, actuator: usize) -> Option<std::ops::RangeInclusive<f32>> {
        self.dm()?.control_actuator_range(actuator)
    }

    /// Keep observing an issued engineering offset while its editor is hidden.
    pub fn dm_control_awaiting_observation(&self) -> bool {
        self.dm()
            .is_some_and(|panel| panel.control_awaiting_observation())
    }

    /// Discard queued or prepared unsent edits when the editor closes; retain admitted requests.
    pub fn cancel_queued_dm_control_edit(&mut self) {
        if let Some(panel) = self.dm_mut() {
            panel.cancel_queued_control_edit();
        }
    }

    /// Associates a live offset edit with the exact admitted native request.
    pub fn set_dm_control_request(&mut self, request: crate::rtc::RtcRequest) {
        if let Some(panel) = self.dm_mut() {
            panel.set_control_request(request);
        }
    }
    /// Identity of the currently observed engineering-offset owner.
    pub fn dm_control_source(&self) -> Option<NodeIdentity> {
        self.dm().and_then(|panel| panel.control_source())
    }
    pub fn set_dm_control_error(&mut self, error: String) {
        if let Some(panel) = self.dm_mut() {
            panel.set_control_error(error);
        }
    }

    pub fn dm_shape_control_binding(&self) -> Option<&crate::dm_control::ShapeControlBinding> {
        match &self.state {
            ViewState::DeformableMirror { spec: view, .. } => view.native_shape_control.as_deref(),
            _ => None,
        }
    }

    pub fn show_live_dm_control_content(
        &mut self,
        ui: &mut egui::Ui,
        content: PanelContent,
        rtc: &crate::rtc::RtcSnapshot,
        session_matches: bool,
    ) {
        if self.show_instrument_unavailable(ui, content) {
            return;
        }
        if content != PanelContent::Settings {
            self.show_header(
                ui,
                self.native_dm_status(DeformableMirrorValues::EngineeringOffset)
                    .unwrap_or(layout::DATA_UNAVAILABLE),
                false,
            );
        }
        let details = self
            .details()
            .with_bindings(&[ViewBinding::Layout, ViewBinding::EngineeringOffset]);
        if let ViewState::DeformableMirror { spec, panel } = &mut self.state {
            panel.show_live_control_content(ui, &spec.id, &details, content, rtc, session_matches);
        }
    }

    /// Advance the bounded offset queue independently of painting.
    /// Reconcile current readback before calling; the host retains final admission.
    pub fn take_dm_control_action(
        &mut self,
        rtc: &crate::rtc::RtcSnapshot,
        session_matches: bool,
        now: f64,
    ) -> Option<RtcPanelAction> {
        let ViewState::DeformableMirror { spec, panel } = &mut self.state else {
            return None;
        };
        panel.take_control_action(&spec.id, rtc, session_matches, now)
    }

    /// Whether a presented control needs the existing queued/adoption repaint cadence.
    pub fn dm_control_needs_update(&self) -> bool {
        self.dm().is_some_and(|panel| panel.control_needs_update())
    }

    /// Shows the shape-control display or settings over the same preview draft.
    pub fn show_dm_control_content(&mut self, ui: &mut egui::Ui, content: PanelContent) {
        if self.show_instrument_unavailable(ui, content) {
            return;
        }
        let ViewState::DeformableMirror { .. } = &self.state else {
            ui.colored_label(
                ui.visuals().error_fg_color,
                "This configured view has no deformable-mirror control panel.",
            );
            return;
        };
        let details = self
            .details()
            .with_bindings(&[ViewBinding::Layout, ViewBinding::EngineeringOffset]);
        let id = egui::Id::unique(("operator-view-content", self.id(), "shape-control"));
        ui.scope_builder(
            egui::UiBuilder::new().scope_id(id.with(content as u8).with(ui.layer_id())),
            |ui| {
                if content != PanelContent::Settings {
                    self.show_header(ui, self.fixture_status(), false);
                }
                self.dm_mut()
                    .expect("deformable-mirror views must own control state")
                    .show_control_content(ui, &details, content);
            },
        );
    }

    /// Shows one independently dockable DM scientific value panel.
    pub fn show_dm_values(&mut self, ui: &mut egui::Ui, values: DeformableMirrorValues) {
        self.show_dm_values_content(ui, values, PanelContent::Combined);
    }

    /// Shows one DM value's display or settings over its independent presentation state.
    pub fn show_dm_values_content(
        &mut self,
        ui: &mut egui::Ui,
        values: DeformableMirrorValues,
        content: PanelContent,
    ) {
        let ViewState::DeformableMirror { .. } = &self.state else {
            ui.colored_label(
                ui.visuals().error_fg_color,
                "This configured view has no deformable-mirror value panel.",
            );
            return;
        };
        if self.show_instrument_unavailable(ui, content) {
            return;
        }
        let roles = if values == DeformableMirrorValues::Demanded {
            vec![
                ViewBinding::Layout,
                values.binding(),
                ViewBinding::CorrectionRole,
                ViewBinding::ConstraintFeedback,
            ]
        } else {
            vec![ViewBinding::Layout, values.binding()]
        };
        let details = self.details().with_bindings(&roles);
        let id = egui::Id::unique(("operator-view-content", self.id(), values));
        ui.scope_builder(
            egui::UiBuilder::new().scope_id(id.with(content as u8).with(ui.layer_id())),
            |ui| {
                if content != PanelContent::Settings {
                    if let Some(h) = self.product_health(values) {
                        h.schedule(ui);
                    }
                    self.show_header(
                        ui,
                        self.native_dm_status(values).unwrap_or_else(|| {
                            if values == DeformableMirrorValues::Residual {
                                layout::DATA_UNAVAILABLE
                            } else {
                                self.fixture_status()
                            }
                        }),
                        false,
                    );
                }
                let panel = self
                    .dm_mut()
                    .expect("deformable-mirror views must own value state");
                if content == PanelContent::Combined {
                    panel.show_values(ui, values, &details);
                } else {
                    panel.show_values_content(ui, values, &details, content);
                }
            },
        );
    }

    pub fn hide(&mut self, intents: &mut Vec<ClientIntent>) {
        self.stop_observations(intents, true);
    }

    /// Release observations for an inactive open tab while retaining chart history.
    pub fn pause_observations(&mut self, intents: &mut Vec<ClientIntent>) {
        self.stop_observations(intents, false);
    }

    fn stop_observations(&mut self, intents: &mut Vec<ClientIntent>, clear_history: bool) {
        match &mut self.state {
            ViewState::NodeProperties { spec, panel, .. } if !self.panel_preview => {
                panel.stop_progress(&spec.id, intents);
            }
            ViewState::VideoSource { spec, panel } => {
                panel.hide_observations(&spec.id, self.panel_preview, intents);
            }
            ViewState::NdArray { spec, panel } => {
                panel.hide_observations(&spec.id, self.panel_preview, intents);
            }
            ViewState::TimeSeries { spec, panel } => {
                if clear_history {
                    panel.clear();
                } else {
                    panel.pause_observation();
                }
                if !self.panel_preview {
                    intents.push(stop_observation_intent(
                        &spec.id,
                        chart_binding(spec),
                        ObservationKind::NdArray,
                    ));
                }
            }
            ViewState::DeformableMirror { spec, panel } => {
                panel.hide_observations(&spec.id, intents)
            }
            _ => {}
        }
    }

    pub fn kind(&self) -> &'static str {
        match &self.state {
            ViewState::VideoSource { .. } => "video_source",
            ViewState::NdArray { .. } => "ndarray",
            ViewState::DeformableMirror { .. } => "deformable_mirror_actuator_map",
            ViewState::ComponentStatus(_) => "component_status",
            ViewState::NodeProperties { .. } => "node_properties",
            ViewState::TimeSeries { .. } => "time_series",
        }
    }
}

fn resolve_source_match<'a>(
    snapshot: &'a ClientSnapshot,
    selection: &SourceMatchCriteria,
    eligible: impl Fn(&NodeSnapshot) -> bool,
) -> Option<&'a NodeSnapshot> {
    let mut matches = snapshot
        .nodes
        .iter()
        .filter(|node| eligible(node) && selection.matches(node));
    let selected = matches.next()?;
    matches.next().is_none().then_some(selected)
}

fn chart_binding(spec: &crate::operator_view::TimeSeriesView) -> ViewBinding {
    if spec.indicator().is_some() || spec.is_spectrum() {
        ViewBinding::Source
    } else {
        ViewBinding::Chart
    }
}

fn request_observation_intent(
    view_id: &str,
    binding: ViewBinding,
    kind: ObservationKind,
    source: NodeIdentity,
) -> ClientIntent {
    ClientIntent::RequestObservation {
        observation: ObservationId::new(view_id, binding),
        kind,
        source,
    }
}

fn stop_observation_intent(
    view_id: &str,
    binding: ViewBinding,
    kind: ObservationKind,
) -> ClientIntent {
    ClientIntent::StopObservation {
        observation: ObservationId::new(view_id, binding),
        kind,
    }
}

fn finite_panel_extent(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.max(1.0)
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod settings_tests;

// Workspace state carries only GUI declarations and display settings. In
// particular it cannot replay scientific metadata into a later native session.
fn same_dm_binding(
    saved: Option<&crate::operator_view::NativeDeformableMirrorDemand>,
    current: Option<&crate::operator_view::NativeDeformableMirrorDemand>,
) -> bool {
    // Pupil geometry and limits belong to the current instrument generation.
    // Compare only the declared fields that survive workspace serialization.
    match (saved, current) {
        (Some(a), Some(b)) => {
            a.source == b.source
                && a.units == b.units
                && a.expected_schema == b.expected_schema
                && a.layout == b.layout
        }
        (None, None) => true,
        _ => false,
    }
}

fn persistence_overlay(spec: &OverlaySpec) -> OverlaySpec {
    let mut spec = spec.clone();
    match &mut spec {
        OverlaySpec::ShackHartmannWavefrontSensor(view) if view.instrument.is_some() => {
            view.native_layout = None
        }
        OverlaySpec::PyramidWavefrontSensor(view) if view.instrument.is_some() => {
            view.native_layout = None
        }
        _ => {}
    }
    spec
}
