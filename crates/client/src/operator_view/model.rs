//! Closed semantic view model.

use super::{ColormapCatalog, ScalarColormap};
use std::{num::NonZeroUsize, sync::Arc};

use serde::{Deserialize, Serialize};

/// Maintained operator-view YAML schema version.
///
/// Schema 11 adds owner-declared Zernike shape specifications.
pub const OPERATOR_VIEW_SCHEMA_VERSION: u16 = 11;

/// Maximum explicitly configured RTC graph query targets in one GUI document.
pub const MAX_SESSION_GRAPHS: usize = 16;

/// Caller-selected finite limits for one candidate document.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConfigLimits {
    /// Maximum count of views, groups, layout presets, or overlays, applied separately.
    pub max_views: NonZeroUsize,
    /// Maximum byte length of a logical identifier or an exact RTC graph name.
    pub max_identifier_bytes: NonZeroUsize,
    /// Maximum byte length of a title, layout preset name, or session discovery label.
    pub max_title_bytes: NonZeroUsize,
}

impl ConfigLimits {
    /// Operator-view limits shared by the desktop, browser, TUI, and bridge.
    pub const DEFAULT: Self = Self {
        max_views: NonZeroUsize::new(64).unwrap(),
        max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
        max_title_bytes: NonZeroUsize::new(160).unwrap(),
    };
}

/// One complete versioned operator-view document.
#[derive(Clone, Debug, PartialEq)]
pub struct OperatorViewDocument {
    schema_version: u16,
    colormap_files: Vec<String>,
    colormaps: Arc<ColormapCatalog>,
    session: Option<SessionBinding>,
    parameter: Box<[crate::artifact::ParameterBinding]>,
    group: Vec<GroupSpec>,
    layout_preset: Vec<LayoutPreset>,
    overlay: Vec<OverlaySpec>,
    view: Vec<OperatorViewSpec>,
}

impl OperatorViewDocument {
    pub fn colormap_files(&self) -> &[String] {
        &self.colormap_files
    }

    pub fn colormaps(&self) -> &Arc<ColormapCatalog> {
        &self.colormaps
    }

    /// Instrument-authored layout previews, in declaration order.
    pub fn layout_presets(&self) -> &[LayoutPreset] {
        &self.layout_preset
    }

    /// Compare the configuration that an Arrange preset change can leave in place.
    pub fn same_configuration_ignoring_layout_presets(&self, other: &Self) -> bool {
        let Self {
            schema_version,
            colormap_files,
            colormaps,
            session,
            parameter,
            group,
            layout_preset: _,
            overlay,
            view,
        } = self;
        *schema_version == other.schema_version
            && *colormap_files == other.colormap_files
            && *colormaps == other.colormaps
            && *session == other.session
            && *parameter == other.parameter
            && *group == other.group
            && *overlay == other.overlay
            && *view == other.view
    }

    /// Document schema version.
    pub const fn schema_version(&self) -> u16 {
        self.schema_version
    }

    /// Optional session discovery filter and explicit graph query targets.
    pub fn session(&self) -> Option<&SessionBinding> {
        self.session.as_ref()
    }

    /// Override an authored discovery label and validate the complete document.
    pub fn with_session_label(
        mut self,
        label: String,
        limits: ConfigLimits,
    ) -> Result<Self, super::ConfigError> {
        let session = self
            .session
            .as_mut()
            .ok_or(super::ConfigError::MissingSessionBinding)?;
        session.label = label;
        super::validate(&self, limits)?;
        Ok(self)
    }

    /// Declared native parameter targets; never inferred from scalar properties.
    pub fn parameters(&self) -> &[crate::artifact::ParameterBinding] {
        &self.parameter
    }

    /// Configured logical views in declaration order.
    pub fn views(&self) -> &[OperatorViewSpec] {
        &self.view
    }

    /// Append independently addressable analysis panels after the authored views.
    pub fn focal_analyses(&self) -> impl Iterator<Item = NdArrayView> + '_ {
        self.views().iter().filter_map(|view| {
            let OperatorViewSpec::NdArray(detector) = view else {
                return None;
            };
            detector.egui.as_ref()?.focal_plane.as_ref()?;
            let mut analysis = detector.clone();
            analysis.id = format!("analysis:{}", detector.id);
            while self.views().iter().any(|v| v.id() == analysis.id) {
                analysis.id.push(':');
            }
            analysis.title = format!("{} analysis", detector.title);
            analysis.egui.as_mut()?.open_on_start = false;
            Some(analysis)
        })
    }

    /// GUI navigation groups in declaration order; independent of RTC identity.
    pub fn groups(&self) -> &[GroupSpec] {
        &self.group
    }

    /// GUI display overlays in declaration order; no live compatibility claim.
    pub fn overlays(&self) -> &[OverlaySpec] {
        &self.overlay
    }
}

/// GUI-owned session discovery filter, graph queries and control references.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SessionBinding {
    /// Expected scientific instrument identity, checked after native verification.
    pub instrument: Option<String>,
    /// Exact discovery label filter; native session verification remains required.
    pub label: String,
    /// Exact RTC graph names for Properties queries, in declaration order.
    /// Empty or omitted means no configured graph queries or control targets.
    #[serde(default)]
    pub graphs: Vec<String>,
    /// Explicit presentation references to owner-published Boolean loop properties.
    #[serde(default)]
    pub correction_loops: Vec<CorrectionLoopBinding>,
}

/// Presentation binding only; the referenced published Boolean is authoritative.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CorrectionLoopBinding {
    /// Stable identity within the session's correction-loop namespace.
    pub id: String,
    /// Operator-facing title.
    pub title: String,
    /// Exact RTC graph declared in `session.graphs`.
    pub graph: String,
    /// Exact qualified scalar property, `node:property`.
    pub property: String,
}

/// A workspace preset refers to primary views by their stable configuration IDs.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LayoutPreset {
    pub name: String,
    pub template: crate::workspace::arrange::Template,
    pub views: Vec<String>,
}

/// Scientist-defined GUI navigation group, with no transport or control role.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GroupSpec {
    /// Stable identity within the GUI navigation group namespace.
    pub id: String,
    /// Human-readable navigation title.
    pub title: String,
    /// Optional containing group identity.
    pub parent: Option<String>,
}

/// Exact native source criteria, not a stable RTC or scientific identity.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SourceBinding {
    /// Require an explicit matching optical classification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optical_classification: Option<OpticalClassification>,
    /// Exact PipeWire `node.name` value.
    pub node_name: String,
    /// Exact PipeWire `media.name` value; not a port name or frame identity.
    pub media_name: String,
    /// Require an independent matching low/high electrical fact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_state: Option<TriggerState>,
}

/// Owner-classified optical content, independent of electrical trigger polarity.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub enum OpticalClassification {
    /// The exposure has no optical classification.
    Absent,
    /// The exposure contains fringes.
    Fringed,
    /// The exposure contains no fringes.
    Unfringed,
    /// The exposure mixes optical classes.
    Mixed,
}

/// Owner-classified electrical state over the complete exposure.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub enum TriggerClassification {
    /// The owner explicitly supplies no electrical classification.
    Absent,
    /// The exposure has a low electrical trigger state.
    Low,
    /// The exposure has a high electrical trigger state.
    High,
    /// The exposure mixes electrical trigger states.
    Mixed,
}

impl TriggerClassification {
    /// The low/high selector matched by this fact; absent and mixed match neither.
    pub const fn trigger_state(self) -> Option<TriggerState> {
        match self {
            Self::Low => Some(TriggerState::Low),
            Self::High => Some(TriggerState::High),
            _ => None,
        }
    }
}

impl From<TriggerState> for TriggerClassification {
    fn from(state: TriggerState) -> Self {
        match state {
            TriggerState::Low => Self::Low,
            TriggerState::High => Self::High,
        }
    }
}

/// Electrical trigger states selectable from validated per-buffer metadata.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub enum TriggerState {
    /// Owner-declared low electrical trigger state.
    Low,
    /// Owner-declared high electrical trigger state.
    High,
}

/// GUI-only component/product declaration with no native resolution contract.
///
/// These names document preview products; they do not select fixture content,
/// establish scientific identity, or authorize observations or mutations.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PreviewBinding {
    /// Configured illustrative component name, not an RTC target identity.
    pub component: String,
    /// Configured illustrative product name, not a PipeWire port or media name.
    pub product: String,
}

const fn default_true() -> bool {
    true
}

fn default_image_colormap() -> ScalarColormap {
    ScalarColormap::Grayscale
}

/// Graphical presentation defaults for a generic `Video/Source` view.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VideoEguiPresentation {
    /// Whether the panel is initially visible.
    #[serde(default = "default_true")]
    pub open_on_start: bool,
    /// Initial image colormap.
    #[serde(default = "default_image_colormap")]
    pub colormap: ScalarColormap,
    /// Whether detector pixels retain square visual aspect.
    #[serde(default = "default_true")]
    pub preserve_square_pixels: bool,
    /// Initial raw scalar readouts and measurement scope.
    #[serde(default)]
    pub measurements: crate::array_display::Measurements,
}

/// Terminal disposition for a generic `Video/Source` view.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VideoRatatuiPresentation {
    /// Terminal handling; quantitative pixel rendering is not implied.
    pub presentation: VideoTerminalPresentation,
}

/// Maintained terminal dispositions for a generic `Video/Source` view.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum VideoTerminalPresentation {
    /// Present bounded statistics and hand off image inspection.
    Statistics,
    /// Report that graphical inspection is required.
    GraphicalHandoff,
}

/// One generic PipeWire `Video/Source` view.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VideoSourceView {
    /// Stable view identity independent of title.
    pub id: String,
    /// Human-readable title.
    pub title: String,
    /// Optional GUI navigation group identity.
    pub group: Option<String>,
    /// Optional declared pixel-display overlay identity.
    pub overlay: Option<String>,
    /// Native Video/Source selection criteria.
    pub source: SourceBinding,
    /// Optional graphical presentation defaults.
    pub egui: Option<VideoEguiPresentation>,
    /// Optional terminal disposition.
    pub ratatui: Option<VideoRatatuiPresentation>,
}

/// Graphical presentation defaults for a scalar ndarray image.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NdArrayEguiPresentation {
    /// Whether the panel is initially visible.
    #[serde(default = "default_true")]
    pub open_on_start: bool,
    /// Initial scalar colormap.
    #[serde(default = "default_image_colormap")]
    pub colormap: ScalarColormap,
    /// Whether array elements retain square visual aspect.
    #[serde(default = "default_true")]
    pub preserve_square_elements: bool,
    /// Calibrated focal-plane products registered to this detector.
    pub focal_plane: Option<Box<FocalPlane>>,
    /// Optional boundary drawn in the configured detector's pixel coordinates.
    pub pixel_outline: Option<PixelOutline>,
    /// Optional owner-published binary fact for the displayed acquisition.
    pub metadata_indicator: Option<Box<NdArrayMetadataIndicator>>,
    /// Initial raw scalar readouts and measurement scope.
    #[serde(default)]
    pub measurements: crate::array_display::Measurements,
}

/// One-based column and row predictions in graph aperture order.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FocalPlane {
    pub detector_schema: String,
    pub detector_shape: [u32; 2],
    pub kind: SpotKind,
    pub spots: SourceBinding,
    pub registration: Option<SourceBinding>,
    #[serde(default)]
    pub predicted_xy: Vec<[f64; 2]>,
    pub aperture_px: Option<f64>,
}

impl FocalPlane {
    pub(crate) const MAX_SPOTS: usize = 256;

    pub(crate) fn contains(&self, [x, y]: [f64; 2]) -> bool {
        let [rows, columns] = self.detector_shape;
        (0.5..=f64::from(columns) + 0.5).contains(&x) && (0.5..=f64::from(rows) + 0.5).contains(&y)
    }
}

/// Select the owner's measurement and optional registration schemas explicitly.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SpotKind {
    SatelliteOrders,
    AperturePhotometry,
}

/// One binary metadata row matched to the image's acquisition identity.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NdArrayMetadataIndicator {
    /// Exact source of the scalar fact.
    pub source: SourceBinding,
    /// Exact schema for the scalar flag.
    pub expected_schema: String,
    /// Metadata row label.
    pub label: String,
    /// Display value for a zero flag.
    pub zero: String,
    /// Display value for a one flag.
    pub one: String,
}

/// One outline in full-frame pixel-edge coordinates, with the origin at the
/// top left and the closing edge implicit.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PixelOutline {
    pub label: String,
    /// Width and height of the registered source.
    pub dimensions: [u32; 2],
    pub vertices: Vec<[u32; 2]>,
}

/// Terminal disposition for a scalar ndarray image.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NdArrayRatatuiPresentation {
    /// Terminal handling; quantitative rendering is not implied.
    pub presentation: NdArrayTerminalPresentation,
}

/// Maintained terminal dispositions for a scalar ndarray image.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum NdArrayTerminalPresentation {
    /// Present bounded statistics and hand off array inspection.
    Statistics,
    /// Report that graphical inspection is required.
    GraphicalHandoff,
}

/// One scalar ndarray image, optionally selected by an owner-published plane name.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NdArrayView {
    /// Inclusive upper digitizer code of this source, independent of storage width.
    pub detector_max_adu: Option<std::num::NonZeroU16>,
    /// Stable view identity independent of title.
    pub id: String,
    /// Human-readable title.
    pub title: String,
    /// Optional GUI navigation group identity.
    pub group: Option<String>,
    /// Optional declared pixel-display overlay identity.
    pub overlay: Option<String>,
    /// Native ndarray output-source selection criteria.
    pub source: SourceBinding,
    /// Source-owned leading-axis plane name; requires `expected_schema`.
    pub plane_name: Option<String>,
    /// Exact owner schema for a named-plane selection.
    pub expected_schema: Option<String>,
    /// Optional graphical presentation defaults.
    pub egui: Option<NdArrayEguiPresentation>,
    /// Optional terminal disposition.
    pub ratatui: Option<NdArrayRatatuiPresentation>,
}

/// Display defaults shared by references to a Shack-Hartmann overlay.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ShackHartmannOverlayEguiPresentation {
    /// Whether compatible slope pairs are initially drawn as quiver arrows.
    pub show_quiver: bool,
}

/// GUI-owned Shack-Hartmann overlay declaration for pixel products.
///
/// Association does not establish live sample coherence, detector registration,
/// source projection, or authority to request native observations.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ShackHartmannWavefrontSensorOverlay {
    /// Component key in the verified session instrument definition.
    pub instrument: Option<String>,
    /// Stable identity within the GUI overlay namespace.
    pub id: String,
    /// Explicit static registration for native raw detector pixels.
    pub native_layout: Option<NativeShackHartmannLayout>,
    pub native_products: Option<Box<NativeShackHartmannProducts>>,
    /// Prepared subaperture layout.
    pub layout: Option<PreviewBinding>,
    /// Paired interleaved slope vector.
    pub slopes: Option<PreviewBinding>,
    /// Subaperture flux vector.
    pub flux: Option<PreviewBinding>,
    /// Subaperture validity vector.
    pub validity: Option<PreviewBinding>,
    /// Optional graphical display defaults, independent of panel visibility.
    pub egui: Option<ShackHartmannOverlayEguiPresentation>,
}

/// Static detector geometry declared against one exact native ndarray schema.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NativeShackHartmannLayout {
    pub expected_schema: String,
    /// Native rows and columns.
    pub detector_shape: [u32; 2],
    /// Region height and width in detector pixels.
    pub subaperture_shape: [u32; 2],
    /// Zero-based native [row, column] origins in declared owner order.
    pub subaperture_origins: Vec<[u32; 2]>,
}

/// One explicitly selected scientific product in the declared source group.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NativeShackHartmannProduct {
    pub source: SourceBinding,
    pub expected_schema: String,
}

/// GUI presentation bindings for frame-associated native sensing products.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NativeShackHartmannProducts {
    pub source_group: String,
    pub frame_association: NativeFrameAssociation,
    /// Native X/Y slope to normalized full-detector X/Y displacement.
    pub slope_to_image: [f32; 2],
    pub slope_units: String,
    /// Glyph conversion only; readouts retain the native flux value.
    pub flux_display_scale: f32,
    pub flux_units: String,
    pub slopes: NativeShackHartmannProduct,
    pub flux: NativeShackHartmannProduct,
    pub validity: NativeShackHartmannProduct,
    /// Optional owner-published frame-associated F32[8] summary.
    pub summary: Option<NativeShackHartmannProduct>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum NativeFrameAssociation {
    SpaHeaderSequence,
    /// Match the publication sequence and the complete owner-published acquisition identity.
    SpaHeaderSequenceAndAcquisitionIdentity,
}

/// Explicit native DM vector with owner-declared schema, units and source order.
/// The containing field selects demanded, applied, offset or residual semantics.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NativeDeformableMirrorDemand {
    pub source: SourceBinding,
    pub expected_schema: String,
    /// Display label for unchanged native values; no unit conversion.
    pub units: String,
    pub layout: crate::actuator_layout::ActuatorLayout,
    /// Command-indexed Cartesian normalized-pupil x/y from the verified owner.
    #[serde(skip)]
    pub pupil_coordinates: Option<Vec<[f64; 2]>>,
    /// Owner registration from native mirror axes into optical pupil coordinates.
    #[serde(skip)]
    pub pupil_registration: Option<NativeDeformableMirrorPupilRegistration>,
    /// Optical aperture from the verified owner; never a mechanical mirror edge.
    #[serde(skip)]
    pub pupil: Option<NativeDeformableMirrorPupil>,
    /// Usable mirror aperture from the verified owner, independently of illumination.
    #[serde(skip)]
    pub clear_aperture: Option<NativeDeformableMirrorClearAperture>,
    /// Verified owner command bounds, only when this product uses command units.
    /// Display metadata; it does not grant command authority.
    #[serde(skip)]
    pub limiter: Option<NativeDeformableMirrorLimiter>,
}

/// Published rigid/reflected pupil registration; command indices never change.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NativeDeformableMirrorPupilRegistration {
    /// Native actuator pitch in normalized pupil-radius units.
    pub actuator_pitch_pupil_radius: f64,
    /// Counterclockwise rotation from reflected native axes to optical axes.
    pub rotation_deg: f64,
    /// Reflect native Cartesian y before applying the rotation.
    pub flip_y: bool,
    /// Native pupil center [dx,dy] in actuator pitches.
    pub offset_actuators: [f64; 2],
}

impl NativeDeformableMirrorPupilRegistration {
    pub(crate) fn pupil_center(self) -> [f64; 2] {
        self.offset_actuators
            .map(|offset| self.actuator_pitch_pupil_radius * offset)
    }

    /// Invert P = R(theta) diag(1,s) (V - pitch*offset), in Cartesian axes.
    pub(crate) fn native_position(self, pupil: [f64; 2]) -> [f64; 2] {
        let (sin, cos) = (self.rotation_deg % 360.0).to_radians().sin_cos();
        let sign = if self.flip_y { -1.0 } else { 1.0 };
        let center = self.pupil_center();
        [
            cos * pupil[0] + sin * pupil[1] + center[0],
            sign * (-sin * pupil[0] + cos * pupil[1]) + center[1],
        ]
    }
}

/// Owner-published circular clear aperture centered on the native mirror origin,
/// with radius in normalized pupil-radius units.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NativeDeformableMirrorClearAperture {
    pub radius: f64,
}

/// Owner-published circular optical pupil in normalized-pupil coordinates.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NativeDeformableMirrorPupil {
    /// Positive outer optical aperture radius.
    pub outer_radius: f64,
    /// Central obstruction radius; zero denotes an unobstructed pupil.
    pub inner_radius: f64,
}

/// Optional frame-associated owner feedback in the demanded vector's command order.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NativeDeformableMirrorFeedback {
    /// Acquisition Header association, requiring matching sequence and timestamp.
    pub frame_association: NativeFrameAssociation,
    /// Native residual units; identical to demanded command units.
    pub units: String,
    /// Rank-one U8 owner assignment codes in command order.
    pub correction_role: NativeDeformableMirrorFeedbackProduct,
    /// Rank-one F32 requested minus demanded residual in command order.
    pub constraint_feedback: NativeDeformableMirrorFeedbackProduct,
    /// Owner-declared constraint semantics and bounds.
    pub limiter: NativeDeformableMirrorLimiter,
}

/// One explicitly selected owner feedback stream.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NativeDeformableMirrorFeedbackProduct {
    /// Exact native source selectors.
    pub source: SourceBinding,
    /// Exact owner schema, validated on every incoming sample.
    pub expected_schema: String,
}

/// Only amplitude clipping is admitted; other constraint kinds need owner semantics.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NativeDeformableMirrorLimiter {
    /// Scalar amplitude bounds, with other constraint kinds disabled.
    Amplitude {
        /// Lower command bound for each actuator.
        lower: Vec<f32>,
        /// Upper command bound for each actuator.
        upper: Vec<f32>,
    },
}

/// Display defaults shared by references to a pyramid wavefront-sensor overlay.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PyramidOverlayEguiPresentation {
    /// Whether prepared pupil regions are initially displayed.
    pub show_regions: bool,
    /// Whether prepared region centers are initially displayed.
    pub show_region_centers: bool,
}

/// GUI-owned pyramid wavefront-sensor overlay declaration for pixel products.
///
/// Association does not establish live sample coherence, detector registration,
/// source projection, or authority to request native observations.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PyramidWavefrontSensorOverlay {
    /// Component key in the verified session instrument definition.
    pub instrument: Option<String>,
    /// Stable identity within the GUI overlay namespace.
    pub id: String,
    /// Explicit static registration for owner-published detector pixels.
    pub native_layout: Option<NativePyramidLayout>,
    /// Optional owner-published, frame-associated four-pupil flux product.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_flux: Option<NativePyramidFlux>,
    /// Prepared pupil-region declaration.
    pub regions: Option<PreviewBinding>,
    /// Pupil-region flux declaration.
    pub flux: Option<PreviewBinding>,
    /// Optional graphical display defaults, independent of panel visibility.
    pub egui: Option<PyramidOverlayEguiPresentation>,
}

/// Owner-published F64 four-pupil flux, in the native layout's pupil order.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NativePyramidFlux {
    pub source: SourceBinding,
    pub expected_schema: String,
    pub units: String,
}

/// Four owner-declared rectangular pupils, in zero-based detector row/column order.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NativePyramidLayout {
    /// Exact owner geometry kind.
    pub kind: PyramidLayoutKind,
    /// Exact detector ndarray schema; no registration on other pixel sources.
    pub expected_schema: String,
    /// Full detector dimensions in rows and columns.
    pub detector_shape: [u32; 2],
    /// Common pupil-region dimensions in rows and columns.
    pub pupil_shape: [u32; 2],
    /// Four origins in owner-declared pupil order, using zero-based row/column.
    pub pupil_origins: [[u32; 2]; 4],
}

/// Discriminator for the owner-published pyramid layout.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PyramidLayoutKind {
    /// Four rectangular pyramid pupil regions.
    Pyramid,
}

/// Closed registry of supported GUI pixel-display overlays.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OverlaySpec {
    /// Shack-Hartmann layout, slopes, flux, and validity display overlay.
    ShackHartmannWavefrontSensor(ShackHartmannWavefrontSensorOverlay),
    /// Pyramid prepared pupil regions and flux display overlay.
    PyramidWavefrontSensor(PyramidWavefrontSensorOverlay),
}

impl OverlaySpec {
    pub(crate) fn instrument(&self) -> Option<&str> {
        match self {
            Self::ShackHartmannWavefrontSensor(v) => v.instrument.as_deref(),
            Self::PyramidWavefrontSensor(v) => v.instrument.as_deref(),
        }
    }

    pub(crate) fn has_native_layout(&self) -> bool {
        match self {
            Self::ShackHartmannWavefrontSensor(v) => v.native_layout.is_some(),
            Self::PyramidWavefrontSensor(v) => v.native_layout.is_some(),
        }
    }

    /// Stable overlay identity, separate from view and group identities.
    pub fn id(&self) -> &str {
        match self {
            Self::ShackHartmannWavefrontSensor(overlay) => &overlay.id,
            Self::PyramidWavefrontSensor(overlay) => &overlay.id,
        }
    }

    /// Declared bindings: layout/slopes/flux/validity for Shack-Hartmann,
    /// or regions/flux for pyramid, in those orders.
    pub fn bindings(&self) -> Vec<&PreviewBinding> {
        match self {
            Self::ShackHartmannWavefrontSensor(overlay) => vec![
                overlay.layout.as_ref(),
                overlay.slopes.as_ref(),
                overlay.flux.as_ref(),
                overlay.validity.as_ref(),
            ]
            .into_iter()
            .flatten()
            .collect(),
            Self::PyramidWavefrontSensor(overlay) => [&overlay.regions, &overlay.flux]
                .into_iter()
                .flatten()
                .collect(),
        }
    }
}

/// Graphical presentation defaults for a deformable-mirror view.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DeformableMirrorEguiPresentation {
    /// Initial scalar palette for every DM product and shape preview.
    #[serde(default = "ScalarColormap::blue_white_red")]
    pub colormap: ScalarColormap,
    /// Whether the panel is initially visible.
    pub open_on_start: bool,
}

/// One physical deformable-mirror actuator-map view.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DeformableMirrorActuatorMapView {
    /// Component key in the verified session instrument definition.
    pub instrument: Option<String>,
    /// Unresolved transport bindings; scientific arrays belong to the RTC owner.
    #[serde(skip)]
    pub instrument_bindings: Option<Box<super::instrument::InstrumentDmBindings>>,
    /// Stable view identity.
    pub id: String,
    /// Read-only native demanded vector and its declared source-grid ordering.
    pub native_demanded: Option<Box<NativeDeformableMirrorDemand>>,
    /// Read-only simulator-adopted command vector in its declared source order.
    pub native_applied: Option<Box<NativeDeformableMirrorDemand>>,
    /// Read-only graph-adopted engineering-offset parameter output.
    pub native_engineering_offset: Option<Box<NativeDeformableMirrorDemand>>,
    /// Read-only owner-published residual vector in its declared source order.
    #[serde(default)]
    pub native_residual: Option<Box<NativeDeformableMirrorDemand>>,
    /// Resolved RTC parameter binding and owner-declared bases; never read from YAML.
    #[serde(skip)]
    pub native_shape_control: Option<Box<crate::dm_control::ShapeControlBinding>>,
    /// Optional correction assignment and amplitude constraint feedback.
    pub native_feedback: Option<Box<NativeDeformableMirrorFeedback>>,
    /// Human-readable title.
    pub title: String,
    /// Optional GUI navigation group identity.
    pub group: Option<String>,
    /// Immutable physical actuator layout.
    pub layout: Option<PreviewBinding>,
    /// Demanded physical actuator vector.
    pub demanded: Option<PreviewBinding>,
    /// Applied physical actuator vector.
    pub applied: Option<PreviewBinding>,
    /// Active engineering-offset vector.
    pub engineering_offset: Option<PreviewBinding>,
    /// Optional graphical presentation defaults.
    pub egui: Option<DeformableMirrorEguiPresentation>,
}

/// Maximum scalar fields in one read-only node-properties panel.
pub const MAX_NODE_PROPERTIES: usize = 64;

/// One exact node-info or observed scalar Props name to display.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NodePropertySpec {
    /// Exact owner-published property name.
    pub name: String,
    /// Operator-visible label.
    pub title: String,
    /// Optional display metadata; never a conversion or inferred unit.
    pub units: Option<String>,
}

/// Initial presentation of a read-only node-properties panel.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NodePropertiesEguiPresentation {
    /// Whether the panel is initially visible.
    pub open_on_start: bool,
}

/// Read-only projection of one exact observed PipeWire node.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NodePropertiesView {
    /// Stable view identity.
    pub id: String,
    /// Operator-visible panel title.
    pub title: String,
    /// Optional GUI navigation group.
    pub group: Option<String>,
    /// Exact node.name and media.name selectors, independent of media class.
    pub source: SourceBinding,
    /// Ordered, bounded read-only property declarations in the main display.
    pub properties: Vec<NodePropertySpec>,
    /// Optional read-only rows in Settings, within the same panel field budget.
    #[serde(default)]
    pub settings_properties: Vec<NodePropertySpec>,
    /// Offer owner-described startup settings through the simulator management service.
    #[serde(default)]
    pub simulator_settings: bool,
    /// Optional initial visibility.
    pub egui: Option<NodePropertiesEguiPresentation>,
}

/// Unimplemented component-status surface; not a discovered RTC status target.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ComponentStatusView {
    /// Stable view identity.
    pub id: String,
    /// Human-readable title.
    pub title: String,
    /// Optional GUI navigation group identity.
    pub group: Option<String>,
    /// GUI-only component declaration with no RTC endpoint mapping.
    pub component: String,
}

/// One scalar channel in an owner-published ndarray frame.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TimeSeriesChannel {
    /// Zero-based row-major logical element index, independent of storage layout.
    pub index: usize,
    /// Owner-declared quantitative label.
    pub title: String,
}

/// Graphical presentation of an owner measurement.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TimeSeriesEguiPresentation {
    /// Whether the panel is initially visible.
    pub open_on_start: bool,
    /// Show the current state of a single Bool8 or U8 element.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indicator: Option<Box<BinaryIndicator>>,
}

/// Labels for the two states of an owner-published flag.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BinaryIndicator {
    /// Label shown for a published value of 0.
    pub zero: String,
    /// Label shown for a published value of 1.
    pub one: String,
    /// Mark the last value stale after this many milliseconds without a new sample.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_after_ms: Option<std::num::NonZeroU32>,
}

/// Same-frame X/Y projection of channels in a generic measurement history.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct XyAxes {
    /// Logical ndarray indices, each declared in `channels`.
    pub x_index: usize,
    /// Logical index of the Y channel.
    pub y_index: usize,
    /// X axis title.
    pub x_axis_title: String,
    /// Y axis title.
    pub y_axis_title: String,
    /// Labels only: input values are never converted.
    pub x_units: String,
    /// Y input units without numerical conversion.
    pub y_units: String,
    /// Whether one unit has the same screen distance on each axis.
    #[serde(default)]
    pub equal_axes: bool,
    /// Optional fixed X bounds [minimum, maximum] in the input units.
    #[serde(default)]
    pub x_range: Option<[f64; 2]>,
    /// Optional fixed Y bounds, declared together with `x_range`.
    #[serde(default)]
    pub y_range: Option<[f64; 2]>,
}

/// Generic history of already measured scalar channels from one ndarray stream.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TimeSeriesView {
    /// Stable view identity.
    pub id: String,
    /// Operator-visible panel title.
    pub title: String,
    /// Optional GUI navigation group.
    pub group: Option<String>,
    /// Exact native observation selectors.
    pub source: SourceBinding,
    /// Exact owner schema checked on every frame.
    pub expected_schema: String,
    /// Channels sampled together from each owned frame.
    #[serde(default)]
    pub channels: Vec<TimeSeriesChannel>,
    /// Source field names for a waveform; alternative to numeric channels or X/Y.
    pub channel_names: Option<Vec<String>>,
    /// Source field names in X/Y order; alternative to waveform selections.
    pub xy_channels: Option<[String; 2]>,
    /// Equal axis scale for a named X/Y view; source values are never converted.
    pub xy_equal_axes: Option<bool>,
    /// Optional same-frame X/Y chart using the existing bounded history.
    pub xy_axes: Option<XyAxes>,
    /// Explicit raw-view units. Named views resolve units from the source.
    #[serde(default)]
    pub units: String,
    /// Vertical plot presentation title.
    #[serde(default = "default_value_axis_title")]
    pub y_axis_title: String,
    /// Horizontal plot axis title.
    #[serde(default = "default_time_axis_title")]
    pub time_axis_title: String,
    /// Optional model period; elapsed time uses Header sequence differences.
    pub sample_period_seconds: Option<f64>,
    /// Maximum retained frames, from 1 through 65536.
    #[serde(default = "default_history_capacity")]
    pub history_capacity: usize,
    /// Optional graphical presentation.
    pub egui: Option<TimeSeriesEguiPresentation>,
}

impl TimeSeriesView {
    pub(crate) fn is_spectrum(&self) -> bool {
        self.expected_schema == crate::schemas::WELCH_PSD_F64_V1
    }

    pub(crate) fn indicator(&self) -> Option<&BinaryIndicator> {
        self.egui.as_ref()?.indicator.as_deref()
    }

    pub(crate) fn named_channels(&self) -> Option<&[String]> {
        self.channel_names
            .as_deref()
            .or_else(|| self.xy_channels.as_ref().map(|names| names.as_slice()))
    }

    pub(crate) fn is_xy(&self) -> bool {
        self.xy_axes.is_some() || self.xy_channels.is_some()
    }

    pub(crate) fn channel_count(&self) -> usize {
        self.named_channels()
            .map_or(self.channels.len(), <[String]>::len)
    }

    pub(crate) fn equal_axes(&self) -> bool {
        self.xy_equal_axes
            .unwrap_or_else(|| self.xy_axes.as_ref().is_some_and(|axes| axes.equal_axes))
    }
}

fn default_value_axis_title() -> String {
    "Value".into()
}

fn default_time_axis_title() -> String {
    "Elapsed time (s)".into()
}

const fn default_history_capacity() -> usize {
    2048
}

/// Closed registry of supported logical view kinds.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OperatorViewSpec {
    /// Generic PipeWire `Video/Source` inspection and controls.
    VideoSource(VideoSourceView),
    /// Quantitative scalar ndarray inspection, including named leading-axis planes.
    #[serde(rename = "ndarray")]
    NdArray(NdArrayView),
    /// Physical deformable-mirror actuator layout and values.
    DeformableMirrorActuatorMap(DeformableMirrorActuatorMapView),
    /// Component status placeholder; live projection remains unimplemented.
    ComponentStatus(ComponentStatusView),
    /// Read-only node-info and observed scalar Props.
    NodeProperties(NodePropertiesView),
    /// Read-only time series of owner-published scalar channels.
    TimeSeries(TimeSeriesView),
}

impl OperatorViewSpec {
    /// Optional pixel-display overlay; other view kinds cannot declare one.
    pub fn overlay(&self) -> Option<&str> {
        match self {
            Self::VideoSource(view) => view.overlay.as_deref(),
            Self::NdArray(view) => view.overlay.as_deref(),
            Self::DeformableMirrorActuatorMap(_)
            | Self::ComponentStatus(_)
            | Self::NodeProperties(_)
            | Self::TimeSeries(_) => None,
        }
    }

    /// Optional GUI navigation group, independent of scientific binding.
    pub fn group(&self) -> Option<&str> {
        match self {
            Self::VideoSource(view) => view.group.as_deref(),
            Self::NdArray(view) => view.group.as_deref(),
            Self::DeformableMirrorActuatorMap(view) => view.group.as_deref(),
            Self::ComponentStatus(view) => view.group.as_deref(),
            Self::NodeProperties(view) => view.group.as_deref(),
            Self::TimeSeries(view) => view.group.as_deref(),
        }
    }

    /// Stable view identity.
    pub fn id(&self) -> &str {
        match self {
            Self::VideoSource(view) => &view.id,
            Self::NdArray(view) => &view.id,
            Self::DeformableMirrorActuatorMap(view) => &view.id,
            Self::ComponentStatus(view) => &view.id,
            Self::NodeProperties(view) => &view.id,
            Self::TimeSeries(view) => &view.id,
        }
    }

    pub(super) fn title(&self) -> &str {
        match self {
            Self::VideoSource(view) => &view.title,
            Self::NdArray(view) => &view.title,
            Self::DeformableMirrorActuatorMap(view) => &view.title,
            Self::ComponentStatus(view) => &view.title,
            Self::NodeProperties(view) => &view.title,
            Self::TimeSeries(view) => &view.title,
        }
    }
}

// Decode reference bindings before strict native types: no invented geometry is
// needed to represent a document awaiting its verified owner definition.
#[derive(Deserialize)]
#[serde(remote = "OperatorViewDocument", deny_unknown_fields)]
struct DocumentFields {
    schema_version: u16,
    #[serde(default)]
    colormap_files: Vec<String>,
    #[serde(skip)]
    colormaps: Arc<ColormapCatalog>,
    session: Option<SessionBinding>,
    #[serde(default)]
    parameter: Box<[crate::artifact::ParameterBinding]>,
    #[serde(default)]
    group: Vec<GroupSpec>,
    #[serde(default)]
    layout_preset: Vec<LayoutPreset>,
    #[serde(default)]
    overlay: Vec<OverlaySpec>,
    view: Vec<OperatorViewSpec>,
}
impl<'de> Deserialize<'de> for OperatorViewDocument {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut value = serde_yaml_ng::Value::deserialize(deserializer)?;
        let bindings =
            super::instrument::extract_bindings(&mut value).map_err(serde::de::Error::custom)?;
        let mut document = DocumentFields::deserialize(value).map_err(serde::de::Error::custom)?;
        for (index, binding) in bindings {
            if let OperatorViewSpec::DeformableMirrorActuatorMap(view) = &mut document.view[index] {
                view.instrument_bindings = Some(Box::new(binding));
            }
        }
        Ok(document)
    }
}
impl OperatorViewDocument {
    pub(super) fn views_mut(&mut self) -> &mut [OperatorViewSpec] {
        &mut self.view
    }
    pub(super) fn overlays_mut(&mut self) -> &mut [OverlaySpec] {
        &mut self.overlay
    }
}

impl ShackHartmannWavefrontSensorOverlay {
    pub(super) fn bindings_present(&self) -> bool {
        self.layout.is_some()
            || self.slopes.is_some()
            || self.flux.is_some()
            || self.validity.is_some()
    }
}

impl OperatorViewDocument {
    pub(super) fn resolve_colormaps(&mut self, catalog: ColormapCatalog) -> Result<(), String> {
        for view in &mut self.view {
            let colormap = match view {
                OperatorViewSpec::VideoSource(view) => view.egui.as_mut().map(|v| &mut v.colormap),
                OperatorViewSpec::NdArray(view) => view.egui.as_mut().map(|v| &mut v.colormap),
                OperatorViewSpec::DeformableMirrorActuatorMap(view) => {
                    view.egui.as_mut().map(|v| &mut v.colormap)
                }
                _ => None,
            };
            if let Some(colormap) = colormap {
                *colormap = catalog
                    .resolve(colormap.id())
                    .ok_or_else(|| format!("Unknown colormap {:?}", colormap.id()))?;
            }
        }
        self.colormaps = Arc::new(catalog);
        Ok(())
    }
}
