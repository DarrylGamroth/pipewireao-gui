//! Owned raw telemetry for charts. These records never enter live controls, grouped
//! acquisition, or the last-frame cache. A new format or source epoch starts a new ring.
use super::{NdArrayFrameSnapshot, SampleBytes};
use std::{collections::VecDeque, sync::Arc};

const MAX_RECORDS: usize = 8192;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const PREFIX: usize = 17;

/// A reader only advances its own position. A source restart or replacement
/// invalidates every outstanding position, even if sequence numbers overlap.
#[derive(Debug, Default)]
pub struct HistoryReader {
    epoch: Option<Arc<()>>,
    after: Option<u64>,
    acquisition: bool,
}

impl HistoryReader {
    pub fn new(acquisition: bool) -> Self {
        Self {
            acquisition,
            ..Self::default()
        }
    }
}

/// The chart uses its configured model period or elapsed source PTS.
/// Arrival time is never a proxy for either one.
#[derive(Clone, Copy)]
pub(crate) struct HistoryWindow {
    pub seconds: f64,
    pub period: Option<f64>,
    pub limit: usize,
    pub warmup: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ObservationHistory {
    epoch: Arc<()>,
    template: Option<NdArrayFrameSnapshot>,
    records: VecDeque<Record>,
}
#[derive(Clone, Debug)]
struct Record {
    sequence: u64,
    time: i64,
    gap: bool,
    acquisition: Option<u64>,
    bytes: Arc<SampleBytes>,
}

fn encode_record(
    data: &mut Vec<u8>,
    sequence: u64,
    time: i64,
    gap: bool,
    acquisition: Option<u64>,
    bytes: &[u8],
) {
    data.extend(sequence.to_le_bytes());
    data.extend(time.to_le_bytes());
    data.push(u8::from(gap));
    if let Some(id) = acquisition {
        data.extend(id.to_le_bytes());
    }
    data.extend_from_slice(bytes);
}

impl ObservationHistory {
    pub fn eligible(f: &NdArrayFrameSnapshot) -> bool {
        Self::eligible_header(f.header)
            && Self::eligible_layout(f.native_rank, f.rows, f.columns, f.bytes.len(), &f.schema)
    }

    pub fn eligible_header(header: Option<super::SampleHeader>) -> bool {
        header.is_some_and(|h| !h.corrupted && h.timestamp_nanoseconds.is_some_and(|t| t >= 0))
    }

    pub fn eligible_layout(rank: u32, rows: u32, columns: u32, bytes: usize, schema: &str) -> bool {
        (rank == 1 || (rank == 2 && (matches!(rows, 1 | 2) || matches!(columns, 1 | 2))))
            && (1..=4096).contains(&bytes)
            && schema != crate::schemas::WELCH_PSD_F64_V1
    }

    /// Save a superseded raw sample until the owner polls. The live sample is
    /// separate and the receiver checks the entire prefix before importing it.
    pub fn append_pending(prefix: &mut Vec<u8>, header: super::SampleHeader, bytes: &[u8]) {
        Self::append_acquired(prefix, header, None, bytes);
    }

    pub fn append_acquired(
        prefix: &mut Vec<u8>,
        header: super::SampleHeader,
        acquisition: Option<super::SampleAcquisition>,
        bytes: &[u8],
    ) {
        if !Self::eligible_header(Some(header)) || !(1..=4096).contains(&bytes.len()) {
            prefix.clear();
            return;
        }
        let cap = MAX_RECORDS.min(MAX_BYTES / (bytes.len() + 64));
        let width = PREFIX + bytes.len() + 8 * usize::from(acquisition.is_some());
        if prefix.len() >= (cap - 1) * width {
            // Amortize eviction if the reader stops polling.
            prefix.drain(..(cap / 2) * width);
        }
        encode_record(
            prefix,
            header.sequence,
            header.timestamp_nanoseconds.unwrap(),
            header.discontinuity,
            acquisition.map(|a| a.sequence),
            bytes,
        );
    }

    fn compatible(&self, f: &NdArrayFrameSnapshot) -> bool {
        self.template.as_ref().is_some_and(|t| {
            t.source == f.source
                && t.schema == f.schema
                && t.native_shape == f.native_shape
                && t.element_type == f.element_type
                && t.layout == f.layout
                && t.bytes.len() == f.bytes.len()
                && match (t.acquisition, f.acquisition) {
                    (Some(a), Some(b)) => a.same_epoch(b),
                    (None, None) => true,
                    _ => false,
                }
        })
    }
    fn restart(&mut self) {
        self.records.clear();
        self.epoch = Arc::new(());
    }

    fn append(&mut self, r: Record) {
        if let Some(last) = self.records.back() {
            if last.sequence == r.sequence
                && last.time == r.time
                && last.acquisition == r.acquisition
                && last.bytes[..] == r.bytes[..]
            {
                return;
            }
            if last.sequence >= r.sequence || last.time >= r.time {
                self.restart();
            }
        }
        let cap = MAX_RECORDS.min(MAX_BYTES / (r.bytes.len() + 64));
        if self.records.len() >= cap {
            self.records.pop_front();
        }
        self.records.push_back(r);
    }
    pub fn push(&mut self, frame: &NdArrayFrameSnapshot) {
        if !Self::eligible(frame) {
            *self = Self::default();
            return;
        }
        if !self.compatible(frame) {
            self.restart();
            let mut template = frame.clone();
            template.metadata_records.clear();
            template.bytes = Arc::new(SampleBytes::new(frame.bytes.to_vec()));
            self.template = Some(template);
        }
        let h = frame.header.unwrap();
        // An old cursor must not filter out the beginning of the new run.
        if self
            .records
            .back()
            .is_some_and(|r| r.sequence > h.sequence || r.time > h.timestamp_nanoseconds.unwrap())
        {
            self.restart();
        }
        if !frame.bytes.backfill.is_empty() {
            let watermark = self.records.back().map(|r| r.sequence);
            let offset = PREFIX + 8 * usize::from(frame.bytes.acquired_history);
            let width = offset + frame.bytes.len();
            for row in frame.bytes.backfill.chunks_exact(width) {
                let sequence = u64::from_le_bytes(row[..8].try_into().unwrap());
                let time = i64::from_le_bytes(row[8..16].try_into().unwrap());
                if watermark.is_none_or(|s| sequence > s) {
                    self.append(Record {
                        sequence,
                        time,
                        gap: row[16] != 0,
                        acquisition: frame
                            .bytes
                            .acquired_history
                            .then(|| u64::from_le_bytes(row[PREFIX..offset].try_into().unwrap())),
                        bytes: Arc::new(SampleBytes::new(row[offset..].to_vec())),
                    });
                }
            }
        }
        self.append(Record {
            sequence: h.sequence,
            time: h.timestamp_nanoseconds.unwrap(),
            gap: h.discontinuity,
            acquisition: frame.acquisition.map(|a| a.sequence),
            bytes: if frame.bytes.backfill.is_empty() {
                frame.bytes.clone()
            } else {
                Arc::new(SampleBytes::new(frame.bytes.to_vec()))
            },
        });
    }

    /// Keep the union of configured time bases for a shared recorder.
    /// Model time is sequence-derived, even when a simulation runs slowly.
    /// The count and byte caps always take precedence.
    pub fn retain_window(&mut self, seconds: f64, pts: bool, period: Option<f64>) {
        let Some(last) = self.records.back() else {
            return;
        };
        let expired = self.records.partition_point(|r| {
            (!pts || (last.time - r.time) as f64 / 1e9 > seconds)
                && period.is_none_or(|dt| (last.sequence - r.sequence) as f64 * dt > seconds)
        });
        self.records.drain(..expired.min(self.records.len() - 1));
    }

    /// Serialize complete records strictly before the matching live watermark.
    pub fn before(&self, frame: &NdArrayFrameSnapshot, after: Option<u64>) -> Vec<u8> {
        self.prefix(frame, after, false).unwrap_or_default()
    }

    pub fn read(&self, frame: &NdArrayFrameSnapshot, reader: &mut HistoryReader) -> Vec<u8> {
        let same = reader
            .epoch
            .as_ref()
            .is_some_and(|epoch| Arc::ptr_eq(epoch, &self.epoch));
        let after = if same { reader.after } else { None };
        let Some(data) = self.prefix(frame, after, reader.acquisition) else {
            return vec![];
        };
        reader.epoch = Some(self.epoch.clone());
        reader.after = frame.header.map(|h| h.sequence);
        data
    }

    fn prefix(
        &self,
        frame: &NdArrayFrameSnapshot,
        after: Option<u64>,
        acquisition: bool,
    ) -> Option<Vec<u8>> {
        if !self.compatible(frame) {
            return None;
        }
        let h = frame.header?;
        let end = self.records.partition_point(|r| r.sequence < h.sequence);
        if self.records.get(end).is_none_or(|r| {
            r.sequence != h.sequence
                || Some(r.time) != h.timestamp_nanoseconds
                || r.acquisition != frame.acquisition.map(|a| a.sequence)
        }) {
            return None;
        }
        let start = after
            .map_or(0, |s| self.records.partition_point(|r| r.sequence <= s))
            .min(end);
        let acquired = acquisition && frame.acquisition.is_some();
        let mut data = Vec::with_capacity(
            (end - start) * (PREFIX + 8 * usize::from(acquired) + frame.bytes.len()),
        );
        for r in self.records.range(start..end) {
            // Never promote a legacy sample to an identified observation.
            let identity = if acquired { Some(r.acquisition?) } else { None };
            encode_record(&mut data, r.sequence, r.time, r.gap, identity, &r.bytes);
        }
        Some(data)
    }
    /// Admit only complete, monotonically ordered prefixes of this delivery.
    pub fn attach(frame: &mut NdArrayFrameSnapshot, bytes: Vec<u8>) -> Result<(), String> {
        Self::attach_history(frame, bytes, false)
    }
    pub fn attach_history(
        frame: &mut NdArrayFrameSnapshot,
        bytes: Vec<u8>,
        acquisition: bool,
    ) -> Result<(), String> {
        let acquired = acquisition && frame.acquisition.is_some();
        let width = PREFIX + 8 * usize::from(acquired) + frame.bytes.len();
        if !Self::eligible(frame)
            || bytes.len() > MAX_BYTES
            || !bytes.len().is_multiple_of(width)
            || bytes.len() / width > MAX_RECORDS
        {
            return Err("Invalid telemetry history size or format".into());
        }
        let h = frame.header.unwrap();
        let (mut seq, mut ts) = (h.sequence, h.timestamp_nanoseconds.unwrap());
        for row in bytes.rchunks_exact(width) {
            let s = u64::from_le_bytes(row[..8].try_into().unwrap());
            let t = i64::from_le_bytes(row[8..16].try_into().unwrap());
            if t < 0 || t >= ts || s >= seq || row[16] > 1 {
                return Err("Invalid telemetry history order".into());
            }
            (seq, ts) = (s, t);
        }
        let owned = Arc::get_mut(&mut frame.bytes).ok_or("History requires a fresh frame")?;
        owned.backfill = bytes;
        owned.acquired_history = acquired;
        Ok(())
    }
    pub(crate) fn visit(
        &self,
        f: &NdArrayFrameSnapshot,
        after: Option<(u64, i64)>,
        window: HistoryWindow,
        mut visit: impl FnMut(&NdArrayFrameSnapshot),
    ) {
        if !self.compatible(f) {
            return;
        }
        let Some(h) = f.header else { return };
        let Some(latest) = h.timestamp_nanoseconds else {
            return;
        };
        let start = self.records.partition_point(|r| {
            let age = window.period.map_or_else(
                || latest.saturating_sub(r.time) as f64 / 1e9,
                |dt| h.sequence.saturating_sub(r.sequence) as f64 * dt,
            );
            age > window.seconds
        });
        let first = after
            .map_or(0, |(s, t)| {
                self.records
                    .partition_point(|r| r.sequence <= s || r.time <= t)
            })
            .max(start.saturating_sub(window.warmup))
            .max(
                self.records
                    .len()
                    .saturating_sub(window.limit.saturating_add(window.warmup)),
            );
        if first + 1 >= self.records.len() {
            return;
        }
        let mut point = f.clone();
        point.metadata_records.clear();
        point.optical_classification = None;
        point.trigger_classification = None;
        for r in self
            .records
            .range(first..)
            .take_while(|r| r.sequence < h.sequence)
        {
            point.bytes = r.bytes.clone();
            point.acquisition = r
                .acquisition
                .zip(f.acquisition)
                .map(|(sequence, epoch)| super::SampleAcquisition { sequence, ..epoch });
            point.header = Some(super::SampleHeader {
                sequence: r.sequence,
                timestamp_nanoseconds: Some(r.time),
                discontinuity: r.gap,
                ..h
            });
            visit(&point);
        }
    }
}

#[cfg(test)]
mod pending_tests {
    use super::*;
    #[test]
    fn delayed_poll_retains_a_bounded_ordered_suffix_and_rejects_invalid_records() {
        let mut prefix = Vec::new();
        let mut h = super::super::SampleHeader {
            sequence: 0,
            flags: 0,
            offset: 0,
            timestamp_nanoseconds: None,
            discontinuity: false,
            corrupted: false,
        };
        for i in 1..=MAX_RECORDS as u64 + 2 {
            h.sequence = i;
            h.timestamp_nanoseconds = Some(i as i64);
            ObservationHistory::append_pending(&mut prefix, h, &[1, 2, 3, 4]);
        }
        let seq = |row: &[u8]| u64::from_le_bytes(row[..8].try_into().unwrap());
        let (rows, remainder) = prefix.as_chunks::<{ PREFIX + 4 }>();
        assert!(remainder.is_empty());
        let mut rows = rows.iter();
        assert!(rows.len() < MAX_RECORDS);
        assert!(seq(rows.next().unwrap()) > 1);
        assert_eq!(seq(rows.next_back().unwrap()), h.sequence);
        h.corrupted = true;
        ObservationHistory::append_pending(&mut prefix, h, &[1, 2, 3, 4]);
        assert!(prefix.is_empty());
    }
}
