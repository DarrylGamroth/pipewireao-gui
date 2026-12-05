//! Observed sample fields shared by image and DM panels.

use crate::client::{NodeIdentity, SampleHeader, SampleMetadataRecord};
use crate::settings_search::Section;

use super::layout::{settings_label, settings_label_width, settings_value, show_settings_grid};

pub(crate) struct SampleMetadata<'a> {
    pub dimensions: &'a str,
    pub format: &'a str,
    pub schema: Option<&'a str>,
    pub source: Option<NodeIdentity>,
    pub header: Option<SampleHeader>,
    pub records: &'a [SampleMetadataRecord],
}

impl SampleMetadata<'_> {
    // Only populated facts enter the normal view. Fields are decoded by the
    // native owner and transported as strings, preserving every nanosecond.
    pub(crate) fn rows(&self) -> Vec<(&'static str, String)> {
        let field = |type_id, name: &str| {
            self.records
                .iter()
                .find(|record| record.type_id == type_id && record.validity == Some(true))
                .and_then(|record| record.fields.iter().find(|(field, _)| field == name))
                .map(|(_, value)| value.as_str())
        };
        let mut rows = vec![
            ("Dimensions", self.dimensions.to_owned()),
            ("Type", self.format.to_owned()),
        ];
        if let Some(schema) = self.schema {
            rows.push(("Array schema", schema.to_owned()));
        }
        if let Some(source) = self.source {
            rows.push(("Node ID", source.object_id.to_string()));
        }
        let source_sequence = field(0x300, "Acquisition sequence");
        if let Some(header) = self.header {
            let sequence = header.sequence.to_string();
            if let Some(source) = source_sequence.filter(|source| *source != sequence) {
                rows.push(("Header sequence", sequence));
                rows.push(("Source sequence", source.to_owned()));
            } else {
                rows.push(("Sequence", sequence));
            }
        } else if let Some(sequence) = source_sequence {
            rows.push(("Source sequence", sequence.to_owned()));
        }
        if let Some(timestamp) = field(0x305, "Timestamp (ns)") {
            rows.push(("Timestamp (ns)", timestamp.to_owned()));
            if let Some(clock) = field(0x305, "Clock") {
                rows.push(("Clock", clock.to_owned()));
            }
        } else if let Some(timestamp) = self.header.and_then(|header| header.timestamp_nanoseconds)
        {
            rows.push(("Timestamp (ns)", timestamp.to_string()));
            if let Some(clock) =
                field(1, "Presentation clock").filter(|clock| *clock != "unavailable")
            {
                rows.push(("Clock", clock.to_owned()));
            }
        }
        if let Some(duration) = field(0x301, "Duration (ns)") {
            rows.push(("Exposure duration (ns)", duration.to_owned()));
        }
        for (type_id, name, label) in [
            (0x303, "Optical classification", "Chopping"),
            (0x304, "Electrical classification", "Trigger"),
        ] {
            if let Some(value) =
                field(type_id, name).filter(|value| !value.is_empty() && *value != "absent")
            {
                rows.push((label, value.to_owned()));
            }
        }
        rows
    }

    pub(crate) fn show(&self, ui: &mut egui::Ui, additional_row: Option<(&str, &str)>) {
        show_settings_grid(ui, "sample-metadata", |ui| {
            let mut row = |label: &str, value: &str| {
                ui.label(label);
                settings_value(ui, value);
                ui.end_row();
            };
            for (label, value) in self.rows() {
                row(label, &value);
            }
            if let Some((label, value)) = additional_row {
                row(label, value);
            }
        });
        if !self.records.is_empty() {
            Section::new("Details").keywords("Publication sequence Acquisition sequence Presentation timestamp Exposure start Trigger Clock Duration")
                .id_salt("sample-record-details")
                .show(ui, |ui| {
                    let label_width = settings_label_width(ui.available_width());
                    for record in self.records {
                        ui.strong(&record.name);
                        show_settings_grid(ui, ("sample-metadata-record", record.type_id), |ui| {
                            settings_label(ui, "Status", label_width);
                            settings_value(
                                ui,
                                match record.validity {
                                    Some(true) => "Valid",
                                    Some(false) => "No populated fact",
                                    None => "Opaque optional record",
                                },
                            );
                            ui.end_row();
                            for (name, value) in &record.fields {
                                let label = settings_label(ui, name, label_width).on_hover_text(name);
                                match name.as_str() {
                                    "Publication sequence" => {
                                        label.on_hover_text("Advances for each publication. A held acquisition may be republished.");
                                    }
                                    "Acquisition sequence" => {
                                        label.on_hover_text("Identifies the physical acquisition and stays stable when it is republished. Domain and generation disambiguate the acquisition.");
                                    }
                                    _ => {}
                                }
                                settings_value(ui, value);
                                ui.end_row();
                            }
                        });
                    }
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(type_id: u32, fields: &[(&str, &str)]) -> SampleMetadataRecord {
        SampleMetadataRecord {
            timing: match type_id {
                0x301 => Some(crate::client::SampleTiming::Exposure {
                    clock: crate::client::SampleClock::Unavailable,
                    start_nanoseconds: None,
                    duration_nanoseconds: Some("9007199254740993".into()),
                }),
                0x305 => Some(crate::client::SampleTiming::Reference {
                    clock: crate::client::SampleClock::Tai,
                    timestamp_nanoseconds: "18446744073709551614".into(),
                    duration_nanoseconds: None,
                }),
                _ => None,
            },
            type_id,
            name: "fixture".into(),
            validity: Some(true),
            fields: fields
                .iter()
                .map(|(name, value)| ((*name).into(), (*value).into()))
                .collect(),
            bytes: vec![],
        }
    }

    #[test]
    fn native_and_browser_rows_keep_exact_reference_timestamp_and_distinct_sequences() {
        let records = vec![
            record(1, &[("Presentation clock", "model")]),
            record(
                0x300,
                &[
                    ("Domain", "0123456789abcdef"),
                    ("Acquisition sequence", "6"),
                ],
            ),
            record(
                0x305,
                &[("Clock", "TAI"), ("Timestamp (ns)", "18446744073709551614")],
            ),
            record(0x301, &[("Duration (ns)", "9007199254740993")]),
            record(0x303, &[("Optical classification", "fringed")]),
            record(0x304, &[("Electrical classification", "absent")]),
        ];
        let json = serde_json::to_string(&records).unwrap();
        assert!(json.contains("\"18446744073709551614\""));
        let browser: Vec<SampleMetadataRecord> = serde_json::from_str(&json).unwrap();
        let metadata = |records| SampleMetadata {
            dimensions: "1 × 1",
            format: "U16",
            schema: None,
            source: None,
            header: Some(SampleHeader {
                sequence: 7,
                flags: 0,
                offset: 0,
                timestamp_nanoseconds: Some(3),
                discontinuity: false,
                corrupted: false,
            }),
            records,
        };
        let expected = vec![
            ("Dimensions", "1 × 1".into()),
            ("Type", "U16".into()),
            ("Header sequence", "7".into()),
            ("Source sequence", "6".into()),
            ("Timestamp (ns)", "18446744073709551614".into()),
            ("Clock", "TAI".into()),
            ("Exposure duration (ns)", "9007199254740993".into()),
            ("Chopping", "fringed".into()),
        ];
        assert_eq!(metadata(&records).rows(), expected);
        assert_eq!(metadata(&browser).rows(), expected);
    }

    #[test]
    fn empty_optional_records_and_absent_classifications_do_not_add_rows() {
        let mut unavailable = record(0x305, &[("Timestamp (ns)", "0")]);
        unavailable.validity = Some(false);
        unavailable.timing = None;
        let records = vec![
            unavailable,
            record(0x303, &[("Optical classification", "absent")]),
            record(0x304, &[]),
        ];
        assert_eq!(
            SampleMetadata {
                dimensions: "1",
                format: "U8",
                schema: None,
                source: None,
                header: None,
                records: &records
            }
            .rows(),
            [("Dimensions", "1".into()), ("Type", "U8".into())],
        );
    }
}
