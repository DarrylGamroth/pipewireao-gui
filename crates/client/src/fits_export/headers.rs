//! Human-readable cards derived from owned semantic facts, never inspection labels.

use super::*;
use crate::client::{SampleClock, SampleMetadataRecord, SampleTiming};
use serde::Deserialize;

pub(super) fn cards(properties: &serde_json::Value) -> Result<Vec<Card>, String> {
    let mut cards = vec![card(
        "CREATOR",
        Value::String(concat!("PipeWireAO GUI ", env!("CARGO_PKG_VERSION")).into()),
    )?];
    for (keyword, value) in [
        ("SRCNAME", &properties["source_node_at_export"]["name"]),
        ("PRODUCT", &properties["product"]),
        ("VIEWID", &properties["view"]),
        ("LAYOUT", &properties["layout"]["name"]),
        ("PUBSEQ", &properties["publication_header"]["sequence"]),
        (
            "PUBPTS",
            &properties["publication_header"]["timestamp_nanoseconds"],
        ),
        ("ACQGEN", &properties["acquisition"]["generation"]),
        ("ACQSEQ", &properties["acquisition"]["sequence"]),
    ] {
        if let Some(text) = value.as_str() {
            text_card(&mut cards, keyword, text)?;
        }
    }
    if let Some(domain) = properties["acquisition"]["domain"].as_array()
        && domain.len() == 16
        && let Some(bytes) = domain
            .iter()
            .map(|v| v.as_u64().and_then(|v| u8::try_from(v).ok()))
            .collect::<Option<Vec<_>>>()
    {
        text_card(
            &mut cards,
            "ACQDOM",
            &bytes.iter().map(|v| format!("{v:02x}")).collect::<String>(),
        )?;
    }
    if let Some(nanoseconds) = properties["exported_at_unix_nanoseconds"]
        .as_str()
        .and_then(|s| s.parse::<i128>().ok())
        && let Some(date) = calendar(nanoseconds)
    {
        text_card(&mut cards, "DATE", &date)?;
    }
    if let Some(raw) = properties.get("metadata_records") {
        let records = Vec::<SampleMetadataRecord>::deserialize(raw)
            .map_err(|error| format!("Invalid owned FITS metadata: {error}"))?;
        crate::client::validate_sample_metadata_records(&records).map_err(str::to_owned)?;
        for record in records {
            match record.timing {
                Some(SampleTiming::Exposure {
                    clock,
                    start_nanoseconds,
                    duration_nanoseconds,
                }) => {
                    text_card(&mut cards, "EXPCLK", clock_label(clock))?;
                    if let Some(start) = start_nanoseconds {
                        text_card(&mut cards, "EXPSTNS", &start)?;
                        // Only an explicit POSIX-epoch exposure start can be promoted
                        // to UTC. Reference timestamps and publication PTS are not starts.
                        if clock == SampleClock::Realtime
                            && let Some(date) =
                                calendar(start.parse::<i128>().map_err(|e| e.to_string())?)
                        {
                            text_card(&mut cards, "DATE-BEG", &date)?;
                            text_card(&mut cards, "TIMESYS", "UTC")?;
                        }
                    }
                    if let Some(duration) = duration_nanoseconds {
                        text_card(&mut cards, "EXPDURNS", &duration)?;
                        let nanoseconds = duration.parse::<u64>().map_err(|e| e.to_string())?;
                        cards.push(card("EXPTIME", Value::Float(nanoseconds as f64 / 1e9))?);
                    }
                }
                Some(SampleTiming::Reference {
                    clock,
                    timestamp_nanoseconds,
                    duration_nanoseconds,
                }) => {
                    text_card(&mut cards, "REFCLK", clock_label(clock))?;
                    text_card(&mut cards, "REFNS", &timestamp_nanoseconds)?;
                    if let Some(duration) = duration_nanoseconds {
                        text_card(&mut cards, "REFDUR", &duration)?;
                    }
                }
                None => {}
            }
        }
    }
    Ok(cards)
}

fn clock_label(clock: SampleClock) -> &'static str {
    match clock {
        SampleClock::Unavailable => "UNAVAILABLE",
        SampleClock::Monotonic => "MONOTONIC",
        SampleClock::Realtime => "REALTIME (POSIX epoch)",
        SampleClock::Tai => "TAI",
        SampleClock::Model => "MODEL",
    }
}

fn text_card(cards: &mut Vec<Card>, keyword: &str, text: &str) -> Result<(), String> {
    // Full UTF-8 source descriptions remain in PROPERTIES. Avoid truncation or
    // letting an optional long/non-ASCII label prevent the numerical export.
    if text.bytes().all(|b| (0x20..=0x7e).contains(&b))
        && text.len() + text.bytes().filter(|&b| b == b'\'').count() <= 68
    {
        cards.push(card(keyword, Value::String(text.into()))?);
    }
    Ok(())
}

fn calendar(nanoseconds: i128) -> Option<String> {
    let date = time::OffsetDateTime::from_unix_timestamp_nanos(nanoseconds).ok()?;
    date.format(
        &time::format_description::parse_borrowed::<2>(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:9]",
        )
        .ok()?,
    )
    .ok()
}
