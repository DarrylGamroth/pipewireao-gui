use std::{ops::Deref, sync::Arc};

use super::{NodeIdentity, ObservationKind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoPixelFormat {
    Gray8,
    Gray16Le,
}

#[derive(Debug)]
pub struct SampleBytes {
    pub(super) acquired_history: bool,
    pub(super) backfill: Vec<u8>,
    bytes: Vec<u8>,
}

impl SampleBytes {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            backfill: vec![],
            acquired_history: false,
        }
    }
}

impl Deref for SampleBytes {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.bytes
    }
}

/// Owned facts copied from the source SPA Header, never synthesized from local capture order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SampleHeader {
    pub sequence: u64,
    pub flags: u32,
    pub offset: u32,
    pub timestamp_nanoseconds: Option<i64>,
    pub discontinuity: bool,
    pub corrupted: bool,
}

#[derive(Clone, Debug)]
pub struct VideoFrameSnapshot {
    /// Owned metadata copied before releasing the source buffer.
    pub metadata_records: Vec<SampleMetadataRecord>,
    /// Validated electrical fact, independent of acquisition identity.
    pub trigger_classification: Option<crate::operator_view::TriggerClassification>,
    /// Validated optical fact, independent of electrical state.
    pub optical_classification: Option<crate::operator_view::OpticalClassification>,
    /// Owned validated physical acquisition identity.
    pub acquisition: Option<SampleAcquisition>,
    pub source: NodeIdentity,
    /// Adapter-local ordering token for successive owned sample snapshots.
    ///
    /// This is not `SPA_META_Header.seq` and does not identify an RTC frame.
    pub sample_revision: u64,
    pub header: Option<SampleHeader>,
    pub width: u32,
    pub height: u32,
    pub format: VideoPixelFormat,
    pub pixels: Arc<SampleBytes>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum NdArrayElementType {
    Bool8,
    I8,
    U8,
    I16Le,
    U16Le,
    I32Le,
    U32Le,
    I64Le,
    U64Le,
    I128Le,
    U128Le,
    F32Le,
    F64Le,
    Unsupported(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum NdArrayLayout {
    RowMajor,
    ColumnMajor,
    Unsupported(u32),
}

/// Maximum supported rank for bounded native ndarray observation.
/// Matches the fixed-shape capacity of the public PipeWireAO parser.
pub const MAX_NDARRAY_DIMENSIONS: usize = 64;

/// Owned validated physical acquisition identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SampleAcquisition {
    /// Opaque owner acquisition domain, compared bytewise.
    pub domain: [u8; 16],
    /// Owner acquisition generation within the domain.
    pub generation: u64,
    /// Owner sequence; never used to infer trigger state.
    pub sequence: u64,
}

impl SampleAcquisition {
    /// Compare acquisition domains and generations independently of frame gaps.
    pub fn same_epoch(self, other: Self) -> bool {
        self.domain == other.domain && self.generation == other.generation
    }
}

#[derive(Clone, Debug)]
pub struct NdArrayFrameSnapshot {
    /// Owned independent source metadata, including opaque optional payloads.
    pub metadata_records: Vec<SampleMetadataRecord>,
    /// Electrical classification fact; missing differs from explicit absent/mixed.
    pub trigger_classification: Option<crate::operator_view::TriggerClassification>,
    /// Validated optical fact; missing content cannot satisfy an optical selector.
    pub optical_classification: Option<crate::operator_view::OpticalClassification>,
    /// Owned validated acquisition identity, independent of electrical state.
    pub acquisition: Option<SampleAcquisition>,
    pub source: NodeIdentity,
    /// Adapter-local ordering token for successive owned sample snapshots.
    ///
    /// This is not `SPA_META_Header.seq` and does not identify an RTC frame.
    pub sample_revision: u64,
    pub header: Option<SampleHeader>,
    /// Exact negotiated dimensions, preserving their native axis order.
    pub native_shape: Vec<u32>,
    /// Negotiated native rank, equal to `native_shape.len()`.
    pub native_rank: u32,
    /// Penultimate native dimension, or one for a rank-one vector.
    pub rows: u32,
    /// Last native dimension.
    pub columns: u32,
    pub element_type: NdArrayElementType,
    pub layout: NdArrayLayout,
    pub schema: String,
    pub bytes: Arc<SampleBytes>,
}

impl NdArrayFrameSnapshot {
    /// Electrical selection also supports electrical-only frames without acquisition identity.
    pub fn trigger_state(&self) -> Option<crate::operator_view::TriggerState> {
        self.trigger_classification
            .and_then(|fact| fact.trigger_state())
    }
}

/// Canonical member order for the SHWFS product observations.
pub const SHACK_HARTMANN_PRODUCT_ROLES: [super::ViewBinding; 3] = [
    super::ViewBinding::Slopes,
    super::ViewBinding::Flux,
    super::ViewBinding::Validity,
];

/// Canonical member order for one coherent pixel and SHWFS product observation.
pub const NDARRAY_OBSERVATION_GROUP_ROLES: [super::ViewBinding; 4] = [
    super::ViewBinding::Source,
    super::ViewBinding::Slopes,
    super::ViewBinding::Flux,
    super::ViewBinding::Validity,
];

/// Supported coherent product roles, in canonical publication order.
/// Partial sets and unrelated roles never form an observation group.
pub fn ndarray_observation_group_roles(
    bindings: impl IntoIterator<Item = super::ViewBinding>,
) -> Option<&'static [super::ViewBinding]> {
    use super::ViewBinding::{Flux, Slopes, Source, Summary, Validity};
    const PYRAMID: &[super::ViewBinding] = &[Source, Flux];
    const SHWFS: &[super::ViewBinding] = &[Source, Slopes, Flux, Validity, Summary];
    let bindings = bindings.into_iter().collect::<Vec<_>>();
    [
        PYRAMID,
        &SHACK_HARTMANN_PRODUCT_ROLES,
        &NDARRAY_OBSERVATION_GROUP_ROLES,
        SHWFS,
    ]
    .into_iter()
    .find(|roles| roles.len() == bindings.len() && roles.iter().all(|role| bindings.contains(role)))
}

/// Atomically admitted, owned observations with matching SPA Headers.
#[derive(Clone, Debug)]
pub struct NdArrayObservationGroup {
    /// Source/Flux for pyramid pupils, SHWFS products, or pixels and SHWFS
    /// products with an optional final Summary.
    pub frames: Vec<NdArrayFrameSnapshot>,
}

#[derive(Clone, Debug)]
pub enum SampleSnapshot {
    Video(VideoFrameSnapshot),
    NdArray(NdArrayFrameSnapshot),
}

impl SampleSnapshot {
    pub fn source(&self) -> NodeIdentity {
        match self {
            Self::Video(frame) => frame.source,
            Self::NdArray(frame) => frame.source,
        }
    }

    pub fn kind(&self) -> ObservationKind {
        match self {
            Self::Video(_) => ObservationKind::Video,
            Self::NdArray(_) => ObservationKind::NdArray,
        }
    }

    pub fn sample_revision(&self) -> u64 {
        match self {
            Self::Video(frame) => frame.sample_revision,
            Self::NdArray(frame) => frame.sample_revision,
        }
    }
}

/// Identified source clock; a label does not assert synchronization or accuracy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SampleClock {
    /// Valid only for an exposure with duration and no start.
    Unavailable,
    /// Monotonic clock with a source-defined origin.
    Monotonic,
    /// POSIX epoch clock.
    Realtime,
    /// International Atomic Time clock.
    Tai,
    /// Source model clock.
    Model,
}

/// Owned semantic timing facts. Decimal strings retain full native precision
/// across browser and JSON consumers; native payload bytes are not a wire codec.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SampleTiming {
    /// Exposure start and duration are independently optional, but not both absent.
    Exposure {
        /// Clock of the exposure start, unavailable for duration-only timing.
        clock: SampleClock,
        /// Exact signed 64-bit start in nanoseconds.
        start_nanoseconds: Option<String>,
        /// Exact positive unsigned 64-bit duration in nanoseconds.
        duration_nanoseconds: Option<String>,
    },
    /// Sample-associated reference time, distinct from exposure start and receipt.
    Reference {
        /// Identified reference clock.
        clock: SampleClock,
        /// Exact unsigned 64-bit nanoseconds; UINT64_MAX is not a timestamp.
        timestamp_nanoseconds: String,
        /// Exact unsigned duration; absent corresponds to native UINT64_MAX.
        duration_nanoseconds: Option<String>,
    },
}

impl SampleTiming {
    fn valid_for(&self, type_id: u32, validity: Option<bool>) -> bool {
        fn unsigned(value: &str) -> Option<u64> {
            if value.len() > 20 {
                return None;
            }
            value.parse::<u64>().ok().filter(|n| n.to_string() == value)
        }
        if validity != Some(true) {
            return false;
        }
        match self {
            Self::Exposure {
                clock,
                start_nanoseconds,
                duration_nanoseconds,
            } => {
                type_id == 0x301
                    && start_nanoseconds.as_deref().is_none_or(|start| {
                        start.len() <= 20
                            && start.parse::<i64>().is_ok_and(|n| n.to_string() == start)
                    })
                    && (start_nanoseconds.is_some() == (*clock != SampleClock::Unavailable))
                    && (start_nanoseconds.is_some() || duration_nanoseconds.is_some())
                    && duration_nanoseconds
                        .as_deref()
                        .is_none_or(|duration| unsigned(duration).is_some_and(|n| n > 0))
            }
            Self::Reference {
                clock,
                timestamp_nanoseconds,
                duration_nanoseconds,
            } => {
                type_id == 0x305
                    && *clock != SampleClock::Unavailable
                    && unsigned(timestamp_nanoseconds).is_some_and(|n| n < u64::MAX)
                    && duration_nanoseconds
                        .as_deref()
                        .is_none_or(|duration| unsigned(duration).is_some_and(|n| n < u64::MAX))
            }
        }
    }
}

/// Owned inspection of an independent source record. Native bytes remain opaque
/// to browser clients; decoded values (including 64-bit nanoseconds) use decimal strings and clock labels.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SampleMetadataRecord {
    pub type_id: u32,
    pub name: String,
    pub validity: Option<bool>,
    pub fields: Vec<(String, String)>,
    pub bytes: Vec<u8>,
    /// Validated semantic timing facts copied before the native lease returns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<SampleTiming>,
}

/// Validate portable inspection bounds independently of native pointer layouts.
pub fn validate_sample_metadata_records(
    records: &[SampleMetadataRecord],
) -> Result<(), &'static str> {
    if records.len() > 64 {
        return Err("too many sample metadata records");
    }
    let mut total = 0usize;
    let mut inspection_bytes = 0usize;
    let mut field_count = 0usize;
    for (i, record) in records.iter().enumerate() {
        if record.name.len() > 64 || record.fields.len() > 40 || record.bytes.len() > 4096 {
            return Err("invalid sample metadata inspection");
        }
        inspection_bytes += record.name.len()
            + record
                .fields
                .iter()
                .map(|(name, value)| name.len() + value.len())
                .sum::<usize>();
        field_count += record.fields.len();
        total = total
            .checked_add(record.bytes.len().next_multiple_of(8))
            .ok_or("metadata size overflow")?;
        if total > 4096
            || inspection_bytes > 16 * 1024
            || field_count > 256
            || record.type_id == 0
            || matches!(record.type_id, 7 | 9 | 11..=13 | 0x302 | 0x10000..=u32::MAX)
            || record
                .timing
                .as_ref()
                .is_some_and(|timing| !timing.valid_for(record.type_id, record.validity))
            || (matches!(record.type_id, 0x301 | 0x305)
                && record.validity == Some(true)
                && record.timing.is_none())
            || record.name.len() > 64
            || record.fields.len() > 40
            || record
                .fields
                .iter()
                .any(|(name, value)| name.len() > 64 || value.len() > 256)
            || records[..i]
                .iter()
                .any(|previous| previous.type_id == record.type_id)
        {
            return Err("invalid sample metadata inspection");
        }
    }
    Ok(())
}

#[cfg(test)]
mod metadata_record_tests {
    use super::*;
    #[test]
    fn owned_inspections_reject_transport_state() {
        for type_id in [7, 9, 0x10000, 0x3f00001] {
            let record = SampleMetadataRecord {
                timing: None,
                type_id,
                name: String::new(),
                validity: None,
                fields: Vec::new(),
                bytes: Vec::new(),
            };
            assert!(validate_sample_metadata_records(&[record]).is_err());
        }
        let record = SampleMetadataRecord {
            timing: None,
            type_id: 0x3fe,
            name: String::new(),
            validity: None,
            fields: Vec::new(),
            bytes: vec![42; 8],
        };
        assert!(validate_sample_metadata_records(&[record]).is_ok());
    }
}

#[cfg(test)]
mod timing_tests {
    use super::*;

    fn record(type_id: u32, timing: SampleTiming) -> SampleMetadataRecord {
        SampleMetadataRecord {
            type_id,
            name: String::new(),
            validity: Some(true),
            fields: Vec::new(),
            bytes: Vec::new(),
            timing: Some(timing),
        }
    }

    #[test]
    fn timing_retains_signed_starts_unsigned_reference_and_duration_only_exposure() {
        for timing in [
            SampleTiming::Exposure {
                clock: SampleClock::Model,
                start_nanoseconds: Some(i64::MIN.to_string()),
                duration_nanoseconds: Some(u64::MAX.to_string()),
            },
            SampleTiming::Exposure {
                clock: SampleClock::Unavailable,
                start_nanoseconds: None,
                duration_nanoseconds: Some("1".into()),
            },
            SampleTiming::Exposure {
                clock: SampleClock::Monotonic,
                start_nanoseconds: Some(i64::MAX.to_string()),
                duration_nanoseconds: None,
            },
            SampleTiming::Reference {
                clock: SampleClock::Tai,
                timestamp_nanoseconds: (u64::MAX - 1).to_string(),
                duration_nanoseconds: Some("0".into()),
            },
        ] {
            let type_id = if matches!(timing, SampleTiming::Reference { .. }) {
                0x305
            } else {
                0x301
            };
            let record = record(type_id, timing);
            assert!(validate_sample_metadata_records(std::slice::from_ref(&record)).is_ok());
            let json = serde_json::to_string(&record).unwrap();
            assert_eq!(
                serde_json::from_str::<SampleMetadataRecord>(&json).unwrap(),
                record
            );
            let mut wrong = record.clone();
            wrong.type_id = 0x3fe;
            assert!(validate_sample_metadata_records(&[wrong]).is_err());
            for validity in [Some(false), None] {
                let mut wrong = record.clone();
                wrong.validity = validity;
                assert!(validate_sample_metadata_records(&[wrong]).is_err());
            }
        }
    }

    #[test]
    fn timing_rejects_sentinels_overflow_noncanonical_numbers_and_clock_confusion() {
        for timestamp in [
            u64::MAX.to_string(),
            "18446744073709551616".into(),
            "-1".into(),
            "+1".into(),
            "01".into(),
            "1.0".into(),
            "1e9".into(),
            " 1".into(),
        ] {
            let timing = SampleTiming::Reference {
                clock: SampleClock::Realtime,
                timestamp_nanoseconds: timestamp,
                duration_nanoseconds: None,
            };
            assert!(validate_sample_metadata_records(&[record(0x305, timing)]).is_err());
        }
        for duration in [u64::MAX.to_string(), "-1".into(), "01".into()] {
            let timing = SampleTiming::Reference {
                clock: SampleClock::Tai,
                timestamp_nanoseconds: "0".into(),
                duration_nanoseconds: Some(duration),
            };
            assert!(validate_sample_metadata_records(&[record(0x305, timing)]).is_err());
        }
        for (clock, start, duration) in [
            (SampleClock::Unavailable, Some("0"), Some("1")),
            (SampleClock::Model, None, Some("1")),
            (SampleClock::Unavailable, None, None),
            (SampleClock::Model, Some("9223372036854775808"), None),
            (SampleClock::Model, Some("-9223372036854775809"), None),
            (SampleClock::Model, Some("-0"), None),
            (SampleClock::Model, Some("0"), Some("0")),
        ] {
            let timing = SampleTiming::Exposure {
                clock,
                start_nanoseconds: start.map(str::to_owned),
                duration_nanoseconds: duration.map(str::to_owned),
            };
            assert!(validate_sample_metadata_records(&[record(0x301, timing)]).is_err());
        }
        let timing = SampleTiming::Reference {
            clock: SampleClock::Unavailable,
            timestamp_nanoseconds: "0".into(),
            duration_nanoseconds: None,
        };
        assert!(validate_sample_metadata_records(&[record(0x305, timing)]).is_err());
    }

    #[test]
    fn optional_timing_does_not_grant_validity_or_accept_retired_records() {
        let mut value = record(
            0x305,
            SampleTiming::Reference {
                clock: SampleClock::Realtime,
                timestamp_nanoseconds: "0".into(),
                duration_nanoseconds: None,
            },
        );
        value.timing = None;
        assert!(validate_sample_metadata_records(std::slice::from_ref(&value)).is_err());
        value.validity = Some(false);
        assert!(validate_sample_metadata_records(std::slice::from_ref(&value)).is_ok());
        let json = serde_json::to_string(&value).unwrap();
        assert!(!json.contains("timing"));
        assert_eq!(
            serde_json::from_str::<SampleMetadataRecord>(&json).unwrap(),
            value
        );
        value.type_id = 0x302;
        assert!(validate_sample_metadata_records(&[value]).is_err());
        assert!(serde_json::from_str::<SampleTiming>(r#"{"kind":"reference","clock":"utc","timestamp_nanoseconds":"0","duration_nanoseconds":null}"#).is_err());
    }
}
