//! TCP/HTTP/WebSocket host for the shared binary protocol service.

use crate::service::{Endpoint, Service, ServiceConfig};
use axum::{
    Router,
    body::Body,
    extract::{FromRequestParts, Request, State, WebSocketUpgrade},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::any,
};
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use std::{
    fs::File,
    io::{self, IoSlice, Read},
    net::{SocketAddr, TcpListener},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    thread,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_io_timeout::TimeoutStream;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
#[cfg(test)]
use {
    super::wire::{self, id, long},
    crate::service::{POLL, PROTOCOL, check_invalidation},
    crate::transport::Transport,
    crate::{
        observation::SharedObservations,
        pipewire_worker::{PipeWireWorker, SampleInvalidation},
    },
    pipewire::spa::{self, pod::Value},
    pipewireao_gui::{
        bridge_protocol::{self, Kind},
        client::{ConnectionGeneration, NodeIdentity, ObservationKind},
    },
    std::{
        io::{Cursor, Write},
        net::TcpStream,
        time::Instant,
    },
    tungstenite::{Message, WebSocket, handshake::server::Request as WsRequest},
};
const STALL: Duration = Duration::from_secs(2);
const MAX_CONNECTIONS: usize = 128;
const MAX_SAMPLE_CONNECTIONS: usize = 64;

/// Validated HTTP/WebSocket configuration and native service options.
#[derive(Clone)]
pub struct Config {
    /// Listener address; non-loopback binding requires explicit opt-in.
    pub listen: SocketAddr,
    /// Permit plain HTTP on a non-loopback address.
    pub allow_insecure_network: bool,
    /// Expected authentication token, or explicit unauthenticated operation.
    pub token: Option<String>,
    /// Allowed browser origin; defaults to the bound listener.
    pub origin: Option<String>,
    /// Optional browser asset directory, canonicalized before serving.
    pub assets: Option<PathBuf>,
    /// Native protocol service options.
    pub service: ServiceConfig,
}

/// File-based web host options. Authentication must be selected explicitly.
#[derive(Clone, Debug)]
pub struct Options {
    /// Listener address; non-loopback binding requires explicit opt-in.
    pub listen: SocketAddr,
    /// Permit plain HTTP on a non-loopback address.
    pub allow_insecure_network: bool,
    /// Selected native PipeWire remote.
    pub remote: String,
    /// Owner-only file containing a 64-character hexadecimal token.
    pub token_file: Option<PathBuf>,
    /// Explicitly disable token authentication.
    pub no_auth: bool,
    /// Allowed browser origin; defaults to the bound listener.
    pub origin: Option<String>,
    /// Optional browser asset directory, canonicalized before serving.
    pub assets: Option<PathBuf>,
    /// Optional operator-view configuration file.
    pub view_config: Option<PathBuf>,
    /// Enable RTC operations after verification and operator intent.
    pub allow_rtc_controls: bool,
    /// Enable direct engineering access after individual operator opt-in.
    pub allow_engineering_controls: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:8080".parse().unwrap(),
            allow_insecure_network: false,
            remote: std::env::var("PIPEWIREAO_REMOTE").unwrap_or_else(|_| "pipewire-ao-0".into()),
            token_file: None,
            no_auth: false,
            origin: None,
            assets: None,
            view_config: None,
            allow_rtc_controls: false,
            allow_engineering_controls: false,
        }
    }
}
impl Config {
    /// Load files and enforce the same policy for all web-module hosts.
    pub fn from_options(options: Options) -> Result<Self, String> {
        let Options {
            listen,
            allow_insecure_network,
            remote,
            token_file,
            no_auth,
            origin,
            assets,
            view_config,
            allow_rtc_controls,
            allow_engineering_controls,
        } = options;
        let token = if no_auth {
            if token_file.is_some() {
                return Err("--no-auth and --token-file are mutually exclusive".into());
            }
            None
        } else {
            let path = token_file.ok_or("--token-file or --no-auth is required")?;
            let mut file = File::open(path).map_err(|e| format!("cannot open token file: {e}"))?;
            let metadata = file.metadata().map_err(|e| e.to_string())?;
            if !metadata.is_file() || metadata.permissions().mode() & 0o077 != 0 {
                return Err("token file must be a regular file readable only by its owner".into());
            }
            let mut bytes = Vec::new();
            (&mut file)
                .take(128)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            let token = std::str::from_utf8(&bytes)
                .map_err(|_| "invalid token file")?
                .trim();
            if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("token file must contain 64 hexadecimal characters".into());
            }
            Some(token.to_owned())
        };
        let mut service = ServiceConfig {
            remote,
            allow_rtc_controls,
            allow_engineering_controls,
            ..ServiceConfig::default()
        };
        if let Some(path) = view_config {
            service.load_views(&path)?;
        }
        service.validate()?;
        let mut config = Self {
            listen,
            allow_insecure_network,
            token,
            origin,
            assets,
            service,
        };
        config.validate()?;
        Ok(config)
    }
    /// Compatibility adapter for the existing executable-option fixtures.
    #[cfg(test)]
    pub fn parse(args: impl Iterator<Item = String>) -> Result<Option<Self>, String> {
        let mut options = Options::default();
        let mut args = args;
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--help" | "-h" => {
                    println!("{}", crate::module_args::HELP);
                    return Ok(None);
                }
                "--no-auth" => options.no_auth = true,
                "--allow-rtc-controls" => options.allow_rtc_controls = true,
                "--allow-insecure-network" => options.allow_insecure_network = true,
                _ => {
                    let value = args
                        .next()
                        .ok_or_else(|| format!("missing value for {arg}"))?;
                    match arg.as_str() {
                        "--listen" => {
                            options.listen = value.parse().map_err(|_| "invalid listen address")?
                        }
                        "--remote" => options.remote = value,
                        "--token-file" => options.token_file = Some(value.into()),
                        "--origin" => options.origin = Some(value),
                        "--assets" => options.assets = Some(value.into()),
                        "--view-config" => options.view_config = Some(value.into()),
                        _ => return Err(format!("unknown argument {arg}")),
                    }
                }
            }
        }
        Self::from_options(options).map(Some)
    }
    fn validate(&mut self) -> Result<(), String> {
        if !self.listen.ip().is_loopback() && !self.allow_insecure_network {
            return Err("network listen address requires explicit plain HTTP opt-in".into());
        }
        if let Some(origin) = &self.origin {
            authority(origin)?;
        }
        if let Some(token) = &self.token
            && (token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            return Err("token must contain 64 hexadecimal characters".into());
        }
        if let Some(path) = &mut self.assets {
            *path = path
                .canonicalize()
                .map_err(|error| format!("invalid assets directory: {error}"))?;
            if !path.is_dir() {
                return Err("assets path is not a directory".into());
            }
        }
        Ok(())
    }
}

fn authority(origin: &str) -> Result<String, String> {
    let uri = origin
        .parse::<tungstenite::http::Uri>()
        .map_err(|_| "invalid browser origin")?;
    if !matches!(uri.scheme_str(), Some("http" | "https"))
        || uri.path() != "/"
        || uri.query().is_some()
    {
        return Err("origin must be an http(s) scheme and authority only".into());
    }
    uri.authority()
        .map(|a| a.as_str().to_owned())
        .ok_or_else(|| "origin has no authority".into())
}

struct Permit(Arc<AtomicUsize>);
impl Permit {
    fn reserve(count: &Arc<AtomicUsize>, limit: usize) -> Result<Self, String> {
        let mut current = count.load(Ordering::Acquire);
        loop {
            if current >= limit {
                return Err("connection budget exhausted".into());
            }
            match count.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(next) => current = next,
            }
        }
        Ok(Self(Arc::clone(count)))
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Owned async listener and client lifetime, usable by an executable or local module.
pub struct Bridge {
    address: SocketAddr,
    stop: CancellationToken,
    thread: Option<thread::JoinHandle<Result<(), String>>>,
}

impl Bridge {
    #[cfg(test)]
    /// Start from legacy arguments for root-package regression fixtures.
    pub fn start(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let config = Config::parse(args)?.ok_or("Help is only available from the executable")?;
        Self::configured(config)
    }

    /// Actual bound address, including the assigned port for port zero.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Join the server and consume its result. Call after receiving its exit notification.
    pub fn join(&mut self) -> Option<Result<(), String>> {
        Some(
            self.thread
                .take()?
                .join()
                .unwrap_or_else(|_| Err("Bridge listener panicked".into())),
        )
    }

    /// Bind synchronously; run bounded async connections on one owned runtime thread.
    /// Cancellation drains protocol sessions and joins native work before return.
    pub fn configured(config: Config) -> Result<Self, String> {
        Self::configured_with_exit(config, || {})
    }

    /// Start the server and notify the host when the runtime has shut down.
    pub fn configured_with_exit(
        mut config: Config,
        on_exit: impl FnOnce() + Send + 'static,
    ) -> Result<Self, String> {
        config.validate()?;
        let listener = TcpListener::bind(config.listen).map_err(|e| e.to_string())?;
        config.listen = listener.local_addr().map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        if config.origin.is_none() {
            config.origin = Some(format!("http://{}", config.listen));
        }
        let service = Service::start(config.service.clone())?;
        let address = config.listen;
        let stop = CancellationToken::new();
        let shutdown = stop.clone();
        // Construct before returning success so runtime resource failures reach the loader.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(8)
            .thread_name("pipewireao-web-job")
            .build()
            .map_err(|e| e.to_string())?;
        let thread = thread::Builder::new()
            .name("pipewireao-web".into())
            .spawn(move || {
                notify_on_exit(
                    move || runtime.block_on(run(listener, Arc::new(config), service, shutdown)),
                    on_exit,
                )
            })
            .map_err(|e| e.to_string())?;
        eprintln!(
            "pipewireao-bridge listening on http://{address}; async HTTP/WebSocket server, uncompressed"
        );
        Ok(Self {
            address,
            stop,
            thread: Some(thread),
        })
    }
}

fn notify_on_exit(
    run: impl FnOnce() -> Result<(), String>,
    on_exit: impl FnOnce(),
) -> Result<(), String> {
    // The closure owns the runtime, whose drop joins its blocking tasks before
    // either the return or panic path can notify the module.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
        .unwrap_or_else(|_| Err("Bridge listener panicked".into()));
    on_exit();
    result
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// A selected backend can join native workers when its final reference drops.
// Keep its admission lease until offloaded destruction finishes, including when
// HTTP handling is canceled or an upgrade never starts. At most one retirement
// job per admitted connection can therefore occupy the blocking queue.
struct RequestOwner<T: Send + 'static> {
    value: Option<T>,
    cleanup: Option<tokio::runtime::Handle>,
    permit: Arc<Permit>,
}
impl<T: Send + 'static> std::ops::Deref for RequestOwner<T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.value.as_ref().expect("live request owner")
    }
}
impl<T: Send + 'static> Drop for RequestOwner<T> {
    fn drop(&mut self) {
        if let Some(runtime) = &self.cleanup {
            let value = self.value.take();
            let permit = Arc::clone(&self.permit);
            // Runtime shutdown joins this job; no timed or background shutdown
            // is allowed before module unload.
            runtime.spawn_blocking(move || {
                drop(value);
                drop(permit);
            });
        }
    }
}

const HTTP_WRITE_TIMEOUT: Duration = Duration::from_millis(200);

struct HttpStream<S> {
    stream: Pin<Box<TimeoutStream<S>>>,
    upgraded: Arc<AtomicBool>,
}

impl<S: AsyncRead + AsyncWrite> HttpStream<S> {
    fn new(stream: S, upgraded: Arc<AtomicBool>) -> Self {
        let mut stream = TimeoutStream::new(stream);
        stream.set_write_timeout(Some(HTTP_WRITE_TIMEOUT));
        Self {
            stream: Box::pin(stream),
            upgraded,
        }
    }

    fn writer(&mut self) -> Pin<&mut TimeoutStream<S>> {
        // Hyper transfers the same IO object to Axum after a successful upgrade.
        // The WebSocket driver then bounds writes with its own send deadline.
        if self.stream.write_timeout().is_some() && self.upgraded.load(Ordering::Relaxed) {
            self.stream.as_mut().set_write_timeout_pinned(None);
        }
        self.stream.as_mut()
    }
}

impl<S: AsyncRead + AsyncWrite> AsyncRead for HttpStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.stream.as_mut().poll_read(cx, buf)
    }
}

impl<S: AsyncRead + AsyncWrite> AsyncWrite for HttpStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.writer().poll_write(cx, buf)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.writer().poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.writer().poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.writer().poll_shutdown(cx)
    }
}

struct WebState {
    config: Arc<Config>,
    service: Arc<Service>,
    stop: CancellationToken,
    sessions: TaskTracker,
    samples: Arc<AtomicUsize>,
}

async fn run(
    listener: TcpListener,
    config: Arc<Config>,
    service: Arc<Service>,
    stop: CancellationToken,
) -> Result<(), String> {
    let listener = tokio::net::TcpListener::from_std(listener).map_err(|e| e.to_string())?;
    let sessions = TaskTracker::new();
    let state = Arc::new(WebState {
        config,
        service,
        stop: stop.clone(),
        sessions: sessions.clone(),
        samples: Arc::new(AtomicUsize::new(0)),
    });
    let router = Router::new()
        .fallback(any(request))
        .layer(axum::middleware::map_response(close_http))
        .with_state(state);
    let count = Arc::new(AtomicUsize::new(0));
    let mut connections = tokio::task::JoinSet::new();
    let result = loop {
        tokio::select! {
            biased;
            _ = stop.cancelled() => break Ok(()),
            completed = connections.join_next(), if !connections.is_empty() => {
                if let Some(Err(error)) = completed { break Err(format!("HTTP task failed: {error}")); }
            }
            accepted = listener.accept() => {
                let (socket, _) = match accepted {
                    Ok(value) => value,
                    Err(error) => break Err(error.to_string()),
                };
                let Ok(permit) = Permit::reserve(&count, MAX_CONNECTIONS) else { continue; };
                let _ = socket.set_nodelay(true);
                let router = router.clone();
                let shutdown = stop.clone();
                connections.spawn(async move {
                    let upgraded = Arc::new(AtomicBool::new(false));
                    let socket = HttpStream::new(socket, Arc::clone(&upgraded));
                    let router = router
                        .layer(axum::Extension(Arc::new(permit)))
                        .layer(axum::Extension(upgraded));
                    let mut builder = hyper::server::conn::http1::Builder::new();
                    builder.keep_alive(true).max_headers(32).max_buf_size(8192)
                        .timer(TokioTimer::new()).header_read_timeout(STALL);
                    let connection = builder.serve_connection(TokioIo::new(socket), TowerToHyperService::new(router)).with_upgrades();
                    tokio::pin!(connection);
                    // Dropping the HTTP connection retires partial headers and asset
                    // bodies. Upgraded sessions are tracked and drained separately.
                    tokio::select! { _ = shutdown.cancelled() => {}, _ = &mut connection => {} }
                });
            }
        }
    };
    stop.cancel();
    drop(listener);
    while connections.join_next().await.is_some() {}
    sessions.close();
    sessions.wait().await;
    // All accepted upgrades have drained. Runtime Drop also joins every
    // offloaded destructor and filesystem job before the module can unload.
    result
}

async fn close_http(mut response: Response) -> Response {
    // Preserve a single ordinary request per connection while leaving the
    // WebSocket Upgrade header intact (including strict existing clients).
    if response.status() != StatusCode::SWITCHING_PROTOCOLS {
        response
            .headers_mut()
            .insert("Connection", "close".parse().unwrap());
    }
    response
}

pub(super) fn response(
    status: StatusCode,
    mime: &'static str,
    bytes: impl Into<Body>,
    cache: &'static str,
) -> Response {
    let mut response = (status, bytes.into()).into_response();
    response
        .headers_mut()
        .insert("Content-Type", mime.parse().unwrap());
    response
        .headers_mut()
        .insert("Cache-Control", cache.parse().unwrap());
    response
        .headers_mut()
        .insert("X-Content-Type-Options", "nosniff".parse().unwrap());
    response
        .headers_mut()
        .insert("Connection", "close".parse().unwrap());
    response
}
pub(super) fn status(status: StatusCode) -> Response {
    response(status, "text/plain", Body::empty(), "no-store")
}

fn websocket_endpoint(path: &str, headers: &HeaderMap) -> Option<Endpoint> {
    let full_observation = || offered(headers, pipewireao_gui::engineering::FULL_PROTOCOL);
    Some(match path {
        "/sessions" => Endpoint::Sessions,
        "/management" => Endpoint::Management,
        "/rtc" => Endpoint::Rtc {
            full: offered(headers, pipewireao_gui::rtc_bridge::FULL_PROTOCOL),
        },
        "/samples" => Endpoint::Samples {
            full: full_observation(),
        },
        "/events" => Endpoint::Events {
            full: full_observation(),
        },
        _ => return None,
    })
}

async fn request(State(state): State<Arc<WebState>>, request: Request) -> Response {
    if request.method() != Method::GET {
        return status(StatusCode::METHOD_NOT_ALLOWED);
    }
    let uri = request
        .uri()
        .path_and_query()
        .map(|s| s.as_str())
        .unwrap_or("/");
    let Ok((path, attachment)) = pipewireao_gui::session_bridge::split_endpoint(uri) else {
        return status(StatusCode::BAD_REQUEST);
    };
    let endpoint = websocket_endpoint(path, request.headers());
    let authenticated = match endpoint {
        Some(endpoint) => authorized_protocol(&request, &state.config, endpoint.protocol()),
        None => authorized_headers(request.headers(), &state.config),
    };
    let Some(permit) = request.extensions().get::<Arc<Permit>>().cloned() else {
        return status(StatusCode::INTERNAL_SERVER_ERROR);
    };
    let mut service = RequestOwner {
        value: Some(Arc::clone(&state.service)),
        cleanup: None,
        permit,
    };
    if let Some(attachment) = attachment {
        if !authenticated {
            return status(StatusCode::FORBIDDEN);
        }
        let attachment = attachment.to_owned();
        let source = Arc::clone(&service);
        let cleanup = tokio::runtime::Handle::current();
        let permit = Arc::clone(&service.permit);
        let selected = tokio::task::spawn_blocking(move || {
            source.select(&attachment).map(|value| RequestOwner {
                value: Some(value),
                cleanup: Some(cleanup),
                permit,
            })
        })
        .await;
        service = match selected {
            Ok(Ok(owner)) => owner,
            _ => return status(StatusCode::BAD_REQUEST),
        };
    }
    if path == "/rtc"
        && !service.supports(Endpoint::Rtc { full: false })
        && !service.supports(Endpoint::Rtc { full: true })
    {
        return status(StatusCode::NOT_FOUND);
    }
    let Some(endpoint) = endpoint else {
        if matches!(path, "/backend-capabilities" | "/instrument-definition") {
            if !authenticated {
                return status(StatusCode::FORBIDDEN);
            }
            let bytes = if path == "/backend-capabilities" {
                serde_json::to_vec(&serde_json::json!({
                    "full_observation": true,
                    "rtc_controls": service.backend.config.allow_rtc_controls,
                    "engineering_controls": service.backend.config.allow_engineering_controls,
                    // Earlier browser builds use this field for wire protocol selection.
                    "native_parity": true,
                }))
            } else {
                let Some(instrument) = service.backend.instrument.as_ref() else {
                    return status(StatusCode::NOT_FOUND);
                };
                serde_json::to_vec(&instrument.snapshot())
            };
            return match bytes {
                Ok(bytes) => response(StatusCode::OK, "application/json", bytes, "no-store"),
                Err(_) => status(StatusCode::INTERNAL_SERVER_ERROR),
            };
        }
        return crate::assets::response(
            path,
            state.config.assets.as_deref(),
            service.backend.config.view_config.as_deref(),
            &service.backend.config.view_colormaps,
            authenticated,
        )
        .await;
    };
    if !service.supports(endpoint) || !authenticated {
        return status(StatusCode::FORBIDDEN);
    }
    let sample_permit = if path == "/samples" {
        match Permit::reserve(&state.samples, MAX_SAMPLE_CONNECTIONS) {
            Ok(permit) => Some(permit),
            Err(_) => return status(StatusCode::SERVICE_UNAVAILABLE),
        }
    } else {
        None
    };
    // The request extension keeps total connection admission occupied after upgrade.
    let permit = request.extensions().get::<Arc<Permit>>().cloned();
    let Some(upgraded) = request.extensions().get::<Arc<AtomicBool>>().cloned() else {
        return status(StatusCode::INTERNAL_SERVER_ERROR);
    };
    let (mut parts, _) = request.into_parts();
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade,
        Err(rejection) => return rejection.into_response(),
    };
    // Register before handing the upgrade to Axum so shutdown also waits for
    // accepted upgrades whose callback has not started running yet.
    let tracked = state.sessions.token();
    let stop = state.stop.clone();
    upgrade
        .read_buffer_size(4096)
        .write_buffer_size(0)
        .max_write_buffer_size(endpoint.max_response() + 1024)
        .max_message_size(endpoint.max_request())
        .max_frame_size(endpoint.max_request())
        .protocols([endpoint.protocol()])
        .on_upgrade(move |socket| async move {
            upgraded.store(true, Ordering::Relaxed);
            let _tracked = tracked;
            let (_permit, _sample_permit) = (permit, sample_permit);
            if let Err(error) =
                crate::async_service::serve(endpoint, Arc::clone(&service), socket, stop).await
            {
                eprintln!("bridge {endpoint:?} connection closed: {error}");
            }
        })
}

fn offered(headers: &HeaderMap, protocol: &str) -> bool {
    headers
        .get_all("Sec-WebSocket-Protocol")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|value| value.split(',').map(str::trim))
        .any(|value| value == protocol)
}
fn host_allowed(headers: &HeaderMap, config: &Config) -> bool {
    let Some(origin) = &config.origin else {
        return false;
    };
    let Ok(host) = authority(origin) else {
        return false;
    };
    headers.get_all("Host").iter().count() == 1
        && headers.get("Host").and_then(|h| h.to_str().ok()) == Some(host.as_str())
        && headers.get_all("Origin").iter().count() <= 1
        && headers
            .get("Origin")
            .is_none_or(|h| h.to_str().ok() == Some(origin.as_str()))
}
fn authorized_headers(headers: &HeaderMap, config: &Config) -> bool {
    if !host_allowed(headers, config) {
        return false;
    }
    let Some(token) = &config.token else {
        return true;
    };
    let expected = format!("Bearer {token}");
    headers.get_all("Authorization").iter().count() == 1
        && headers
            .get("Authorization")
            .is_some_and(|v| constant_token(v.as_bytes(), expected.as_bytes()))
}
fn constant_token(value: &[u8], expected: &[u8]) -> bool {
    value.len() == expected.len()
        && value
            .iter()
            .zip(expected)
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

#[cfg(test)]
fn authorized_config(bytes: &[u8], config: &Config) -> bool {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut request = httparse::Request::new(&mut headers);
    if !matches!(request.parse(bytes), Ok(httparse::Status::Complete(_))) {
        return false;
    }
    let one = |name: &str| -> Option<&[u8]> {
        let mut matches = request
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(name));
        let value = matches.next()?.value;
        matches.next().is_none().then_some(value)
    };
    let Some(origin) = &config.origin else {
        return false;
    };
    let Ok(host) = authority(origin) else {
        return false;
    };
    if one("Host") != Some(host.as_bytes()) {
        return false;
    }
    if request
        .headers
        .iter()
        .any(|h| h.name.eq_ignore_ascii_case("Origin"))
        && one("Origin") != Some(origin.as_bytes())
    {
        return false;
    }
    let Some(token) = &config.token else {
        return true;
    };
    let expected = format!("Bearer {token}");
    one("Authorization").is_some_and(|v| {
        v.len() == expected.len()
            && v.iter()
                .zip(expected.as_bytes())
                .fold(0u8, |diff, (a, b)| diff | (a ^ b))
                == 0
    })
}

#[cfg(test)]
fn authorized(request: &WsRequest, config: &Config) -> bool {
    authorized_protocol(request, config, PROTOCOL)
}

fn authorized_protocol<B>(
    request: &axum::http::Request<B>,
    config: &Config,
    protocol: &str,
) -> bool {
    if !host_allowed(request.headers(), config) || !offered(request.headers(), protocol) {
        return false;
    }
    let Some(token) = &config.token else {
        return true;
    };
    let expected = format!("token.{token}");
    request
        .headers()
        .get_all("Sec-WebSocket-Protocol")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|value| value.split(',').map(str::trim))
        .any(|value| constant_token(value.as_bytes(), expected.as_bytes()))
}

// Compatibility exports for the native observation owner and regression fixtures.
#[cfg(test)]
use crate::service::{Window, connection, connection_for, handle, registry, sample, send_sample};

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
