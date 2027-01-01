//! User-requested snapshots. No disk I/O or serialization on the acquisition path.
use super::{Inspection, Monitor, ProfileView};
use hdrhistogram::serialization::{
    V2DeflateSerializer,
    interval_log::{IntervalLogWriterBuilder, Tag},
};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ProfileExport {
    Intervals,
    Frame,
}
impl ProfileExport {
    pub const ALL: [Self; 2] = [Self::Intervals, Self::Frame];
    pub fn label(self) -> &'static str {
        match self {
            Self::Intervals => "WFS interval log",
            Self::Frame => "Frame trace",
        }
    }
    pub fn filename(self) -> &'static str {
        match self {
            Self::Intervals => "wfs.hlog",
            Self::Frame => "frame.json",
        }
    }
    pub fn available(self, view: &Inspection, monitor: &Monitor) -> bool {
        match self {
            Self::Intervals => {
                view.view == ProfileView::Overview
                    && monitor.sources.iter().any(|h| h.has_intervals())
            }
            Self::Frame => view.selection.is_some(),
        }
    }
    pub fn text(self, view: &Inspection, monitor: &Monitor) -> Result<String, String> {
        match self {
            Self::Intervals => intervals(monitor),
            Self::Frame => {
                let selected = view.selection.as_ref().ok_or("Select a frame first")?;
                let capture = &selected.capture;
                let root = &capture.rows[0];
                let mut events = Vec::new();
                for span in super::sections(capture).iter().flat_map(|s| &s.spans) {
                    // Device offsets cannot be placed on the host clock. Store those
                    // measurements as attributes of their corresponding host stage.
                    if span.gpu.is_some() {
                        continue;
                    }
                    let (start, end) = span.interval();
                    let mut args =
                        serde_json::json!({"frame":root.cycle, "source":root.source_name()});
                    if let Some(gpu) = &span.row.gpu {
                        args["cuda_duration_ns"] = gpu.ns.into();
                        args["cuda_offsets_ns"] = gpu
                            .algorithms
                            .iter()
                            .map(|a| serde_json::json!([a.name(span.row), a.start, a.end]))
                            .collect();
                    }
                    events.push(serde_json::json!({"ph":"X", "name":span.name(), "cat":"PipeWireAO",
                        "pid":1, "tid":events.len()+1, "ts":start.saturating_sub(root.start) as f64/1000.,
                        "dur":end.saturating_sub(start) as f64/1000., "args":args}));
                }
                Ok(serde_json::json!({"traceEvents":events}).to_string())
            }
        }
    }
}

fn intervals(monitor: &Monitor) -> Result<String, String> {
    let origin = monitor
        .sources
        .iter()
        .filter_map(|h| h.columns.front())
        .map(|c| c.start)
        .min()
        .ok_or("No WFS history")?;
    let mut output = Vec::new();
    let mut serializer = V2DeflateSerializer::new();
    let mut count = 0;
    {
        let mut log = IntervalLogWriterBuilder::new()
            .add_comment(
                "WFS to command in ns. Times relative to first retained interval. Gaps omitted.",
            )
            .with_max_value_divisor(1_000_000.)
            .begin_log_with(&mut output, &mut serializer)
            .map_err(|e| e.to_string())?;
        for (i, h) in monitor.sources.iter().enumerate() {
            let tag = format!("wfs-{}", i + 1);
            log.write_comment(&format!(
                "{} {}",
                tag,
                h.current.source_name().replace(['\n', '\r'], " ")
            ))
            .map_err(|e| e.to_string())?;
            for c in &h.columns {
                let Some(buckets) = c.buckets() else { continue };
                let mut hist = hdrhistogram::Histogram::<u64>::new(3).map_err(|e| e.to_string())?;
                for &(ns, n) in buckets {
                    hist.record_n(ns, n).map_err(|e| e.to_string())?;
                }
                log.write_histogram(
                    &hist,
                    Duration::from_nanos(c.start - origin),
                    Duration::from_nanos(c.end - c.start),
                    Tag::new(&tag),
                )
                .map_err(|e| e.to_string())?;
                count += 1;
            }
        }
    }
    if count == 0 {
        return Err("No HDR intervals retained".into());
    }
    String::from_utf8(output).map_err(|e| e.to_string())
}
