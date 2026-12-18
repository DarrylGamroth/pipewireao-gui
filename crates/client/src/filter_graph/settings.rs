//! Read-only stage settings shared by the graphical and terminal clients.
use super::{BTreeMap, Details, NodeSnapshot, RtcSnapshot};

#[derive(Default)]
pub struct StageSettings {
    pub properties: BTreeMap<String, StageProperty>,
    pub diagnostics: BTreeMap<String, String>,
    pub configuration: BTreeMap<String, String>,
}

pub struct StageProperty {
    pub current: String,
    /// Present only when the published startup value differs or the current value is unavailable.
    pub startup: Option<String>,
}

fn diagnostic(name: &str) -> bool {
    matches!(
        name,
        "active-generation"
            | "requested-generation"
            | "active-parameter-sequence"
            | "requested-parameter-sequence"
    ) || name.ends_with(".primed")
}

impl Details {
    pub fn stages(&self) -> impl Iterator<Item = &str> {
        self.graph.nodes.iter().map(|stage| stage.name.as_str())
    }

    pub fn settings(&self, node: &NodeSnapshot, stage: &str, rtc: &RtcSnapshot) -> StageSettings {
        let mut settings = StageSettings::default();
        for (name, current) in observed_stage(node, stage, rtc) {
            if diagnostic(&name) {
                settings.diagnostics.insert(name, current);
            } else {
                settings.properties.insert(
                    name,
                    StageProperty {
                        current,
                        startup: None,
                    },
                );
            }
        }
        if let Some(start) = self.parameters.get(stage) {
            for (name, value) in &start.properties {
                if diagnostic(name) {
                    continue;
                }
                let row =
                    settings
                        .properties
                        .entry(name.clone())
                        .or_insert_with(|| StageProperty {
                            current: "—".into(),
                            startup: None,
                        });
                let text = match value
                    .as_number()
                    .filter(|n| n.is_f64())
                    .and_then(|n| n.as_f64())
                {
                    Some(number) => number.to_string(),
                    None => value.to_string(),
                };
                if text != row.current {
                    row.startup = Some(text);
                }
            }
            settings.configuration = start
                .configuration
                .iter()
                .map(|(k, v)| (k.clone(), v.to_string()))
                .collect();
        }
        settings
    }
}

// Graph properties use the exact stage:property key. Prefer the current
// PipeWire observation over a potentially older RTC transaction readback.
fn observed_stage(
    node: &crate::client::NodeSnapshot,
    stage: &str,
    rtc: &crate::rtc::RtcSnapshot,
) -> std::collections::BTreeMap<String, String> {
    use crate::client::{ObservedPropertyValue, PropertyValue};
    use crate::rtc::RtcScalar;
    let prefix = format!("{stage}:");
    let mut values = std::collections::BTreeMap::new();
    let readback = rtc.properties.get(&node.name);
    if let Some(properties) = readback {
        for (key, value) in properties {
            if let Some(name) = key.strip_prefix(&prefix) {
                values.insert(name.to_owned(), value.value_text());
            }
        }
    }
    if let Some(params) = &node.props_params {
        for (key, value) in params.iter() {
            if let Some(name) = key.strip_prefix(&prefix) {
                let text = match value {
                    // Props widens both SPA Float and Double to f64. Use the RTC
                    // type for formatting only, keeping the latest PipeWire value.
                    ObservedPropertyValue::Value(PropertyValue::Float(v))
                        if matches!(
                            readback.and_then(|p| p.get(key)),
                            Some(RtcScalar::Float(_))
                        ) && v.is_finite()
                            && f64::from(*v as f32) == *v =>
                    {
                        Some((*v as f32).to_string())
                    }
                    ObservedPropertyValue::Value(value) => {
                        crate::property_display::scalar_text(value)
                    }
                    _ => None,
                };
                values.insert(name.to_owned(), text.unwrap_or_else(|| "—".into()));
            }
        }
    }
    values
}

#[test]
fn stage_settings_preserve_float_precision_across_readback_sources() {
    use crate::client::{ObservedPropertyValue, PropertyValue};
    use crate::filter_graph::tests::{SAMPLE, fixture};
    use crate::rtc::RtcScalar;
    use std::{collections::BTreeMap, sync::Arc};

    let (mut snapshot, mut rtc) = fixture(SAMPLE, "compute");
    let node = &mut snapshot.nodes[1];
    let double = f64::from(0.99_f32);
    let values = BTreeMap::from([
        ("a:gain".into(), RtcScalar::Float(-0.3)),
        ("a:pole".into(), RtcScalar::Float(0.99)),
        ("a:anti-windup-gain".into(), RtcScalar::Float(0.99)),
        ("a:precise".into(), RtcScalar::Double(double)),
    ]);
    rtc.properties.insert(node.name.clone(), values);
    let expected = observed_stage(node, "a", &rtc);
    assert_eq!(expected["gain"], "-0.3");
    assert_eq!(expected["pole"], "0.99");
    assert_eq!(expected["precise"], double.to_string());
    let observed = |v| ObservedPropertyValue::Value(PropertyValue::Float(v));
    node.props_params = Some(Arc::new(BTreeMap::from([
        ("a:gain".into(), observed(f64::from(-0.3_f32))),
        ("a:pole".into(), observed(double)),
        ("a:anti-windup-gain".into(), observed(double)),
        ("a:precise".into(), observed(double)),
    ])));
    assert_eq!(observed_stage(node, "a", &rtc), expected);
    let params = Arc::make_mut(node.props_params.as_mut().unwrap());
    params.insert("a:gain".into(), observed(f64::from(-0.31_f32)));
    assert_eq!(observed_stage(node, "a", &rtc)["gain"], "-0.31");
}

#[test]
fn stage_settings_group_diagnostics_and_keep_startup_distinct() {
    use crate::filter_graph::{
        Publication,
        tests::{SAMPLE, fixture},
    };
    use crate::rtc::RtcScalar;
    let (snapshot, mut rtc) = fixture(SAMPLE, "compute");
    let mut info = serde_json::from_str::<Publication>(SAMPLE)
        .unwrap()
        .graphs
        .pop()
        .unwrap()
        .into_details()
        .unwrap();
    info.parameters.insert(
        "a".into(),
        serde_json::from_value(serde_json::json!({
            "properties":{"gain":0.0,"closed":false,"unread":42},
            "configuration":{"size":[1,2]}
        }))
        .unwrap(),
    );
    rtc.properties.insert(
        "compute".into(),
        BTreeMap::from([
            ("a:gain".into(), RtcScalar::Float(0.0)),
            ("a:closed".into(), RtcScalar::Bool(true)),
            ("a:closed.primed".into(), RtcScalar::Bool(false)),
            ("a:active-generation".into(), RtcScalar::Long(1)),
            ("a:requested-generation".into(), RtcScalar::Long(1)),
            ("a:active-parameter-sequence".into(), RtcScalar::Long(0)),
            ("a:requested-parameter-sequence".into(), RtcScalar::Long(0)),
        ]),
    );
    let settings = info.settings(&snapshot.nodes[1], "a", &rtc);
    assert_eq!(settings.diagnostics.len(), 5);
    assert_eq!(settings.properties.len(), 3);
    assert_eq!(settings.properties["gain"].startup, None);
    assert_eq!(settings.properties["closed"].current, "true");
    assert_eq!(
        settings.properties["closed"].startup.as_deref(),
        Some("false")
    );
    assert_eq!(settings.properties["unread"].current, "—");
    assert_eq!(settings.properties["unread"].startup.as_deref(), Some("42"));
    assert_eq!(settings.configuration["size"], "[1,2]");
}
