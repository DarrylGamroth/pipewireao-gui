//! Owned pixel products for disconnected WFS previews.

use crate::array_display::ScalarFrame;

#[derive(Clone, Debug, PartialEq)]
pub(in crate::view_panel) struct DetectorFrame {
    dimensions: [u32; 2],
    values: Vec<f64>,
    calibrated: bool,
}

impl DetectorFrame {
    pub(in crate::view_panel) fn new(
        dimensions: [u32; 2],
        values: Vec<f64>,
        calibrated: bool,
    ) -> Self {
        assert_eq!(
            values.len(),
            dimensions[0] as usize * dimensions[1] as usize
        );
        Self {
            dimensions,
            values,
            calibrated,
        }
    }
}

impl ScalarFrame for DetectorFrame {
    fn node_identity(&self) -> Option<crate::client::NodeIdentity> {
        None
    }
    fn columns(&self) -> u32 {
        self.dimensions[0]
    }
    fn rows(&self) -> u32 {
        self.dimensions[1]
    }
    fn sample_revision(&self) -> u64 {
        u64::from(self.calibrated)
    }
    fn format_label(&self) -> String {
        if self.calibrated {
            "Preview scalar pixels · illustrative background subtraction".to_owned()
        } else {
            "Preview Gray8".to_owned()
        }
    }
    fn validate(&self) -> Result<usize, String> {
        Ok(self.values.len())
    }
    fn value(&self, index: usize) -> f64 {
        self.values[index]
    }
    fn integer_values(&self) -> bool {
        !self.calibrated
    }
}
