//! Included only in the native unit-test binary by build.py.
use super::*;
use pipewireao_gui::operator_view::{OpticalClassification as O, TriggerState as T};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::AtomicUsize,
};

struct CountingAllocator;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static LARGE_LIVE: AtomicUsize = AtomicUsize::new(0);
static LARGE_PEAK: AtomicUsize = AtomicUsize::new(0);
static LARGE_ALLOCS: AtomicUsize = AtomicUsize::new(0);
fn allocated(size: usize) {
    ALLOCS.fetch_add(1, Ordering::Relaxed);
    let live = LIVE.fetch_add(size, Ordering::Relaxed) + size;
    PEAK.fetch_max(live, Ordering::Relaxed);
    if size >= 65536 {
        LARGE_ALLOCS.fetch_add(1, Ordering::Relaxed);
        let live = LARGE_LIVE.fetch_add(size, Ordering::Relaxed) + size;
        LARGE_PEAK.fetch_max(live, Ordering::Relaxed);
    }
}
fn freed(size: usize) {
    LIVE.fetch_sub(size, Ordering::Relaxed);
    if size >= 65536 {
        LARGE_LIVE.fetch_sub(size, Ordering::Relaxed);
    }
}
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            allocated(l.size());
        }
        p
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(l) };
        if !p.is_null() {
            allocated(l.size());
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        freed(l.size());
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, n) };
        if !q.is_null() {
            freed(l.size());
            allocated(n);
        }
        q
    }
}
#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn report(
    phase: &str,
    started: Instant,
    rejected: usize,
    drops: usize,
    checked: usize,
    samples: &mut LatestSamples,
    held: &[SamplePollSnapshot],
) {
    let mut payloads = HashMap::new();
    let current = samples.poll_snapshot();
    for poll in std::iter::once(&current).chain(held.iter()) {
        for frame in poll
            .ndarray_frames
            .values()
            .chain(poll.ndarray_pair_frames.values())
            .chain(poll.ndarray_optical_frames.values())
            .chain(poll.ndarray_trigger_frames.values())
        {
            payloads.insert(Arc::as_ptr(&frame.bytes) as usize, frame.bytes.len());
        }
    }
    let retained_payload_bytes: usize = payloads.values().sum();
    let retained_images = payloads.len();
    drop(current);
    drop(payloads);
    let live = LIVE.load(Ordering::Relaxed);
    let peak = PEAK.load(Ordering::Relaxed);
    let allocs = ALLOCS.load(Ordering::Relaxed);
    let large_live = LARGE_LIVE.load(Ordering::Relaxed);
    let large_peak = LARGE_PEAK.load(Ordering::Relaxed);
    let large_allocs = LARGE_ALLOCS.load(Ordering::Relaxed);
    let pool_stats = pool_stats();
    let elapsed_us = started.elapsed().as_micros();
    let smaps = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap();
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let kb = |text: &str, key: &str| -> u64 {
        text.lines()
            .find_map(|line| line.strip_prefix(key))
            .and_then(|s| s.split_whitespace().next())
            .unwrap()
            .parse()
            .unwrap()
    };
    println!(
        "MEMORY {}",
        serde_json::json!({"phase":phase,"elapsed_us":elapsed_us,
        "live_bytes":live,"peak_bytes":peak,"allocations":allocs,
        "large_live_bytes":large_live,"large_peak_bytes":large_peak,"large_allocations":large_allocs,
        "rss_kib":kb(&smaps,"Rss:"),"private_dirty_kib":kb(&smaps,"Private_Dirty:"),
        "hwm_kib":kb(&status,"VmHWM:"),"rejected":rejected,"drops":drops,"checks":checked,
        "retained_payload_bytes":retained_payload_bytes,"retained_images":retained_images,
        "pool_stats":pool_stats})
    );
}
fn reset() -> Instant {
    PEAK.store(LIVE.load(Ordering::Relaxed), Ordering::Relaxed);
    LARGE_PEAK.store(LARGE_LIVE.load(Ordering::Relaxed), Ordering::Relaxed);
    ALLOCS.store(0, Ordering::Relaxed);
    LARGE_ALLOCS.store(0, Ordering::Relaxed);
    Instant::now()
}
fn format(dim: u32) -> Arc<NdArrayCaptureFormat> {
    Arc::new(NdArrayCaptureFormat {
        native: spa::param::format::NdArrayFormat::new(
            spa::param::format::ElementType::F32Le,
            vec![dim, dim],
            spa::param::format::NdArrayLayout::RowMajor,
            None,
        )
        .unwrap(),
        display_shape: [dim, dim],
        schema: "org.pipewireao.test/raw/1".into(),
    })
}
const CLASSES: [(Option<O>, Option<T>); 9] = [
    (None, None),
    (Some(O::Fringed), Some(T::High)),
    (Some(O::Unfringed), Some(T::Low)),
    (Some(O::Fringed), None),
    (Some(O::Unfringed), Some(T::High)),
    (Some(O::Fringed), Some(T::Low)),
    (Some(O::Unfringed), None),
    (None, Some(T::Low)),
    (None, Some(T::High)),
];
fn class_at(id: u64) -> (Option<O>, Option<T>) {
    if id <= 9 {
        CLASSES[id as usize - 1]
    } else if (id - 9).is_multiple_of(17) {
        CLASSES[1 + (((id - 9) / 17 - 1) as usize % 8)]
    } else {
        CLASSES[0]
    }
}

fn emit(
    pool: &Arc<SampleBufferPool>,
    format: &Arc<NdArrayCaptureFormat>,
    source: &[u8],
    node: u32,
    id: u64,
    samples: &mut LatestSamples,
    queue: &crossbeam_queue::ArrayQueue<CapturedSample>,
) -> bool {
    let callback_allocations = ALLOCS.load(Ordering::Relaxed);
    let Some(mut bytes) = pool.acquire() else {
        return false;
    };
    copy_chunk_bytes(source, 0, source.len(), &mut bytes).unwrap();
    bytes[..8].copy_from_slice(&id.to_le_bytes());
    let (optical, trigger) = class_at(id);
    // The queue and captured frame are the production handoff representations.
    assert!(
        queue
            .push(CapturedSample::NdArray(CapturedNdArrayFrame {
                metadata_records: Default::default(),
                trigger_classification: trigger.map(Into::into),
                optical_classification: optical,
                acquisition: None,
                sample_revision: id,
                header: None,
                format: Arc::clone(format),
                bytes,
                pool: Arc::clone(pool),
            }))
            .is_ok()
    );
    assert_eq!(
        ALLOCS.load(Ordering::Relaxed),
        callback_allocations,
        "capture copy/queue publication allocated"
    );
    let Some(CapturedSample::NdArray(frame)) = queue.pop() else {
        unreachable!()
    };
    samples.replace_ndarray_frame(
        node,
        NdArrayFrameSnapshot {
            metadata_records: frame.metadata_records.into_owned(),
            trigger_classification: frame.trigger_classification,
            optical_classification: frame.optical_classification,
            acquisition: frame.acquisition,
            node_id: node,
            sample_revision: frame.sample_revision,
            header: frame.header,
            native_shape: frame.format.native.shape().to_vec(),
            native_rank: 2,
            rows: format.display_shape[0],
            columns: format.display_shape[1],
            element_type: format.native.element_type(),
            layout: format.native.layout(),
            schema: format.schema.clone(),
            bytes: Arc::new(ReusableBytes {
                bytes: frame.bytes,
                pool: Some(frame.pool),
            }),
        },
    );
    true
}
fn verify(samples: &mut LatestSamples, last: &[u64], selectors: usize) -> usize {
    let poll = samples.poll_snapshot();
    let mut checked = 0;
    for (source, &id) in last.iter().enumerate() {
        if id == 0 {
            continue;
        }
        let frame = &poll.ndarray_frames[&(source as u32 + 1)];
        assert_eq!(frame.sample_revision, id, "latest raw");
        assert_eq!(
            u64::from_le_bytes(frame.bytes[..8].try_into().unwrap()),
            id,
            "owned payload"
        );
        checked += 2;
        let last_matching = |optical: Option<O>, trigger: Option<T>| {
            (1..=id).rev().find(|candidate| {
                let (o, t) = class_at(*candidate);
                optical.is_none_or(|x| o == Some(x)) && trigger.is_none_or(|x| t == Some(x))
            })
        };
        if selectors >= 1
            && let Some(expected) = last_matching(Some(O::Fringed), None)
        {
            assert_eq!(
                poll.ndarray_optical_frames[&(source as u32 + 1, O::Fringed)].sample_revision,
                expected
            );
            checked += 1;
        }
        if selectors >= 2
            && let Some(expected) = last_matching(None, Some(T::Low))
        {
            assert_eq!(
                poll.ndarray_trigger_frames[&(source as u32 + 1, T::Low)].sample_revision,
                expected
            );
            checked += 1;
        }
        if selectors == 9 {
            if let Some(expected) = last_matching(Some(O::Unfringed), None) {
                assert_eq!(
                    poll.ndarray_optical_frames[&(source as u32 + 1, O::Unfringed)].sample_revision,
                    expected
                );
                checked += 1;
            }
            if let Some(expected) = last_matching(None, Some(T::High)) {
                assert_eq!(
                    poll.ndarray_trigger_frames[&(source as u32 + 1, T::High)].sample_revision,
                    expected
                );
                checked += 1;
            }
            for optical in [O::Fringed, O::Unfringed] {
                for trigger in [T::Low, T::High] {
                    if let Some(expected) = last_matching(Some(optical), Some(trigger)) {
                        assert_eq!(
                            poll.ndarray_pair_frames
                                [&(source as u32 + 1, Some(optical), Some(trigger))]
                                .sample_revision,
                            expected
                        );
                        checked += 1;
                    }
                }
            }
        }
    }
    for frame in poll
        .ndarray_pair_frames
        .values()
        .chain(poll.ndarray_optical_frames.values())
        .chain(poll.ndarray_trigger_frames.values())
    {
        assert_eq!(
            u64::from_le_bytes(frame.bytes[..8].try_into().unwrap()),
            frame.sample_revision,
            "retained selected payload"
        );
        checked += 1;
    }
    checked
}

#[test]
#[ignore = "explicit fresh-process memory experiment"]
fn sample_memory_measurement() {
    let dim: u32 = std::env::var("MEMORY_DIM").unwrap().parse().unwrap();
    let sources: usize = std::env::var("MEMORY_SOURCES").unwrap().parse().unwrap();
    let selectors: usize = std::env::var("MEMORY_SELECTORS").unwrap().parse().unwrap();
    let panels: usize = std::env::var("MEMORY_PANELS").unwrap().parse().unwrap();
    let mut samples = LatestSamples::default();
    configure(&mut samples, sources, selectors);
    let format = format(dim);
    let input = vec![0x5a; format.native.byte_count()];
    let queue = crossbeam_queue::ArrayQueue::new(14);
    let mut rejected = 0;
    let mut drops = 0;
    let mut checked = 0;
    report("idle", reset(), rejected, drops, checked, &mut samples, &[]);
    let started = reset();
    let mut pools = Vec::new();
    for _ in 0..sources {
        match make_pool(input.len(), selectors) {
            Ok(pool) => pools.push(pool),
            Err(_) => {
                rejected += 1;
                break;
            }
        }
    }
    report(
        "cold_prepare",
        started,
        rejected,
        drops,
        checked,
        &mut samples,
        &[],
    );
    let mut last = vec![0; pools.len()];
    let mut held = Vec::new();
    for (phase, rounds) in [("warmup", 2), ("steady", 8), ("stalled", 8)] {
        let started = reset();
        for _ in 0..rounds {
            for _ in 0..CLASSES.len() {
                for (source, pool) in pools.iter().enumerate() {
                    let id = last[source] + 1;
                    if emit(
                        pool,
                        &format,
                        &input,
                        source as u32 + 1,
                        id,
                        &mut samples,
                        &queue,
                    ) {
                        last[source] = id;
                    } else {
                        drops += 1;
                    }
                    replenish(pool, selectors);
                }
                owner_maintenance();
            }
            checked += verify(&mut samples, &last, selectors);
            if phase == "warmup" || phase == "steady" {
                held.clear();
            }
            if held.is_empty() {
                for _ in 0..panels {
                    held.push(samples.poll_snapshot());
                }
            }
        }
        report(
            phase,
            started,
            rejected,
            drops,
            checked,
            &mut samples,
            &held,
        );
        assert_eq!(
            drops, 0,
            "finite sequential publication must stay fresh with bounded old readers"
        );
    }
    let started = reset();
    let supports_pruning = prune_samples(&mut samples);
    let empty = samples.poll_snapshot();
    if supports_pruning {
        assert!(empty.ndarray_frames.is_empty());
        assert!(empty.ndarray_optical_frames.is_empty());
        assert!(empty.ndarray_trigger_frames.is_empty());
        assert!(empty.ndarray_pair_frames.is_empty());
    }
    drop(empty);
    for snapshot in &held {
        for frame in snapshot
            .ndarray_frames
            .values()
            .chain(snapshot.ndarray_pair_frames.values())
            .chain(snapshot.ndarray_optical_frames.values())
            .chain(snapshot.ndarray_trigger_frames.values())
        {
            assert_eq!(frame.bytes.len(), input.len());
            assert_eq!(
                u64::from_le_bytes(frame.bytes[..8].try_into().unwrap()),
                frame.sample_revision
            );
            checked += 2;
        }
    }
    report(
        "zero_demand",
        started,
        rejected,
        drops,
        checked,
        &mut samples,
        &held,
    );
    let started = reset();
    // Retire the generation while old panel snapshots remain alive.
    samples.clear();
    retire_pools(&pools);
    pools.clear();
    match make_pool(input.len() / 4, selectors) {
        Ok(pool) => pools.push(pool),
        Err(_) => {
            rejected += 1;
        }
    }
    report(
        "format_generation",
        started,
        rejected,
        drops,
        checked,
        &mut samples,
        &held,
    );
    let started = reset();
    held.clear();
    retire_pools(&pools);
    pools.clear();
    samples.clear();
    idle_maintenance();
    report(
        "closed",
        started,
        rejected,
        drops,
        checked,
        &mut samples,
        &held,
    );
    let started = reset();
    let pool = make_pool(input.len(), selectors).unwrap();
    configure(&mut samples, 1, selectors);
    assert!(emit(&pool, &format, &input, 1, 1, &mut samples, &queue));
    checked += verify(&mut samples, &[1], selectors);
    report(
        "recovery",
        started,
        rejected,
        drops,
        checked,
        &mut samples,
        &held,
    );
}
