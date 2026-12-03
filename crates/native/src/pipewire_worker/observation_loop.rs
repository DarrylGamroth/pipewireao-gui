//! Owns the PipeWire context and dispatches read-only connections on one loop.

use super::{
    Connection, ConnectionInputs, ConnectionStatus, NativeNotifier, PipeWireWorker,
    REQUEST_POLL_INTERVAL, Retirement, attach_connection, display_error, observation_context,
    publish_connection_status, sample_observation,
};
use pipewire::{loop_::Timeout, main_loop::MainLoopRc, spa::support::system::IoFlags};
use rustix::{
    event::{EventfdFlags, eventfd},
    io,
};
use std::{
    os::fd::OwnedFd,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    thread::{self, JoinHandle},
    time::Instant,
};

// One bounded inbox, with room for the bridge's admitted browser sockets and
// shared sources. Each connection keeps its existing request budget.
const OPEN_CAPACITY: usize = 144;

type SourceStep = Box<dyn FnMut(&PipeWireWorker) -> bool + Send>;

/// A PipeWire loop and context shared by independent read-only connections.
pub struct ObservationLoop {
    open: Option<SyncSender<Open>>,
    wake: Arc<OwnedFd>,
    thread: Option<JoinHandle<()>>,
}

/// Keeps a source admitted until its native streams have retired.
pub struct ObservationSource {
    owner: Arc<ObservationLoop>,
    cancel: Arc<AtomicBool>,
    retired: Receiver<()>,
}

struct Open {
    inputs: ConnectionInputs,
    source: Option<Source>,
    retired: SyncSender<()>,
}

struct Source {
    worker: PipeWireWorker,
    step: SourceStep,
    changed: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    next_check: Instant,
}

struct Active<'l> {
    connection: Connection<'l>,
    source: Option<Source>,
    // Closing this sender after destroying the connection wakes the lease.
    _retired: SyncSender<()>,
}

impl ObservationLoop {
    /// Start the owner and wait for the PipeWire context to be ready.
    pub fn start() -> Result<Arc<Self>, String> {
        let wake = Arc::new(
            eventfd(0, EventfdFlags::NONBLOCK | EventfdFlags::CLOEXEC).map_err(display_error)?,
        );
        let (open, pending) = mpsc::sync_channel(OPEN_CAPACITY);
        let (ready, started) = mpsc::sync_channel(1);
        let loop_wake = Arc::clone(&wake);
        let thread = thread::Builder::new()
            .name("pipewireao-observation".into())
            .spawn(move || run(pending, loop_wake, ready))
            .map_err(display_error)?;
        // Own the join before waiting for initialization.
        let owner = Arc::new(Self {
            open: Some(open),
            wake,
            thread: Some(thread),
        });
        started.recv().map_err(display_error)??;
        Ok(owner)
    }

    /// Open a registry connection on the shared context.
    pub fn connect(
        self: &Arc<Self>,
        remote: String,
        notify: NativeNotifier,
    ) -> Result<PipeWireWorker, String> {
        let (mut worker, inputs) = PipeWireWorker::new_connection(
            notify,
            remote,
            sample_observation::MAX_SAMPLE_BYTE_COUNT,
        )?;
        let retired = self.enqueue(inputs, None)?;
        worker.retirement = Some(Retirement::Observation {
            retired,
            _owner: Arc::clone(self),
        });
        Ok(worker)
    }

    /// Run one bounded source step on publication or the next native poll.
    /// Return false to retire the source. The callback runs outside PipeWire
    /// callbacks and must never wait on the owner loop.
    pub fn observe(
        self: &Arc<Self>,
        remote: String,
        sample_byte_limit: usize,
        step: impl FnMut(&PipeWireWorker) -> bool + Send + 'static,
    ) -> Result<ObservationSource, String> {
        let changed = Arc::new(AtomicBool::new(true));
        let cancel = Arc::new(AtomicBool::new(false));
        let published = Arc::clone(&changed);
        let (worker, inputs) = PipeWireWorker::new_connection(
            Arc::new(move || published.store(true, Ordering::Release)),
            remote,
            sample_byte_limit,
        )?;
        let source = Source {
            worker,
            step: Box::new(step),
            changed,
            cancel: Arc::clone(&cancel),
            next_check: Instant::now(),
        };
        let retired = self.enqueue(inputs, Some(source))?;
        Ok(ObservationSource {
            owner: Arc::clone(self),
            cancel,
            retired,
        })
    }

    fn enqueue(
        &self,
        inputs: ConnectionInputs,
        source: Option<Source>,
    ) -> Result<Receiver<()>, String> {
        let (done, retired) = mpsc::sync_channel(1);
        self.open
            .as_ref()
            .ok_or("Observation loop stopped")?
            .try_send(Open {
                inputs,
                source,
                retired: done,
            })
            .map_err(|error| match error {
                TrySendError::Full(_) => "Observation loop admission queue is full",
                TrySendError::Disconnected(_) => "Observation loop stopped",
            })?;
        self.wake();
        Ok(retired)
    }

    fn wake(&self) {
        // A full eventfd already has a wakeup pending.
        let _ = io::write(&*self.wake, &1_u64.to_ne_bytes());
    }
}

impl Drop for ObservationSource {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.owner.wake();
        let _ = self.retired.recv();
    }
}

impl Drop for ObservationLoop {
    fn drop(&mut self) {
        self.open.take();
        self.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(pending: Receiver<Open>, wake: Arc<OwnedFd>, ready: SyncSender<Result<(), String>>) {
    let setup = MainLoopRc::new(None)
        .map_err(display_error)
        .and_then(|main_loop| observation_context(&main_loop).map(|context| (main_loop, context)));
    let (main_loop, context) = match setup {
        Ok(setup) => setup,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let loop_ = main_loop.loop_();
    let _inbox = loop_.add_io(wake, IoFlags::IN, |wake| {
        let _ = io::read(&**wake, &mut [0_u8; 8]);
    });
    if ready.send(Ok(())).is_err() {
        return;
    }
    let mut active = Vec::<Active<'_>>::new();
    let mut stopping = false;
    loop {
        let result = loop_.iterate(Timeout::Infinite);
        if result < 0 && result != -libc::EINTR {
            let error = format!(
                "PipeWire observation loop failed: {}",
                std::io::Error::from_raw_os_error(-result)
            );
            for active in &mut active {
                (active.connection.fail)(error.clone());
                if let Some(source) = &mut active.source {
                    (source.step)(&source.worker);
                }
            }
            for Open {
                inputs,
                mut source,
                retired: _done,
            } in pending.try_iter()
            {
                publish_connection_status(
                    &inputs.latest,
                    &inputs.notifier,
                    inputs.generation,
                    ConnectionStatus::Disconnected,
                    Some(error.clone()),
                );
                if let Some(source) = &mut source {
                    (source.step)(&source.worker);
                }
            }
            break;
        }
        for _ in 0..OPEN_CAPACITY {
            let Open {
                inputs,
                mut source,
                retired,
            } = match pending.try_recv() {
                Ok(open) => open,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    stopping = true;
                    break;
                }
            };
            if source
                .as_ref()
                .is_some_and(|source| source.cancel.load(Ordering::Acquire))
            {
                continue;
            }
            let latest = inputs.latest.clone();
            let notify = Arc::clone(&inputs.notifier);
            let generation = inputs.generation;
            match attach_connection(&main_loop, &context, inputs, None) {
                Ok(connection) => active.push(Active {
                    connection,
                    source,
                    _retired: retired,
                }),
                Err(error) => {
                    publish_connection_status(
                        &latest,
                        &notify,
                        generation,
                        ConnectionStatus::Disconnected,
                        Some(error),
                    );
                    if let Some(source) = &mut source {
                        (source.step)(&source.worker);
                    }
                }
            }
        }
        let now = Instant::now();
        active.retain_mut(|active| {
            let connection = &active.connection;
            if connection.finished.get() {
                if let Some(source) = &mut active.source
                    && !source.cancel.load(Ordering::Acquire)
                {
                    (source.step)(&source.worker);
                }
                return false;
            }
            if stopping {
                connection.stop.set(true);
            }
            if let Some(source) = &mut active.source {
                let changed = source.changed.swap(false, Ordering::AcqRel);
                let done = source.cancel.load(Ordering::Acquire)
                    || ((changed || now >= source.next_check) && !(source.step)(&source.worker));
                if done {
                    connection.stop.set(true);
                    active.source = None;
                } else if changed || now >= source.next_check {
                    source.next_check = now + REQUEST_POLL_INTERVAL;
                }
            }
            true
        });
        if stopping && active.is_empty() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    #[ignore = "requires the private daemon from scripts/test-native-registry.sh"]
    fn shared_sources_retire_without_stopping_registry_peers() {
        let remote = std::env::var("PIPEWIREAO_GUI_REGISTRY_TEST_REMOTE").unwrap();
        let owner = ObservationLoop::start().unwrap();
        let (changed, notices) = mpsc::sync_channel(1);
        let registry = owner
            .connect(
                remote.clone(),
                Arc::new(move || {
                    let _ = changed.try_send(());
                }),
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let registered = loop {
            let graph = registry.snapshot();
            if graph.connection_status == ConnectionStatus::Connected && graph.core_cookie.is_some()
            {
                break graph;
            }
            notices
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        };

        for retire_in_step in [true, false] {
            let (connected, status) = mpsc::sync_channel(1);
            let source = owner
                .observe(
                    remote.clone(),
                    sample_observation::MAX_SAMPLE_BYTE_COUNT,
                    move |worker| {
                        let graph = worker.snapshot();
                        if graph.connection_status == ConnectionStatus::Connected
                            && graph.nodes.iter().any(|node| node.name == "gui-test-node")
                        {
                            let _ = connected.try_send((graph.generation, graph.core_cookie));
                            return !retire_in_step;
                        }
                        true
                    },
                )
                .unwrap();
            let (source_generation, cookie) = status.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_ne!(source_generation, registered.generation);
            assert_eq!(cookie, registered.core_cookie);
            if retire_in_step {
                assert_eq!(
                    source.retired.recv_timeout(Duration::from_secs(3)),
                    Err(mpsc::RecvTimeoutError::Disconnected)
                );
            }
            let (retired, retirement) = mpsc::channel();
            let release = thread::spawn(move || {
                drop(source);
                retired.send(()).unwrap();
            });
            retirement.recv_timeout(Duration::from_secs(3)).unwrap();
            release.join().unwrap();
            let current = registry.snapshot();
            assert_eq!(current.generation, registered.generation);
            assert_eq!(current.connection_status, ConnectionStatus::Connected);
        }
    }
}
