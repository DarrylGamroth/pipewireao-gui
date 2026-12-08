//! Native SPA POD translation for observed scalar Props and advertised controls.

use std::{collections::BTreeMap, io::Cursor};

use pipewire::spa::{
    self,
    pod::{
        ChoiceValue, Object, Property, PropertyFlags, Value, deserialize::PodDeserializer,
        serialize::PodSerializer,
    },
    utils::{Choice, ChoiceEnum},
};
use pipewireao_gui::client::{
    EnumerationChoice, FloatConstraint, FloatStorage, IntegerConstraint, IntegerStorage,
    ObservedPropertyValue, PropInfoSnapshot, PropertyKey, PropertyRole, PropertyShape,
    PropertyValue, PropertyVisibility,
};

pub(crate) const MAX_PROPS_RECORDS: usize = 64;
pub(crate) const MAX_PROPS_BYTES: usize = 1024 * 1024;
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
            if property.key != spa::sys::SPA_PROP_params {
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
                            <= if name == pipewireao_gui::client::NDARRAY_CHANNELS_PROPERTY {
                                pipewireao_gui::client::MAX_NDARRAY_CHANNELS_BYTES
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
    let (_, Value::Object(object)) = PodDeserializer::deserialize_any_from(bytes)
        .map_err(|error| format!("could not parse Props POD: {error:?}"))?
    else {
        return Err("Props POD is not an Object".into());
    };
    if object.type_ != spa::sys::SPA_TYPE_OBJECT_Props || object.id != spa::sys::SPA_PARAM_Props {
        return Err("parameter is not SPA_PARAM_Props".into());
    }
    Ok(object)
}

pub fn parse_prop_info(bytes: &[u8]) -> Result<PropInfoSnapshot, String> {
    let (_, Value::Object(object)) = PodDeserializer::deserialize_any_from(bytes)
        .map_err(|error| format!("could not parse PropInfo POD: {error:?}"))?
    else {
        return Err("PropInfo POD is not an Object".into());
    };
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
        if property.key == spa::sys::SPA_PROP_params {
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

pub(crate) fn serialize_property(
    info: &PropInfoSnapshot,
    value: &PropertyValue,
) -> Result<Vec<u8>, String> {
    let value = spa_value(info, value)?;
    let property = match &info.key {
        PropertyKey::Id(id) => Property::new(*id, value),
        PropertyKey::Name(name) => Property::new(
            spa::sys::SPA_PROP_params,
            Value::Struct(vec![Value::String(name.clone()), value]),
        ),
    };
    let object = Object {
        type_: spa::sys::SPA_TYPE_OBJECT_Props,
        id: spa::sys::SPA_PARAM_Props,
        properties: vec![property],
    };
    PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
        .map(|serialized| serialized.0.into_inner())
        .map_err(|error| format!("could not serialize Props: {error:?}"))
}

fn parse_prop_info_object(object: &Object) -> Result<PropInfoSnapshot, String> {
    if object.type_ != spa::sys::SPA_TYPE_OBJECT_PropInfo
        || object.id != spa::sys::SPA_PARAM_PropInfo
    {
        return Err("parameter is not SPA_PARAM_PropInfo".into());
    }
    let advertised_name = string_property(object, spa::sys::SPA_PROP_INFO_name);
    let description = string_property(object, spa::sys::SPA_PROP_INFO_description);
    let group = string_property(object, spa::sys::SPA_PROP_INFO_group)
        .map(|group| {
            group
                .split('/')
                .filter(|category| !category.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|group| !group.is_empty());
    let visibility = string_property(object, spa::sys::SPA_PROP_INFO_visibility)
        .map(|value| parse_visibility(&value));
    let id = object.properties.iter().find_map(|property| {
        (property.key == spa::sys::SPA_PROP_INFO_id).then_some(&property.value)
    });
    let params = object.properties.iter().find_map(|property| {
        (property.key == spa::sys::SPA_PROP_INFO_params).then_some(&property.value)
    });
    let key = match (id, params) {
        (Some(Value::Id(id)), _) => PropertyKey::Id(id.0),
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
        .find(|property| property.key == spa::sys::SPA_PROP_INFO_type)
        .ok_or_else(|| "PropInfo has no type".to_owned())?;
    let writable = !type_property.flags.contains(PropertyFlags::READONLY)
        && !matches!(params, Some(Value::Bool(false)));
    let shape = property_shape(&type_property.value, labels(object)?, writable)?;
    let role = if name.starts_with("genicam-command.") {
        PropertyRole::MomentaryCommand
    } else {
        PropertyRole::Value
    };
    // Compatibility prefixes become presentation metadata; native keys stay exact.
    let display_name = string_property(object, spa::sys::SPA_PROP_INFO_displayName)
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
    let Some(value) = object.properties.iter().find_map(|property| {
        (property.key == spa::sys::SPA_PROP_INFO_labels).then_some(&property.value)
    }) else {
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
        Value::Choice(ChoiceValue::Bool(Choice(_, choice))) => match choice {
            ChoiceEnum::None(default) | ChoiceEnum::Enum { default, .. } => {
                Ok(PropertyShape::Boolean { default: *default })
            }
            _ => Err("Boolean PropInfo has unsupported choice".into()),
        },
        Value::Int(default) => Ok(PropertyShape::Integer {
            storage: IntegerStorage::Int,
            constraint: unconstrained_integer(i64::from(*default)),
        }),
        Value::Long(default) => Ok(PropertyShape::Integer {
            storage: IntegerStorage::Long,
            constraint: unconstrained_integer(*default),
        }),
        Value::Choice(ChoiceValue::Int(Choice(_, choice))) if !labels.is_empty() => {
            Ok(PropertyShape::Enumeration {
                default: choice_default(choice),
                choices: labels,
            })
        }
        Value::Choice(ChoiceValue::Int(Choice(_, choice))) => Ok(PropertyShape::Integer {
            storage: IntegerStorage::Int,
            constraint: integer_choice(choice, i64::from),
        }),
        Value::Choice(ChoiceValue::Long(Choice(_, choice))) => Ok(PropertyShape::Integer {
            storage: IntegerStorage::Long,
            constraint: integer_choice(choice, |value| value),
        }),
        Value::Float(default) if !writable || default.is_finite() => Ok(PropertyShape::Float {
            storage: FloatStorage::Float,
            constraint: unconstrained_float(f64::from(*default)),
        }),
        Value::Double(default) if !writable || default.is_finite() => Ok(PropertyShape::Float {
            storage: FloatStorage::Double,
            constraint: unconstrained_float(*default),
        }),
        Value::Choice(ChoiceValue::Float(Choice(_, choice))) => Ok(PropertyShape::Float {
            storage: FloatStorage::Float,
            constraint: float_choice(choice, f64::from),
        }),
        Value::Choice(ChoiceValue::Double(Choice(_, choice))) => Ok(PropertyShape::Float {
            storage: FloatStorage::Double,
            constraint: float_choice(choice, |value| value),
        }),
        Value::String(default) => Ok(PropertyShape::String {
            default: default.clone(),
        }),
        _ => Err("PropInfo type is not a supported scalar property".into()),
    }
}

fn choice_default(choice: &ChoiceEnum<i32>) -> i32 {
    match choice {
        ChoiceEnum::None(value) => *value,
        ChoiceEnum::Range { default, .. }
        | ChoiceEnum::Step { default, .. }
        | ChoiceEnum::Enum { default, .. }
        | ChoiceEnum::Flags { default, .. } => *default,
    }
}

fn unconstrained_integer(default: i64) -> IntegerConstraint {
    IntegerConstraint {
        default,
        minimum: None,
        maximum: None,
        step: None,
    }
}

fn integer_choice<T: spa::pod::CanonicalFixedSizedPod + Copy>(
    choice: &ChoiceEnum<T>,
    convert: impl Fn(T) -> i64,
) -> IntegerConstraint {
    match choice {
        ChoiceEnum::Range { default, min, max } => IntegerConstraint {
            default: convert(*default),
            minimum: Some(convert(*min)),
            maximum: Some(convert(*max)),
            step: None,
        },
        ChoiceEnum::Step {
            default,
            min,
            max,
            step,
        } => IntegerConstraint {
            default: convert(*default),
            minimum: Some(convert(*min)),
            maximum: Some(convert(*max)),
            step: Some(convert(*step)),
        },
        ChoiceEnum::None(default)
        | ChoiceEnum::Enum { default, .. }
        | ChoiceEnum::Flags { default, .. } => unconstrained_integer(convert(*default)),
    }
}

fn unconstrained_float(default: f64) -> FloatConstraint {
    FloatConstraint {
        default,
        minimum: None,
        maximum: None,
        step: None,
    }
}

fn float_choice<T: spa::pod::CanonicalFixedSizedPod + Copy>(
    choice: &ChoiceEnum<T>,
    convert: impl Fn(T) -> f64,
) -> FloatConstraint {
    match choice {
        ChoiceEnum::Range { default, min, max } => FloatConstraint {
            default: convert(*default),
            minimum: Some(convert(*min)),
            maximum: Some(convert(*max)),
            step: None,
        },
        ChoiceEnum::Step {
            default,
            min,
            max,
            step,
        } => FloatConstraint {
            default: convert(*default),
            minimum: Some(convert(*min)),
            maximum: Some(convert(*max)),
            step: Some(convert(*step)),
        },
        ChoiceEnum::None(default)
        | ChoiceEnum::Enum { default, .. }
        | ChoiceEnum::Flags { default, .. } => unconstrained_float(convert(*default)),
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
        (Value::Float(value), PropertyShape::Float { .. }) => {
            Ok(PropertyValue::Float(f64::from(*value)))
        }
        (Value::Double(value), PropertyShape::Float { .. }) => Ok(PropertyValue::Float(*value)),
        (Value::String(value), PropertyShape::String { .. }) => {
            Ok(PropertyValue::String(value.clone()))
        }
        _ => Err("Props value does not match its PropInfo type".into()),
    }
}

fn spa_value(info: &PropInfoSnapshot, value: &PropertyValue) -> Result<Value, String> {
    match (&info.shape, value) {
        (PropertyShape::Boolean { .. }, PropertyValue::Boolean(value)) => Ok(Value::Bool(*value)),
        (
            PropertyShape::Integer {
                storage: IntegerStorage::Int,
                ..
            },
            PropertyValue::Integer(value),
        ) => i32::try_from(*value)
            .map(Value::Int)
            .map_err(|_| format!("{} is outside the Int range", info.name)),
        (
            PropertyShape::Integer {
                storage: IntegerStorage::Long,
                ..
            },
            PropertyValue::Integer(value),
        ) => Ok(Value::Long(*value)),
        (
            PropertyShape::Float {
                storage: FloatStorage::Float,
                ..
            },
            PropertyValue::Float(value),
        ) => {
            let narrowed = *value as f32;
            if !narrowed.is_finite() && value.is_finite() {
                Err(format!("{} is outside the Float range", info.name))
            } else {
                Ok(Value::Float(narrowed))
            }
        }
        (
            PropertyShape::Float {
                storage: FloatStorage::Double,
                ..
            },
            PropertyValue::Float(value),
        ) => Ok(Value::Double(*value)),
        (PropertyShape::Enumeration { .. }, PropertyValue::Enumeration(value)) => {
            Ok(Value::Int(*value))
        }
        (PropertyShape::String { .. }, PropertyValue::String(value)) => {
            Ok(Value::String(value.clone()))
        }
        _ => Err(format!("{} has an invalid draft type", info.name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipewire::spa::{
        pod::Property,
        utils::{ChoiceFlags, Id},
    };

    fn object(type_: u32, id: u32, properties: Vec<Property>) -> Object {
        Object {
            type_,
            id,
            properties,
        }
    }

    fn bytes(object: Object) -> Vec<u8> {
        PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
            .unwrap()
            .0
            .into_inner()
    }

    #[test]
    fn channel_transport_reserved_string_limit_matches_portable_props_projection() {
        use pipewireao_gui::client::{MAX_NDARRAY_CHANNELS_BYTES, NDARRAY_CHANNELS_PROPERTY};
        for (name, length, available) in [
            ("ordinary", 4096, true),
            ("ordinary", 4097, false),
            (NDARRAY_CHANNELS_PROPERTY, 4097, true),
            (NDARRAY_CHANNELS_PROPERTY, MAX_NDARRAY_CHANNELS_BYTES, true),
            (
                NDARRAY_CHANNELS_PROPERTY,
                MAX_NDARRAY_CHANNELS_BYTES + 1,
                false,
            ),
        ] {
            let text = "x".repeat(length);
            let records = vec![(
                0,
                bytes(object(
                    spa::sys::SPA_TYPE_OBJECT_Props,
                    spa::sys::SPA_PARAM_Props,
                    vec![Property::new(
                        spa::sys::SPA_PROP_params,
                        Value::Struct(vec![
                            Value::String(name.into()),
                            Value::String(text.clone()),
                        ]),
                    )],
                )),
            )];
            let native = parse_props_params(&records).unwrap();
            let portable = pipewireao_gui::bridge_properties::parse_props_params(&records).unwrap();
            assert_eq!(native, portable, "{name} at {length} bytes");
            assert_eq!(
                native[name],
                if available {
                    ObservedPropertyValue::Value(PropertyValue::String(text))
                } else {
                    ObservedPropertyValue::Unavailable
                },
                "{name} at {length} bytes"
            );
        }
    }

    fn named_info(name: &str, value: Value) -> Object {
        object(
            spa::sys::SPA_TYPE_OBJECT_PropInfo,
            spa::sys::SPA_PARAM_PropInfo,
            vec![
                Property::new(spa::sys::SPA_PROP_INFO_name, Value::String(name.into())),
                Property::new(spa::sys::SPA_PROP_INFO_params, Value::Bool(true)),
                Property::new(spa::sys::SPA_PROP_INFO_type, value),
            ],
        )
    }

    #[test]
    fn unavailable_read_only_measurement_preserves_scalar_metadata_and_readback() {
        use pipewireao_gui::bridge_properties as portable;
        let mut status = named_info("fraction", Value::Double(f64::NAN));
        status.properties[2].flags = PropertyFlags::READONLY;
        let metadata = bytes(status);
        let native = parse_prop_info(&metadata).unwrap();
        let browser = portable::parse_prop_info(&metadata).unwrap();
        assert_eq!(native, browser);
        assert!(!native.writable);
        assert!(parse_prop_info(&bytes(named_info("gain", Value::Double(f64::NAN)))).is_err());

        let gain = parse_prop_info(&bytes(named_info("gain", Value::Double(0.5)))).unwrap();
        let read = |fraction| {
            bytes(object(
                spa::sys::SPA_TYPE_OBJECT_Props,
                spa::sys::SPA_PARAM_Props,
                vec![Property::new(
                    spa::sys::SPA_PROP_params,
                    Value::Struct(vec![
                        Value::String("fraction".into()),
                        Value::Double(fraction),
                        Value::String("gain".into()),
                        Value::Double(0.5),
                    ]),
                )],
            ))
        };
        let mut expected = BTreeMap::from([(gain.key.clone(), PropertyValue::Float(0.5))]);
        let infos = [native.clone(), gain];
        for fraction in [f64::NAN, 0.25] {
            if fraction.is_finite() {
                expected.insert(native.key.clone(), PropertyValue::Float(fraction));
            }
            let props = read(fraction);
            assert_eq!(parse_props(&props, &infos).unwrap(), expected);
            assert_eq!(portable::parse_props(&props, &infos).unwrap(), expected);
        }
    }

    #[test]
    fn numeric_driver_properties_may_omit_name() {
        let id = spa::sys::SPA_PROP_clockDevice;
        let info = parse_prop_info(&bytes(object(
            spa::sys::SPA_TYPE_OBJECT_PropInfo,
            spa::sys::SPA_PARAM_PropInfo,
            vec![
                Property::new(spa::sys::SPA_PROP_INFO_id, Value::Id(spa::utils::Id(id))),
                Property::new(
                    spa::sys::SPA_PROP_INFO_description,
                    Value::String("Clock device".into()),
                ),
                Property::new(spa::sys::SPA_PROP_INFO_type, Value::String("".into())),
            ],
        )))
        .unwrap();
        assert_eq!(info.key, PropertyKey::Id(id));
        assert_eq!(info.name, format!("0x{id:08x}"));
        assert_eq!(info.display_name.as_deref(), Some("Clock device"));
        assert_eq!(info.role, PropertyRole::Value);
        let value = PropertyValue::String("device0".into());
        let serialized = serialize_property(&info, &value).unwrap();
        assert_eq!(
            parse_props(&serialized, std::slice::from_ref(&info)).unwrap()[&info.key],
            value
        );
    }

    #[test]
    fn unnamed_numeric_properties_keep_id_identity_without_inferred_command_roles() {
        let id = 0xf00d_babe;
        for description in [None, Some("genicam-command.Reset"), Some(" ")] {
            let mut properties = vec![
                Property::new(spa::sys::SPA_PROP_INFO_id, Value::Id(spa::utils::Id(id))),
                Property::new(spa::sys::SPA_PROP_INFO_type, Value::Bool(false)),
            ];
            if let Some(description) = description {
                properties.push(Property::new(
                    spa::sys::SPA_PROP_INFO_description,
                    Value::String(description.into()),
                ));
            }
            let info = parse_prop_info(&bytes(object(
                spa::sys::SPA_TYPE_OBJECT_PropInfo,
                spa::sys::SPA_PARAM_PropInfo,
                properties,
            )))
            .unwrap();
            assert_eq!(info.name, "0xf00dbabe");
            assert_eq!(info.key, PropertyKey::Id(id));
            assert_eq!(
                info.display_name.as_deref(),
                description.filter(|label| !label.trim().is_empty())
            );
            assert_eq!(info.role, PropertyRole::Value);
        }
        let mut named = named_info("missing-name", Value::Bool(false));
        named
            .properties
            .retain(|property| property.key != spa::sys::SPA_PROP_INFO_name);
        assert!(parse_prop_info(&bytes(named)).is_err());
    }

    #[test]
    fn genicam_scalars_decode_and_serialize_with_exact_native_keys() {
        for (name, advertised, value) in [
            (
                "genicam.ReverseX",
                Value::Bool(false),
                PropertyValue::Boolean(false),
            ),
            (
                "genicam.Width",
                Value::Int(640),
                PropertyValue::Integer(640),
            ),
            (
                "genicam.Timestamp",
                Value::Long(1_i64 << 40),
                PropertyValue::Integer(1_i64 << 40),
            ),
            ("genicam.Gain", Value::Float(1.5), PropertyValue::Float(1.5)),
            (
                "genicam.ExposureTime",
                Value::Double(2500.0),
                PropertyValue::Float(2500.0),
            ),
            (
                "genicam.DeviceUserID",
                Value::String("camera A".into()),
                PropertyValue::String("camera A".into()),
            ),
            (
                "genicam-command.Reset",
                Value::Bool(false),
                PropertyValue::Boolean(false),
            ),
        ] {
            let info = parse_prop_info(&bytes(named_info(name, advertised.clone()))).unwrap();
            assert_eq!(info.name, name);
            assert_eq!(info.key, PropertyKey::Name(name.into()));
            assert_eq!(
                info.display_name.as_deref(),
                name.split_once('.').map(|(_, feature)| feature)
            );
            assert_eq!(info.shape.default_value(), value);
            assert_eq!(
                info.role,
                if name.starts_with("genicam-command.") {
                    PropertyRole::MomentaryCommand
                } else {
                    PropertyRole::Value
                }
            );
            let serialized = serialize_property(&info, &value).unwrap();
            let (_, Value::Object(props)) =
                PodDeserializer::deserialize_any_from(&serialized).unwrap()
            else {
                panic!("serialized Props was not an Object");
            };
            assert_eq!(props.properties[0].key, spa::sys::SPA_PROP_params);
            assert_eq!(
                props.properties[0].value,
                Value::Struct(vec![Value::String(name.into()), advertised])
            );
            assert_eq!(
                parse_props(&serialized, std::slice::from_ref(&info)).unwrap()[&info.key],
                value
            );
        }
    }

    #[test]
    fn display_name_mapping_is_limited_to_native_compatibility_prefixes() {
        for name in ["Width", "vendor.genicam.Width", "genicamish.Width"] {
            let info = parse_prop_info(&bytes(named_info(name, Value::Int(640)))).unwrap();
            assert_eq!(info.display_name, None);
            assert_eq!(info.name, name);
            assert_eq!(info.key, PropertyKey::Name(name.into()));
        }
    }

    #[test]
    fn advertised_display_labels_preserve_named_property_identity_and_writes() {
        for name in ["correction:gain", "vendor.threshold", "genicam.Gain"] {
            let mut object = named_info(name, Value::Float(0.5));
            object.properties.push(Property::new(
                spa::sys::SPA_PROP_INFO_displayName,
                Value::String("Gain".into()),
            ));
            let info = parse_prop_info(&bytes(object)).unwrap();
            assert_eq!(info.display_name.as_deref(), Some("Gain"));
            assert_eq!(info.name, name);
            assert_eq!(info.key, PropertyKey::Name(name.into()));
            let serialized = serialize_property(&info, &PropertyValue::Float(0.25)).unwrap();
            let (_, Value::Object(props)) =
                PodDeserializer::deserialize_any_from(&serialized).unwrap()
            else {
                panic!("serialized Props was not an Object");
            };
            assert_eq!(
                props.properties[0].value,
                Value::Struct(vec![Value::String(name.into()), Value::Float(0.25)])
            );
        }
    }

    #[test]
    fn blank_display_labels_fall_back_without_stripping_arbitrary_prefixes() {
        for label in ["", "  "] {
            let mut object = named_info("filter:gain", Value::Float(0.5));
            object.properties.push(Property::new(
                spa::sys::SPA_PROP_INFO_displayName,
                Value::String(label.into()),
            ));
            let info = parse_prop_info(&bytes(object)).unwrap();
            assert_eq!(info.display_name, None);
            assert_eq!(info.name, "filter:gain");
        }
    }

    #[test]
    fn numeric_properties_use_advertised_display_labels_without_changing_id() {
        let id = spa::sys::SPA_PROP_clockDevice;
        let info = parse_prop_info(&bytes(object(
            spa::sys::SPA_TYPE_OBJECT_PropInfo,
            spa::sys::SPA_PARAM_PropInfo,
            vec![
                Property::new(spa::sys::SPA_PROP_INFO_id, Value::Id(Id(id))),
                Property::new(spa::sys::SPA_PROP_INFO_type, Value::String(String::new())),
                Property::new(
                    spa::sys::SPA_PROP_INFO_description,
                    Value::String("Detailed description".into()),
                ),
                Property::new(
                    spa::sys::SPA_PROP_INFO_displayName,
                    Value::String("Clock".into()),
                ),
            ],
        )))
        .unwrap();
        assert_eq!(info.display_name.as_deref(), Some("Clock"));
        assert_eq!(info.key, PropertyKey::Id(id));
        assert_eq!(info.description.as_deref(), Some("Detailed description"));
    }

    #[test]
    fn genicam_constraints_preserve_range_step_and_storage() {
        let info = parse_prop_info(&bytes(named_info(
            "genicam.Width",
            Value::Choice(ChoiceValue::Long(Choice(
                ChoiceFlags::empty(),
                ChoiceEnum::Step {
                    default: 640,
                    min: 64,
                    max: 4096,
                    step: 8,
                },
            ))),
        )))
        .unwrap();
        assert_eq!(
            info.shape,
            PropertyShape::Integer {
                storage: IntegerStorage::Long,
                constraint: IntegerConstraint {
                    default: 640,
                    minimum: Some(64),
                    maximum: Some(4096),
                    step: Some(8)
                },
            }
        );
        let info = parse_prop_info(&bytes(named_info(
            "genicam.ExposureTime",
            Value::Choice(ChoiceValue::Double(Choice(
                ChoiceFlags::empty(),
                ChoiceEnum::Range {
                    default: 1000.0,
                    min: 10.0,
                    max: 10000.0,
                },
            ))),
        )))
        .unwrap();
        assert_eq!(
            info.shape,
            PropertyShape::Float {
                storage: FloatStorage::Double,
                constraint: FloatConstraint {
                    default: 1000.0,
                    minimum: Some(10.0),
                    maximum: Some(10000.0),
                    step: None
                },
            }
        );
    }

    #[test]
    fn read_only_flags_and_named_params_permissions_follow_each_advertisement() {
        for (readonly, params, writable) in [
            (false, true, true),
            (true, true, false),
            (false, false, false),
            (false, true, true),
        ] {
            let mut object = named_info("genicam.Width", Value::Int(640));
            object.properties[1].value = Value::Bool(params);
            object.properties[2]
                .flags
                .set(PropertyFlags::READONLY, readonly);
            let info = parse_prop_info(&bytes(object)).unwrap();
            assert_eq!(info.writable, writable);
            assert_eq!(info.key, PropertyKey::Name("genicam.Width".into()));
            assert_eq!(info.display_name.as_deref(), Some("Width"));
        }
    }

    #[test]
    fn visibility_metadata_decodes_all_supported_levels() {
        for (label, expected) in [
            ("Beginner", PropertyVisibility::Beginner),
            ("expert", PropertyVisibility::Expert),
            ("GURU", PropertyVisibility::Guru),
            ("Invisible", PropertyVisibility::Invisible),
        ] {
            let mut object = named_info("genicam.Width", Value::Int(640));
            object.properties.push(Property::new(
                spa::sys::SPA_PROP_INFO_visibility,
                Value::String(label.into()),
            ));
            assert_eq!(
                parse_prop_info(&bytes(object)).unwrap().visibility,
                Some(expected)
            );
        }
    }

    #[test]
    fn missing_optional_presentation_metadata_stays_missing() {
        let object = Object {
            type_: spa::sys::SPA_TYPE_OBJECT_PropInfo,
            id: spa::sys::SPA_PARAM_PropInfo,
            properties: vec![
                Property::new(
                    spa::sys::SPA_PROP_INFO_name,
                    Value::String("genicam.Width".into()),
                ),
                Property::new(spa::sys::SPA_PROP_INFO_params, Value::Bool(true)),
                Property::new(spa::sys::SPA_PROP_INFO_type, Value::Int(640)),
            ],
        };
        let info = parse_prop_info_object(&object).unwrap();
        assert_eq!(info.display_name.as_deref(), Some("Width"));
        assert_eq!(info.description, None);
        assert_eq!(info.group, None);
        assert_eq!(info.visibility, None);
        assert_eq!(info.role, PropertyRole::Value);
    }

    #[test]
    fn command_compatibility_name_maps_only_at_native_boundary() {
        let object = Object {
            type_: spa::sys::SPA_TYPE_OBJECT_PropInfo,
            id: spa::sys::SPA_PARAM_PropInfo,
            properties: vec![
                Property::new(
                    spa::sys::SPA_PROP_INFO_name,
                    Value::String("genicam-command.Reset".into()),
                ),
                Property::new(spa::sys::SPA_PROP_INFO_params, Value::Bool(true)),
                Property::new(spa::sys::SPA_PROP_INFO_type, Value::Bool(false)),
            ],
        };
        assert_eq!(
            parse_prop_info_object(&object).unwrap().role,
            PropertyRole::MomentaryCommand
        );
    }

    #[test]
    fn parses_named_enumeration_presentation() {
        let info = parse_prop_info(&bytes(object(
            spa::sys::SPA_TYPE_OBJECT_PropInfo,
            spa::sys::SPA_PARAM_PropInfo,
            vec![
                Property::new(
                    spa::sys::SPA_PROP_INFO_name,
                    Value::String("genicam.TriggerMode".into()),
                ),
                Property::new(
                    spa::sys::SPA_PROP_INFO_description,
                    Value::String("Trigger mode".into()),
                ),
                Property::new(
                    spa::sys::SPA_PROP_INFO_group,
                    Value::String("AcquisitionControl/TriggerControl".into()),
                ),
                Property::new(
                    spa::sys::SPA_PROP_INFO_visibility,
                    Value::String("Expert".into()),
                ),
                Property::new(
                    spa::sys::SPA_PROP_INFO_type,
                    Value::Choice(ChoiceValue::Int(Choice(
                        ChoiceFlags::empty(),
                        ChoiceEnum::Enum {
                            default: 0,
                            alternatives: vec![0, 1],
                        },
                    ))),
                ),
                Property::new(
                    spa::sys::SPA_PROP_INFO_labels,
                    Value::Struct(vec![
                        Value::Int(0),
                        Value::String("Off".into()),
                        Value::Int(1),
                        Value::String("On".into()),
                    ]),
                ),
                Property::new(spa::sys::SPA_PROP_INFO_params, Value::Bool(true)),
            ],
        )))
        .unwrap();
        assert_eq!(info.key, PropertyKey::Name("genicam.TriggerMode".into()));
        assert_eq!(info.name, "genicam.TriggerMode");
        assert_eq!(info.display_name.as_deref(), Some("TriggerMode"));
        assert_eq!(
            info.group,
            Some(vec!["AcquisitionControl".into(), "TriggerControl".into()])
        );
        assert_eq!(info.visibility, Some(PropertyVisibility::Expert));
        assert!(info.writable);
        assert_eq!(
            info.shape,
            PropertyShape::Enumeration {
                default: 0,
                choices: vec![
                    EnumerationChoice {
                        value: 0,
                        label: "Off".into()
                    },
                    EnumerationChoice {
                        value: 1,
                        label: "On".into()
                    }
                ],
            }
        );
        let serialized = serialize_property(&info, &PropertyValue::Enumeration(1)).unwrap();
        assert_eq!(
            parse_props(&serialized, std::slice::from_ref(&info)).unwrap()[&info.key],
            PropertyValue::Enumeration(1)
        );
    }

    #[test]
    fn numeric_property_preserves_id_storage_and_read_only_flag() {
        let mut type_property = Property::new(spa::sys::SPA_PROP_INFO_type, Value::Long(4));
        type_property.flags = PropertyFlags::READONLY;
        let info = parse_prop_info_object(&object(
            spa::sys::SPA_TYPE_OBJECT_PropInfo,
            spa::sys::SPA_PARAM_PropInfo,
            vec![
                Property::new(spa::sys::SPA_PROP_INFO_id, Value::Id(Id(0x100_0001))),
                Property::new(
                    spa::sys::SPA_PROP_INFO_name,
                    Value::String("iterations".into()),
                ),
                type_property,
            ],
        ))
        .unwrap();
        assert_eq!(info.key, PropertyKey::Id(0x100_0001));
        assert!(!info.writable);
        assert!(matches!(
            info.shape,
            PropertyShape::Integer {
                storage: IntegerStorage::Long,
                ..
            }
        ));
    }

    #[test]
    fn parses_named_props_against_advertised_shape() {
        let info = PropInfoSnapshot {
            key: PropertyKey::Name("genicam.ExposureTime".into()),
            name: "genicam.ExposureTime".into(),
            display_name: Some("ExposureTime".into()),
            description: None,
            group: None,
            visibility: None,
            shape: PropertyShape::Float {
                storage: FloatStorage::Double,
                constraint: unconstrained_float(1000.0),
            },
            writable: true,
            role: PropertyRole::Value,
        };
        let values = parse_props(
            &bytes(object(
                spa::sys::SPA_TYPE_OBJECT_Props,
                spa::sys::SPA_PARAM_Props,
                vec![Property::new(
                    spa::sys::SPA_PROP_params,
                    Value::Struct(vec![
                        Value::String("genicam.ExposureTime".into()),
                        Value::Double(2500.0),
                    ]),
                )],
            )),
            std::slice::from_ref(&info),
        )
        .unwrap();
        assert_eq!(values[&info.key], PropertyValue::Float(2500.0));
    }

    #[test]
    fn serializes_numeric_property_with_advertised_id_and_storage() {
        let info = PropInfoSnapshot {
            key: PropertyKey::Id(0x100_0001),
            name: "iterations".into(),
            display_name: None,
            description: None,
            group: None,
            visibility: None,
            shape: PropertyShape::Integer {
                storage: IntegerStorage::Long,
                constraint: unconstrained_integer(4),
            },
            writable: true,
            role: PropertyRole::Value,
        };
        let serialized = serialize_property(&info, &PropertyValue::Integer(12)).unwrap();
        let (_, Value::Object(props)) = PodDeserializer::deserialize_any_from(&serialized).unwrap()
        else {
            panic!("serialized Props was not an Object");
        };
        assert_eq!(props.properties[0].key, 0x100_0001);
        assert_eq!(props.properties[0].value, Value::Long(12));
    }
}

#[cfg(test)]
#[path = "native_property/props_params_tests.rs"]
mod props_params_tests;
