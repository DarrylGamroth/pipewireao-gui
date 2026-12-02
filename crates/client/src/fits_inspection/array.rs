use crate::array_display::ScalarFrame;
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

/// Maximum owned decoded array extent, shared with native read admission.
pub const MAX_DECODED_BYTES: usize = 256 * 1024 * 1024;
/// Maximum number of cards returned for one selected HDU.
pub const MAX_HEADER_CARDS: usize = 4096;
static REVISION: AtomicU64 = AtomicU64::new(1);
fn revision() -> u64 {
    REVISION.fetch_add(1, Ordering::Relaxed)
}

/// Target-neutral metadata for one ordinary image HDU.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InspectionDataset {
    /// Physical zero-based FITS HDU number.
    pub index: usize,
    /// Source extension name or fallback HDU label.
    pub name: String,
    /// Logical NAXIS1, NAXIS2, … extents; first axis varies fastest.
    pub shape: Vec<usize>,
    /// Declared BUNIT, without conversion.
    pub units: Option<String>,
    /// Original BITPIX storage type; values may include decoded BSCALE/BZERO.
    pub source_type: String,
    /// Selected source header attributes.
    pub attributes: BTreeMap<String, String>,
    /// Ordered FITS header cards for the selected image HDU.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub header: Vec<String>,
}

/// Checked owned f64 samples and a two-dimensional view of the selected axes.
#[derive(Debug)]
pub struct InspectionArray {
    dataset: InspectionDataset,
    values: Vec<f64>,
    coordinates: Vec<usize>,
    strides: Vec<usize>,
    axes: [usize; 3],
    offset: usize,
    revision: u64,
}

impl InspectionArray {
    /// Validate all extents and the 256 MiB decoded bound before adoption.
    /// NaN and infinity remain available to hover and finite-sample measurements.
    pub fn new(dataset: InspectionDataset, values: Vec<f64>) -> Result<Self, String> {
        if !(1..=8).contains(&dataset.shape.len()) {
            return Err("FITS inspection supports rank 1–8".into());
        }
        let count = dataset
            .shape
            .iter()
            .try_fold(1usize, |count, &extent| {
                if extent == 0 {
                    None
                } else {
                    count.checked_mul(extent)
                }
            })
            .filter(|count| *count <= MAX_DECODED_BYTES / size_of::<f64>())
            .ok_or("FITS extents exceed the 256 MiB decoded inspection limit")?;
        if values.len() != count {
            return Err("FITS array extent differs from its owned sample count".into());
        }
        let mut stride = 1;
        let strides = dataset
            .shape
            .iter()
            .map(|extent| {
                let result = stride;
                stride *= extent;
                result
            })
            .collect();
        let coordinates = vec![0; dataset.shape.len().saturating_sub(2)];
        Ok(Self {
            dataset,
            values,
            coordinates,
            strides,
            axes: [0, 1, 2],
            offset: 0,
            revision: revision(),
        })
    }
    /// Metadata of the loaded image HDU.
    pub fn dataset(&self) -> &InspectionDataset {
        &self.dataset
    }
    /// Physical FITS axes in display order (horizontal, vertical, slice).
    pub fn axes(&self) -> [usize; 3] {
        self.axes
    }
    /// Choose the display order of the three physical axes in a cube.
    pub fn set_axes(&mut self, axes: [usize; 3]) -> Result<(), String> {
        let mut sorted = axes;
        sorted.sort_unstable();
        if self.dataset.shape.len() != 3 || sorted != [0, 1, 2] {
            return Err("FITS axis order requires a three-dimensional cube".into());
        }
        if axes != self.axes {
            self.axes = axes;
            self.coordinates.fill(0);
            self.offset = 0;
            self.revision = revision();
        }
        Ok(())
    }
    /// Physical axis used in a given position in the display order.
    pub fn physical_axis(&self, position: usize) -> usize {
        self.axes.get(position).copied().unwrap_or(position)
    }
    /// Zero-based indices for slice axes in display order.
    pub fn coordinates(&self) -> &[usize] {
        &self.coordinates
    }
    /// Select a zero-based coordinate on an axis in display order.
    pub fn set_coordinate(&mut self, axis: usize, coordinate: usize) -> Result<(), String> {
        if axis < 2
            || axis >= self.dataset.shape.len()
            || coordinate >= self.dataset.shape[self.physical_axis(axis)]
        {
            return Err("FITS plane coordinate is outside the selected HDU".into());
        }
        if self.coordinates[axis - 2] != coordinate {
            self.coordinates[axis - 2] = coordinate;
            self.offset = self
                .coordinates
                .iter()
                .enumerate()
                .map(|(axis, coordinate)| coordinate * self.strides[self.physical_axis(axis + 2)])
                .sum();
            self.revision = revision();
        }
        Ok(())
    }

    fn plane_count(&self) -> usize {
        self.columns() as usize * self.rows() as usize
    }
}

impl ScalarFrame for InspectionArray {
    fn fits_export(&self) -> Result<crate::fits_export::FitsExportRequest, String> {
        self.validate()?;
        if self.plane_count() > crate::fits_export::MAX_ARRAY_BYTES / 8 {
            return Err("Inspection plane exceeds the FITS export byte limit".into());
        }
        Ok(crate::fits_export::FitsExportRequest {
            array: crate::fits_export::FitsArray {
                shape: if self.is_vector() {
                    vec![self.columns() as usize]
                } else {
                    vec![self.rows() as usize, self.columns() as usize]
                },
                element_type: crate::client::NdArrayElementType::F64Le,
                layout: crate::client::NdArrayLayout::RowMajor,
                bytes: std::sync::Arc::new(crate::client::SampleBytes::new(
                    (0..self.plane_count())
                        .flat_map(|index| self.value(index).to_le_bytes())
                        .collect(),
                )),
            },
            properties: serde_json::json!({
                "origin": "local_fits_inspection",
                "representation": "decoded inspection values",
                "dataset": {
                    "index": self.dataset.index,
                    "name": self.dataset.name,
                    "shape": self.dataset.shape,
                    "units": self.dataset.units,
                    "source_type": self.dataset.source_type,
                    "attributes": self.dataset.attributes,
                },
                "axis_order": self.axes.map(|axis| axis + 1),
                "selected_coordinates": self.coordinates,
                "units": self.dataset.units,
            }),
            dm: None,
        })
    }

    fn is_vector(&self) -> bool {
        self.dataset.shape.len() == 1
    }

    fn node_identity(&self) -> Option<crate::client::NodeIdentity> {
        None
    }
    fn columns(&self) -> u32 {
        self.dataset.shape[self.axes[0]] as u32
    }
    fn rows(&self) -> u32 {
        self.dataset.shape.get(self.axes[1]).copied().unwrap_or(1) as u32
    }
    fn sample_revision(&self) -> u64 {
        self.revision
    }
    fn format_label(&self) -> String {
        self.dataset.source_type.clone()
    }
    fn validate(&self) -> Result<usize, String> {
        Ok(self.plane_count())
    }
    fn value(&self, logical_index: usize) -> f64 {
        if self.axes == [0, 1, 2] {
            return self.values[self.offset + logical_index];
        }
        let columns = self.columns() as usize;
        self.values[self.offset
            + logical_index % columns * self.strides[self.axes[0]]
            + logical_index / columns * self.strides[self.axes[1]]]
    }
    // Integer storage can become fractional after FITS scaling. Use f64 display precision.
    fn integer_values(&self) -> bool {
        false
    }
}
