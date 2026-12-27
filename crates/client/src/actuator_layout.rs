//! Bounded source-grid metadata for GUI studies and explicit demanded views.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

pub const MAX_LAYOUT_BYTES: usize = 1024 * 1024;
const MAX_METADATA_BYTES: usize = 4096;
const MAX_GRID_DIMENSION: usize = 4096;
const MAX_ACTUATORS: usize = 16_384;

/// A declared layout in one-based source-grid coordinates and command order.
/// The first coordinate increases right; the second increases down. Neither
/// coordinate establishes physical orientation or pupil registration.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct ActuatorLayout {
    document: LayoutDocument,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct LayoutDocument {
    schema_version: u32,
    name: String,
    command_order: String,
    axis_labels: [String; 2],
    grid_shape: [usize; 2],
    command_positions: Vec<[usize; 2]>,
}

// Device properties may carry a compact source description. Keep the
// same explicit layout as the sealed instrument and GUI workspace.
#[derive(Deserialize)]
#[serde(untagged)]
enum LayoutSource {
    Explicit(LayoutDocument),
    Spans(SpanLayout),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpanLayout {
    schema_version: u32,
    name: String,
    command_order: String,
    axis_labels: [String; 2],
    grid_shape: [usize; 2],
    row_spans: Vec<[usize; 3]>,
}

impl LayoutSource {
    fn expand(self) -> Result<LayoutDocument, String> {
        let layout = match self {
            Self::Explicit(layout) => return Ok(layout),
            Self::Spans(layout) => layout,
        };
        if layout.schema_version != 2 {
            return Err("row_spans requires layout schema_version 2".to_owned());
        }
        let mut positions = Vec::new();
        for [row, start, end] in layout.row_spans {
            if start.abs_diff(end) >= MAX_ACTUATORS - positions.len() {
                return Err("Row spans exceed the actuator limit".to_owned());
            }
            if start <= end {
                positions.extend((start..=end).map(|column| [column, row]));
            } else {
                positions.extend((end..=start).rev().map(|column| [column, row]));
            }
        }
        Ok(LayoutDocument {
            schema_version: 1,
            name: layout.name,
            command_order: layout.command_order,
            axis_labels: layout.axis_labels,
            grid_shape: layout.grid_shape,
            command_positions: positions,
        })
    }
}

impl ActuatorLayout {
    /// Parses and validates the internal offline YAML study format.
    pub fn parse(input: &str) -> Result<Self, String> {
        if input.len() > MAX_LAYOUT_BYTES {
            return Err("Actuator-layout input exceeds 1 MiB".to_owned());
        }
        serde_yaml_ng::from_str(input).map_err(|error| error.to_string())
    }

    fn validated(layout: LayoutDocument) -> Result<Self, String> {
        if layout.schema_version != 1 {
            return Err("Actuator-layout schema_version must be 1".to_owned());
        }
        for (field, text) in [
            ("name", layout.name.as_str()),
            ("command_order", layout.command_order.as_str()),
            ("axis_labels[0]", layout.axis_labels[0].as_str()),
            ("axis_labels[1]", layout.axis_labels[1].as_str()),
        ] {
            if text.trim().is_empty() || text.len() > MAX_METADATA_BYTES {
                return Err(format!(
                    "{field} must contain 1–4096 bytes of nonempty text"
                ));
            }
        }
        if layout
            .grid_shape
            .iter()
            .any(|dimension| !(1..=MAX_GRID_DIMENSION).contains(dimension))
        {
            return Err("grid_shape dimensions must be in 1..=4096".to_owned());
        }
        if !(1..=MAX_ACTUATORS).contains(&layout.command_positions.len()) {
            return Err("command_positions must contain 1–16384 actuators".to_owned());
        }
        let mut occupied = HashSet::with_capacity(layout.command_positions.len());
        for (index, position) in layout.command_positions.iter().enumerate() {
            if position
                .iter()
                .zip(layout.grid_shape)
                .any(|(coordinate, dimension)| !(1..=dimension).contains(coordinate))
            {
                return Err(format!(
                    "Command {} is outside the one-based source grid",
                    index + 1
                ));
            }
            if !occupied.insert(*position) {
                return Err(format!(
                    "Command {} repeats a source-grid position",
                    index + 1
                ));
            }
        }
        Ok(Self { document: layout })
    }

    pub fn schema_version(&self) -> u32 {
        self.document.schema_version
    }

    pub fn name(&self) -> &str {
        &self.document.name
    }

    pub fn command_order(&self) -> &str {
        &self.document.command_order
    }

    pub fn axis_labels(&self) -> &[String; 2] {
        &self.document.axis_labels
    }

    pub fn grid_shape(&self) -> [usize; 2] {
        self.document.grid_shape
    }

    /// Entry zero is command 1, independently of source-grid traversal order.
    pub fn command_positions(&self) -> &[[usize; 2]] {
        &self.document.command_positions
    }
}

#[cfg(test)]
mod tests;

impl<'de> Deserialize<'de> for ActuatorLayout {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        LayoutSource::deserialize(deserializer)?
            .expand()
            .and_then(Self::validated)
            .map_err(serde::de::Error::custom)
    }
}
