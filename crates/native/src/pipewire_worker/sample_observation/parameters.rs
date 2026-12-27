use std::{ffi::CStr, io::Cursor};

use pipewire::spa;
use pipewireao_gui::client::ObservationKind;
use spa::{
    pod::{ChoiceValue, Object, Pod, Property, Value, serialize::PodSerializer},
    utils::{Choice, ChoiceEnum, ChoiceFlags, Id, Rectangle},
};

use super::capture::{NdArrayCaptureFormat, SAMPLE_BUFFER_COUNT};

pub(super) fn parse_ndarray_capture_format(param: &Pod) -> Result<NdArrayCaptureFormat, String> {
    let object = param
        .as_object()
        .map_err(|_| "ndarray sample format must be a fixed native format object".to_owned())?;
    if !object.is_fixated() {
        return Err("ndarray sample format must be fixed after negotiation".into());
    }
    let mut info = std::mem::MaybeUninit::<spa::sys::spa_ndarray_info>::zeroed();
    // The public owner parser validates required fields, duplicates, shapes,
    // rates, and both direct and fixed ChoiceNone representations. `param`
    // remains borrowed for the entire call. Initialize unused shape entries
    // to zero; the parser fills the reported dimensions on success.
    let result = unsafe {
        spa::sys::spa_format_ndarray_ext_parse(
            param.as_raw_ptr(),
            info.as_mut_ptr(),
            std::mem::size_of::<spa::sys::spa_ndarray_info>(),
        )
    };
    if result < 0 {
        return Err("ndarray panel requires a fixed native ndarray format".into());
    }
    let info = unsafe { info.assume_init() };
    const _: () = assert!(
        pipewireao_gui::client::MAX_NDARRAY_DIMENSIONS
            == spa::sys::SPA_NDARRAY_MAX_DIMENSIONS as usize
    );
    if info.n_dimensions == 0 || info.n_dimensions > spa::sys::SPA_NDARRAY_MAX_DIMENSIONS {
        return Err("ndarray observation rank exceeds the supported native shape capacity".into());
    }
    let shape = info.shape[..info.n_dimensions as usize].to_vec();
    let display_shape = match shape.as_slice() {
        [length] => [1, *length],
        [.., rows, columns] => [*rows, *columns],
        [] => unreachable!("validated observation rank"),
    };
    let native = spa::param::format::NdArrayFormat::new(
        spa::param::format::ElementType::from_raw(info.element_type),
        shape,
        spa::param::format::NdArrayLayout::from_raw(info.layout),
        (info.rate.denom != 0).then_some(info.rate),
    )
    .map_err(|error| format!("invalid ndarray sample format: {error:?}"))?;
    let mut schema = std::ptr::null();
    // The owner returns a NUL-terminated string borrowed from this POD and
    // rejects duplicate or non-fixed schema properties. Copy it before the
    // callback's borrowed POD expires.
    let result = unsafe {
        spa::sys::spa_format_ndarray_parse_string(
            param.as_raw_ptr(),
            spa::sys::SPA_FORMAT_NDARRAY_schema,
            &mut schema,
        )
    };
    if result < 0 {
        return Err("ndarray format has an invalid or duplicate semantic schema".into());
    }
    if schema.is_null() {
        return Err("ndarray format has no semantic schema".into());
    }
    let schema = unsafe { CStr::from_ptr(schema) }
        .to_str()
        .map_err(|_| "ndarray format semantic schema is not UTF-8".to_owned())?;
    if schema.is_empty() {
        return Err("ndarray format has no semantic schema".into());
    }
    if let Some(expected) = crate::schemas::schema_element_type(schema) {
        use spa::param::format::ElementType as E;
        let actual = match native.element_type() {
            E::Bool8 => "BOOL8",
            E::I8 => "I8",
            E::U8 => "U8",
            E::I16Le => "I16_LE",
            E::U16Le => "U16_LE",
            E::I32Le => "I32_LE",
            E::U32Le => "U32_LE",
            E::I64Le => "I64_LE",
            E::U64Le => "U64_LE",
            E::I128Le => "I128_LE",
            E::U128Le => "U128_LE",
            E::F32Le => "F32_LE",
            E::F64Le => "F64_LE",
            _ => "unsupported",
        };
        if actual != expected {
            return Err(format!(
                "ndarray schema {schema} requires {expected}, received {actual}"
            ));
        }
    }
    Ok(NdArrayCaptureFormat {
        native,
        display_shape,
        schema: schema.to_owned(),
    })
}

pub(super) fn video_enum_format() -> Result<Vec<u8>, String> {
    let object = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        spa::param::ParamType::EnumFormat,
        spa::pod::property!(
            spa::param::format::FormatProperties::MediaType,
            Id,
            spa::param::format::MediaType::Video
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::MediaSubtype,
            Id,
            spa::param::format::MediaSubtype::Raw
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            spa::param::video::VideoFormat::GRAY8,
            spa::param::video::VideoFormat::GRAY8,
            spa::param::video::VideoFormat::GRAY16_LE,
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle {
                width: 640,
                height: 480,
            },
            Rectangle {
                width: 1,
                height: 1,
            },
            Rectangle {
                width: 65535,
                height: 65535,
            }
        ),
    );
    PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(object))
        .map(|serialized| serialized.0.into_inner())
        .map_err(|error| format!("could not serialize video EnumFormat: {error:?}"))
}

#[cfg(test)]
pub(super) fn sample_stream_parameters(kind: ObservationKind) -> Result<Vec<Vec<u8>>, String> {
    sample_stream_parameters_with_metadata(kind, &scientific_metadata_profile())
}
pub(super) fn sample_stream_parameters_with_metadata(
    kind: ObservationKind,
    metadata: &[MetadataLayout],
) -> Result<Vec<Vec<u8>>, String> {
    let mut parameters = vec![match kind {
        ObservationKind::Video => video_enum_format()?,
        ObservationKind::NdArray => ndarray_enum_format()?,
    }];
    parameters.extend(sample_metadata_parameters(metadata)?);
    Ok(parameters)
}

#[cfg(test)]
pub(super) fn sample_buffer_parameters(
    byte_count: usize,
    stride: usize,
) -> Result<Vec<Vec<u8>>, String> {
    sample_buffer_parameters_with_metadata(byte_count, stride, &scientific_metadata_profile())
}
pub(super) fn sample_buffer_parameters_with_metadata(
    byte_count: usize,
    stride: usize,
    metadata: &[MetadataLayout],
) -> Result<Vec<Vec<u8>>, String> {
    let byte_count =
        i64::try_from(byte_count).map_err(|_| "sample byte count exceeds SPA Long".to_owned())?;
    let stride =
        i64::try_from(stride).map_err(|_| "sample buffer stride exceeds SPA Long".to_owned())?;
    let memory_types = [
        spa::buffer::DataType::MemPtr,
        spa::buffer::DataType::MemFd,
        spa::buffer::DataType::DmaBuf,
    ]
    .into_iter()
    .try_fold(0i32, |types, data_type| {
        1i32.checked_shl(data_type.as_raw())
            .map(|flag| types | flag)
    })
    .ok_or_else(|| "sample buffer data type exceeds SPA flag width".to_owned())?;
    let buffers = Object {
        type_: spa::sys::SPA_TYPE_OBJECT_ParamBuffers,
        id: spa::sys::SPA_PARAM_Buffers,
        properties: vec![
            Property::new(
                spa::param::BufferProperties::Buffers.as_raw(),
                Value::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: SAMPLE_BUFFER_COUNT as i32,
                        min: 2,
                        max: 64,
                    },
                ))),
            ),
            Property::new(spa::param::BufferProperties::Blocks.as_raw(), Value::Int(1)),
            Property::new(
                spa::param::BufferProperties::Size.as_raw(),
                Value::Long(byte_count),
            ),
            Property::new(
                spa::param::BufferProperties::Stride.as_raw(),
                Value::Long(stride),
            ),
            Property::new(
                spa::param::BufferProperties::DataType.as_raw(),
                Value::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Flags {
                        default: memory_types,
                        flags: Vec::new(),
                    },
                ))),
            ),
        ],
    };
    let mut parameters = vec![
        PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(buffers))
            .map(|serialized| serialized.0.into_inner())
            .map_err(|error| format!("could not serialize sample Buffers parameter: {error:?}"))?,
    ];
    parameters.extend(sample_metadata_parameters(metadata)?);
    Ok(parameters)
}

fn sample_metadata_parameters(metadata: &[MetadataLayout]) -> Result<Vec<Vec<u8>>, String> {
    metadata
        .iter()
        .map(|record| {
            sample_meta_parameter(
                record.type_id,
                record.size as usize,
                record.type_id == spa::sys::SPA_META_Header,
            )
        })
        .collect()
}
#[cfg(test)]
fn scientific_metadata_profile() -> Vec<MetadataLayout> {
    [
        spa::sys::SPA_META_Header,
        spa::sys::SPA_META_AcquisitionIdentity,
        spa::sys::SPA_META_ExposureTiming,
        spa::sys::SPA_META_OpticalChopping,
        spa::sys::SPA_META_ElectricalTrigger,
        spa::sys::SPA_META_ReferenceTimestamp,
    ]
    .into_iter()
    .map(|type_id| MetadataLayout {
        type_id,
        size: unsafe { spa::sys::spa_meta_record_size(type_id) },
    })
    .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::pipewire_worker) struct MetadataLayout {
    pub(super) type_id: u32,
    pub(super) size: u32,
}

#[derive(Default)]
pub(in crate::pipewire_worker) struct MetadataOffers {
    entries: Vec<(u32, MetadataLayout)>,
    error: Option<String>,
    received: usize,
}
impl MetadataOffers {
    pub(in crate::pipewire_worker) fn push(&mut self, index: u32, pod: Option<&Pod>) {
        self.received += 1;
        if self.received > 64 {
            self.error = Some("source metadata offer count exceeds 64".into());
            return;
        }
        let parsed = pod
            .ok_or_else(|| "missing source metadata offer".to_owned())
            .and_then(parse_metadata_offer);
        match parsed {
            Ok(Some(record)) => self.entries.push((index, record)),
            Ok(None) => (),
            Err(error) => self.error = Some(error),
        }
    }
    pub(in crate::pipewire_worker) fn complete(mut self) -> Result<Vec<MetadataLayout>, String> {
        if let Some(error) = self.error {
            return Err(error);
        }
        self.entries.sort_by_key(|(index, _)| *index);
        let mut records = vec![MetadataLayout {
            type_id: spa::sys::SPA_META_Header,
            size: size_of::<spa::sys::spa_meta_header>() as u32,
        }];
        let mut header_seen = false;
        let mut bytes = records[0].size;
        for (_, record) in self.entries {
            if record.type_id == spa::sys::SPA_META_Header {
                if header_seen {
                    return Err("duplicate source Header offer".into());
                }
                header_seen = true;
                continue;
            }
            if records.iter().any(|prior| prior.type_id == record.type_id) {
                return Err("duplicate source metadata type".into());
            }
            bytes += (record.size + 7) & !7;
            if records.len() == 64 || bytes > 4096 {
                return Err("source metadata layout exceeds observation bounds".into());
            }
            records.push(record);
        }
        Ok(records)
    }
}
fn parse_metadata_offer(pod: &Pod) -> Result<Option<MetadataLayout>, String> {
    if pod.as_bytes().len() > 16 * 1024 {
        return Err("source metadata POD exceeds bound".into());
    }
    let (_, value) = spa::pod::deserialize::PodDeserializer::deserialize_any_from(pod.as_bytes())
        .map_err(|_| "invalid source metadata POD")?;
    let Value::Object(object) = value else {
        return Err("source metadata offer is not an object".into());
    };
    if object.type_ != spa::sys::SPA_TYPE_OBJECT_ParamMeta {
        return Err("source metadata offer has wrong object type".into());
    }
    fn exact(value: Value) -> Option<u32> {
        match value {
            Value::Id(Id(value)) => Some(value),
            Value::Int(value) => u32::try_from(value).ok(),
            Value::Choice(ChoiceValue::Id(choice)) => match choice.1 {
                ChoiceEnum::None(value) => Some(value.0),
                _ => None,
            },
            Value::Choice(ChoiceValue::Int(choice)) => match choice.1 {
                ChoiceEnum::None(value) => u32::try_from(value).ok(),
                ChoiceEnum::Range { default, min, max } if default == min && min == max => {
                    u32::try_from(default).ok()
                }
                _ => None,
            },
            _ => None,
        }
    }
    let mut type_id = None;
    let mut size = None;
    for property in object.properties {
        match property.key {
            spa::sys::SPA_PARAM_META_type if type_id.is_none() => {
                type_id = Some(exact(property.value).ok_or("nonexact source metadata type")?)
            }
            spa::sys::SPA_PARAM_META_size if size.is_none() => {
                size = Some(exact(property.value).ok_or("nonexact source metadata size")?)
            }
            spa::sys::SPA_PARAM_META_type | spa::sys::SPA_PARAM_META_size => {
                return Err("duplicate source metadata field".into());
            }
            _ => (),
        }
    }
    let record = MetadataLayout {
        type_id: type_id.ok_or("source metadata type is missing")?,
        size: size.ok_or("source metadata size is missing")?,
    };
    if !unsafe { spa::sys::spa_meta_record_layout_validate(record.type_id, record.size, 4096) } {
        return Err("unsupported source metadata layout".into());
    }
    if unsafe { spa::sys::spa_meta_type_is_transport_owned(record.type_id) } {
        return Ok(None);
    }
    Ok(Some(record))
}

pub(super) fn ndarray_enum_format() -> Result<Vec<u8>, String> {
    let object = Object {
        type_: spa::sys::SPA_TYPE_OBJECT_Format,
        id: spa::sys::SPA_PARAM_EnumFormat,
        properties: vec![
            Property::new(
                spa::param::format::FormatProperties::MediaType.as_raw(),
                Value::Id(Id(spa::param::format::MediaType::Application.as_raw())),
            ),
            Property::new(
                spa::param::format::FormatProperties::MediaSubtype.as_raw(),
                Value::Id(Id(spa::param::format::MediaSubtype::NdArray.as_raw())),
            ),
        ],
    };
    PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
        .map(|serialized| serialized.0.into_inner())
        .map_err(|error| format!("could not serialize ndarray EnumFormat: {error:?}"))
}

fn sample_meta_parameter(meta_type: u32, size: usize, required: bool) -> Result<Vec<u8>, String> {
    let parameters = spa::param::Parameters::new([])
        .with_metadata_record(meta_type, size, required)
        .map_err(str::to_owned)?;
    Ok(parameters.pods()[0].as_bytes().to_vec())
}

#[cfg(test)]
mod metadata_offer_tests {
    use super::*;
    fn push(offers: &mut MetadataOffers, index: u32, type_id: u32, size: usize) {
        let object = Value::Object(Object {
            type_: spa::sys::SPA_TYPE_OBJECT_ParamMeta,
            id: spa::sys::SPA_PARAM_Meta,
            properties: vec![
                Property::new(spa::sys::SPA_PARAM_META_type, Value::Id(Id(type_id))),
                Property::new(spa::sys::SPA_PARAM_META_size, Value::Int(size as i32)),
            ],
        });
        let bytes = PodSerializer::serialize(Cursor::new(Vec::new()), &object)
            .unwrap()
            .0
            .into_inner();
        offers.push(index, Pod::from_bytes(&bytes));
    }
    #[test]
    fn source_extension_is_forwarded_into_both_observer_parameter_sets() {
        let mut offers = MetadataOffers::default();
        push(&mut offers, 0, spa::sys::SPA_META_Header, 32);
        push(&mut offers, 1, 0x3fe, 8);
        push(
            &mut offers,
            2,
            spa::sys::SPA_META_Busy,
            size_of::<spa::sys::spa_meta_busy>(),
        );
        let profile = offers.complete().unwrap();
        assert_eq!(
            profile,
            vec![
                MetadataLayout {
                    type_id: 1,
                    size: 32
                },
                MetadataLayout {
                    type_id: 0x3fe,
                    size: 8
                }
            ]
        );
        for parameters in [
            sample_stream_parameters_with_metadata(ObservationKind::NdArray, &profile).unwrap(),
            sample_buffer_parameters_with_metadata(64, 4, &profile).unwrap(),
        ] {
            let mut restored = MetadataOffers::default();
            for (index, bytes) in parameters.iter().enumerate() {
                let pod = Pod::from_bytes(bytes).unwrap();
                if pod.as_object().unwrap().type_().as_raw() == spa::sys::SPA_TYPE_OBJECT_ParamMeta
                {
                    restored.push(index as u32, Some(pod));
                }
            }
            assert_eq!(restored.complete().unwrap(), profile);
        }
    }
    #[test]
    fn source_layout_bounds_and_duplicates_fail_before_connect() {
        let mut exact = MetadataOffers::default();
        push(&mut exact, 0, 0x3fe, 4064);
        assert!(exact.complete().is_ok());
        let mut over = MetadataOffers::default();
        push(&mut over, 0, 0x3fe, 4065);
        assert!(over.complete().is_err());
        let mut duplicate = MetadataOffers::default();
        push(&mut duplicate, 0, 0x3fe, 8);
        push(&mut duplicate, 1, 0x3fe, 8);
        assert!(duplicate.complete().is_err());
        let mut wrong = MetadataOffers::default();
        push(&mut wrong, 0, spa::sys::SPA_META_AcquisitionIdentity, 96);
        assert!(wrong.complete().is_err());
        for (type_id, size) in [(0x10001, 8), (11 << 16, 0)] {
            let mut invalid = MetadataOffers::default();
            push(&mut invalid, 0, type_id, size);
            assert!(invalid.complete().is_err());
        }
        for count in [63, 64] {
            let mut offers = MetadataOffers::default();
            for i in 0..count {
                push(&mut offers, i, 0x400 + i, 8);
            }
            assert_eq!(offers.complete().is_ok(), count == 63);
        }
    }
}
