//! Borrowed SHWFS presentation input shared by preview and owned native products.

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::view_panel) struct SensorStatistics {
    pub(in crate::view_panel) total: usize,
    pub(in crate::view_panel) valid: usize,
    pub(in crate::view_panel) mean_flux: f32,
    pub(in crate::view_panel) slope_rms_x: f32,
    pub(in crate::view_panel) slope_rms_y: f32,
    pub(in crate::view_panel) slope_rms: f32,
}

#[derive(Clone, Copy)]
pub(in crate::view_panel) struct SubapertureGeometry {
    pub center: [f32; 2],
    pub half_extent: [f32; 2],
}

pub(in crate::view_panel) trait ShackHartmannData {
    fn len(&self) -> usize;
    fn geometry(&self, index: usize) -> Option<SubapertureGeometry>;
    fn slope(&self, index: usize) -> Option<[f32; 2]>;
    fn flux(&self, index: usize) -> Option<f32>;
    fn validity(&self, index: usize) -> Option<bool>;
    fn slope_display(&self, index: usize) -> Option<[f32; 2]> {
        self.slope(index)
    }
    fn flux_display(&self, index: usize) -> Option<f32> {
        self.flux(index)
    }

    /// An explicit owner or preview-fixture summary; the GUI never reduces pixels or vectors.
    fn statistics(&self) -> Option<SensorStatistics>;
}
