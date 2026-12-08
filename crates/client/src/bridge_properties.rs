//! Projection of public SPA Props and PropInfo for bridge clients.
//!
//! This mirrors the native scalar presentation boundary and preserves
//! owner-declared writability. Transport admission independently
//! forbids direct browser writes; RTC edits use the verified control connection.
//! Unsupported property shapes remain unavailable.

use crate::bridge_pod::{Property, Value, decode};
use crate::client::{
    EnumerationChoice, FloatConstraint, FloatStorage, IntegerConstraint, IntegerStorage,
    ObservedPropertyValue, PropInfoSnapshot, PropertyKey, PropertyRole, PropertyShape,
    PropertyValue, PropertyVisibility,
};
use std::collections::BTreeMap;

// Public ABI IDs from SPA utils/type.h, param/param.h and param/props.h.
// Native-target tests verify these against the owner-provided bindings.
#[allow(non_upper_case_globals)]
mod ids {
    pub const SPA_TYPE_OBJECT_PropInfo: u32 = 0x40001;
    pub const SPA_TYPE_OBJECT_Props: u32 = 0x40002;
    pub const SPA_PARAM_PropInfo: u32 = 1;
    pub const SPA_PARAM_Props: u32 = 2;
    pub const SPA_PROP_params: u32 = 0x80001;
    pub const SPA_PROP_INFO_id: u32 = 1;
    pub const SPA_PROP_INFO_name: u32 = 2;
    pub const SPA_PROP_INFO_type: u32 = 3;
    pub const SPA_PROP_INFO_labels: u32 = 4;
    pub const SPA_PROP_INFO_params: u32 = 6;
    pub const SPA_PROP_INFO_description: u32 = 7;
    pub const SPA_PROP_INFO_group: u32 = 8;
    pub const SPA_PROP_INFO_visibility: u32 = 9;
    pub const SPA_PROP_INFO_displayName: u32 = 10;
}
use ids::*;

struct Object {
    type_: u32,
    id: u32,
    properties: Vec<Property>,
}

fn object(bytes: &[u8]) -> Result<Object, String> {
    let Value::Object {
        type_,
        id,
        properties,
    } = decode(bytes)?
    else {
        return Err("parameter POD is not an Object".into());
    };
    Ok(Object {
        type_,
        id,
        properties,
    })
}

/// Maximum number of property descriptions in one observation.
pub const MAX_PROP_INFO_RECORDS: usize = 1024;
pub const MAX_PROPS_RECORDS: usize = 64;
pub const MAX_PROPS_BYTES: usize = 1024 * 1024;
const MAX_PROPS_PARAMS: usize = 1024;
const MAX_PARAM_NAME_BYTES: usize = 256;
const MAX_PARAM_STRING_BYTES: usize = 4096;

/// Named scalar values observed in Props, independent of control advertisements.
pub fn parse_props_params(
    records: &[(u32, Vec<u8>)],
) -> Result<BTreeMap<String, ObservedPropertyValue>, String> {
    if records.len() > MAX_PROPS_RECORDS
        || records.iter().map(|(_, bytes)| bytes.len()).sum::<usize>() > MAX_PROPS_BYTES
    {
        return Err("Props exceeds the observation limit".into());
    }
    let mut values = BTreeMap::new();
    let mut indices = std::collections::BTreeSet::new();
    let mut count = 0;
    for (index, bytes) in records {
        if !indices.insert(*index) {
            return Err("Props has duplicate record indices".into());
        }
        let object = props_object(bytes)?;
        for property in &object.properties {
            if property.key != SPA_PROP_params {
                continue;
            }
            let Value::Struct(fields) = &property.value else {
                return Err("SPA_PROP_params is not a Struct".into());
            };
            if fields.len() % 2 != 0 {
                return Err("SPA_PROP_params has an incomplete name/value pair".into());
            }
            for pair in fields.as_chunks::<2>().0 {
                count += 1;
                if count > MAX_PROPS_PARAMS {
                    return Err("Props has too many named parameters".into());
                }
                let Value::String(name) = &pair[0] else {
                    return Err("SPA_PROP_params property name is not a String".into());
                };
                if name.trim().is_empty()
                    || name.len() > MAX_PARAM_NAME_BYTES
                    || name.chars().any(char::is_control)
                {
                    return Err("SPA_PROP_params property name is invalid".into());
                }
                let value = match &pair[1] {
                    Value::Bool(value) => Some(PropertyValue::Boolean(*value)),
                    Value::Int(value) => Some(PropertyValue::Integer(i64::from(*value))),
                    Value::Long(value) => Some(PropertyValue::Integer(*value)),
                    Value::Float(value) if value.is_finite() => {
                        Some(PropertyValue::Float(f64::from(*value)))
                    }
                    Value::Double(value) if value.is_finite() => Some(PropertyValue::Float(*value)),
                    Value::String(value)
                        if value.len()
                            <= if name == crate::client::NDARRAY_CHANNELS_PROPERTY {
                                crate::client::MAX_NDARRAY_CHANNELS_BYTES
                            } else {
                                MAX_PARAM_STRING_BYTES
                            }
                            && !value.chars().any(char::is_control) =>
                    {
                        Some(PropertyValue::String(value.clone()))
                    }
                    _ => None,
                };
                let value = value.map_or(
                    ObservedPropertyValue::Unavailable,
                    ObservedPropertyValue::Value,
                );
                match values.entry(name.clone()) {
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(value);
                    }
                    std::collections::btree_map::Entry::Occupied(mut entry) => {
                        entry.insert(ObservedPropertyValue::Unavailable);
                    }
                }
            }
        }
    }
    Ok(values)
}

fn props_object(bytes: &[u8]) -> Result<Object, String> {
    let object = object(bytes)?;
    if object.type_ != SPA_TYPE_OBJECT_Props || object.id != SPA_PARAM_Props {
        return Err("parameter is not SPA_PARAM_Props".into());
    }
    Ok(object)
}

pub fn parse_prop_info(bytes: &[u8]) -> Result<PropInfoSnapshot, String> {
    let object = object(bytes)?;
    parse_prop_info_object(&object)
}

pub fn parse_props(
    bytes: &[u8],
    infos: &[PropInfoSnapshot],
) -> Result<BTreeMap<PropertyKey, PropertyValue>, String> {
    let object = props_object(bytes)?;
    let by_key = infos
        .iter()
        .map(|info| (&info.key, info))
        .collect::<BTreeMap<_, _>>();
    let mut values = BTreeMap::new();
    for property in &object.properties {
        if property.key == SPA_PROP_params {
            let Value::Struct(fields) = &property.value else {
                return Err("SPA_PROP_params is not a Struct".into());
            };
            if fields.len() % 2 != 0 {
                return Err("SPA_PROP_params has an incomplete name/value pair".into());
            }
            for pair in fields.as_chunks::<2>().0 {
                let Value::String(name) = &pair[0] else {
                    return Err("SPA_PROP_params property name is not a String".into());
                };
                insert_observed(
                    &mut values,
                    &by_key,
                    PropertyKey::Name(name.clone()),
                    &pair[1],
                )?;
            }
        } else {
            insert_observed(
                &mut values,
                &by_key,
                PropertyKey::Id(property.key),
                &property.value,
            )?;
        }
    }
    Ok(values)
}

fn parse_prop_info_object(object: &Object) -> Result<PropInfoSnapshot, String> {
    if object.type_ != SPA_TYPE_OBJECT_PropInfo || object.id != SPA_PARAM_PropInfo {
        return Err("parameter is not SPA_PARAM_PropInfo".into());
    }
    let advertised_name = string_property(object, SPA_PROP_INFO_name);
    let description = string_property(object, SPA_PROP_INFO_description);
    let group = string_property(object, SPA_PROP_INFO_group)
        .map(|group| {
            group
                .split('/')
                .filter(|category| !category.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|group| !group.is_empty());
    let visibility =
        string_property(object, SPA_PROP_INFO_visibility).map(|value| parse_visibility(&value));
    let id = object
        .properties
        .iter()
        .find_map(|property| (property.key == SPA_PROP_INFO_id).then_some(&property.value));
    let params = object
        .properties
        .iter()
        .find_map(|property| (property.key == SPA_PROP_INFO_params).then_some(&property.value));
    let key = match (id, params) {
        (Some(Value::Id(id)), _) => PropertyKey::Id(*id),
        (None, Some(Value::Bool(_))) => PropertyKey::Name(
            advertised_name
                .clone()
                .ok_or_else(|| "PropInfo has no property name".to_owned())?,
        ),
        (Some(_), _) => return Err("PropInfo id is not an Id".into()),
        _ => return Err("PropInfo has neither numeric id nor named params key".into()),
    };
    let unnamed_numeric = advertised_name.is_none();
    let name = advertised_name.unwrap_or_else(|| match &key {
        PropertyKey::Id(id) => format!("0x{id:08x}"),
        PropertyKey::Name(name) => name.clone(),
    });
    let type_property = object
        .properties
        .iter()
        .find(|property| property.key == SPA_PROP_INFO_type)
        .ok_or_else(|| "PropInfo has no type".to_owned())?;
    // Public SPA_POD_PROP_FLAG_READONLY is bit zero in spa/pod/pod.h.
    let writable = type_property.flags & 1 == 0 && !matches!(params, Some(Value::Bool(false)));
    let shape = property_shape(&type_property.value, labels(object)?, writable)?;
    let role = if name.starts_with("genicam-command.") {
        PropertyRole::MomentaryCommand
    } else {
        PropertyRole::Value
    };
    // Compatibility prefixes become presentation metadata; native keys stay exact.
    let display_name = string_property(object, SPA_PROP_INFO_displayName)
        .filter(|label| !label.trim().is_empty())
        .or_else(|| {
            name.strip_prefix("genicam-command.")
                .or_else(|| name.strip_prefix("genicam."))
                .map(str::to_owned)
                .or_else(|| {
                    unnamed_numeric
                        .then(|| description.clone())
                        .flatten()
                        .filter(|label| !label.trim().is_empty())
                })
        });
    Ok(PropInfoSnapshot {
        key,
        name,
        display_name,
        description,
        group,
        visibility,
        shape,
        writable,
        role,
    })
}

fn insert_observed(
    values: &mut BTreeMap<PropertyKey, PropertyValue>,
    infos: &BTreeMap<&PropertyKey, &PropInfoSnapshot>,
    key: PropertyKey,
    value: &Value,
) -> Result<(), String> {
    let Some(info) = infos.get(&key) else {
        return Ok(());
    };
    if !info.writable
        && matches!(info.shape, PropertyShape::Float { .. })
        && (matches!(value, Value::Float(value) if !value.is_finite())
            || matches!(value, Value::Double(value) if !value.is_finite()))
    {
        return Ok(());
    }
    values.insert(key, property_value(value, &info.shape)?);
    Ok(())
}

fn string_property(object: &Object, key: u32) -> Option<String> {
    object.properties.iter().find_map(|property| {
        (property.key == key)
            .then_some(&property.value)
            .and_then(|value| match value {
                Value::String(value) => Some(value.clone()),
                _ => None,
            })
    })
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

fn labels(object: &Object) -> Result<Vec<EnumerationChoice>, String> {
    let Some(value) = object
        .properties
        .iter()
        .find_map(|property| (property.key == SPA_PROP_INFO_labels).then_some(&property.value))
    else {
        return Ok(Vec::new());
    };
    let Value::Struct(fields) = value else {
        return Err("PropInfo labels is not a Struct".into());
    };
    if fields.len() % 2 != 0 {
        return Err("PropInfo labels has an incomplete value/label pair".into());
    }
    fields
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| match (&pair[0], &pair[1]) {
            (Value::Int(value), Value::String(label)) => Ok(EnumerationChoice {
                value: *value,
                label: label.clone(),
            }),
            _ => Err("PropInfo label pair is not Int/String".into()),
        })
        .collect()
}

fn property_shape(
    value: &Value,
    labels: Vec<EnumerationChoice>,
    writable: bool,
) -> Result<PropertyShape, String> {
    match value {
        Value::Bool(default) => Ok(PropertyShape::Boolean { default: *default }),
        Value::Int(default) => Ok(PropertyShape::Integer {
            storage: IntegerStorage::Int,
            constraint: integer_constraint(&[i64::from(*default)], 0),
        }),
        Value::Long(default) => Ok(PropertyShape::Integer {
            storage: IntegerStorage::Long,
            constraint: integer_constraint(&[*default], 0),
        }),
        Value::Float(default) if !writable || default.is_finite() => Ok(PropertyShape::Float {
            storage: FloatStorage::Float,
            constraint: float_constraint(&[f64::from(*default)], 0),
        }),
        Value::Double(default) if !writable || default.is_finite() => Ok(PropertyShape::Float {
            storage: FloatStorage::Double,
            constraint: float_constraint(&[*default], 0),
        }),
        Value::String(default) => Ok(PropertyShape::String {
            default: default.clone(),
        }),
        Value::Choice {
            kind,
            child_type,
            child_size,
            values,
            ..
        } => {
            // decode() has already checked element sizes and choice cardinality.
            match child_type {
                2 if matches!(kind, 0 | 3) => Ok(PropertyShape::Boolean {
                    default: u32::from_le_bytes(values[..4].try_into().unwrap()) != 0,
                }),
                4 | 5 => {
                    let values: Vec<i64> = values
                        .chunks_exact(*child_size as usize)
                        .map(|bytes| {
                            if *child_type == 4 {
                                i64::from(i32::from_le_bytes(bytes.try_into().unwrap()))
                            } else {
                                i64::from_le_bytes(bytes.try_into().unwrap())
                            }
                        })
                        .collect();
                    if *child_type == 4 && !labels.is_empty() {
                        Ok(PropertyShape::Enumeration {
                            default: values[0] as i32,
                            choices: labels,
                        })
                    } else {
                        Ok(PropertyShape::Integer {
                            storage: if *child_type == 4 {
                                IntegerStorage::Int
                            } else {
                                IntegerStorage::Long
                            },
                            constraint: integer_constraint(&values, *kind),
                        })
                    }
                }
                6 | 7 => {
                    let values: Vec<f64> = values
                        .chunks_exact(*child_size as usize)
                        .map(|bytes| {
                            if *child_type == 6 {
                                f64::from(f32::from_le_bytes(bytes.try_into().unwrap()))
                            } else {
                                f64::from_le_bytes(bytes.try_into().unwrap())
                            }
                        })
                        .collect();
                    if values.iter().any(|value| !value.is_finite()) {
                        return Err("PropInfo has a non-finite floating-point constraint".into());
                    }
                    Ok(PropertyShape::Float {
                        storage: if *child_type == 6 {
                            FloatStorage::Float
                        } else {
                            FloatStorage::Double
                        },
                        constraint: float_constraint(&values, *kind),
                    })
                }
                _ => Err("PropInfo type is not a supported scalar choice".into()),
            }
        }
        _ => Err("PropInfo type is not a supported scalar property".into()),
    }
}

fn integer_constraint(values: &[i64], kind: u32) -> IntegerConstraint {
    IntegerConstraint {
        default: values[0],
        minimum: matches!(kind, 1 | 2).then(|| values[1]),
        maximum: matches!(kind, 1 | 2).then(|| values[2]),
        step: (kind == 2).then(|| values[3]),
    }
}

fn float_constraint(values: &[f64], kind: u32) -> FloatConstraint {
    FloatConstraint {
        default: values[0],
        minimum: matches!(kind, 1 | 2).then(|| values[1]),
        maximum: matches!(kind, 1 | 2).then(|| values[2]),
        step: (kind == 2).then(|| values[3]),
    }
}

fn property_value(value: &Value, shape: &PropertyShape) -> Result<PropertyValue, String> {
    match (value, shape) {
        (Value::Bool(value), PropertyShape::Boolean { .. }) => Ok(PropertyValue::Boolean(*value)),
        (Value::Int(value), PropertyShape::Integer { .. }) => {
            Ok(PropertyValue::Integer(i64::from(*value)))
        }
        (Value::Long(value), PropertyShape::Integer { .. }) => Ok(PropertyValue::Integer(*value)),
        (Value::Int(value), PropertyShape::Enumeration { .. }) => {
            Ok(PropertyValue::Enumeration(*value))
        }
        (Value::Float(value), PropertyShape::Float { .. }) if value.is_finite() => {
            Ok(PropertyValue::Float(f64::from(*value)))
        }
        (Value::Double(value), PropertyShape::Float { .. }) if value.is_finite() => {
            Ok(PropertyValue::Float(*value))
        }
        (Value::String(value), PropertyShape::String { .. }) => {
            Ok(PropertyValue::String(value.clone()))
        }
        _ => Err("Props value does not match its PropInfo type".into()),
    }
}

#[cfg(test)]
#[path = "bridge_properties_tests.rs"]
mod tests;
