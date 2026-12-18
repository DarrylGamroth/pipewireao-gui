//! Operator-facing text only. Source properties also serve as protocol values.
use crate::client::PropertyValue;
use crate::operator_view::NodePropertySpec;
use std::borrow::Cow;

pub(crate) const MAX_VALUE_BYTES: usize = 4096;

pub(crate) fn scalar_text(value: &PropertyValue) -> Option<String> {
    let text = match value {
        PropertyValue::Boolean(value) => value.to_string(),
        PropertyValue::Integer(value) => value.to_string(),
        PropertyValue::Enumeration(value) => value.to_string(),
        PropertyValue::Float(value) if value.is_finite() => value.to_string(),
        PropertyValue::String(value) if value.len() <= MAX_VALUE_BYTES => value.clone(),
        PropertyValue::Float(_) | PropertyValue::String(_) => return None,
    };
    (!text.chars().any(char::is_control)).then_some(text)
}

pub(crate) fn title(field: &NodePropertySpec) -> &str {
    match (field.name.as_str(), field.title.as_str()) {
        ("aos.simulation.configuration-sha256", "Config SHA-256" | "Configuration SHA-256") => {
            "Configuration"
        }
        ("optics.contract-sha256", "Contract SHA-256") => "Contract",
        _ => &field.title,
    }
}

/// A bare hexadecimal string is only a digest in a property with known semantics.
pub(crate) fn digest<'a>(key: &str, value: &'a str) -> Cow<'a, str> {
    let hex = if let Some((algorithm, hex)) = value.split_once(':') {
        if !algorithm.eq_ignore_ascii_case("sha256") {
            return Cow::Borrowed(value);
        }
        hex
    } else if key.ends_with("-sha256")
        || key.ends_with(".sha256")
        || key.ends_with("_sha256")
        || matches!(
            key,
            "aos.simulation.calibration-identity" | "aos.simulation.prescription-identity"
        )
    {
        value
    } else {
        return Cow::Borrowed(value);
    };
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Cow::Owned(format!("sha256:{}", hex.to_ascii_lowercase()))
    } else {
        Cow::Borrowed(value)
    }
}

pub(crate) fn value(key: &str, raw: String) -> String {
    match (key, raw.as_str()) {
        ("pipewireao.source-snapshot.running" | "pipewireao.source-snapshot.completed", "true") => {
            "Yes".into()
        }
        (
            "pipewireao.source-snapshot.running" | "pipewireao.source-snapshot.completed",
            "false",
        ) => "No".into(),
        ("aos.simulation.backend", "cpu") => "CPU".into(),
        ("aos.simulation.backend", "cuda") => "CUDA".into(),
        _ => match digest(key, &raw) {
            Cow::Owned(tagged) => tagged,
            Cow::Borrowed(_) => raw,
        },
    }
}

pub(crate) fn readout(field: &NodePropertySpec, raw: Option<String>) -> String {
    let Some(raw) = raw else {
        return "Unavailable".into();
    };
    let text = value(&field.name, raw);
    match &field.units {
        Some(unit) => format!("{text} {}", crate::units::compact_units(unit)),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digests_are_complete_and_idempotent_without_guessing_other_ids() {
        let hex = "aB09".repeat(16);
        let canonical = format!("sha256:{}", hex.to_ascii_lowercase());
        for key in [
            "aos.simulation.configuration-sha256",
            "aos.simulation.calibration-identity",
            "aos.simulation.prescription-identity",
            "optics.contract-sha256",
            "pipewireao.rtc.session.instrument.sha256",
            "artifact_sha256",
        ] {
            assert_eq!(digest(key, &hex), canonical);
            assert_eq!(digest(key, &canonical), canonical);
        }
        assert_eq!(digest("identity", &format!("SHA256:{hex}")), canonical);
        assert_eq!(digest("serial", &hex), hex);
        for id in [
            "named-calibration",
            "",
            "sha256:1234",
            &"g".repeat(64),
            &format!("sha256:{hex}0"),
            &format!("sha256:sha256:{hex}"),
            &format!("schema;sha256={hex}"),
            &format!("other:{hex}"),
        ] {
            assert_eq!(digest("aos.simulation.calibration-identity", id), id);
        }
    }

    #[test]
    fn display_labels_are_scoped_to_known_fields() {
        for (name, label, expected) in [
            ("optics.contract-sha256", "Contract SHA-256", "Contract"),
            (
                "aos.simulation.configuration-sha256",
                "Configuration SHA-256",
                "Configuration",
            ),
            (
                "aos.simulation.configuration-sha256",
                "My digest",
                "My digest",
            ),
            ("custom", "Config SHA-256", "Config SHA-256"),
        ] {
            let field = NodePropertySpec {
                name: name.into(),
                title: label.into(),
                units: None,
            };
            assert_eq!(title(&field), expected);
            assert_eq!(readout(&field, None), "Unavailable");
        }
        let field = NodePropertySpec {
            name: "size".into(),
            title: "Size".into(),
            units: Some("pixels".into()),
        };
        assert_eq!(readout(&field, Some("12".into())), "12 px");
        assert_eq!(value("aos.simulation.backend", "cuda".into()), "CUDA");
        assert_eq!(value("aos.simulation.profile", "cpu".into()), "cpu");
        assert_eq!(value("name", "true".into()), "true");
    }
}
