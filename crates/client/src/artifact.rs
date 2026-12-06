//! Format-independent declarations and owned artifact presentation state.

use serde::Deserialize;

/// Logical axes keep their declared order; this selects only linear storage.
#[derive(Clone, Copy, Debug, Deserialize, serde::Serialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum ArrayLayout {
    /// Last logical axis varies fastest.
    RowMajor,
    /// First logical axis varies fastest.
    ColumnMajor,
}

/// Instrument-supplied declaration for an existing native F32_LE parameter.
#[derive(Clone, Debug, Deserialize, serde::Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ParameterBinding {
    pub title: String,
    pub graph: String,
    pub parameter: String,
    pub shape: Vec<u32>,
    pub layout: ArrayLayout,
    pub schema: String,
    /// When declared, loading requires the file's unit string to match exactly.
    pub units: Option<String>,
}

/// A catalog identity bound to one declared parameter; no payload or native lease.
#[derive(Clone, Debug, serde::Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CatalogSelection {
    pub id: String,
    pub binding: ParameterBinding,
}

/// Checked element and byte counts for a native F32_LE parameter binding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ParameterExtent {
    element_count: usize,
    byte_count: u64,
}

impl ParameterExtent {
    pub fn element_count(self) -> usize {
        self.element_count
    }

    pub fn byte_count(self) -> u64 {
        self.byte_count
    }
}

impl ParameterBinding {
    pub fn validate(&self) -> Result<(), String> {
        self.extent().map(|_| ())
    }

    /// Validate the complete declaration and return its bounded F32_LE extent.
    pub fn extent(&self) -> Result<ParameterExtent, String> {
        for (name, value) in [
            ("title", &self.title),
            ("graph", &self.graph),
            ("parameter", &self.parameter),
        ] {
            if value.trim().is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
                return Err(format!("Invalid parameter {name}"));
            }
        }
        if self.schema.len() > 512 || self.schema.chars().any(char::is_control) {
            return Err("Invalid parameter schema".into());
        }
        if crate::schemas::schema_element_type(&self.schema)
            .is_some_and(|element_type| element_type != "F32_LE")
        {
            return Err("Parameter schema requires a different element type than F32_LE".into());
        }
        if self.shape.is_empty() || self.shape.len() > 8 || self.shape.contains(&0) {
            return Err("Parameter requires 1–8 positive dimensions".into());
        }
        let byte_count = self
            .shape
            .iter()
            .try_fold(4_u64, |size, &dimension| {
                size.checked_mul(u64::from(dimension))
            })
            .filter(|&bytes| bytes <= 512 * 1024 * 1024)
            .ok_or("Parameter exceeds the native 512 MiB limit")?;
        if self.units.as_ref().is_some_and(|units| {
            units.trim().is_empty() || units.len() > 512 || units.chars().any(char::is_control)
        }) {
            return Err("Invalid parameter units".into());
        }
        let element_count = usize::try_from(byte_count / 4)
            .map_err(|_| "Parameter extent exceeds the addressable size")?;
        Ok(ParameterExtent {
            element_count,
            byte_count,
        })
    }
}

/// Owned metadata displayed by the shared panels, with no file or buffer lease.
#[derive(Clone, Debug, serde::Serialize, Deserialize)]
pub struct ArtifactPreview {
    pub file: String,
    pub dataset: String,
    pub source_type: String,
    pub shape: Vec<u32>,
    pub units: Option<String>,
    pub attributes: std::collections::BTreeMap<String, String>,
}

/// Describe a FITS import for the RTC-owned configuration catalog.
pub fn catalog_registration_arguments(
    path: &std::path::Path,
    hdu: usize,
    binding: &ParameterBinding,
    session_label: &str,
) -> serde_json::Value {
    serde_json::json!({
        "path": path, "type": "Float32", "shape": binding.shape, "hdu": hdu,
        "axes": (1..=binding.shape.len()).collect::<Vec<_>>(), "label": binding.title,
        "scope": {"session_label": session_label, "graph": binding.graph, "parameter": binding.parameter},
        "schema": binding.schema, "metadata": {"units": binding.units},
    })
}

/// Catalog metadata narrows choices; the native owner validates the complete preparation.
pub fn catalog_matches_parameter(
    artifact: &crate::configuration::CatalogArtifact,
    binding: &ParameterBinding,
) -> bool {
    let manifest = &artifact.manifest;
    binding.validate().is_ok()
        && manifest
            .pointer("/scope/graph")
            .and_then(serde_json::Value::as_str)
            == Some(binding.graph.as_str())
        && manifest
            .pointer("/scope/parameter")
            .and_then(serde_json::Value::as_str)
            == Some(binding.parameter.as_str())
        && manifest.get("schema").and_then(serde_json::Value::as_str)
            == Some(binding.schema.as_str())
        && manifest
            .pointer("/preparation/target_type")
            .and_then(serde_json::Value::as_str)
            == Some("Float32")
        && manifest.pointer("/preparation/target_shape") == Some(&serde_json::json!(binding.shape))
        && binding.units.as_ref().is_none_or(|units| {
            manifest
                .pointer("/preparation/BUNIT")
                .and_then(serde_json::Value::as_str)
                == Some(units.as_str())
        })
}

/// Validate owner materialization metadata against the exact declared target.
pub fn validate_catalog_binding(
    artifact: &crate::configuration::CatalogArtifact,
    result: &serde_json::Value,
    binding: &ParameterBinding,
    session_label: &str,
) -> Result<(), String> {
    binding.validate()?;
    let manifest = &artifact.manifest;
    let scope = serde_json::json!({"session_label":session_label,"graph":binding.graph,"parameter":binding.parameter});
    if manifest.get("scope") != Some(&scope)
        || manifest.get("schema").and_then(serde_json::Value::as_str) != Some(&binding.schema)
    {
        return Err(
            "Stored artifact scope or schema differs from the parameter declaration".into(),
        );
    }
    if manifest
        .pointer("/preparation/target_type")
        .and_then(serde_json::Value::as_str)
        != Some("Float32")
        || manifest.pointer("/preparation/target_shape") != Some(&serde_json::json!(binding.shape))
        || result
            .get("target_type")
            .and_then(serde_json::Value::as_str)
            != Some("Float32")
        || result.get("shape") != Some(&serde_json::json!(binding.shape))
        || result.get("schema").and_then(serde_json::Value::as_str) != Some(&binding.schema)
        || result.get("storage_order") != Some(&serde_json::to_value(binding.layout).unwrap())
    {
        return Err("Prepared artifact type, shape, schema or layout differs from the parameter declaration".into());
    }
    if let Some(units) = &binding.units
        && manifest
            .pointer("/preparation/BUNIT")
            .and_then(serde_json::Value::as_str)
            != Some(units)
    {
        return Err("Stored artifact units differ from the parameter declaration".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fgn_inlet_is_an_owner_advertised_literal_name() {
        let binding = ParameterBinding {
            title: "Reconstructor".into(),
            graph: "rtc".into(),
            parameter: "reconstruction:reconstructor".into(),
            shape: vec![2, 3],
            layout: ArrayLayout::ColumnMajor,
            schema: crate::schemas::SHWFS_RECONSTRUCTOR_V1.into(),
            units: None,
        };
        assert!(binding.validate().is_ok());
    }

    fn binding(shape: Vec<u32>) -> ParameterBinding {
        ParameterBinding {
            title: "Reconstructor".into(),
            graph: "rtc".into(),
            parameter: "reconstruction:reconstructor".into(),
            shape,
            layout: ArrayLayout::ColumnMajor,
            schema: crate::schemas::SHWFS_RECONSTRUCTOR_V1.into(),
            units: None,
        }
    }

    #[test]
    fn parameter_schema_type_must_match_f32_but_custom_schemas_remain_valid() {
        let mut parameter = binding(vec![2, 3]);
        parameter.schema = crate::schemas::RAW_DETECTOR_PIXELS_V1.into();
        assert!(
            parameter
                .validate()
                .unwrap_err()
                .contains("different element type")
        );
        parameter.schema = "owner/custom-matrix/1".into();
        assert!(parameter.validate().is_ok());
    }

    #[test]
    fn checked_extent_includes_the_native_limit_without_allocating_payloads() {
        for (shape, elements) in [
            (vec![2, 3], 6),
            (vec![1; 8], 1),
            (vec![134_217_728], 134_217_728),
        ] {
            let binding = binding(shape);
            let extent = binding.extent().unwrap();
            assert_eq!(extent.element_count(), elements);
            assert_eq!(extent.byte_count(), elements as u64 * 4);
            assert_eq!(binding.validate(), Ok(()));
        }
    }

    #[test]
    fn checked_extent_rejects_invalid_dimensions_overflow_and_oversize() {
        for shape in [
            vec![],
            vec![0],
            vec![1; 9],
            vec![134_217_729],
            vec![u32::MAX],
            vec![u32::MAX; 8],
        ] {
            let binding = binding(shape);
            let error = binding.extent().unwrap_err();
            assert_eq!(binding.validate(), Err(error));
        }
    }

    #[test]
    fn checked_extent_validates_the_complete_binding() {
        let mut declarations = Vec::new();
        let mut invalid = binding(vec![2, 3]);
        invalid.title.clear();
        declarations.push((invalid, "Invalid parameter title"));
        let mut invalid = binding(vec![2, 3]);
        invalid.graph = "\n".into();
        declarations.push((invalid, "Invalid parameter graph"));
        let mut invalid = binding(vec![2, 3]);
        invalid.parameter = "x".repeat(513);
        declarations.push((invalid, "Invalid parameter parameter"));
        let mut invalid = binding(vec![2, 3]);
        invalid.schema = "\0".into();
        declarations.push((invalid, "Invalid parameter schema"));
        let mut invalid = binding(vec![2, 3]);
        invalid.units = Some(" ".into());
        declarations.push((invalid, "Invalid parameter units"));
        for (binding, error) in declarations {
            assert_eq!(binding.extent(), Err(error.into()));
            assert_eq!(binding.validate(), Err(error.into()));
        }
    }
}
