//! Strict, GUI-owned operator-view configuration.
//!
//! The schema selects a closed set of semantic views. It is not an RTC
//! configuration, a transport protocol, or an arbitrary widget language.

mod colormap;
pub mod instrument;
mod model;
pub use colormap::{Colormap, ColormapCatalog, ScalarColormap};
mod validation;

pub use model::{
    BinaryIndicator, ComponentStatusView, ConfigLimits, CorrectionLoopBinding,
    DeformableMirrorActuatorMapView, DeformableMirrorEguiPresentation, FocalPlane, GroupSpec,
    LayoutPreset, MAX_NODE_PROPERTIES, MAX_SESSION_GRAPHS, NativeDeformableMirrorClearAperture,
    NativeDeformableMirrorDemand, NativeDeformableMirrorFeedback,
    NativeDeformableMirrorFeedbackProduct, NativeDeformableMirrorLimiter,
    NativeDeformableMirrorPupil, NativeDeformableMirrorPupilRegistration, NativeFrameAssociation,
    NativePyramidFlux, NativePyramidLayout, NativeShackHartmannLayout, NativeShackHartmannProduct,
    NativeShackHartmannProducts, NdArrayEguiPresentation, NdArrayMetadataIndicator,
    NdArrayRatatuiPresentation, NdArrayTerminalPresentation, NdArrayView,
    NodePropertiesEguiPresentation, NodePropertiesView, NodePropertySpec,
    OPERATOR_VIEW_SCHEMA_VERSION, OperatorViewDocument, OperatorViewSpec, OpticalClassification,
    OverlaySpec, PixelOutline, PreviewBinding, PyramidLayoutKind, PyramidOverlayEguiPresentation,
    PyramidWavefrontSensorOverlay, SessionBinding, ShackHartmannOverlayEguiPresentation,
    ShackHartmannWavefrontSensorOverlay, SourceBinding, SpotKind, TimeSeriesChannel,
    TimeSeriesEguiPresentation, TimeSeriesView, TriggerClassification, TriggerState,
    VideoEguiPresentation, VideoRatatuiPresentation, VideoSourceView, VideoTerminalPresentation,
    XyAxes,
};
pub use validation::{
    ConfigError, parse_and_validate, parse_and_validate_with_colormaps, validate,
};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod named_channel_tests;

#[cfg(not(target_arch = "wasm32"))]
pub use validation::{load_and_validate, parse_and_validate_at};
