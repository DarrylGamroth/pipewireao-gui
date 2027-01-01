//! Node timing batches delivered by PipeWireAO's profiler on the selected core.
use super::{Collector, Role, Timing};
use pipewireao_gui::profiling::{
    AlgorithmNode, AlgorithmSpan, FrameSummary, HdrInterval, Replay, ReplayPhases,
};
use std::sync::Arc;

const EVENT: usize = 40;
const MAX_GRAPHS: usize = 16;

fn word(buf: &[u8], i: usize) -> u64 {
    u64::from_ne_bytes(buf[i * 8..i * 8 + 8].try_into().expect("fixed trace word"))
}

fn label(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|b| *b == 0)?;
    let s = std::str::from_utf8(&bytes[..end]).ok()?;
    (!s.is_empty() && !s.chars().any(char::is_control)).then(|| s.to_owned())
}

// The second string is optional. Original v1 producers zero-fill the tail.
fn extra(slot: &[u8], name: &str) -> String {
    label(&slot[name.len() + 1..]).unwrap_or_default()
}

#[derive(Default)]
struct Frames {
    period: u64,
    sequence: u64,
    summary: FrameSummary,
}

impl Frames {
    fn record(&mut self, data: &mut Collector, group: &str, id: u32, event: &[u8; EVENT]) {
        let [generation, sequence, acquired, published, received] =
            std::array::from_fn(|i| word(event, i));
        if generation == 0
            || sequence == 0
            || acquired == 0
            || generation < self.summary.generation
            || (generation == self.summary.generation && sequence <= self.sequence)
            || (published != 0 && published < acquired)
            || (received != 0 && (published == 0 || received < published))
        {
            data.omitted += 1;
            return;
        }
        if generation != self.summary.generation {
            data.pending.retain(|((key, _), _)| key != group);
            data.rows.retain(|(key, _), _| key != group);
            self.summary = FrameSummary {
                generation,
                ..Default::default()
            };
        }
        self.sequence = sequence;
        if received == 0 {
            self.summary.missing += 1;
        } else {
            self.summary.received += 1;
            if data.detailed {
                data.retain_record(
                    group,
                    0,
                    super::TraceRecord::Frame(
                        generation,
                        pipewireao_gui::profiling::FrameEvent {
                            sequence,
                            acquired,
                            published,
                            received,
                        },
                    ),
                );
            }
            if received - acquired > self.period {
                self.summary.late += 1;
                self.summary.last_late = Some(pipewireao_gui::profiling::FrameEvent {
                    sequence,
                    acquired,
                    published,
                    received,
                });
            }
        }
        // The first row covers the entire path. Its two children partition
        // the same frame at the Header PTS, including the terminal row block.
        for (index, (name, start, end)) in [
            ("WFS to command", acquired, received),
            ("Ready to publication", acquired, published),
            ("Publication to receipt", published, received),
        ]
        .into_iter()
        .enumerate()
        {
            let total = index == 0;
            let valid = start != 0 && end != 0;
            let status = if valid {
                ""
            } else if published == 0 {
                "Not published"
            } else {
                "No timely match"
            };
            data.record(
                index as u64,
                Timing {
                    role: if total { Role::Frame } else { Role::FramePhase },
                    group: group.to_owned(),
                    node_id: Some(id),
                    name: name.into(),
                    display_name: None,
                    nodes: Default::default(),
                    gpu: None,
                    frame: total.then(|| self.summary.clone()),
                    cycle: sequence,
                    signal: start,
                    start,
                    end: end.max(start),
                    period: self.period,
                    xruns: 0,
                    status: status.into(),
                    elapsed: Default::default(),
                    wait: Default::default(),
                    elapsed_bins: Vec::new(),
                },
            );
        }
    }
}

pub(super) struct Reader {
    pub(super) group: String,
    dictionary: Vec<u8>,
    kind: u64,
    node_id: u32,
    labels: Vec<String>,
    captured: bool,
    frames: Option<Frames>,
    nodes: Vec<Arc<[AlgorithmNode]>>,
    cursor: u64,
}

// These are replacement snapshots, not deltas. In particular, a late
// subscriber must see the same counts as the first subscriber.
const CUMULATIVE_WORDS: usize = 32 + 266;
const WINDOW_WORDS: usize = 9 + 266;
const ROLLING_WORDS: usize = CUMULATIVE_WORDS + 2 * WINDOW_WORDS;

fn intervals(bytes: &[u8]) -> Option<Vec<HdrInterval>> {
    let len = bytes.len() / 8;
    if len <= ROLLING_WORDS {
        return Some(Vec::new());
    }
    if len > ROLLING_WORDS + 1 + 2048 || word(bytes, ROLLING_WORDS) != len as u64 {
        return None;
    }
    let mut offset = ROLLING_WORDS + 1;
    let mut result = Vec::new();
    while offset < len {
        if len - offset < 7 || result.len() >= 8 {
            return None;
        }
        let [start, end, timed, late, missing, overflow, size] =
            std::array::from_fn(|i| word(bytes, offset + i));
        let size = usize::try_from(size).ok()?;
        offset += 7;
        if size > (len - offset) / 2 {
            return None;
        }
        let buckets = (size != 0 || timed == 0).then(|| {
            (0..size)
                .map(|i| (word(bytes, offset + 2 * i), word(bytes, offset + 2 * i + 1)))
                .collect()
        });
        result.push(HdrInterval {
            start,
            end,
            timed,
            late,
            missing,
            overflow,
            buckets,
        });
        offset += size * 2;
    }
    result.reverse();
    (!result.is_empty()).then_some(result)
}

fn interval(bytes: &[u8], offset: usize) -> Option<pipewireao_gui::profiling::LatencyInterval> {
    let [
        duration_ns,
        received,
        late,
        missing,
        overflow,
        p50,
        p99,
        p999,
        max,
    ] = std::array::from_fn(|i| word(bytes, offset + i));
    let mut bins: Vec<_> = (9..WINDOW_WORDS).map(|i| word(bytes, offset + i)).collect();
    while bins.last() == Some(&0) {
        bins.pop();
    }
    Some(pipewireao_gui::profiling::LatencyInterval {
        duration_ns,
        late,
        missing,
        elapsed: super::Distribution {
            n: received.checked_sub(overflow)?,
            overflow,
            p50,
            p99,
            p999,
            max,
        },
        bins,
    })
}

fn latency(data: &mut Collector, id: u32, serial: u64, bytes: &[u8]) -> Option<()> {
    let extended = bytes.len() >= ROLLING_WORDS * 8;
    if !bytes.len().is_multiple_of(8)
        || (!extended && bytes.len() != CUMULATIVE_WORDS * 8)
        || word(bytes, 1) == 0
        || word(bytes, 1) & 1 != 0
        || word(bytes, 3) != 0
    {
        return None;
    }
    let owner = label(&bytes[32..160])?;
    let period = word(bytes, 2);
    let [
        generation,
        sequence,
        acquired,
        receipt,
        received,
        late,
        missing,
        overflow,
        p50,
        p99,
        p999,
        max,
    ] = std::array::from_fn(|i| word(bytes, 20 + i));
    let n = received.checked_sub(overflow)?;
    if period == 0
        || generation == 0
        || sequence == 0
        || acquired == 0
        || (receipt != 0 && (receipt < acquired || received == 0))
        || (receipt == 0 && missing == 0)
        || late > received
        || p50 > p99
        || p99 > p999
        || p999 > max
        || max > 10_000_000_000
        || (n == 0 && max != 0)
    {
        return None;
    }
    let mut bins: Vec<_> = (32..CUMULATIVE_WORDS).map(|i| word(bytes, i)).collect();
    if bins.iter().try_fold(0u64, |s, &v| s.checked_add(v))? != n {
        return None;
    }
    while bins.last() == Some(&0) {
        bins.pop();
    }
    let key = (id, serial);
    if let Some((old, _)) = data.latency.get(&key) {
        let prev = old.frame.as_ref()?;
        if generation < prev.generation
            || (generation == prev.generation
                && (sequence < old.cycle
                    || received < prev.received
                    || missing < prev.missing
                    || late < prev.late))
        {
            return None;
        }
    } else if data.latency.len() >= MAX_GRAPHS
        || data.rows.len() + data.latency.len() + data.histograms.len() >= super::MAX_ROWS
    {
        return None;
    }
    let row = Timing {
        role: Role::Frame,
        group: format!("Latency · {owner} · {serial}"),
        name: "WFS to command".into(),
        node_id: Some(id),
        display_name: None,
        nodes: Default::default(),
        gpu: None,
        cycle: sequence,
        signal: acquired,
        start: acquired,
        end: receipt.max(acquired),
        period,
        xruns: 0,
        status: if receipt == 0 {
            "No timely match".into()
        } else {
            String::new()
        },
        frame: Some(FrameSummary {
            cumulative: true,
            intervals: intervals(bytes)?,
            last_late: None,
            windows: if extended {
                Some(Box::new([
                    interval(bytes, CUMULATIVE_WORDS)?,
                    interval(bytes, CUMULATIVE_WORDS + WINDOW_WORDS)?,
                ]))
            } else {
                None
            },
            generation,
            received,
            late,
            missing,
            peaks: vec![],
        }),
        elapsed: super::Distribution {
            n,
            p50,
            p99,
            p999,
            max,
            overflow,
        },
        elapsed_bins: bins,
        wait: Default::default(),
    };
    if !row.frame.as_ref()?.valid_windows(&row) || !row.frame.as_ref()?.valid_intervals() {
        return None;
    }
    data.latency.insert(key, (row, std::time::Instant::now()));
    Some(())
}

fn histogram(data: &mut Collector, id: u32, serial: u64, bytes: &[u8]) -> Option<()> {
    if bytes.len() != (42 + 266) * 8 {
        return None;
    }
    let backend = match word(bytes, 1) {
        2 => "FGN",
        3 => "Julia",
        _ => return None,
    };
    let [index, count, n, p50, p99, p999, max, overflow] =
        std::array::from_fn(|i| word(bytes, i + 2));
    if !(4..=67).contains(&count)
        || index >= count
        || p50 > p99
        || p99 > p999
        || p999 > max
        || max > 10_000_000_000
        || (n == 0 && max != 0)
    {
        return None;
    }
    let owner = label(&bytes[80..208])?;
    let slot = &bytes[208..336];
    let name = label(slot)?;
    let algorithm = extra(slot, &name);
    let mut nodes = Vec::new();
    if index == 2 {
        let mut metadata = &bytes[81 + owner.len()..208];
        if let Some(prefix) = label(metadata)
            && let Some(members) = prefix.strip_prefix("fused=")
        {
            let members = members.parse::<u64>().ok()?;
            if members > count - 3 {
                return None;
            }
            metadata = &metadata[prefix.len() + 1..];
            // Older dictionaries and long names carry only the fused count.
            if metadata.first().is_some_and(|c| *c != 0) {
                for _ in 0..members {
                    let name = label(metadata)?;
                    metadata = &metadata[name.len() + 1..];
                    nodes.push(AlgorithmNode {
                        name,
                        algorithm: String::new(),
                    });
                }
            }
        }
    } else if !algorithm.is_empty() {
        nodes.push(AlgorithmNode {
            name: name.clone(),
            algorithm,
        });
    }
    let mut bins: Vec<_> = (42..308).map(|i| word(bytes, i)).collect();
    if bins.iter().try_fold(0u64, |s, &v| s.checked_add(v))? != n {
        return None;
    }
    while bins.last() == Some(&0) {
        bins.pop();
    }
    let key = (id, serial, index);
    if !data.histograms.contains_key(&key)
        && data.histograms.len() + data.latency.len() + data.rows.len() >= super::MAX_ROWS
    {
        return None;
    }
    let row = Timing {
        group: format!("{backend} · {owner} · {serial}"),
        nodes: nodes.into(),
        name: if index == 2 {
            "Execution group".into()
        } else {
            name
        },
        node_id: Some(id),
        display_name: None,
        role: Role::Stage,
        cycle: 0,
        signal: 0,
        start: 0,
        end: 0,
        period: 0,
        xruns: 0,
        status: String::new(),
        elapsed: super::Distribution {
            n,
            p50,
            p99,
            p999,
            max,
            overflow,
        },
        elapsed_bins: bins,
        wait: Default::default(),
        gpu: None,
        frame: None,
    };
    data.histograms
        .insert(key, (row, std::time::Instant::now()));
    Some(())
}

// The core supplies identity. Never infer membership from a label or PID.
pub(super) fn batch(data: &mut Collector, id: u32, serial: u64, bytes: &[u8]) -> Option<()> {
    if !(200..=49152).contains(&bytes.len()) {
        return None;
    }
    let kind = word(bytes, 0);
    if kind == 5 {
        return histogram(data, id, serial, bytes);
    }
    if kind == 4 {
        return latency(data, id, serial, bytes);
    }
    let begin = word(bytes, 1);
    let field = word(bytes, 2);
    let end = word(bytes, 3);
    let count = if kind == 1 { 0 } else { field };
    if field == 0 || count > 64 || begin >= end {
        return None;
    }
    let (header, events) = bytes.split_at_checked(160 + count as usize * 128)?;
    if !events.len().is_multiple_of(EVENT) || end - begin != (events.len() / EVENT) as u64 {
        return None;
    }
    let key = (id, serial);
    let mut reader = if let Some(r) = data.sources.get(&key) {
        if begin < r.cursor
            || kind != r.kind
            || r.dictionary != header[32..]
            || r.frames.as_ref().is_some_and(|f| f.period != field)
        {
            return None;
        }
        data.sources.remove(&key)?
    } else {
        if data.sources.len() >= MAX_GRAPHS {
            return None;
        }
        Reader::new(id, serial, header)?
    };
    data.omitted = data.omitted.saturating_add(begin - reader.cursor);
    reader.cursor = end;
    reader.drain(data, events);
    data.sources.insert(key, reader);
    Some(())
}

impl Reader {
    fn new(node_id: u32, serial: u64, header: &[u8]) -> Option<Self> {
        let kind = word(header, 0);
        let backend = match kind {
            1 => "WFS",
            2 => "FGN",
            3 => "Julia",
            _ => return None,
        };
        let frames = kind == 1;
        let field = word(header, 2);
        let owner = label(&header[32..160])?;
        let mut labels = vec!["Execution group".to_string()];
        let mut members = Vec::new();
        for slot in header[160..].as_chunks::<128>().0.iter() {
            let name = label(slot)?;
            let algorithm = extra(slot, &name);
            labels.push(name.clone());
            members.push(AlgorithmNode { name, algorithm });
        }
        let mut nodes = vec![Arc::<[AlgorithmNode]>::default(); labels.len()];
        let captured = backend == "Julia"
            && members[0].name == "Captured graph"
            && members[0].algorithm == "captured";
        if captured {
            // The remaining dictionary slots name the members of dispatch 1.
            // Slot zero stays anonymous when a replacement changes names.
            nodes[1] = Arc::from(&members[1..]);
        } else {
            let prefix = if backend == "FGN" {
                // Only whole-graph publication uses dispatch zero.
                members.len()
            } else {
                extra(&header[32..160], &owner)
                    .strip_prefix("fused=")
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0)
            };
            if let Some(group) = members.get(..prefix) {
                nodes[0] = Arc::from(group);
            }
            for (slot, member) in nodes[1..].iter_mut().zip(members) {
                if !member.algorithm.is_empty() {
                    *slot = Arc::from([member]);
                }
            }
        }
        Some(Self {
            group: format!("{backend} · {owner} · {serial}"),
            node_id,
            kind,
            dictionary: header[32..].to_owned(),
            labels,
            captured,
            frames: frames.then(|| Frames {
                period: field,
                ..Default::default()
            }),
            nodes,
            cursor: word(header, 1),
        })
    }

    fn drain(&mut self, data: &mut Collector, scratch: &[u8]) {
        let mut frame = None;
        let mut activation = None;
        let mut events = scratch.as_chunks::<EVENT>().0.iter().peekable();
        while let Some(event) = events.next() {
            if let Some(frames) = &mut self.frames {
                frames.record(data, &self.group, self.node_id, event);
                continue;
            }
            let cycle = word(event, 0);
            let index = word(event, 1);
            let start = word(event, 2);
            let end = word(event, 3);
            let code = word(event, 4);
            if code == 9 {
                activation = None;
                frame = (cycle != 0 && index != 0 && start != 0 && end != 0)
                    .then_some((cycle, [end, index, start]));
                continue;
            }
            if code == 10 {
                if frame.is_some_and(|(invocation, _)| invocation == cycle)
                    && index == 0
                    && start > 0
                    && start <= end
                {
                    activation = Some([start, end]);
                }
                continue;
            }
            let Some(name) = self.labels.get(index as usize) else {
                data.omitted += 1;
                continue;
            };
            if cycle == 0 || end < start || (start == 0 && !matches!(code, 5 | 6)) {
                data.omitted += 1;
                continue;
            }
            // Captured members have no host interval. A ring overrun can
            // leave orphaned children at the start of the committed range.
            if self.captured && index > 1 {
                data.omitted += 1;
                continue;
            }
            let mut gpu = None;
            let status = match code {
                0 => "",
                1 => "Deferred",
                2 => "Rejected/error",
                3 => "Submission",
                4 => "Retry",
                5 => "Skipped",
                6 => "Aborted",
                tag if tag & 0xff == 7 && tag >> 8 <= 10_000_000_000 => {
                    let mut replay = Replay {
                        ns: tag >> 8,
                        ..Default::default()
                    };
                    if (self.captured && index == 1) || self.kind == 2 {
                        // Julia reserves slot 1 for the captured graph. FGN
                        // uses the original dictionary, even when a sensor
                        // launches the graph from an intermediate callback.
                        let base = if self.captured { 2 } else { 1 };
                        let mut next = base;
                        while let Some(&child) = events.peek() {
                            let result = word(child, 4);
                            if result & 0xff != 8 || word(child, 0) != cycle {
                                break;
                            }
                            events.next();
                            let first = word(child, 1);
                            let last = result >> 8;
                            let start = word(child, 2);
                            let end = word(child, 3);
                            if first < next
                                || last < first
                                || last >= self.labels.len() as u64
                                || end < start
                                || end > replay.ns
                            {
                                data.omitted += 1;
                                continue;
                            }
                            replay.algorithms.push(AlgorithmSpan {
                                first: (first - base) as usize,
                                limit: (last - base + 1) as usize,
                                start,
                                end,
                                ..Default::default()
                            });
                            next = last + 1;
                        }
                        if self.kind == 2 && !replay.algorithms.is_empty() {
                            if index != 0 {
                                self.nodes[index as usize] = self.nodes[0].clone();
                            }
                            // A complete quartet follows the algorithm records.
                            // Never pair phases with a different call or stage.
                            let mut phases = [[0; 2]; 4];
                            let mut seen = 0;
                            for (i, p) in phases.iter_mut().enumerate() {
                                let Some(&e) = events.peek() else { break };
                                if word(e, 4) != 11 + i as u64
                                    || word(e, 0) != cycle
                                    || word(e, 1) != index
                                {
                                    break;
                                }
                                events.next();
                                let origin = if i < 2 { start } else { 0 };
                                *p = [
                                    word(e, 2).wrapping_sub(origin),
                                    word(e, 3).wrapping_sub(origin),
                                ];
                                seen += 1;
                            }
                            if seen == 4 {
                                let [launch, synchronize, setup, readback] = phases;
                                replay.phases = Some(ReplayPhases {
                                    launch,
                                    synchronize,
                                    setup,
                                    readback,
                                });
                                if !replay
                                    .valid_algorithms(self.nodes[index as usize].len(), end - start)
                                {
                                    replay.phases = None;
                                    data.omitted += 1;
                                }
                            } else if seen > 0 {
                                data.omitted += 1;
                            }
                        }
                    }
                    gpu = Some(replay);
                    ""
                }
                _ => {
                    data.omitted += 1;
                    continue;
                }
            };
            if data.detailed
                && status.is_empty()
                && let Some((invocation, key)) = frame
                && invocation == cycle
                && key[2] <= start
            {
                if let Some(times) = activation.take()
                    && times[1] <= start
                {
                    data.retain_record(
                        &self.group,
                        index,
                        super::TraceRecord::Activation(key, cycle, times),
                    );
                }
                data.retain_record(
                    &self.group,
                    index,
                    super::TraceRecord::Stage(key, cycle, [start, end], gpu.clone().map(Box::new)),
                );
            }
            data.record(
                index,
                Timing {
                    display_name: None,
                    frame: None,
                    nodes: self.nodes[index as usize].clone(),
                    gpu,
                    node_id: Some(self.node_id),
                    group: self.group.clone(),
                    name: name.clone(),
                    role: Role::Stage,
                    cycle,
                    signal: start,
                    start,
                    end,
                    period: 0,
                    xruns: 0,
                    status: status.into(),
                    elapsed_bins: Vec::new(),
                    elapsed: Default::default(),
                    wait: Default::default(),
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn producer_histograms_are_independent_of_frame_history() {
        let mut words = [0u64; 308];
        words[..10].copy_from_slice(&[5, 3, 3, 4, 5000, 100, 110, 120, 124, 0]);
        words[10] = u64::from_ne_bytes(*b"control\0");
        words[26] = u64::from_ne_bytes(*b"slopes\0\0");
        words[42 + 53] = 5000;
        let packet = |w: &[u64]| w.iter().flat_map(|v| v.to_ne_bytes()).collect::<Vec<_>>();
        let mut data = Collector::default();
        for _ in 0..2 {
            batch(&mut data, 7, 99, &packet(&words)).unwrap();
        }
        let p = data.snapshot().latency_only();
        let p = super::super::Profile::decode(&p.encode().unwrap()).unwrap();
        assert_eq!(p.histograms.len(), 1);
        assert!(p.rows.is_empty() && p.records.is_empty());
        assert_eq!(p.histograms[0].elapsed.n, 5000);
        assert!(p.histogram_lines().iter().any(|s| s.contains("Slopes")));

        let mut labeled = words;
        labeled[26] = u64::from_ne_bytes(*b"slopes\0s");
        labeled[27] = u64::from_ne_bytes(*b"lope-f32");
        batch(&mut data, 7, 99, &packet(&labeled)).unwrap();
        let p = super::super::Profile::decode(&data.snapshot().encode().unwrap()).unwrap();
        let nodes = &p.histograms[0].nodes;
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].name, "slopes");
        assert_eq!(nodes[0].algorithm, "slope-f32");
        for (index, bad) in [(1, 0), (2, 4), (3, 68), (4, 1), (6, 130), (10, 0), (26, 0)] {
            let mut invalid = words;
            invalid[index] = bad;
            assert!(batch(&mut data, 7, 99, &packet(&invalid)).is_none());
        }
        assert!(batch(&mut data, 7, 99, &packet(&words[..300])).is_none());
        assert_eq!(data.histograms.len(), 1);
        words[2] = 2;
        words[3] = 5;
        words[11] = u64::from_ne_bytes(*b"fused=2\0");
        words[12] = u64::from_ne_bytes(*b"a\0b\0\0\0\0\0");
        batch(&mut data, 7, 99, &packet(&words)).unwrap();
        let p = super::super::Profile::decode(&data.snapshot().encode().unwrap()).unwrap();
        assert!(p.histogram_lines().join(" ").contains("a + b"));
        words[3] = 4;
        assert!(batch(&mut data, 7, 99, &packet(&words)).is_none());
    }
    #[test]
    fn rolling_latency_keeps_producer_percentiles_and_checks_nested_counts() {
        use pipewireao_gui::profiling::Profile;
        let mut words = vec![0; CUMULATIVE_WORDS + 2 * WINDOW_WORDS];
        words[..4].copy_from_slice(&[4, 2, 2_000_000, 0]);
        words[4] = u64::from_ne_bytes(*b"wfs\0\0\0\0\0");
        words[20..24].copy_from_slice(&[1, 1000, 99, 1_000_111]);
        for (start, n, p99) in [
            (24, 1000, 1_038_335),
            (299, 100, 1_000_447),
            (574, 600, 1_027_071),
        ] {
            words[start..start + 8]
                .copy_from_slice(&[n, 0, 0, 0, 999_935, p99, 1_040_383, 1_040_471]);
            words[start + 8 + 159] = n;
        }
        words[298] = 10_000_000_000;
        words[573] = 60_000_000_000;
        let mut collector = Collector::default();
        let read = |data: &mut Collector, words: &[u64]| {
            let bytes: Vec<_> = words.iter().flat_map(|n| n.to_ne_bytes()).collect();
            batch(data, 7, 9, &bytes)
        };
        read(&mut collector, &words).unwrap();
        let wire = serde_json::to_vec(&collector.snapshot().latency_only()).unwrap();
        let profile = Profile::decode(&wire).unwrap();
        let frame = profile.rows[0].frame.as_ref().unwrap();
        let w = frame.windows.as_ref().unwrap();
        assert_eq!((w[0].elapsed.p99, w[1].elapsed.p99), (1_000_447, 1_027_071));
        assert_eq!(w[1].bins[159], 600);
        let mut batch_words = words.clone();
        batch_words.extend([
            867, 200, 300, 2, 0, 0, 0, 1, 999_936, 2, 100, 200, 3, 0, 0, 0, 1, 999_936, 3,
        ]);
        let mut fresh = Collector::default();
        read(&mut fresh, &batch_words).unwrap();
        let bytes = serde_json::to_vec(&fresh.snapshot().latency_only()).unwrap();
        let profile = Profile::decode(&bytes).unwrap();
        let history = &profile.rows[0].frame.as_ref().unwrap().intervals;
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].start, 100);
        assert_eq!(history[1].buckets.as_deref().unwrap(), [(999_936, 2)]);
        for (word, invalid) in [
            (848, 866),
            (849, 199),
            (855, u64::MAX),
            (856, 10_000_000_001),
            (857, 3),
        ] {
            let mut bad = batch_words.clone();
            bad[word] = invalid;
            assert!(read(&mut Collector::default(), &bad).is_none());
        }
        assert!(read(&mut collector, &words[..847]).is_none());
        for (index, value) in [
            (298, 10_000_000_001),
            (573, 1),
            (299, 99),
            (302, 101),
            (305, 1),
            (574, 601),
            (307 + 159, 101),
        ] {
            let mut invalid = words.clone();
            invalid[index] = value;
            assert!(read(&mut collector, &invalid).is_none());
        }
    }
    use super::*;

    #[test]
    fn latency_is_a_cumulative_snapshot_independent_of_trace_cursor() {
        let mut data = Collector::default();
        let mut words = [0u64; 298];
        words[..4].copy_from_slice(&[4, 2, 500, 0]);
        words[4] = u64::from_ne_bytes(*b"wfs\0\0\0\0\0");
        words[20..32].copy_from_slice(&[1, 90000, 100, 228, 80000, 0, 1, 0, 128, 128, 128, 128]);
        words[32 + 56] = 80000;
        let pack = |a: &[u64]| a.iter().flat_map(|v| v.to_ne_bytes()).collect::<Vec<_>>();
        let bytes = pack(&words);
        assert!(batch(&mut data, 7, 9, &bytes[..bytes.len() - 8]).is_none());
        for _ in 0..2 {
            batch(&mut data, 7, 9, &bytes).unwrap();
        }
        let view = data.snapshot().latency_only();
        assert_eq!(view.rows.len(), 1);
        assert_eq!(view.rows[0].elapsed.n, 80000);
        assert!(view.histogram_lines().join(" ").contains("80000"));
        assert!(view.lines().join(" ").contains("since reset"));
        pipewireao_gui::profiling::Profile::decode(&serde_json::to_vec(&view).unwrap()).unwrap();
        words[20] = 2;
        words[21] = 1;
        batch(&mut data, 7, 9, &pack(&words)).unwrap();
        assert!(batch(&mut data, 7, 9, &bytes).is_none());
        words[32] = u64::MAX;
        assert!(batch(&mut data, 7, 9, &pack(&words)).is_none());
        words[32] = 0;
        words[1] = 3;
        assert!(batch(&mut data, 7, 9, &pack(&words)).is_none());
    }

    #[test]
    fn missing_outcomes_have_no_duration_and_expire_with_node_identity() {
        use crate::pipewire_worker::{GraphSnapshot, NodeSnapshot};
        let mut data = Collector::default();
        let mut words = [0u64; 298];
        words[..4].copy_from_slice(&[4, 2, 500, 0]);
        words[4] = u64::from_ne_bytes(*b"wfs\0\0\0\0\0");
        words[20..24].copy_from_slice(&[1, 1, 100, 0]);
        let pack = |a: &[u64]| a.iter().flat_map(|v| v.to_ne_bytes()).collect::<Vec<_>>();
        assert!(batch(&mut data, 7, 9, &pack(&words)).is_none());
        words[26] = 1;
        let bytes = pack(&words);
        batch(&mut data, 7, 9, &bytes).unwrap();
        let row = data.snapshot().rows.pop().unwrap();
        assert_eq!(row.status, "No timely match");
        assert_eq!(row.elapsed.n, 0);
        assert!(row.elapsed_bins.is_empty());
        words[32] = 1;
        assert!(batch(&mut data, 7, 9, &pack(&words)).is_none());
        let mut graph = GraphSnapshot::default();
        graph.nodes.push(NodeSnapshot {
            id: 7,
            object_serial: Some(9),
            ..Default::default()
        });
        let mut replacement = graph.clone();
        replacement.nodes[0].object_serial = Some(10);
        batch(&mut data, 7, 10, &bytes).unwrap();
        data.reconcile(&graph, &replacement);
        assert_eq!(data.latency.len(), 1);
        assert!(data.latency.contains_key(&(7, 10)));
        for i in 1..MAX_GRAPHS as u64 {
            batch(&mut data, 8, i, &bytes).unwrap();
        }
        assert!(batch(&mut data, 9, 123, &bytes).is_none());
        batch(&mut data, 7, 10, &bytes).unwrap();
    }

    fn packet(
        kind: u64,
        owner: &[u8],
        names: &[&[u8]],
        start: u64,
        events: &[[u64; 5]],
    ) -> Vec<u8> {
        let field = if kind == 1 { 100 } else { names.len() as u64 };
        let mut bytes = [kind, start, field, start + events.len() as u64]
            .map(u64::to_ne_bytes)
            .concat();
        for name in std::iter::once(owner).chain(names.iter().copied()) {
            let mut slot = [0; 128];
            slot[..name.len()].copy_from_slice(name);
            bytes.extend_from_slice(&slot);
        }
        for record in events {
            bytes.extend_from_slice(&record.map(u64::to_ne_bytes).concat());
        }
        bytes
    }

    #[test]
    fn detailed_wfs_records_retire_pending_frames_when_generation_changes() {
        let mut data = Collector {
            detailed: true,
            ..Default::default()
        };
        let events = [
            [1, 8, 100, 120, 140],
            [2, 1, 200, 220, 250],
            [2, 2, 300, 330, 0],
            [1, 9, 400, 410, 420],
        ];
        batch(&mut data, 7, 56, &packet(1, b"wfs", &[], 0, &events)).unwrap();
        let view = data.snapshot();
        assert_eq!(view.omitted, 1);
        assert_eq!(view.records.len(), 1);
        let (index, record) = &view.records[0];
        let summary = view.rows[*index].frame.as_ref().unwrap();
        assert_eq!(
            (summary.generation, summary.received, summary.missing),
            (2, 1, 1)
        );
        let super::super::TraceRecord::Frame(2, frame) = record else {
            panic!("expected a frame from the current generation");
        };
        assert_eq!(
            (
                frame.sequence,
                frame.acquired,
                frame.published,
                frame.received
            ),
            (1, 200, 220, 250)
        );
        assert!(data.snapshot().records.is_empty());
    }

    #[test]
    fn wfs_frames_preserve_identity_and_exclude_incomplete_observations() {
        let mut collector = Collector::default();
        let events = [
            [1, 1, 50, 70, 150],
            [1, 2, 200, 230, 320],
            [1, 3, 350, 380, 0],
            [1, 4, 450, 0, 0],
            [1, 4, 450, 500, 520],
            [1, 5, 510, 500, 540],
        ];
        batch(&mut collector, 7, 56, &packet(1, b"wfs", &[], 0, &events)).unwrap();
        let profile = collector.snapshot();
        assert_eq!(profile.rows.len(), 3);
        let row = &profile.rows[0];
        let f = row.frame.as_ref().unwrap();
        assert_eq!((f.generation, f.received, f.late, f.missing), (1, 2, 1, 2));
        assert_eq!(
            (row.elapsed.n, row.elapsed.max, profile.omitted),
            (2, 120, 2)
        );
        assert_eq!(f.last_late.unwrap().sequence, 2);
        assert_eq!(f.last_late.unwrap().published, 230);
        assert_eq!(profile.rows[1].elapsed.n, 3);
        assert_eq!(profile.rows[2].elapsed.n, 2);
        assert!(profile.lines().join(" ").contains("2 missing"));
        assert!(
            profile
                .histogram_lines()
                .join(" ")
                .contains("WFS to command")
        );
        let events = [[2, 1, 550, 580, 590], [1, 6, 600, 610, 640]];
        batch(&mut collector, 7, 56, &packet(1, b"wfs", &[], 6, &events)).unwrap();
        let profile = collector.snapshot();
        assert_eq!(profile.omitted, 3);
        assert_eq!(profile.rows[0].elapsed.n, 1);
        assert_eq!(profile.rows[0].frame.as_ref().unwrap().generation, 2);
        assert!(profile.rows[0].frame.as_ref().unwrap().last_late.is_none());
        assert_eq!(profile.rows[0].elapsed.max, 40);
        assert_eq!(profile.rows[1].elapsed.max, 30);
        assert_eq!(profile.rows[2].elapsed.max, 10);
    }

    #[test]
    fn logical_names_follow_the_recorded_dispatch() {
        let names: &[&[u8]] = &[
            b"Captured graph\0captured",
            b"slopes\0pyramid",
            b"control\0integrator",
        ];
        let read = |kind, names| {
            Reader::new(7, 56, &packet(kind, b"controller\0fused=2", names, 0, &[])).unwrap()
        };
        let r = read(3, names);
        assert!(r.nodes[0].is_empty());
        assert_eq!(r.nodes[1][0].name, "slopes");
        assert_eq!(r.nodes[1][1].algorithm, "integrator");
        let names: &[&[u8]] = &[b"clean\0mask", names[1], names[2]];
        let r = read(3, names);
        assert_eq!(r.nodes[0].len(), 2);
        assert_eq!(r.nodes[3][0].name, "control");
        let r = read(2, names);
        assert_eq!(r.nodes[0].len(), 3);
        assert_eq!(r.nodes[1][0].algorithm, "mask");
    }

    #[test]
    fn invocation_markers_follow_the_captured_replay_and_never_leak_to_the_next_call() {
        let mut collector = Collector {
            detailed: true,
            ..Default::default()
        };
        let names: &[&[u8]] = &[b"Captured graph\0captured", b"slopes"];
        let events = [
            [2, 77, 50, 3, 9],
            [2, 0, 65, 90, 10],
            [2, 1, 100, 200, (80 << 8) | 7],
            [2, 2, 0, 55, 0x208],
            [3, 1, 300, 400, 0],
        ];
        batch(
            &mut collector,
            7,
            56,
            &packet(3, b"ctrl", names, 0, &events),
        )
        .unwrap();
        let p = collector.snapshot();
        let p = pipewireao_gui::profiling::Profile::decode(&p.encode().unwrap()).unwrap();
        assert_eq!(p.records.len(), 2);
        assert!(matches!(
            p.records[0].1,
            super::super::TraceRecord::Activation([3, 77, 50], 2, [65, 90])
        ));
        assert!(
            matches!(&p.records[1].1,super::super::TraceRecord::Stage([3,77,50],2,[100,200],Some(g)) if g.algorithms.len()==1)
        );
        assert!(collector.snapshot().records.is_empty());
    }

    #[test]
    fn fgn_fused_replay_keeps_host_and_device_origins_separate() {
        let mut collector = Collector::default();
        let rows = [
            [1, 1, 100, 200, (80 << 8) | 7],
            [1, 1, 10, 50, 0x208],
            [1, 3, 46, 75, 0x308],
            [1, 1, 101, 109, 11],
            [1, 1, 109, 199, 12],
            [1, 1, 0, 10, 13],
            [1, 1, 75, 80, 14],
        ];
        batch(
            &mut collector,
            7,
            56,
            &packet(
                2,
                b"controller",
                &[b"pixels", b"slopes", b"control"],
                0,
                &rows,
            ),
        )
        .unwrap();
        let view = collector.snapshot();
        let row = &view.rows[0];
        let gpu = row.gpu.as_ref().unwrap();
        assert_eq!(gpu.algorithms[0].name(row), "Fused · pixels + slopes");
        assert_eq!(gpu.algorithms[1].name(row), "control");
        let p = gpu.phases.as_ref().unwrap();
        assert_eq!(p.launch, [1, 9]);
        assert_eq!(p.readback, [75, 80]);
        assert_eq!(view.omitted, 0);
    }

    #[test]
    fn gpu_spans_restart_their_distribution_when_the_fused_range_changes() {
        let mut data = Collector::default();
        let events = [
            [8, 1, 100, 200, (80 << 8) | 7],
            [8, 1, 10, 70, 0x208],
            [9, 1, 300, 400, (50 << 8) | 7],
            [9, 1, 10, 30, 0x108],
        ];
        let replay = |start, events: &[[u64; 5]]| {
            packet(2, b"controller", &[b"pixels", b"slopes"], start, events)
        };
        batch(&mut data, 7, 56, &replay(0, &events)).unwrap();
        let row = data.snapshot().rows.pop().unwrap();
        let gpu = row.gpu.as_ref().unwrap();
        assert_eq!(gpu.elapsed.n, 2);
        let span = &gpu.algorithms[0];
        assert_eq!(span.name(&row), "pixels");
        assert_eq!((span.elapsed.n, span.elapsed.max), (1, 20));

        // The producer cursor continues across an invocation counter reset.
        let restarted = [[1, 1, 500, 550, (30 << 8) | 7], [1, 1, 2, 8, 0x108]];
        batch(&mut data, 7, 56, &replay(4, &restarted)).unwrap();
        let row = data.snapshot().rows.pop().unwrap();
        let gpu = row.gpu.unwrap();
        assert_eq!((row.elapsed.n, row.elapsed.max), (1, 50));
        assert_eq!((gpu.elapsed.n, gpu.elapsed.max), (1, 30));
        assert_eq!(gpu.algorithms[0].elapsed.n, 1);
        assert_eq!(gpu.algorithms[0].elapsed.max, 6);
    }

    #[test]
    fn captured_device_children_require_the_same_batch_and_valid_offsets() {
        let mut collector = Collector::default();
        let names: &[&[u8]] = &[
            b"Captured graph\0captured",
            b"pixels",
            b"slopes",
            b"control",
        ];
        let rows = [
            [1u64, 2, 3, 8, 0x208], // lost parent
            [2, 1, 100, 200, (80 << 8) | 7],
            [2, 2, 0, 55, 0x308],  // two fused nodes
            [2, 4, 45, 72, 0x408], // parallel branch
            [2, 4, 70, 71, 0x408], // duplicate
            [3, 2, 0, 44, 0x208],  // different invocation
            [4, 1, 300, 410, (70 << 8) | 7],
            [4, 2, 9, 71, 0x308], // outside replay
            [4, 2, 0, 15, 0x308],
            [4, 4, 65, 63, 0x408], // negative duration
        ];
        batch(
            &mut collector,
            7,
            56,
            &packet(3, b"controller", names, 0, &rows[..6]),
        )
        .unwrap();
        let view = collector.snapshot();
        let gpu = view.rows[0].gpu.as_ref().unwrap();
        assert_eq!(gpu.algorithms.len(), 2);
        let fused = &gpu.algorithms[0];
        assert_eq!(
            (fused.first, fused.limit, fused.start, fused.end),
            (0, 2, 0, 55)
        );
        assert_eq!(gpu.algorithms[1].elapsed.max, 27);
        assert_eq!(view.omitted, 3);
        assert!(
            view.histogram_lines()
                .join(" ")
                .contains("GPU · Fused · pixels + slopes")
        );
        batch(
            &mut collector,
            7,
            56,
            &packet(3, b"controller", names, 6, &rows[6..]),
        )
        .unwrap();
        let view = collector.snapshot();
        assert_eq!(view.omitted, 5);
        let gpu = view.rows[0].gpu.as_ref().unwrap();
        assert_eq!(gpu.algorithms.len(), 1);
        let d = gpu.algorithms[0].elapsed;
        assert_eq!((d.n, d.max), (2, 55));
        let wire = serde_json::to_vec(&view).unwrap();
        assert!(pipewireao_gui::profiling::Profile::decode(&wire).is_ok());
    }

    #[test]
    fn stage_status_and_invalid_records_do_not_pollute_latency() {
        let mut data = Collector::default();
        let emit = |invocation: u64, stage, start, end, code, collector: &mut Collector| {
            let event = [invocation, stage, start, end, code];
            batch(
                collector,
                7,
                56,
                &packet(2, b"controller", &[b"slopes"], invocation - 1, &[event]),
            )
            .unwrap();
        };
        emit(1, 0, 20, 100, 0, &mut data);
        for (i, status) in [
            "Deferred",
            "Rejected/error",
            "Submission",
            "Retry",
            "Skipped",
            "Aborted",
        ]
        .into_iter()
        .enumerate()
        {
            emit(i as u64 + 2, 0, 10, 200, i as u64 + 1, &mut data);
            let row = &data.snapshot().rows[0];
            assert_eq!(row.name, "Execution group");
            assert_eq!(row.status, status);
            assert_eq!((row.elapsed.n, row.elapsed.max), (1, 80));
        }
        emit(8, 0, 10, 9, 0, &mut data);
        emit(9, 2, 10, 11, 0, &mut data);
        emit(10, 1, 10, 11, 8, &mut data);
        emit(11, 1, 100, 200, (70 << 8) | 7, &mut data);
        let view = data.snapshot();
        let gpu = view.rows[1].gpu.as_ref().unwrap();
        assert_eq!((gpu.ns, gpu.elapsed.max, gpu.elapsed.n), (70, 70, 1));
        assert_eq!(view.rows[1].elapsed.max, 100);
        let decoded =
            pipewireao_gui::profiling::Profile::decode(&serde_json::to_vec(&view).unwrap())
                .unwrap();
        assert!(decoded.histogram_lines().join(" ").contains("GPU"));
        assert_eq!(data.omitted, 3);
    }

    #[test]
    fn cursors_and_identity_are_per_node_and_reject_invalid_batches() {
        let mut data = Collector::default();
        let bytes = |i| packet(2, b"same", &[b"slopes"], i, &[[i + 1, 1, 100, 150, 0]]);
        let first = bytes(9);
        for n in 0..first.len() {
            assert!(batch(&mut data, 7, 56, &first[..n]).is_none());
        }
        batch(&mut data, 7, 56, &first).unwrap();
        assert!(batch(&mut data, 7, 56, &first).is_none());
        batch(&mut data, 7, 56, &bytes(12)).unwrap();
        batch(&mut data, 8, 57, &first).unwrap();
        assert_eq!(data.omitted, 2);
        assert_eq!(data.rows.len(), 2);
    }

    #[test]
    fn native_profiler_envelope_supports_node_replacement() {
        use crate::pipewire_worker::{GraphSnapshot, NodeSnapshot};
        use pipewire::spa::{
            self,
            pod::{Object, Pod, Property, Value, serialize::PodSerializer},
        };
        use std::io::Cursor;

        let timing = |serial| {
            Value::Object(Object {
                type_: spa::utils::SpaTypes::ObjectProfiler.as_raw(),
                id: 0,
                properties: vec![Property::new(
                    spa::sys::SPA_PROFILER_START_CUSTOM + 1,
                    Value::Struct(vec![
                        Value::Int(12),
                        Value::Long(serial),
                        Value::Bytes(packet(1, b"wfs", &[], 0, &[[1, 1, 100, 110, 130]])),
                    ]),
                )],
            })
        };
        let envelope = Value::Struct(vec![timing(50), timing(51)]);
        let buf = PodSerializer::serialize(Cursor::new(Vec::new()), &envelope)
            .unwrap()
            .0
            .into_inner();
        let mut data = Collector::default();
        data.batch(Pod::from_bytes(&buf).unwrap());
        assert_eq!(data.omitted, 0);
        assert_eq!(data.rows.len(), 6);
        let snapshot = |serial| GraphSnapshot {
            nodes: vec![NodeSnapshot {
                id: 12,
                object_serial: Some(serial),
                ..Default::default()
            }],
            ..Default::default()
        };
        data.reconcile(&snapshot(50), &snapshot(51));
        assert_eq!(data.sources.len(), 1);
        assert_eq!(data.rows.len(), 3);
        assert!(data.rows.keys().all(|(name, _)| name.ends_with("51")));
    }
}
