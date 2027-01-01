//! One shared collector per requested mode and observation worker. No control or buffer access.
mod stages;
use super::{GraphSnapshots, NativeNotifier};
use hdrhistogram::Histogram;
use pipewire::{self as pw, spa};
pub use pipewireao_gui::profiling::ProfileMode;
use pipewireao_gui::profiling::{Distribution, MAX_ROWS, Profile, Role, Timing, TraceRecord};
use spa::pod::Pod;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    rc::Rc,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const WINDOW: usize = 4096;
fn display_interval(mode: ProfileMode) -> Duration {
    match mode {
        ProfileMode::Latency => Duration::from_millis(500),
        ProfileMode::Cycles | ProfileMode::Trace | ProfileMode::Frames => {
            Duration::from_millis(200)
        }
    }
}

struct Series {
    samples: VecDeque<u64>,
    overflow: u64,
}

impl Default for Series {
    fn default() -> Self {
        Self {
            samples: VecDeque::with_capacity(WINDOW),
            overflow: 0,
        }
    }
}

impl Series {
    fn record(&mut self, ns: u64) {
        if ns > 10_000_000_000 {
            self.overflow += 1;
            return;
        }
        if self.samples.len() == WINDOW {
            self.samples.pop_front();
        }
        self.samples.push_back(ns);
    }
    fn summary(&self, scratch: &mut Vec<u64>) -> Distribution {
        if self.samples.is_empty() {
            return Distribution {
                overflow: self.overflow,
                ..Default::default()
            };
        }
        // A trace window already holds every sample. Select the same nearest
        // ranks as HDR without clearing and scanning a dense histogram per
        // row. HDR bucket boundaries are monotone, so round after selection.
        static BOUNDS: std::sync::LazyLock<Histogram<u8>> = std::sync::LazyLock::new(|| {
            Histogram::new_with_bounds(1, 10_000_000_000, 3).expect("fixed HDR bounds")
        });
        scratch.clear();
        let (head, tail) = self.samples.as_slices();
        scratch.extend_from_slice(head);
        scratch.extend_from_slice(tail);
        let n = scratch.len();
        let max = scratch.iter().copied().max().unwrap_or_default();
        let mut first = 0;
        let mut quantile = |q: f64| {
            let index = (q * n as f64).ceil() as usize - 1;
            let (_, value, _) = scratch[first..].select_nth_unstable(index - first);
            // Consecutive percentiles can refer to the same rank.
            first = index;
            BOUNDS.highest_equivalent(*value).min(max)
        };
        Distribution {
            n: n as u64,
            p50: quantile(0.5),
            p99: quantile(0.99),
            p999: quantile(0.999),
            max,
            overflow: self.overflow,
        }
    }
}

struct Row {
    last: Timing,
    algorithms: BTreeMap<usize, (usize, Series)>,
    gpu: Option<Series>,
    seen: Instant,
    elapsed: Series,
    wait: Series,
}

#[derive(Default)]
struct Collector {
    detailed: bool,
    pending: Vec<((String, u64), TraceRecord)>,
    sources: BTreeMap<(u32, u64), stages::Reader>,
    latency: BTreeMap<(u32, u64), (Timing, Instant)>,
    histograms: BTreeMap<(u32, u64, u64), (Timing, Instant)>,
    rows: BTreeMap<(String, u64), Row>,
    gaps: u64,
    omitted: u64,
    invalid_async: u64,
}

impl Collector {
    fn retain_record(&mut self, group: &str, index: u64, record: TraceRecord) {
        if self.pending.len() < 4096 {
            self.pending.push(((group.to_owned(), index), record));
        } else {
            self.omitted += 1;
        }
    }
    fn record(&mut self, index: u64, sample: Timing) {
        let key = (sample.group.clone(), index);
        if sample.role == Role::Async {
            // The reported status describes the current activation. Its previous
            // timestamp tuple can be repeated, or span two activations. Keep the
            // last coherent observation until it expires in snapshot().
            if !sample.status.is_empty() {
                self.invalid_async += 1;
                return;
            }
            if self.rows.get(&key).is_some_and(|r| {
                r.last.role == Role::Async
                    && r.last.name == sample.name
                    && r.last.signal == sample.signal
            }) {
                return;
            }
        }
        if self.rows.len() + self.latency.len() + self.histograms.len() >= MAX_ROWS
            && !self.rows.contains_key(&key)
        {
            self.omitted += 1;
            return;
        }
        let row = self.rows.entry(key).or_insert_with(|| Row {
            last: sample.clone(),
            algorithms: BTreeMap::new(),
            gpu: None,
            seen: Instant::now(),
            elapsed: Series::default(),
            wait: Series::default(),
        });
        if sample.name != row.last.name
            || sample.role != row.last.role
            || sample.cycle < row.last.cycle
        {
            row.elapsed = Series::default();
            row.wait = Series::default();
            row.gpu = None;
            row.algorithms.clear();
        } else if sample.role == Role::Driver {
            self.gaps += sample
                .cycle
                .saturating_sub(row.last.cycle)
                .saturating_sub(1);
        }
        row.seen = Instant::now();
        if sample.status.is_empty()
            && sample.end >= sample.start
            && sample.start >= sample.signal
            && sample.signal > 0
        {
            row.elapsed.record(sample.end - sample.start);
            if let Some(gpu) = &sample.gpu {
                row.gpu.get_or_insert_with(Series::default).record(gpu.ns);
                for span in &gpu.algorithms {
                    let pair = row
                        .algorithms
                        .entry(span.first)
                        .or_insert_with(|| (span.limit, Series::default()));
                    if pair.0 != span.limit {
                        *pair = (span.limit, Series::default());
                    }
                    pair.1.record(span.end - span.start);
                }
            }
            if matches!(sample.role, Role::Follower | Role::Async) {
                row.wait.record(sample.start - sample.signal)
            }
        }
        row.last = sample;
    }

    fn snapshot(&mut self) -> Profile {
        self.histograms
            .retain(|_, (_, seen)| seen.elapsed() < Duration::from_secs(2));
        let histograms = self
            .histograms
            .values()
            .map(|(row, _)| row.clone())
            .collect();
        self.latency
            .retain(|_, (_, seen)| seen.elapsed() < Duration::from_secs(2));
        self.rows
            .retain(|_, r| r.seen.elapsed() < Duration::from_secs(2));
        // Cumulative WFS snapshots already contain percentiles and bins.
        // No trace window or scratch storage is needed in this case.
        if self.rows.is_empty() {
            return Profile {
                histograms,
                rows: self.latency.values().map(|(row, _)| row.clone()).collect(),
                omitted: self.omitted,
                gaps: self.gaps,
                invalid_async: self.invalid_async,
                ..Default::default()
            };
        }
        let mut scratch = Vec::with_capacity(WINDOW);
        let rows = self
            .latency
            .values()
            .map(|(row, _)| row.clone())
            .chain(self.rows.values().map(|r| {
                let mut row = r.last.clone();
                if let (Some(gpu), Some(series)) = (&mut row.gpu, &r.gpu) {
                    gpu.elapsed = series.summary(&mut scratch);
                    for span in &mut gpu.algorithms {
                        if let Some((limit, samples)) = r.algorithms.get(&span.first)
                            && *limit == span.limit
                        {
                            span.elapsed = samples.summary(&mut scratch);
                            span.elapsed_bins = pipewireao_gui::profiling::elapsed_counts(
                                samples.samples.iter().copied(),
                            );
                        }
                    }
                    gpu.elapsed_bins =
                        pipewireao_gui::profiling::elapsed_counts(series.samples.iter().copied());
                }
                row.elapsed = r.elapsed.summary(&mut scratch);
                row.elapsed_bins =
                    pipewireao_gui::profiling::elapsed_counts(r.elapsed.samples.iter().copied());
                row.wait = r.wait.summary(&mut scratch);
                row
            }))
            .collect();
        let mut records = Vec::new();
        if !self.pending.is_empty() {
            let indices: BTreeMap<_, _> = self
                .rows
                .keys()
                .enumerate()
                .map(|(i, key)| (key, self.latency.len() + i))
                .collect();
            for (key, record) in self.pending.drain(..) {
                if let Some(&i) = indices.get(&key) {
                    records.push((i, record));
                } else {
                    self.omitted += 1;
                }
            }
        }
        Profile {
            histograms,
            mode: ProfileMode::Trace,
            records,
            parents: Vec::new(),
            rows,
            gaps: self.gaps,
            omitted: self.omitted,
            invalid_async: self.invalid_async,
            notice: String::new(),
        }
    }

    // Global IDs are reusable. Retire the previous lifetime's statistics
    // before publishing a snapshot against a changed registry.
    fn reconcile(&mut self, previous: &super::GraphSnapshot, current: &super::GraphSnapshot) {
        for node in &previous.nodes {
            if current
                .nodes
                .iter()
                .any(|next| next.id == node.id && next.object_serial == node.object_serial)
            {
                continue;
            }
            self.sources
                .retain(|&(id, serial), _| id != node.id || Some(serial) != node.object_serial);
            self.latency
                .retain(|&(id, serial), _| id != node.id || Some(serial) != node.object_serial);
            let group = format!("Driver {}", node.id);
            self.histograms
                .retain(|&(id, serial, _), _| id != node.id || Some(serial) != node.object_serial);
            self.pending.clear();
            self.rows.retain(|(key, id), row| {
                if matches!(row.last.role, Role::Stage | Role::Frame | Role::FramePhase) {
                    self.sources.values().any(|source| source.group == *key)
                } else {
                    *key != group && *id != u64::from(node.id)
                }
            });
        }
    }

    fn batch(&mut self, batch: &Pod) {
        let Ok(batch) = batch.as_struct() else {
            self.omitted += 1;
            return;
        };
        for object in batch.fields() {
            if self.cycle(object).is_none() {
                self.omitted += 1;
            }
        }
    }

    fn cycle(&mut self, object: &Pod) -> Option<()> {
        let object = object.as_object().ok()?;
        if object.type_() != spa::utils::SpaTypes::ObjectProfiler {
            return None;
        }
        let fields = |key| {
            object
                .find_prop(spa::utils::Id(key))?
                .value()
                .as_struct()
                .ok()
                .map(|s| s.fields())
        };
        // SPA_PROFILER_nodeTiming is the first PipeWireAO custom property.
        if let Some(mut timing) = fields(spa::sys::SPA_PROFILER_START_CUSTOM + 1) {
            let id = timing.next()?.get_int().ok()? as u32;
            let serial = timing.next()?.get_long().ok()?.try_into().ok()?;
            let bytes = timing.next()?.get_bytes().ok()?;
            return stages::batch(self, id, serial, bytes);
        }
        let cycle = fields(spa::sys::SPA_PROFILER_info)?
            .next()?
            .get_long()
            .ok()?
            .try_into()
            .ok()?;
        let mut clock = fields(spa::sys::SPA_PROFILER_clock)?;
        let rate = clock.nth(4)?.get_fraction().ok()?;
        let quantum = u64::try_from(clock.nth(1)?.get_long().ok()?).ok()?;
        let period = quantum
            .checked_mul(u64::from(rate.num))?
            .checked_mul(1_000_000_000)?
            .checked_div(u64::from(rate.denom))?;
        let mut driver = fields(spa::sys::SPA_PROFILER_driverBlock)?;
        let driver_id = driver.next()?.get_int().ok()?;
        let group = format!("Driver {driver_id}");
        for prop in object.props() {
            let driver = match prop.key().0 {
                spa::sys::SPA_PROFILER_driverBlock => true,
                spa::sys::SPA_PROFILER_followerBlock => false,
                _ => continue,
            };
            let mut fields = prop.value().as_struct().ok()?.fields();
            let id = fields.next()?.get_int().ok()? as u32;
            let name = fields.next()?.get_string_raw().ok()??.to_str().ok()?;
            if name.len() > 240 || name.chars().any(char::is_control) {
                self.omitted += 1;
                continue;
            }
            let signal = fields.nth(1)?.get_long().ok()?;
            let awake = fields.next()?.get_long().ok()?;
            let finish = fields.next()?.get_long().ok()?;
            let status = fields.next()?.get_int().ok()?;
            let xruns = fields.nth(1)?.get_int().ok()? as u32;
            let role = if driver {
                Role::Driver
            } else if fields.next()?.get_bool().ok()? {
                Role::Async
            } else {
                Role::Follower
            };
            // Drivers cover the full graph. Async follower times belong to the previous activation.
            let start = if driver { signal } else { awake };
            // A completed activation (3) may still lack usable timestamps.
            // Never add a fabricated zero or a negative duration to a series.
            let status = if role != Role::Async && status != 3 {
                match status {
                    0 => "Not triggered",
                    1 => "Ready",
                    2 => "Running",
                    4 => "Inactive",
                    _ => "Unknown state",
                }
            } else if signal <= 0 || start <= 0 || finish <= 0 {
                "Missing time"
            } else if start < signal {
                "Early start"
            } else if finish < start {
                "Early finish"
            } else {
                ""
            };
            let (signal, start, end) = if status.is_empty() {
                (signal as u64, start as u64, finish as u64)
            } else {
                (0, 0, 0)
            };
            self.record(
                u64::from(id),
                Timing {
                    display_name: None,
                    frame: None,
                    nodes: Default::default(),
                    gpu: None,
                    node_id: Some(id),
                    group: group.clone(),
                    name: format!("{id} · {name}"),
                    role,
                    cycle,
                    signal,
                    start,
                    end,
                    period,
                    xruns,
                    status: status.into(),
                    elapsed_bins: Vec::new(),
                    elapsed: Default::default(),
                    wait: Default::default(),
                },
            );
        }
        Some(())
    }
}

#[derive(Default)]
pub(super) struct Source {
    pub(super) remote: String,
    pub(super) notify: Option<NativeNotifier>,
    pub(super) active: [Weak<Handle>; ProfileMode::ALL.len()],
}

struct State {
    mode: ProfileMode,
    stop: AtomicBool,
    latest: Mutex<Arc<Profile>>,
    notify: NativeNotifier,
}
impl State {
    fn publish(&self, mut data: Profile) {
        data.mode = self.mode;
        *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = Arc::new(data);
        (self.notify)();
    }
}

pub(super) struct Handle {
    state: Arc<State>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
        if let Some(join) = self.thread.take() {
            let _ = join.join();
        }
    }
}

pub struct Subscription {
    handle: Arc<Handle>,
    previous: Option<Arc<Profile>>,
}
impl Subscription {
    pub fn poll(&mut self) -> Option<Arc<Profile>> {
        let next = self
            .handle
            .state
            .latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if self
            .previous
            .as_ref()
            .is_some_and(|old| Arc::ptr_eq(old, &next))
        {
            return None;
        }
        self.previous = Some(next.clone());
        Some(next)
    }
}

impl super::PipeWireWorker {
    pub fn subscribe_profile(&mut self) -> Result<Subscription, String> {
        self.subscribe_profile_mode(ProfileMode::Trace)
    }

    pub fn subscribe_profile_mode(&mut self, mode: ProfileMode) -> Result<Subscription, String> {
        let index = mode as usize - 1;
        let handle = if let Some(active) = self.profiler.active[index].upgrade() {
            active
        } else {
            let remote = self.profiler.remote.clone();
            let snapshots = self.snapshots();
            let cookie = snapshots
                .latest()
                .core_cookie
                .ok_or("Waiting for PipeWire core identity")?;
            let state = Arc::new(State {
                mode,
                stop: AtomicBool::new(false),
                latest: Mutex::new(Arc::new(Profile {
                    mode,
                    ..Default::default()
                })),
                notify: self.profiler.notify.clone().ok_or("Profiler unavailable")?,
            });
            let output = state.clone();
            let thread = thread::Builder::new()
                .name("ao-profiler".into())
                .spawn(move || {
                    if let Err(notice) = collect(&remote, cookie, snapshots, &output) {
                        output.publish(Profile {
                            notice,
                            ..Default::default()
                        });
                    }
                })
                .map_err(|e| e.to_string())?;
            let handle = Arc::new(Handle {
                state,
                thread: Some(thread),
            });
            self.profiler.active[index] = Arc::downgrade(&handle);
            handle
        };
        Ok(Subscription {
            handle,
            previous: None,
        })
    }
}

fn collect(
    remote: &str,
    expected: u32,
    snapshots: GraphSnapshots,
    state: &State,
) -> Result<(), String> {
    use pw::{
        local_module::LocalModule,
        loop_::{LoopRc, Timeout},
        profiler::Profiler,
        types::ObjectType,
    };
    let event_loop = LoopRc::new(None).map_err(super::display_error)?;
    let context = pw::context::ContextRc::new(&event_loop, None).map_err(super::display_error)?;
    let _module = LocalModule::load(&context, c"libpipewire-module-profiler", None, None)
        .map_err(super::display_error)?;
    let core = context
        .connect(Some(pw::properties::properties! {"remote.name"=>remote, "profiler.mode"=>state.mode.property()}))
        .map_err(super::display_error)?;
    let cookie = Rc::new(Cell::new(None));
    let seen = cookie.clone();
    let failed = Rc::new(Cell::new(false));
    let error = failed.clone();
    let _listener = core
        .add_listener_local()
        .info(move |info| seen.set(Some(info.cookie())))
        .error(move |_, _, _, _| error.set(true))
        .register();
    let registry = core.get_registry().map_err(super::display_error)?;
    let global = Rc::new(RefCell::new(None));
    let seen = global.clone();
    let removed = global.clone();
    let _globals = registry
        .add_listener_local()
        .global(move |obj| {
            if obj.type_ == ObjectType::Profiler {
                seen.replace(Some(obj.to_owned()));
            }
        })
        .global_remove(move |id| {
            if removed.borrow().as_ref().is_some_and(|obj| obj.id == id) {
                removed.replace(None);
            }
        })
        .register();
    let iterate = || {
        if event_loop.iterate(Timeout::Finite(Duration::from_millis(20))) < 0
            || failed.get()
            || snapshots.latest().core_cookie != Some(expected)
            || cookie.get().is_some_and(|c| c != expected)
        {
            Err("Profiler connection lost")
        } else {
            Ok(())
        }
    };
    let mut last = Instant::now();
    while global.borrow().is_none() || cookie.get().is_none() {
        if state.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        if last.elapsed() > Duration::from_secs(2) {
            return Err("Profiler unavailable on this core".into());
        }
        iterate()?;
    }
    if state.mode != ProfileMode::Trace
        && !global
            .borrow()
            .as_ref()
            .and_then(|obj| obj.props.as_ref())
            .and_then(|props| props.get("profiler.modes"))
            .is_some_and(|modes| modes.split(',').any(|s| s == state.mode.property()))
    {
        return Err(
            "Core lacks this profiling mode. Upgrade PipeWireAO or choose Tracing + cycles.".into(),
        );
    }
    let profiler = registry
        .bind::<Profiler, _>(global.borrow().as_ref().ok_or("Profiler removed")?)
        .map_err(super::display_error)?;
    let collector = Rc::new(RefCell::new(Collector {
        detailed: state.mode.frames(),
        ..Default::default()
    }));
    let receiver = collector.clone();
    let _subscription = profiler
        .add_listener_local()
        .profile(move |pod| receiver.borrow_mut().batch(pod))
        .register()
        .map_err(super::display_error)?;
    let mut registry_snapshot = snapshots.latest();
    while !state.stop.load(Ordering::Acquire) {
        iterate()?;
        if global.borrow().is_none() {
            return Err("Profiler removed".into());
        }
        if last.elapsed() >= display_interval(state.mode) {
            let current = snapshots.latest();
            if !Arc::ptr_eq(&registry_snapshot, &current) {
                collector
                    .borrow_mut()
                    .reconcile(&registry_snapshot, &current);
                registry_snapshot = current;
            }
            state.publish(collector.borrow_mut().snapshot());
            last = Instant::now();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_profiler_batches_never_create_rows() {
        use spa::pod::{Object, Property, Value, serialize::PodSerializer};
        use std::io::Cursor;
        let timing = |payload| {
            Value::Object(Object {
                type_: spa::utils::SpaTypes::ObjectProfiler.as_raw(),
                id: 0,
                properties: vec![Property::new(
                    spa::sys::SPA_PROFILER_START_CUSTOM + 1,
                    payload,
                )],
            })
        };
        let mut collector = Collector::default();
        for value in [
            Value::Int(0),
            Value::Struct(vec![
                timing(Value::Struct(vec![])),
                timing(Value::Struct(vec![
                    Value::Int(7),
                    Value::Long(-1),
                    Value::Bytes(vec![0; 200]),
                ])),
                timing(Value::Struct(vec![
                    Value::Int(7),
                    Value::Long(1),
                    Value::Bytes(vec![0; 199]),
                ])),
                timing(Value::String("invalid".into())),
            ]),
        ] {
            let bytes = PodSerializer::serialize(Cursor::new(Vec::new()), &value)
                .unwrap()
                .0
                .into_inner();
            collector.batch(Pod::from_bytes(&bytes).unwrap());
        }
        assert_eq!(collector.omitted, 5);
        assert!(collector.rows.is_empty());
        assert!(collector.sources.is_empty());
    }

    #[test]
    fn cycle_wait_work_async_incomplete_and_replacement() {
        use super::super::{GraphSnapshot, NodeSnapshot};
        use spa::pod::{Object, Property, Value, serialize::PodSerializer};
        use std::io::Cursor;
        let rate = Value::Fraction(spa::utils::Fraction {
            num: 1,
            denom: 48000,
        });
        let block = |id, awake, finish, status, asynchronous| {
            Value::Struct(vec![
                Value::Int(id),
                Value::String("test".into()),
                Value::Long(0),
                Value::Long(100),
                Value::Long(awake),
                Value::Long(finish),
                Value::Int(status),
                rate.clone(),
                Value::Int(3),
                Value::Bool(asynchronous),
            ])
        };
        let cycle = |counter| {
            Value::Object(Object {
                type_: spa::utils::SpaTypes::ObjectProfiler.as_raw(),
                id: 0,
                properties: vec![
                    Property::new(
                        spa::sys::SPA_PROFILER_info,
                        Value::Struct(vec![Value::Long(counter)]),
                    ),
                    Property::new(
                        spa::sys::SPA_PROFILER_clock,
                        Value::Struct(vec![
                            Value::Int(0),
                            Value::Int(1),
                            Value::String("clock".into()),
                            Value::Long(0),
                            rate.clone(),
                            Value::Long(0),
                            Value::Long(48),
                        ]),
                    ),
                    Property::new(
                        spa::sys::SPA_PROFILER_driverBlock,
                        block(1, 0, 500, 3, false),
                    ),
                    Property::new(
                        spa::sys::SPA_PROFILER_followerBlock,
                        block(2, 120, 170, 3, false),
                    ),
                    Property::new(
                        spa::sys::SPA_PROFILER_followerBlock,
                        block(3, 130, 170, 1, true),
                    ),
                    Property::new(
                        spa::sys::SPA_PROFILER_followerBlock,
                        block(4, 130, 50, 3, false),
                    ),
                    Property::new(
                        spa::sys::SPA_PROFILER_followerBlock,
                        block(3, 80, 90, 3, true),
                    ),
                ],
            })
        };
        let value = Value::Struct(vec![cycle(1), Value::Int(0), cycle(4)]);
        let bytes = PodSerializer::serialize(Cursor::new(Vec::new()), &value)
            .unwrap()
            .0
            .into_inner();
        let mut collector = Collector::default();
        collector.batch(Pod::from_bytes(&bytes).unwrap());
        let view = collector.snapshot();
        assert_eq!((view.gaps, view.omitted), (2, 1));
        let rows = view.rows;
        assert_eq!(rows.len(), 4);
        assert_eq!(view.invalid_async, 2);
        assert_eq!(rows[2].elapsed.n, 1);
        assert_eq!(rows[2].cycle, 1);
        assert_eq!((rows[0].period, rows[0].elapsed.max), (1_000_000, 400));
        assert_eq!((rows[1].wait.max, rows[1].elapsed.max), (20, 50));
        assert_eq!((rows[2].role, rows[2].elapsed.max), (Role::Async, 40));
        assert_eq!(rows[3].elapsed.n, 0);
        assert_eq!(rows[3].status, "Early finish");
        // A recent invocation is independent of the cycle. Do not substitute
        // an earlier stage just because its interval fits inside the follower.
        let mut stage = rows[1].clone();
        stage.role = Role::Stage;
        stage.group = "Rust".into();
        for (cycle, start) in [(8, 130), (9, 600)] {
            stage.cycle = cycle;
            stage.signal = start;
            stage.start = start;
            stage.end = start + 12;
            stage.gpu = Some(pipewireao_gui::profiling::Replay {
                ns: cycle,
                ..Default::default()
            });
            collector.record(0, stage.clone());
        }
        let latest = collector.snapshot().rows.pop().unwrap();
        assert_eq!((latest.cycle, latest.start, latest.end), (9, 600, 612));
        assert_eq!(latest.elapsed_bins.iter().sum::<u64>(), 2);
        assert_eq!(latest.gpu.as_ref().unwrap().ns, 9);
        stage.gpu = None;
        stage.status = "Deferred".into();
        collector.record(0, stage);
        assert_eq!(collector.snapshot().rows.last().unwrap().status, "Deferred");
        collector.rows.retain(|_, r| r.last.role != Role::Stage);
        let mut graph = GraphSnapshot::default();
        graph.nodes.push(NodeSnapshot {
            id: 2,
            object_serial: Some(20),
            ..Default::default()
        });
        let mut changed = graph.clone();
        changed.nodes[0].object_serial = Some(21);
        collector.reconcile(&graph, &changed);
        assert_eq!(collector.rows.len(), 3);
        graph.nodes[0].id = 1;
        collector.reconcile(&graph, &changed);
        assert!(collector.rows.is_empty());
    }

    #[test]
    fn histogram_refresh_preserves_counts_without_cycle_rows() {
        assert_eq!(
            display_interval(ProfileMode::Latency),
            Duration::from_millis(500)
        );
        for mode in [ProfileMode::Cycles, ProfileMode::Frames, ProfileMode::Trace] {
            assert_eq!(display_interval(mode), Duration::from_millis(200));
        }
        let mut collector = Collector {
            omitted: 3,
            ..Default::default()
        };
        let snapshot = collector.snapshot();
        assert!(snapshot.rows.is_empty());
        assert_eq!(snapshot.omitted, 3);
    }

    #[test]
    fn bounded_tail_and_overflow() {
        let mut data = Series::default();
        data.record(1_000_000);
        for i in 1..=WINDOW {
            data.record(i as u64);
        }
        data.record(10_000_000_001);
        let summary = data.summary(&mut Vec::new());
        assert_eq!((summary.n, summary.overflow, summary.max), (4096, 1, 4096));
        assert!((4054..=4059).contains(&summary.p99));
    }

    #[test]
    fn trace_quantiles_match_hdr_for_short_full_and_wrapped_windows() {
        let mut h = Histogram::<u32>::new_with_bounds(1, 10_000_000_000, 3).unwrap();
        let mut scratch = Vec::new();
        let mut data = Series::default();
        data.record(10_000_000_001);
        for i in 0..=WINDOW + 73 {
            if i > 0 {
                data.record(match i % WINDOW {
                    7 => 10_000_000_000,
                    1 => 0,
                    2..=4 => 1_024_001,
                    _ => (i as u64 * 7919) % 2_000_000,
                });
            }
            if i > 105 && ![999, 1000, 1001, WINDOW, WINDOW + 73].contains(&i) {
                continue;
            }
            let original = data.samples.clone();
            h.reset();
            for &ns in &original {
                h.record(ns).unwrap();
            }
            let max = original.iter().copied().max().unwrap_or_default();
            let d = data.summary(&mut scratch);
            assert_eq!(data.samples, original);
            assert_eq!((d.n, d.max, d.overflow), (h.len(), max, 1));
            assert_eq!(
                [d.p50, d.p99, d.p999],
                [0.5, 0.99, 0.999].map(|q| h.value_at_quantile(q).min(max))
            );
        }
    }

    #[test]
    #[ignore = "requires PIPEWIREAO_GUI_REGISTRY_TEST_REMOTE and a running test driver"]
    fn live_profiler_rebind() {
        let remote = std::env::var("PIPEWIREAO_GUI_REGISTRY_TEST_REMOTE").unwrap();
        let owner_loop = pw::loop_::LoopRc::new(None).unwrap();
        let context = pw::context::ContextRc::new(&owner_loop, None).unwrap();
        let core = context
            .connect_rc(Some(
                pw::properties::properties! {"remote.name"=>remote.as_str()},
            ))
            .unwrap();
        let filter = pw::filter::FilterRc::new(
            core,
            "profile-owner",
            pw::properties::properties! {"node.name"=>"profile-owner","media.class"=>"Control"},
        )
        .unwrap();
        filter
            .connect(pw::filter::FilterFlags::INACTIVE, &mut [])
            .unwrap();
        let mut worker = super::super::PipeWireWorker::start(Arc::new(|| {}), remote).unwrap();
        let now = Instant::now();
        while worker.snapshot().core_cookie.is_none()
            || !worker
                .snapshot()
                .nodes
                .iter()
                .any(|n| n.name == "profile-owner")
        {
            owner_loop.iterate(pw::loop_::Timeout::Finite(Duration::from_millis(5)));
            assert!(
                now.elapsed() < Duration::from_secs(4),
                "{:?}",
                worker.snapshot()
            );
            thread::sleep(Duration::from_millis(10));
        }
        let modes = std::env::var("PIPEWIREAO_GUI_TEST_PROFILER_MODES").unwrap();
        let supported = |mode: ProfileMode| modes.split(',').any(|m| m == mode.property());
        // An unadvertised mode must fail explicitly, without enabling cycle hooks.
        for mode in ProfileMode::ALL.into_iter().filter(|&m| !supported(m)) {
            let mut sub = worker.subscribe_profile_mode(mode).unwrap();
            let start = Instant::now();
            loop {
                if let Some(p) = sub.poll() {
                    assert_eq!(p.mode, mode);
                    assert!(p.rows.is_empty());
                    if !p.notice.is_empty() {
                        assert!(p.notice.contains("choose Tracing + cycles"), "{p:?}");
                        break;
                    }
                }
                assert!(start.elapsed() < Duration::from_secs(4), "{mode:?}");
                owner_loop.iterate(pw::loop_::Timeout::Finite(Duration::from_millis(5)));
            }
        }
        let mut optional =
            |mode| supported(mode).then(|| worker.subscribe_profile_mode(mode).unwrap());
        let mut latency = optional(ProfileMode::Latency);
        let mut frames = optional(ProfileMode::Frames);
        // On legacy cores exercise release and rebind with the combined stream twice.
        let second_mode = if supported(ProfileMode::Cycles) {
            ProfileMode::Cycles
        } else {
            ProfileMode::Trace
        };
        for mode in [ProfileMode::Trace, second_mode] {
            let first = worker.subscribe_profile_mode(mode).unwrap();
            let mut second = worker.subscribe_profile_mode(mode).unwrap();
            if let Some(latency) = &latency {
                assert!(!Arc::ptr_eq(&latency.handle, &second.handle));
            }
            assert!(Arc::ptr_eq(&first.handle, &second.handle));
            drop(first);
            frames.as_mut().and_then(Subscription::poll);
            let mut frame_updates = 0;
            let mut last = Arc::<Profile>::default();
            let now = Instant::now();
            loop {
                owner_loop.iterate(pw::loop_::Timeout::Finite(Duration::from_millis(5)));
                if let Some(p) = latency.as_mut().and_then(Subscription::poll) {
                    assert_eq!(p.mode, ProfileMode::Latency);
                    assert!(p.notice.is_empty() && p.rows.is_empty(), "{p:?}");
                }
                if let Some(p) = frames.as_mut().and_then(Subscription::poll) {
                    assert_eq!(p.mode, ProfileMode::Frames);
                    assert!(p.notice.is_empty() && p.rows.is_empty(), "{p:?}");
                    frame_updates += 1;
                }
                if let Some(p) = second.poll() {
                    assert_eq!(p.mode, mode);
                    assert!(p.notice.is_empty(), "{p:?}");
                    if (frames.is_none() || frame_updates >= 2)
                        && p.rows
                            .iter()
                            .any(|r| r.role == Role::Driver && r.elapsed.n >= 2 && r.period > 0)
                    {
                        let wire = serde_json::to_vec(&*p).unwrap();
                        let view = Profile::decode(&wire).unwrap();
                        assert!(view.lines().iter().any(|s| s.contains("Cycle")));
                        eprintln!("{:?}", view.lines());
                        break;
                    }
                    last = p;
                }
                assert!(now.elapsed() < Duration::from_secs(5), "{last:?}");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an isolated core and a trace-enabled CPU controller"]
fn live_stage_profile() {
    let remote = std::env::var("PIPEWIREAO_GUI_REGISTRY_TEST_REMOTE").unwrap();
    let name = std::env::var("PIPEWIREAO_GUI_TEST_STAGE").unwrap();
    let mut worker = super::PipeWireWorker::start(Arc::new(|| {}), remote).unwrap();
    let start = Instant::now();
    while worker.snapshot().core_cookie.is_none() {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(10));
    }
    let mut profile = worker.subscribe_profile().unwrap();
    loop {
        if let Some(frame) = profile.poll() {
            assert!(frame.notice.is_empty(), "{frame:?}");
            if frame
                .rows
                .iter()
                .any(|r| r.role == Role::Stage && r.name == name && r.elapsed.n >= 2)
            {
                eprintln!("{:?}", frame.lines());
                return;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "stage not observed"
        );
        thread::sleep(Duration::from_millis(20));
    }
}
