// Isolated Wayland decoration probe; MIT. Client dispatch patterns adapted from
// smithay-client-toolkit 0.19.2 examples/simple_window.rs (original license copied to ../LICENSE.txt).
// Uses a socket pair and published wayland-server; never connects to a desktop compositor.
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_output, delegate_registry, delegate_shm, delegate_subcompositor,
    output::{OutputHandler, OutputState},
    reexports::csd_frame::{DecorationsFrame, WindowState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{xdg::fallback_frame::FallbackFrame, WaylandSurface},
    shm::{Shm, ShmHandler},
    subcompositor::SubcompositorState,
};
use std::{
    collections::HashMap,
    fs::File,
    num::NonZeroU32,
    os::unix::{fs::FileExt, net::UnixStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_output, wl_surface},
    Connection, QueueHandle,
};
use wayland_server::{
    protocol::{
        wl_buffer as buffer, wl_compositor as sc, wl_region as region, wl_shm as shm,
        wl_shm_pool as pool, wl_subcompositor as ss, wl_subsurface as sub, wl_surface as surf,
    },
    Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New, Resource,
};

struct ClientState {
    registry: RegistryState,
    output: OutputState,
    shm: Shm,
}
impl ProvidesRegistryState for ClientState {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState,];
}
impl ShmHandler for ClientState {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}
impl OutputHandler for ClientState {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}
impl CompositorHandler for ClientState {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: i32,
    ) {
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}
delegate_compositor!(ClientState);
delegate_output!(ClientState);
delegate_registry!(ClientState);
delegate_shm!(ClientState);
delegate_subcompositor!(ClientState);
struct Parent(wl_surface::WlSurface);
impl WaylandSurface for Parent {
    fn wl_surface(&self) -> &wl_surface::WlSurface {
        &self.0
    }
}

struct PoolData {
    file: File,
    len: AtomicUsize,
    destroyed: AtomicBool,
}
struct BufferData {
    pool: Arc<PoolData>,
    offset: u64,
    len: usize,
    round: usize,
    bytes: Mutex<Option<Vec<u8>>>,
    released: AtomicBool,
}
impl BufferData {
    fn read(&self) -> Vec<u8> {
        let mut bytes = vec![0; self.len];
        self.pool
            .file
            .read_exact_at(&mut bytes, self.offset)
            .expect("retained buffer backing must remain readable");
        bytes
    }
}
#[derive(Default, Debug)]
struct Counts {
    pools: usize,
    pool_bytes: usize,
    largest_pool_bytes: usize,
    resizes: usize,
    resize_after_attach: usize,
    buffers: usize,
    destroyed_buffers: usize,
    destroyed_pools: usize,
    released: usize,
    checks: usize,
    checks_after_pool_destroy: usize,
    peak_buffers: usize,
}
#[derive(Default)]
struct ServerState {
    counts: Counts,
    round: usize,
    surfaces: HashMap<u32, Option<buffer::WlBuffer>>,
    buffers: HashMap<u32, buffer::WlBuffer>,
}
impl ServerState {
    fn check(&mut self, release_all: bool) {
        self.round += 1;
        for resource in self.buffers.values() {
            let data = resource.data::<Arc<BufferData>>().unwrap();
            if !data.released.load(Ordering::Relaxed) {
                if let Some(snapshot) = data.bytes.lock().unwrap().as_ref() {
                    assert_eq!(
                        &data.read(),
                        snapshot,
                        "unreleased contents changed for buffer {}",
                        resource.id().protocol_id()
                    );
                    self.counts.checks += 1;
                    if data.pool.destroyed.load(Ordering::Relaxed) {
                        self.counts.checks_after_pool_destroy += 1;
                    }
                    if release_all || self.round >= data.round + 3 {
                        resource.release();
                        data.released.store(true, Ordering::Relaxed);
                        self.counts.released += 1;
                    }
                }
            }
        }
        self.counts.peak_buffers = self.counts.peak_buffers.max(self.buffers.len());
    }
}
macro_rules! global {
    ($interface:ty) => {
        impl GlobalDispatch<$interface, ()> for ServerState {
            fn bind(
                _: &mut Self,
                _: &DisplayHandle,
                _: &Client,
                resource: New<$interface>,
                _: &(),
                init: &mut DataInit<'_, Self>,
            ) {
                init.init(resource, ());
            }
        }
    };
}
global!(sc::WlCompositor);
global!(ss::WlSubcompositor);
impl GlobalDispatch<shm::WlShm, ()> for ServerState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        r: New<shm::WlShm>,
        _: &(),
        i: &mut DataInit<'_, Self>,
    ) {
        let r = i.init(r, ());
        r.format(shm::Format::Argb8888);
        r.format(shm::Format::Xrgb8888);
    }
}
impl Dispatch<sc::WlCompositor, ()> for ServerState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &sc::WlCompositor,
        req: sc::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match req {
            sc::Request::CreateSurface { id } => {
                let s = init.init(id, ());
                state.surfaces.insert(s.id().protocol_id(), None);
            }
            sc::Request::CreateRegion { id } => {
                init.init(id, ());
            }
            _ => panic!("unexpected compositor request"),
        }
    }
}
impl Dispatch<ss::WlSubcompositor, ()> for ServerState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ss::WlSubcompositor,
        req: ss::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match req {
            ss::Request::GetSubsurface { id, .. } => {
                init.init(id, ());
            }
            ss::Request::Destroy => {}
            _ => panic!("unexpected subcompositor request"),
        }
    }
}
impl Dispatch<sub::WlSubsurface, ()> for ServerState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &sub::WlSubsurface,
        _: sub::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}
impl Dispatch<region::WlRegion, ()> for ServerState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &region::WlRegion,
        _: region::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}
impl Dispatch<surf::WlSurface, ()> for ServerState {
    fn request(
        state: &mut Self,
        _: &Client,
        r: &surf::WlSurface,
        req: surf::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match req {
            surf::Request::Attach { buffer, .. } => {
                state.surfaces.insert(r.id().protocol_id(), buffer);
            }
            surf::Request::Commit => {
                if let Some(Some(b)) = state.surfaces.get(&r.id().protocol_id()) {
                    let data = b.data::<Arc<BufferData>>().unwrap();
                    let mut snap = data.bytes.lock().unwrap();
                    if snap.is_none() {
                        let bytes = data.read();
                        let shade = if data.round % 2 == 0 { 0x3A } else { 0x24 };
                        assert_eq!(
                            &bytes[..4],
                            &[shade, shade, shade, 0xFF],
                            "unexpected decoration pixel contents"
                        );
                        *snap = Some(bytes);
                    }
                }
            }
            surf::Request::Destroy => {
                state.surfaces.remove(&r.id().protocol_id());
            }
            surf::Request::Damage { .. }
            | surf::Request::DamageBuffer { .. }
            | surf::Request::SetBufferScale { .. }
            | surf::Request::SetOpaqueRegion { .. }
            | surf::Request::SetInputRegion { .. } => {}
            _ => panic!("unexpected surface request"),
        }
    }
}
impl Dispatch<shm::WlShm, ()> for ServerState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &shm::WlShm,
        req: shm::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match req {
            shm::Request::CreatePool { id, fd, size } => {
                assert!(size > 0);
                state.counts.pools += 1;
                state.counts.pool_bytes += size as usize;
                state.counts.largest_pool_bytes =
                    state.counts.largest_pool_bytes.max(size as usize);
                init.init(
                    id,
                    Arc::new(PoolData {
                        file: File::from(fd),
                        len: AtomicUsize::new(size as usize),
                        destroyed: AtomicBool::new(false),
                    }),
                );
            }
            _ => panic!("unexpected shm request"),
        }
    }
}
impl Dispatch<pool::WlShmPool, Arc<PoolData>> for ServerState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &pool::WlShmPool,
        req: pool::Request,
        data: &Arc<PoolData>,
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match req {
            pool::Request::CreateBuffer {
                id,
                offset,
                width,
                height,
                stride,
                ..
            } => {
                assert!(offset >= 0 && width > 0 && height > 0 && stride >= width * 4);
                let len = (height as usize).checked_mul(stride as usize).unwrap();
                assert!((offset as usize) + len <= data.len.load(Ordering::Relaxed));
                let b = init.init(
                    id,
                    Arc::new(BufferData {
                        pool: data.clone(),
                        offset: offset as u64,
                        len,
                        round: state.round,
                        bytes: Mutex::new(None),
                        released: AtomicBool::new(false),
                    }),
                );
                state.buffers.insert(b.id().protocol_id(), b);
                state.counts.buffers += 1;
            }
            pool::Request::Resize { size } => {
                assert!(size as usize >= data.len.load(Ordering::Relaxed));
                let previous = data.len.swap(size as usize, Ordering::Relaxed);
                state.counts.pool_bytes += size as usize - previous;
                state.counts.largest_pool_bytes =
                    state.counts.largest_pool_bytes.max(size as usize);
                state.counts.resizes += 1;
                if state.buffers.values().any(|b| {
                    let d = b.data::<Arc<BufferData>>().unwrap();
                    Arc::ptr_eq(&d.pool, data) && d.bytes.lock().unwrap().is_some()
                }) {
                    state.counts.resize_after_attach += 1;
                }
            }
            pool::Request::Destroy => {
                data.destroyed.store(true, Ordering::Relaxed);
                state.counts.destroyed_pools += 1;
            }
            _ => panic!("unexpected pool request"),
        }
    }
}
impl Dispatch<buffer::WlBuffer, Arc<BufferData>> for ServerState {
    fn request(
        state: &mut Self,
        _: &Client,
        r: &buffer::WlBuffer,
        _: buffer::Request,
        data: &Arc<BufferData>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        assert!(
            data.released.load(Ordering::Relaxed),
            "buffer destroyed before delayed release"
        );
        state.buffers.remove(&r.id().protocol_id());
        state.counts.destroyed_buffers += 1;
    }
}
enum Command {
    Check(bool, mpsc::Sender<()>),
    Finish(mpsc::Sender<Counts>),
}
fn main() {
    let mut fixed_size = false;
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--expect-no-resize" => {}
            "--fixed-size" => fixed_size = true,
            _ => panic!("unknown probe argument: {argument}"),
        }
    }
    let (client_socket, server_socket) = UnixStream::pair().unwrap();
    let (tx, rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut display = Display::<ServerState>::new().unwrap();
        let mut handle = display.handle();
        handle.create_global::<ServerState, sc::WlCompositor, _>(4, ());
        handle.create_global::<ServerState, ss::WlSubcompositor, _>(1, ());
        handle.create_global::<ServerState, shm::WlShm, _>(1, ());
        handle.insert_client(server_socket, Arc::new(())).unwrap();
        let mut state = ServerState::default();
        loop {
            display.dispatch_clients(&mut state).unwrap();
            match rx.try_recv() {
                Ok(Command::Check(all, reply)) => {
                    state.check(all);
                    display.flush_clients().unwrap();
                    reply.send(()).unwrap();
                }
                Ok(Command::Finish(reply)) => {
                    reply.send(state.counts).unwrap();
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(_) => panic!("client ended without report"),
            }
            display.flush_clients().unwrap();
            thread::sleep(Duration::from_micros(100));
        }
    });
    let conn = Connection::from_socket(client_socket).unwrap();
    let (globals, mut queue) = registry_queue_init::<ClientState>(&conn).unwrap();
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh).unwrap();
    let subcompositor = Arc::new(
        SubcompositorState::bind(compositor.wl_compositor().clone(), &globals, &qh).unwrap(),
    );
    let shm = Shm::bind(&globals, &qh).unwrap();
    let mut client = ClientState {
        registry: RegistryState::new(&globals),
        output: OutputState::new(&globals, &qh),
        shm,
    };
    let parent = Parent(compositor.create_surface(&qh));
    let mut frame = FallbackFrame::new(&parent, &client.shm, subcompositor, qh).unwrap();
    let sizes = [
        (802, 621, 1.0),
        (1387, 1141, 1.0),
        (320, 240, 1.25),
        (2001, 1501, 2.0),
        (801, 622, 1.5),
        (1, 1, 1.0),
    ];
    let mut times = Vec::new();
    for n in 0..36 {
        let (w, h, scale) = sizes[if fixed_size { 0 } else { n % sizes.len() }];
        frame.set_scaling_factor(scale);
        frame.resize(NonZeroU32::new(w).unwrap(), NonZeroU32::new(h).unwrap());
        frame.update_state(if n % 2 == 0 {
            WindowState::ACTIVATED
        } else {
            WindowState::empty()
        });
        let start = Instant::now();
        frame.draw();
        times.push(start.elapsed().as_nanos());
        parent.commit();
        queue.roundtrip(&mut client).unwrap();
        let (reply, wait) = mpsc::channel();
        tx.send(Command::Check(false, reply)).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        queue.roundtrip(&mut client).unwrap();
    }
    let (reply, wait) = mpsc::channel();
    tx.send(Command::Check(true, reply)).unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    queue.roundtrip(&mut client).unwrap();
    drop(frame);
    parent.0.destroy();
    queue.roundtrip(&mut client).unwrap();
    let (reply, wait) = mpsc::channel();
    tx.send(Command::Finish(reply)).unwrap();
    let counts = wait.recv_timeout(Duration::from_secs(5)).unwrap();
    server.join().unwrap();
    times.sort_unstable();
    println!(
        "draws=36 delay_rounds=3 metrics={counts:?} draw_ns_p50={} draw_ns_max={}",
        times[times.len() / 2],
        times.last().unwrap()
    );
    // Linux getrusage is process-wide: includes the local server and snapshot checking.
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    assert_eq!(
        unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) },
        0
    );
    let usage = unsafe { usage.assume_init() };
    println!(
        "process_maxrss_kib={} process_user_us={} process_system_us={}",
        usage.ru_maxrss,
        usage.ru_utime.tv_sec * 1_000_000 + usage.ru_utime.tv_usec,
        usage.ru_stime.tv_sec * 1_000_000 + usage.ru_stime.tv_usec
    );
    assert_eq!(counts.buffers, 180);
    assert_eq!(counts.released, counts.buffers);
    assert_eq!(counts.destroyed_buffers, counts.buffers);
    assert_eq!(counts.destroyed_pools, counts.pools);
    assert!(counts.checks >= counts.buffers);
    assert_eq!(counts.resizes, 0, "decoration pool must not resize");
    assert!(
        counts.checks_after_pool_destroy > 0,
        "must exercise buffer backing after old pool destruction"
    );
}
