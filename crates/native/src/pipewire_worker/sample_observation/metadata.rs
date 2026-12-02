//! Borrowed independent-record admission; owned facts escape only as snapshots.
use pipewire::spa;
use pipewireao_gui::client::{SampleAcquisition, SampleClock, SampleMetadataRecord, SampleTiming};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct SampleMetadata {
    pub(super) acquisition: Option<SampleAcquisition>,
    pub(super) optical_classification: Option<pipewireao_gui::operator_view::OpticalClassification>,
    pub(super) trigger_classification: Option<pipewireao_gui::operator_view::TriggerClassification>,
}

/// # Safety
/// Payloads must cover advertised allocations and remain immutable for this call.
pub(super) unsafe fn sample_metadata(
    metas: &[spa::sys::spa_meta],
) -> Result<SampleMetadata, &'static str> {
    let required = [spa::sys::spa_meta_requirement {
        type_: spa::sys::SPA_META_Header,
        size: std::mem::size_of::<spa::sys::spa_meta_header>() as u32,
        flags: spa::sys::SPA_META_REQUIREMENT_REQUIRED,
        reserved: 0,
    }];
    let records = unsafe { spa::buffer::meta::MetadataRecords::from_raw(metas, &required) }
        .map_err(|_| "invalid independent sample metadata")?;
    use pipewireao_gui::operator_view::{OpticalClassification as O, TriggerClassification as T};
    Ok(SampleMetadata {
        acquisition: records
            .acquisition_identity()
            .map(|identity| SampleAcquisition {
                domain: identity.domain,
                generation: identity.generation,
                sequence: identity.sequence,
            }),
        optical_classification: records.optical_chopping().map(|record| {
            match record.classification {
                spa::sys::SPA_META_OPTICAL_ABSENT => O::Absent,
                spa::sys::SPA_META_OPTICAL_UNFRINGED => O::Unfringed,
                spa::sys::SPA_META_OPTICAL_FRINGED => O::Fringed,
                _ => O::Mixed,
            }
        }),
        trigger_classification: records.electrical_trigger().map(|record| {
            match record.classification {
                spa::sys::SPA_META_TRIGGER_ABSENT => T::Absent,
                spa::sys::SPA_META_TRIGGER_LOW => T::Low,
                spa::sys::SPA_META_TRIGGER_HIGH => T::High,
                _ => T::Mixed,
            }
        }),
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
fn clock(value: u32) -> &'static str {
    match value {
        spa::sys::SPA_META_CLOCK_MONOTONIC => "MONOTONIC",
        spa::sys::SPA_META_CLOCK_REALTIME => "REALTIME (POSIX epoch)",
        spa::sys::SPA_META_CLOCK_TAI => "TAI",
        spa::sys::SPA_META_CLOCK_MODEL => "MODEL",
        _ => "unavailable",
    }
}

fn source_clock(value: u32) -> SampleClock {
    match value {
        spa::sys::SPA_META_CLOCK_MONOTONIC => SampleClock::Monotonic,
        spa::sys::SPA_META_CLOCK_REALTIME => SampleClock::Realtime,
        spa::sys::SPA_META_CLOCK_TAI => SampleClock::Tai,
        spa::sys::SPA_META_CLOCK_MODEL => SampleClock::Model,
        0 => SampleClock::Unavailable,
        _ => unreachable!("validated source clock"),
    }
}
/// Copy bounded inspection data after observation decimation, before lease return.
pub(super) fn owned_records(
    records: spa::buffer::meta::MetadataRecords<'_>,
) -> Vec<SampleMetadataRecord> {
    records
        .iter()
        .filter(|record| !unsafe { spa::sys::spa_meta_type_is_transport_owned(record.type_id()) })
        .map(|record| {
            let mut timing = None;
            let mut fields = Vec::new();
            let mut add = |name: &str, value: String| fields.push((name.to_owned(), value));
            let name = match record.type_id() {
                spa::sys::SPA_META_Header => {
                    if let Some(header) = records.header() {
                        add("Publication sequence", header.seq.to_string());
                        add("Presentation timestamp (ns)", header.pts.to_string());
                        add("Presentation clock", "unavailable".into());
                    }
                    "Header"
                }
                spa::sys::SPA_META_AcquisitionIdentity => {
                    if let Some(identity) = records.acquisition_identity() {
                        add("Domain", hex(&identity.domain));
                        add("Generation", identity.generation.to_string());
                        add("Acquisition sequence", identity.sequence.to_string());
                    }
                    "Acquisition identity"
                }
                spa::sys::SPA_META_ExposureTiming => {
                    if let Some(value) = records.exposure_timing() {
                        let start = value.flags & spa::sys::SPA_META_EXPOSURE_START_VALID != 0;
                        let duration =
                            value.flags & spa::sys::SPA_META_EXPOSURE_DURATION_VALID != 0;
                        if start {
                            add("Clock", clock(value.clock).into());
                            add("Exposure start (ns)", value.start_nsec.to_string());
                        }
                        if duration {
                            add("Duration (ns)", value.duration_nsec.to_string());
                        }
                        timing = Some(SampleTiming::Exposure {
                            clock: source_clock(value.clock),
                            start_nanoseconds: start.then(|| value.start_nsec.to_string()),
                            duration_nanoseconds: duration.then(|| value.duration_nsec.to_string()),
                        });
                    }
                    "Exposure timing"
                }
                spa::sys::SPA_META_ReferenceTimestamp => {
                    if let Some(time) = records.reference_timestamp() {
                        add("Clock", clock(time.clock).into());
                        add("Timestamp (ns)", time.timestamp_nsec.to_string());
                        if time.duration_nsec != u64::MAX {
                            add("Reference duration (ns)", time.duration_nsec.to_string());
                        }
                        timing = Some(SampleTiming::Reference {
                            clock: source_clock(time.clock),
                            timestamp_nanoseconds: time.timestamp_nsec.to_string(),
                            duration_nanoseconds: (time.duration_nsec != u64::MAX)
                                .then(|| time.duration_nsec.to_string()),
                        });
                    }
                    "Reference timestamp"
                }
                spa::sys::SPA_META_OpticalChopping => {
                    if let Some(value) = records.optical_chopping() {
                        add(
                            "Optical classification",
                            ["absent", "unfringed", "fringed", "mixed"]
                                [value.classification as usize]
                                .into(),
                        );
                    }
                    "Optical chopping"
                }
                spa::sys::SPA_META_ElectricalTrigger => {
                    if let Some(value) = records.electrical_trigger() {
                        add(
                            "Electrical classification",
                            ["absent", "low", "high", "mixed"][value.classification as usize]
                                .into(),
                        );
                    }
                    "Electrical trigger"
                }
                _ => "Unknown optional record",
            };
            SampleMetadataRecord {
                type_id: record.type_id(),
                name: name.into(),
                validity: record.validity(),
                fields,
                bytes: record.bytes().expect("immutable fact").to_vec(),
                timing,
            }
        })
        .collect()
}

/// Prepared-size ownership for callbacks: no pointers or heap allocation escape.
pub(super) struct CapturedMetadata {
    layouts: [[u32; 3]; 64],
    count: usize,
    words: [u64; 512],
}
impl Default for CapturedMetadata {
    fn default() -> Self {
        Self {
            layouts: [[0; 3]; 64],
            count: 0,
            words: [0; 512],
        }
    }
}
impl CapturedMetadata {
    pub(super) fn copy_from(records: spa::buffer::meta::MetadataRecords<'_>) -> Self {
        let mut owned = Self::default();
        let mut offset = 0usize;
        for record in records.iter().filter(|record| !unsafe {
            spa::sys::spa_meta_type_is_transport_owned(record.type_id())
        }) {
            // Native validation already proves count and aligned aggregate bounds.
            owned.layouts[owned.count] = [record.type_id(), record.size() as u32, offset as u32];
            unsafe {
                std::ptr::copy_nonoverlapping(
                    record.bytes().expect("immutable fact").as_ptr(),
                    owned.words.as_mut_ptr().cast::<u8>().add(offset),
                    record.size(),
                );
            }
            offset += record.size().next_multiple_of(8);
            owned.count += 1;
        }
        owned
    }
    pub(super) fn into_owned(self) -> Vec<SampleMetadataRecord> {
        let mut raw: [spa::sys::spa_meta; 64] = unsafe { std::mem::zeroed() };
        for (record, layout) in raw.iter_mut().zip(&self.layouts[..self.count]) {
            *record = spa::sys::spa_meta {
                type_: layout[0],
                size: layout[1],
                data: unsafe {
                    self.words
                        .as_ptr()
                        .cast::<u8>()
                        .add(layout[2] as usize)
                        .cast_mut()
                        .cast()
                },
            };
        }
        // Main-loop conversion owns the inspection allocation. No native lease
        // is retained and no formatting or allocation runs in the RT callback.
        let records =
            unsafe { spa::buffer::meta::MetadataRecords::from_raw(&raw[..self.count], &[]) }
                .expect("validated owned metadata copy");
        owned_records(records)
    }
}

pub(super) fn label_header_timeline(
    records: &mut [SampleMetadataRecord],
    properties: Option<&std::collections::BTreeMap<String, String>>,
) {
    let clock = properties
        .and_then(|properties| properties.get("pipewireao.header.pts.clock"))
        .map(String::as_str)
        .filter(|clock| {
            matches!(
                *clock,
                "monotonic" | "realtime" | "tai" | "model" | "unavailable"
            )
        })
        .unwrap_or("unavailable");
    for record in records
        .iter_mut()
        .filter(|record| record.type_id == spa::sys::SPA_META_Header)
    {
        for (name, value) in &mut record.fields {
            if name == "Presentation clock" {
                *value = clock.into();
            }
        }
    }
}
