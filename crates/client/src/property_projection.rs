//! Shared projection of decoded scalar SPA property descriptions.

use std::collections::BTreeMap;

use crate::client::{
    EnumerationChoice, FloatConstraint, FloatStorage, IntegerConstraint, IntegerStorage,
    PropInfoSnapshot, PropertyKey, PropertyRole, PropertyShape, PropertyValue, PropertyVisibility,
};

/// Ignore unadvertised keys and unavailable measurements. A non-finite
/// writable readback cannot be used as the baseline for a proposed edit.
pub fn insert_observed(
    values: &mut BTreeMap<PropertyKey, PropertyValue>,
    infos: &BTreeMap<&PropertyKey, &PropInfoSnapshot>,
    key: PropertyKey,
    decode: impl FnOnce(&PropertyShape) -> Result<PropertyValue, String>,
) -> Result<(), String> {
    let Some(info) = infos.get(&key) else {
        return Ok(());
    };
    let value = decode(&info.shape)?;
    if matches!(value, PropertyValue::Float(number) if !number.is_finite()) {
        return if info.writable {
            Err("Writable Props value is not finite".into())
        } else {
            Ok(())
        };
    }
    values.insert(key, value);
    Ok(())
}

pub struct PropInfoMetadata {
    pub id: Option<u32>,
    pub params: Option<bool>,
    pub read_only: bool,
    pub advertised_name: Option<String>,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub group: Option<String>,
    pub visibility: Option<String>,
}

impl PropInfoMetadata {
    pub fn project(
        self,
        shape: impl FnOnce(bool) -> Result<PropertyShape, String>,
    ) -> Result<PropInfoSnapshot, String> {
        let key = match (self.id, self.params) {
            (Some(id), _) => PropertyKey::Id(id),
            (None, Some(_)) => PropertyKey::Name(
                self.advertised_name
                    .clone()
                    .ok_or_else(|| "PropInfo has no property name".to_owned())?,
            ),
            _ => return Err("PropInfo has neither numeric id nor named params key".into()),
        };
        let writable = !self.read_only && self.params != Some(false);
        let shape = shape(writable)?;
        let unnamed_numeric = self.advertised_name.is_none();
        let name = self.advertised_name.unwrap_or_else(|| match &key {
            PropertyKey::Id(id) => format!("0x{id:08x}"),
            PropertyKey::Name(name) => name.clone(),
        });
        let role = if name.starts_with("genicam-command.") {
            PropertyRole::MomentaryCommand
        } else {
            PropertyRole::Value
        };
        // Compatibility prefixes become presentation metadata; native keys stay exact.
        let display_name = self
            .display_name
            .filter(|label| !label.trim().is_empty())
            .or_else(|| {
                name.strip_prefix("genicam-command.")
                    .or_else(|| name.strip_prefix("genicam."))
                    .map(str::to_owned)
                    .or_else(|| {
                        unnamed_numeric
                            .then(|| self.description.clone())
                            .flatten()
                            .filter(|label| !label.trim().is_empty())
                    })
            });
        let group = self
            .group
            .map(|group| {
                group
                    .split('/')
                    .filter(|category| !category.is_empty())
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .filter(|group| !group.is_empty());
        Ok(PropInfoSnapshot {
            key,
            name,
            display_name,
            description: self.description,
            group,
            visibility: self.visibility.as_deref().map(parse_visibility),
            shape,
            writable,
            role,
        })
    }
}

fn parse_visibility(value: &str) -> PropertyVisibility {
    if value.eq_ignore_ascii_case("expert") {
        PropertyVisibility::Expert
    } else if value.eq_ignore_ascii_case("guru") {
        PropertyVisibility::Guru
    } else if value.eq_ignore_ascii_case("invisible") {
        PropertyVisibility::Invisible
    } else {
        PropertyVisibility::Beginner
    }
}

/// The meaningful members of a decoded numeric SPA choice or plain scalar.
pub struct NumericChoice<T> {
    pub default: T,
    pub bounds: Option<(T, T)>,
    pub step: Option<T>,
    pub alternatives: Vec<T>,
}

impl<T> NumericChoice<T> {
    pub fn fixed(default: T) -> Self {
        Self {
            default,
            bounds: None,
            step: None,
            alternatives: Vec::new(),
        }
    }
}

impl NumericChoice<i64> {
    pub fn integer_shape(
        self,
        storage: IntegerStorage,
        labels: Vec<EnumerationChoice>,
    ) -> PropertyShape {
        if storage == IntegerStorage::Int && !labels.is_empty() {
            // Int values have already been decoded as i32, then widened to i64.
            return PropertyShape::Enumeration {
                default: self.default as i32,
                choices: labels,
            };
        }
        let (minimum, maximum) = self.bounds.unzip();
        PropertyShape::Integer {
            storage,
            constraint: IntegerConstraint {
                default: self.default,
                minimum,
                maximum,
                step: self.step,
            },
        }
    }
}

impl NumericChoice<f64> {
    pub fn float_shape(
        self,
        storage: FloatStorage,
        writable: bool,
    ) -> Result<PropertyShape, String> {
        let (minimum, maximum) = self.bounds.unzip();
        // An unavailable read-only measurement can still advertise its scalar type.
        if (writable && !self.default.is_finite())
            || minimum
                .into_iter()
                .chain(maximum)
                .chain(self.step)
                .chain(self.alternatives)
                .any(|value| !value.is_finite())
        {
            return Err("PropInfo has a non-finite floating-point constraint".into());
        }
        Ok(PropertyShape::Float {
            storage,
            constraint: FloatConstraint {
                default: self.default,
                minimum,
                maximum,
                step: self.step,
            },
        })
    }
}
