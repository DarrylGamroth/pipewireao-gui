//! Owned catalog records from the headless configuration owner.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Immutable artifact identity and its owner-authored manifest.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CatalogArtifact {
    pub id: String,
    pub content_oid: String,
    pub commit_oid: String,
    pub object_format: String,
    pub manifest: Value,
    pub sequence: u64,
}

impl CatalogArtifact {
    /// Display the declared label without interpreting scientific metadata.
    pub fn label(&self) -> &str {
        self.manifest
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or(&self.id)
    }

    /// Graph and parameter named in the owner manifest.
    pub fn scope_label(&self) -> String {
        let scope = &self.manifest["scope"];
        format!(
            "{} / {}",
            scope["graph"].as_str().unwrap_or("—"),
            scope["parameter"].as_str().unwrap_or("—"),
        )
    }
}

/// One bounded page of immutable catalog registrations.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct CatalogPage {
    pub items: Vec<CatalogArtifact>,
    pub next_after_sequence: Option<u64>,
}

impl CatalogPage {
    /// Decode a bounded catalog reply and check that pagination advances.
    pub fn decode(value: Value, after: Option<u64>) -> Result<Self, String> {
        let page: Self = serde_json::from_value(value).map_err(|error| error.to_string())?;
        if page.items.len() > 100
            || page
                .next_after_sequence
                .is_some_and(|next| next <= after.unwrap_or(0))
        {
            return Err("Invalid catalog page".into());
        }
        Ok(page)
    }
}

/// Request the first catalog page after sequence zero, or continue at the given cursor.
pub fn catalog_list_arguments(after: Option<u64>) -> Value {
    serde_json::json!({"limit": 50, "after_sequence": after.unwrap_or(0)})
}

/// Catalog availability is independent of RTC attachment.
#[derive(Clone, Debug)]
pub struct ConfigurationSnapshot {
    pub available: bool,
    pub busy: bool,
    /// The host accepted a catalogue read; failed and empty reads still count.
    pub catalog_requested: bool,
    pub status: String,
    pub catalog: CatalogPage,
}

impl Default for ConfigurationSnapshot {
    fn default() -> Self {
        Self {
            available: false,
            busy: false,
            catalog_requested: false,
            status: "Configuration store unavailable.".into(),
            catalog: CatalogPage::default(),
        }
    }
}

/// Compact owner-value presentation; complete values remain available in details.
pub fn value_text(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}
