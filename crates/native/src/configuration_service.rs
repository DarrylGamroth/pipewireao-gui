//! Bounded client for the independently owned local RTC management endpoint.

use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const TRANSPORT: &str = "pipewireao.management/1";
const CONFIGURATION: &str = "pipewireao.configuration/1";
const SIMULATOR: &str = "pipewireao.simulator-settings/1";
const MAX_REQUEST: usize = 64 * 1024;
const MAX_CONFIGURATION_RESPONSE: usize = 16 * 1024 * 1024;
const MAX_SIMULATOR_RESPONSE: usize = 1024 * 1024;
const MAX_RECEIPT_RESPONSE: usize = MAX_CONFIGURATION_RESPONSE + 4096;
const MAX_INPUT: u64 = 512 * 1024 * 1024;
const TICK: Duration = Duration::from_millis(10);

const MAX_CLIENT_WORKERS: usize = 64;
struct WorkerCapacity {
    active: AtomicUsize,
    limit: usize,
}
static WORKER_CAPACITY: WorkerCapacity = WorkerCapacity {
    active: AtomicUsize::new(0),
    limit: MAX_CLIENT_WORKERS,
};
struct WorkerPermit(&'static WorkerCapacity);
impl WorkerCapacity {
    fn acquire(&'static self) -> Result<WorkerPermit, String> {
        self.active
            .try_update(Ordering::AcqRel, Ordering::Acquire, |active| {
                (active < self.limit).then_some(active + 1)
            })
            .map(|_| WorkerPermit(self))
            .map_err(|_| "RTC management client capacity unavailable".into())
    }
}
impl Drop for WorkerPermit {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::AcqRel);
    }
}

type Retained = Option<Arc<dyn std::any::Any + Send + Sync>>;
struct Request {
    id: String,
    bytes: Vec<u8>,
    input: Option<File>,
    timeout: Duration,
    _retained: Retained,
}

fn response_deadline(protocol: &str, op: &str) -> Duration {
    Duration::from_secs(if protocol == SIMULATOR && op == "describe" {
        120
    } else {
        60
    })
}

#[derive(Debug)]
pub enum ServiceError {
    Rejected(String),
    Unavailable(String),
}

pub struct ConfigurationService {
    requests: mpsc::SyncSender<Request>,
    responses: mpsc::Receiver<Result<Value, ServiceError>>,
    stop: Arc<AtomicBool>,
    pending: Option<String>,
    protocol: &'static str,
    #[cfg(test)]
    timeout: Option<Duration>,
}

impl ConfigurationService {
    pub fn configured() -> Result<Self, String> {
        Self::connect(endpoint()?, CONFIGURATION)
    }
    pub fn simulator() -> Result<Self, String> {
        Self::connect(endpoint()?, SIMULATOR)
    }

    /// Connect only to an RTC-owned local endpoint; no helper fallback exists.
    pub fn connect(path: PathBuf, protocol: &'static str) -> Result<Self, String> {
        Self::connect_with_capacity(path, protocol, &WORKER_CAPACITY)
    }

    fn connect_with_capacity(
        path: PathBuf,
        protocol: &'static str,
        capacity: &'static WorkerCapacity,
    ) -> Result<Self, String> {
        if ![CONFIGURATION, SIMULATOR, TRANSPORT].contains(&protocol) {
            return Err("Unsupported management request domain".into());
        }
        validate_endpoint(&path)?;
        let permit = capacity.acquire()?;
        let (requests, receiver) = mpsc::sync_channel::<Request>(1);
        let (sender, responses) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        std::thread::Builder::new()
            .name("configuration-client".into())
            .spawn(move || {
                let _permit = permit;
                while !worker_stop.load(Ordering::Acquire) {
                    let request = match receiver.recv_timeout(TICK) {
                        Ok(request) => request,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    // A caller disappearing cannot release an input/native lease while
                    // admitted work might consume it. Keep this bounded worker alive
                    // through its reply/deadline; it never signals the owner process.
                    let result = exchange(&path, protocol, &request);
                    if sender.try_send(result).is_err() {
                        break;
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            requests,
            responses,
            stop,
            pending: None,
            protocol,
            #[cfg(test)]
            timeout: None,
        })
    }

    pub fn request(&mut self, op: &str, arguments: Value) -> Result<(), String> {
        self.request_retaining(op, arguments, None)
    }

    /// Retain a native resource through completion or the bounded unknown outcome.
    pub fn request_retaining(
        &mut self,
        op: &str,
        mut arguments: Value,
        retained: Retained,
    ) -> Result<(), String> {
        if self.pending.is_some() {
            return Err("Configuration service is busy".into());
        }
        if !arguments.is_object() {
            return Err("Not sent: management arguments must be an object".into());
        }
        let input = if self.protocol == CONFIGURATION && op == "register" {
            let path = arguments
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "Not sent: register requires an input path".to_owned())?;
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW)
                .open(path)
                .map_err(|error| format!("Not sent: cannot open register input: {error}"))?;
            let metadata = file
                .metadata()
                .map_err(|error| format!("Not sent: cannot inspect input: {error}"))?;
            if !metadata.is_file() || metadata.len() > MAX_INPUT {
                return Err(
                    "Not sent: register input must be a regular file of at most 512 MiB".into(),
                );
            }
            arguments.as_object_mut().unwrap().remove("path");
            Some(file)
        } else {
            None
        };
        let mut random = [0u8; 16];
        File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut random))
            .map_err(|error| {
                format!("Not sent: cannot generate management request identity: {error}")
            })?;
        let id: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let envelope = json!({"protocol":TRANSPORT,"id":id,"request":{"protocol":self.protocol,"op":op,"arguments":arguments}});
        let mut bytes = serde_json::to_vec(&envelope).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        if bytes.len() > MAX_REQUEST {
            return Err("Not sent: management request exceeds 64 KiB including framing".into());
        }
        let timeout = response_deadline(self.protocol, op);
        #[cfg(test)]
        let timeout = self.timeout.unwrap_or(timeout);
        self.requests
            .try_send(Request {
                id: id.clone(),
                bytes,
                input,
                timeout,
                _retained: retained,
            })
            .map_err(|_| "Not sent: configuration worker unavailable".to_owned())?;
        self.pending = Some(id);
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Result<Value, ServiceError>> {
        self.pending.as_ref()?;
        let result = match self.responses.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err(ServiceError::Unavailable(format!(
                "Unknown management outcome (request {}): client worker stopped; not retried",
                self.pending.as_deref().unwrap()
            ))),
        };
        self.pending = None;
        Some(result)
    }
}

impl Drop for ConfigurationService {
    fn drop(&mut self) {
        // No join: a cold owner reply can take 120 seconds. The sole bounded
        // worker owns its stream and resources and exits after settling it.
        self.stop.store(true, Ordering::Release);
    }
}

fn endpoint() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("PIPEWIREAO_MANAGEMENT_SOCKET") {
        return Ok(path.into());
    }
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(|root| PathBuf::from(root).join("pipewireao/management.sock"))
        .ok_or_else(|| "RTC management unavailable: XDG_RUNTIME_DIR is absent".into())
}

fn validate_endpoint(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("RTC management endpoint must be absolute".into());
    }
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("RTC management endpoint unavailable: {error}"))?;
    if !metadata.file_type().is_socket()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err(
            "RTC management endpoint must be an owned private socket without a symlink".into(),
        );
    }
    Ok(())
}

fn connect_socket(path: &Path, deadline: Instant) -> Result<UnixStream, String> {
    validate_endpoint(path)?;
    let path_bytes = path.as_os_str().as_bytes();
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if path_bytes.len() >= address.sun_path.len() || path_bytes.contains(&0) {
        return Err("Invalid management socket path".into());
    }
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (slot, byte) in address.sun_path.iter_mut().zip(path_bytes) {
        *slot = *byte as libc::c_char;
    }
    // SAFETY: an owned CLOEXEC descriptor is immediately wrapped; sockaddr has
    // initialized family/path storage, and getsockopt receives its exact size.
    let descriptor = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        )
    };
    if descriptor < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let stream = unsafe { UnixStream::from_raw_fd(descriptor) };
    let result = unsafe {
        libc::connect(
            descriptor,
            (&address as *const libc::sockaddr_un).cast(),
            std::mem::size_of_val(&address) as libc::socklen_t,
        )
    };
    if result < 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EINPROGRESS) {
            return Err(error.to_string());
        }
        loop {
            if Instant::now() >= deadline {
                return Err("management connection timed out".into());
            }
            let mut descriptor = libc::pollfd {
                fd: stream.as_raw_fd(),
                events: libc::POLLOUT,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut descriptor, 1, 10) };
            if ready < 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            if ready > 0 {
                if let Some(error) = stream.take_error().map_err(|error| error.to_string())? {
                    return Err(error.to_string());
                }
                break;
            }
        }
    }
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of_val(&credentials) as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut length,
        )
    };
    if result != 0
        || length as usize != std::mem::size_of_val(&credentials)
        || credentials.uid != unsafe { libc::geteuid() }
    {
        return Err("management owner peer UID could not be verified".into());
    }
    Ok(stream)
}

fn send_input(stream: &UnixStream, byte: u8, input: &File) -> std::io::Result<usize> {
    let mut byte = byte;
    let mut vector = libc::iovec {
        iov_base: (&mut byte as *mut u8).cast(),
        iov_len: 1,
    };
    // usize storage supplies the alignment required by cmsghdr.
    let mut control = [0usize; 8];
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut vector;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen =
        unsafe { libc::CMSG_SPACE(std::mem::size_of::<libc::c_int>() as u32) } as usize;
    // SAFETY: control has sufficient aligned space for one descriptor and the
    // iovec/control buffers live through sendmsg. MSG_NOSIGNAL protects the host.
    let count = unsafe {
        let header = libc::CMSG_FIRSTHDR(&message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<libc::c_int>() as u32) as usize;
        std::ptr::write(
            libc::CMSG_DATA(header).cast::<libc::c_int>(),
            input.as_raw_fd(),
        );
        libc::sendmsg(stream.as_raw_fd(), &message, libc::MSG_NOSIGNAL)
    };
    if count < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(count as usize)
    }
}

fn exchange(path: &Path, protocol: &str, request: &Request) -> Result<Value, ServiceError> {
    let unknown = |error: String| {
        ServiceError::Unavailable(format!(
            "Unknown management outcome (request {}): {error}; not retried",
            request.id
        ))
    };
    let deadline = Instant::now() + request.timeout;
    let mut stream = connect_socket(path, deadline)
        .map_err(|error| ServiceError::Rejected(format!("Not sent: {error}")))?;
    let mut written = 0;
    let mut response = Vec::new();
    let limit = match protocol {
        CONFIGURATION => MAX_CONFIGURATION_RESPONSE,
        TRANSPORT => MAX_RECEIPT_RESPONSE,
        _ => MAX_SIMULATOR_RESPONSE,
    };
    loop {
        if Instant::now() >= deadline {
            return Err(unknown("response timed out".into()));
        }
        let mut progressed = false;
        let mut write_error = None;
        if written < request.bytes.len() {
            let result = if written == 0
                && let Some(input) = &request.input
            {
                send_input(&stream, request.bytes[0], input)
            } else {
                stream.write(&request.bytes[written..])
            };
            match result {
                Ok(0) => write_error = Some("request stream closed".to_owned()),
                Ok(count) => {
                    written += count;
                    progressed = true;
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => write_error = Some(error.to_string()),
            }
        }
        let mut buffer = [0u8; 8192];
        match stream.read(&mut buffer) {
            Ok(0) => return Err(unknown("owner closed before a complete response".into())),
            Ok(count) => {
                progressed = true;
                if response.len() + count > limit {
                    return Err(unknown(format!(
                        "response exceeds {limit} bytes including framing"
                    )));
                }
                response.extend_from_slice(&buffer[..count]);
                if let Some(offset) = buffer[..count].iter().position(|byte| *byte == b'\n') {
                    let end = response.len() - count + offset;
                    if end + 1 != response.len() {
                        return Err(unknown("extra response bytes".into()));
                    }
                    let reply: Value = serde_json::from_slice(&response[..end])
                        .map_err(|error| unknown(format!("malformed response: {error}")))?;
                    // An authenticated owner may exhaust its handler slots before
                    // reading an identity. Only this exact pre-admission sentinel
                    // establishes that none of this request was admitted.
                    if reply.as_object().is_some_and(|fields| fields.len() == 5)
                        && reply.get("protocol").and_then(Value::as_str) == Some(TRANSPORT)
                        && reply.get("id").and_then(Value::as_str) == Some("")
                        && reply.get("ok") == Some(&Value::Bool(false))
                        && reply.get("admitted") == Some(&Value::Bool(false))
                        && let Some(error) = reply.get("error").and_then(Value::as_str)
                    {
                        return Err(ServiceError::Rejected(format!(
                            "Not sent: management owner did not admit request: {error}"
                        )));
                    }
                    if written != request.bytes.len() {
                        return Err(unknown(
                            "owner responded before receiving the complete request".into(),
                        ));
                    }
                    if reply.get("protocol").and_then(Value::as_str) != Some(TRANSPORT)
                        || reply.get("id").and_then(Value::as_str) != Some(&request.id)
                    {
                        return Err(unknown(
                            "response protocol or request identity mismatch".into(),
                        ));
                    }
                    return match reply.get("ok").and_then(Value::as_bool) {
                        Some(true)
                            if !reply
                                .get("unavailable")
                                .is_some_and(|value| value != &Value::Bool(false)) =>
                        {
                            reply
                                .get("result")
                                .cloned()
                                .ok_or_else(|| unknown("response omitted result".into()))
                        }
                        Some(false) => {
                            let error = reply
                                .get("error")
                                .and_then(Value::as_str)
                                .ok_or_else(|| unknown("response omitted string error".into()))?;
                            match reply.get("unavailable") {
                                Some(Value::Bool(true)) => Err(unknown(error.to_owned())),
                                None | Some(Value::Bool(false)) => Err(ServiceError::Rejected(
                                    format!("Management owner: {error}"),
                                )),
                                _ => {
                                    Err(unknown("response unavailable flag must be boolean".into()))
                                }
                            }
                        }
                        _ => Err(unknown("response omitted valid boolean ok".into())),
                    };
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(unknown(error.to_string())),
        }
        if let Some(error) = write_error {
            return Err(unknown(error));
        }
        if !progressed {
            std::thread::sleep(TICK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Seek},
        os::unix::{
            fs::{PermissionsExt, symlink},
            net::UnixListener,
        },
    };

    struct Endpoint {
        _directory: tempfile::TempDir,
        path: PathBuf,
        listener: UnixListener,
    }
    impl Endpoint {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("management.sock");
            let listener = UnixListener::bind(&path).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            Self {
                _directory: directory,
                path,
                listener,
            }
        }
        fn client(&self, protocol: &'static str) -> ConfigurationService {
            ConfigurationService::connect(self.path.clone(), protocol).unwrap()
        }
    }
    fn read_request(stream: &UnixStream) -> Value {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut byte = 0u8;
        let mut vector = libc::iovec {
            iov_base: (&mut byte as *mut u8).cast(),
            iov_len: 1,
        };
        let mut control = [0usize; 8];
        let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
        message.msg_iov = &mut vector;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = std::mem::size_of_val(&control);
        assert_eq!(
            unsafe { libc::recvmsg(stream.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC) },
            1
        );
        assert!(
            unsafe { libc::CMSG_FIRSTHDR(&message) }.is_null(),
            "non-register request sent an input descriptor"
        );
        let mut line = vec![byte];
        BufReader::new(stream).read_until(b'\n', &mut line).unwrap();
        assert!(line.len() <= MAX_REQUEST);
        serde_json::from_slice(&line).unwrap()
    }
    fn reply(stream: &mut UnixStream, request: &Value, result: Value) {
        let response = json!({"protocol":TRANSPORT,"id":request["id"],"ok":true,"result":result});
        writeln!(stream, "{response}").unwrap();
    }
    fn wait(service: &mut ConfigurationService) -> Result<Value, ServiceError> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = service.poll() {
                return result;
            }
            assert!(Instant::now() < deadline, "client did not settle");
            std::thread::sleep(TICK);
        }
    }

    #[test]
    fn only_simulator_description_has_the_cold_read_budget() {
        assert_eq!(
            response_deadline(SIMULATOR, "describe"),
            Duration::from_secs(120)
        );
        for (protocol, op) in [
            (SIMULATOR, "start_rebuild"),
            (SIMULATOR, "job"),
            (CONFIGURATION, "describe"),
            (CONFIGURATION, "list"),
        ] {
            assert_eq!(response_deadline(protocol, op), Duration::from_secs(60));
        }
    }

    #[test]
    fn fresh_connections_use_correlated_domain_envelopes_and_one_inflight() {
        let endpoint = Endpoint::new();
        let mut client = endpoint.client(SIMULATOR);
        let owner = std::thread::spawn(move || {
            let mut ids = Vec::new();
            for op in ["describe", "job"] {
                let (mut stream, _) = endpoint.listener.accept().unwrap();
                let request = read_request(&stream);
                assert_eq!(request["protocol"], TRANSPORT);
                assert_eq!(request["request"]["protocol"], SIMULATOR);
                assert_eq!(request["request"]["op"], op);
                assert!(request["request"].get("root").is_none());
                let id = request["id"].as_str().unwrap();
                assert_eq!(id.len(), 32);
                assert!(
                    id.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                );
                ids.push(id.to_owned());
                reply(&mut stream, &request, json!({"operation":op}));
            }
            assert_ne!(ids[0], ids[1]);
        });
        for op in ["describe", "job"] {
            client.request(op, json!({})).unwrap();
            assert!(
                client
                    .request("job", json!({}))
                    .unwrap_err()
                    .contains("busy")
            );
            assert_eq!(wait(&mut client).unwrap()["operation"], op);
        }
        owner.join().unwrap();
    }

    #[test]
    fn invalid_endpoint_and_missing_connection_are_not_sent() {
        let endpoint = Endpoint::new();
        for path in [
            PathBuf::from("relative"),
            endpoint.path.with_extension("absent"),
        ] {
            assert!(ConfigurationService::connect(path, CONFIGURATION).is_err());
        }
        let regular = endpoint._directory.path().join("regular");
        std::fs::write(&regular, b"file").unwrap();
        assert!(ConfigurationService::connect(regular, CONFIGURATION).is_err());
        let link = endpoint._directory.path().join("link");
        symlink(&endpoint.path, &link).unwrap();
        assert!(ConfigurationService::connect(link, CONFIGURATION).is_err());
        std::fs::set_permissions(&endpoint.path, std::fs::Permissions::from_mode(0o660)).unwrap();
        assert!(ConfigurationService::connect(endpoint.path.clone(), CONFIGURATION).is_err());
        std::fs::set_permissions(&endpoint.path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut client = endpoint.client(CONFIGURATION);
        drop(endpoint.listener);
        client.request("list", json!({})).unwrap();
        assert!(
            matches!(wait(&mut client),Err(ServiceError::Rejected(error)) if error.contains("Not sent"))
        );
    }

    #[test]
    fn rejects_oversized_requests_including_envelope_and_newline_before_send() {
        let endpoint = Endpoint::new();
        let mut client = endpoint.client(CONFIGURATION);
        let overhead=serde_json::to_vec(&json!({"protocol":TRANSPORT,"id":"0".repeat(32),"request":{"protocol":CONFIGURATION,"op":"list","arguments":{"padding":""}}})).unwrap().len()+1;
        assert!(
            client
                .request(
                    "list",
                    json!({"padding":"x".repeat(MAX_REQUEST-overhead+1)})
                )
                .unwrap_err()
                .contains("64 KiB")
        );
        let owner = std::thread::spawn(move || {
            let (mut stream, _) = endpoint.listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            assert_eq!(line.len(), MAX_REQUEST);
            let request = serde_json::from_str(&line).unwrap();
            reply(&mut stream, &request, json!({}));
        });
        client
            .request("list", json!({"padding":"x".repeat(MAX_REQUEST-overhead)}))
            .unwrap();
        wait(&mut client).unwrap();
        owner.join().unwrap();
    }

    #[test]
    fn strict_replies_classify_owner_rejection_and_unknown_without_retry() {
        for variant in [
            "rejected",
            "unavailable",
            "wrong-id",
            "wrong-protocol",
            "missing-result",
            "bad-error",
            "malformed",
            "eof",
            "extra",
        ] {
            let endpoint = Endpoint::new();
            let mut client = endpoint.client(CONFIGURATION);
            let owner = std::thread::spawn(move || {
                let (mut stream, _) = endpoint.listener.accept().unwrap();
                let request = read_request(&stream);
                let mut response =
                    json!({"protocol":TRANSPORT,"id":request["id"],"ok":true,"result":{}});
                match variant {
                    "rejected" => {
                        response = json!({"protocol":TRANSPORT,"id":request["id"],"ok":false,"error":"invalid"})
                    }
                    "unavailable" => {
                        response = json!({"protocol":TRANSPORT,"id":request["id"],"ok":false,"error":"worker lost","unavailable":true})
                    }
                    "wrong-id" => response["id"] = "0".repeat(32).into(),
                    "wrong-protocol" => response["protocol"] = "legacy".into(),
                    "missing-result" => {
                        response.as_object_mut().unwrap().remove("result");
                    }
                    "bad-error" => {
                        response["ok"] = false.into();
                        response["error"] = json!({});
                    }
                    "malformed" => {
                        stream.write_all(b"invalid\n").unwrap();
                    }
                    "eof" => {}
                    "extra" => {
                        stream.write_all(b"{}\n{}\n").unwrap();
                    }
                    _ => unreachable!(),
                }
                if !["malformed", "eof", "extra"].contains(&variant) {
                    writeln!(stream, "{response}").unwrap();
                }
                drop(stream);
                endpoint.listener.set_nonblocking(true).unwrap();
                std::thread::sleep(Duration::from_millis(40));
                assert!(
                    matches!(endpoint.listener.accept(),Err(error) if error.kind()==std::io::ErrorKind::WouldBlock),
                    "client retried {variant}"
                );
                request["id"].as_str().unwrap().to_owned()
            });
            client.request("get", json!({})).unwrap();
            let result = wait(&mut client);
            let id = owner.join().unwrap();
            if variant == "rejected" {
                assert!(
                    matches!(result,Err(ServiceError::Rejected(error)) if error.contains("invalid"))
                );
            } else {
                assert!(
                    matches!(result,Err(ServiceError::Unavailable(error)) if error.contains(&id) && error.contains("not retried")),
                    "{variant}"
                );
            }
        }
    }

    #[test]
    fn only_exact_authenticated_preadmission_sentinel_is_not_sent() {
        for variant in [
            "exact",
            "admitted",
            "unavailable",
            "result",
            "wrong-protocol",
            "error-type",
            "missing-admitted",
        ] {
            let endpoint = Endpoint::new();
            let mut client = endpoint.client(CONFIGURATION);
            let owner = std::thread::spawn(move || {
                let (mut stream, _) = endpoint.listener.accept().unwrap();
                // Reject before reading a single byte or the request identity.
                let mut response = json!({"protocol":TRANSPORT,"id":"","ok":false,"admitted":false,"error":"Busy"});
                match variant {
                    "exact" => {}
                    "admitted" => response["admitted"] = true.into(),
                    "unavailable" => response["unavailable"] = false.into(),
                    "result" => response["result"] = json!({}),
                    "wrong-protocol" => response["protocol"] = "legacy".into(),
                    "error-type" => response["error"] = 1.into(),
                    "missing-admitted" => {
                        response.as_object_mut().unwrap().remove("admitted");
                    }
                    _ => unreachable!(),
                }
                writeln!(stream, "{response}").unwrap();
                stream.shutdown(std::net::Shutdown::Write).unwrap();
                let _ = read_request(&stream);
            });
            client.request("get", json!({})).unwrap();
            let result = wait(&mut client);
            if variant == "exact" {
                assert!(
                    matches!(result, Err(ServiceError::Rejected(error)) if error.contains("Not sent") && error.contains("Busy"))
                );
            } else {
                assert!(
                    matches!(result, Err(ServiceError::Unavailable(error)) if error.contains("Unknown") && error.contains("not retried")),
                    "{variant}"
                );
            }
            owner.join().unwrap();
        }
    }

    #[test]
    fn deliberate_receipt_read_uses_management_domain_and_original_identity() {
        let endpoint = Endpoint::new();
        let mut client = endpoint.client(TRANSPORT);
        let original = "a".repeat(32);
        let owner = std::thread::spawn(move || {
            let (mut stream, _) = endpoint.listener.accept().unwrap();
            let request = read_request(&stream);
            assert_eq!(request["request"]["protocol"], TRANSPORT);
            assert_eq!(request["request"]["op"], "receipt");
            assert_eq!(request["request"]["arguments"]["id"], original);
            assert_ne!(request["id"], original);
            reply(
                &mut stream,
                &request,
                json!({"id": original, "state":"unknown"}),
            );
        });
        client
            .request("receipt", json!({"id":"a".repeat(32)}))
            .unwrap();
        assert_eq!(wait(&mut client).unwrap()["state"], "unknown");
        owner.join().unwrap();
    }

    #[test]
    fn domain_reply_limits_include_framing() {
        for (protocol, limit) in [
            (SIMULATOR, MAX_SIMULATOR_RESPONSE),
            (CONFIGURATION, MAX_CONFIGURATION_RESPONSE),
            (TRANSPORT, MAX_RECEIPT_RESPONSE),
        ] {
            for extra in [0, 1] {
                let endpoint = Endpoint::new();
                let mut client = endpoint.client(protocol);
                let owner = std::thread::spawn(move || {
                    let (mut stream, _) = endpoint.listener.accept().unwrap();
                    let request = read_request(&stream);
                    let mut response =
                        json!({"protocol":TRANSPORT,"id":request["id"],"ok":true,"result":""});
                    let overhead = serde_json::to_vec(&response).unwrap().len() + 1;
                    response["result"] = "x".repeat(limit - overhead + extra).into();
                    // An oversized response may be closed before its final byte.
                    let mut bytes = serde_json::to_vec(&response).unwrap();
                    bytes.push(b'\n');
                    let _ = stream.write_all(&bytes);
                });
                let (op, arguments) = if protocol == TRANSPORT {
                    ("receipt", json!({"id":"a".repeat(32)}))
                } else {
                    ("list", json!({}))
                };
                client.request(op, arguments).unwrap();
                let result = wait(&mut client);
                if extra == 0 {
                    assert_eq!(result.unwrap().as_str().unwrap().len(), limit - 101);
                } else {
                    assert!(
                        matches!(result,Err(ServiceError::Unavailable(error)) if error.contains("exceeds"))
                    );
                }
                owner.join().unwrap();
            }
        }
    }

    fn receive_input(stream: &UnixStream) -> (Value, File) {
        let mut byte = 0u8;
        let mut vector = libc::iovec {
            iov_base: (&mut byte as *mut u8).cast(),
            iov_len: 1,
        };
        let mut control = [0usize; 8];
        let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
        message.msg_iov = &mut vector;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = std::mem::size_of_val(&control);
        assert_eq!(
            unsafe { libc::recvmsg(stream.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC) },
            1
        );
        let input = unsafe {
            let header = libc::CMSG_FIRSTHDR(&message);
            assert!(!header.is_null());
            assert_eq!((*header).cmsg_level, libc::SOL_SOCKET);
            assert_eq!((*header).cmsg_type, libc::SCM_RIGHTS);
            assert_eq!(
                (*header).cmsg_len,
                libc::CMSG_LEN(std::mem::size_of::<i32>() as u32) as usize
            );
            assert!(libc::CMSG_NXTHDR(&message, header).is_null());
            File::from_raw_fd(std::ptr::read(libc::CMSG_DATA(header).cast::<i32>()))
        };
        let mut line = vec![byte];
        BufReader::new(stream).read_until(b'\n', &mut line).unwrap();
        (serde_json::from_slice(&line).unwrap(), input)
    }

    #[test]
    fn register_transfers_only_fd_retains_unlinked_input_and_native_lease_after_drop() {
        let endpoint = Endpoint::new();
        let mut client = endpoint.client(CONFIGURATION);
        let input = endpoint._directory.path().join("input.fits");
        std::fs::write(&input, b"retained scientific bytes").unwrap();
        let (seen_tx, seen_rx) = mpsc::channel();
        let (finish_tx, finish_rx) = mpsc::channel();
        let owner = std::thread::spawn(move || {
            let (mut stream, _) = endpoint.listener.accept().unwrap();
            let (request, mut descriptor) = receive_input(&stream);
            assert!(request["request"]["arguments"].get("path").is_none());
            seen_tx.send(()).unwrap();
            finish_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let mut bytes = String::new();
            descriptor.read_to_string(&mut bytes).unwrap();
            assert_eq!(bytes, "retained scientific bytes");
            reply(&mut stream, &request, json!({"registered":true}));
            // The owner independently retains its descriptor beyond client exit.
            descriptor.rewind().unwrap();
            let mut retained = String::new();
            descriptor.read_to_string(&mut retained).unwrap();
            assert_eq!(retained, bytes);
        });
        let resource = Arc::new(());
        let weak = Arc::downgrade(&resource);
        client
            .request_retaining("register", json!({"path":input}), Some(resource.clone()))
            .unwrap();
        drop(resource);
        seen_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        std::fs::remove_file(input).unwrap();
        let start = Instant::now();
        drop(client);
        assert!(start.elapsed() < Duration::from_millis(100));
        assert!(weak.upgrade().is_some());
        finish_tx.send(()).unwrap();
        owner.join().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while weak.upgrade().is_some() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(TICK);
        }
    }

    #[test]
    fn invalid_and_oversized_register_inputs_are_not_sent() {
        let endpoint = Endpoint::new();
        let mut client = endpoint.client(CONFIGURATION);
        assert!(
            client
                .request("register", json!({}))
                .unwrap_err()
                .contains("Not sent")
        );
        assert!(
            client
                .request("register", json!({"path":endpoint._directory.path()}))
                .unwrap_err()
                .contains("regular file")
        );
        let file = tempfile::NamedTempFile::new_in(endpoint._directory.path()).unwrap();
        file.as_file().set_len(MAX_INPUT + 1).unwrap();
        assert!(
            client
                .request("register", json!({"path":file.path()}))
                .unwrap_err()
                .contains("512 MiB")
        );
        let target = endpoint._directory.path().join("real.fits");
        std::fs::write(&target, b"bounded regular input").unwrap();
        let link = endpoint._directory.path().join("symlink.fits");
        symlink(target, &link).unwrap();
        assert!(
            client
                .request("register", json!({"path":link}))
                .unwrap_err()
                .contains("Not sent")
        );
        endpoint.listener.set_nonblocking(true).unwrap();
        assert!(endpoint.listener.accept().is_err());
    }

    #[test]
    fn detached_inflight_workers_hold_capacity_and_release_after_deadline() {
        static CAPACITY: WorkerCapacity = WorkerCapacity {
            active: AtomicUsize::new(0),
            limit: 2,
        };
        let endpoint = Endpoint::new();
        let path = endpoint.path.clone();
        let (seen_tx, seen_rx) = mpsc::channel();
        let (finish_tx, finish_rx) = mpsc::channel();
        let owner = std::thread::spawn(move || {
            let mut streams = Vec::new();
            for _ in 0..2 {
                let (stream, _) = endpoint.listener.accept().unwrap();
                read_request(&stream);
                streams.push(stream);
                seen_tx.send(()).unwrap();
            }
            finish_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            // Owner/listener survives both client drops and client deadlines.
            endpoint.listener.set_nonblocking(true).unwrap();
            assert!(
                matches!(endpoint.listener.accept(),Err(error) if error.kind()==std::io::ErrorKind::WouldBlock)
            );
            drop(streams);
        });
        let resource = Arc::new(());
        let weak = Arc::downgrade(&resource);
        for _ in 0..2 {
            let mut client =
                ConfigurationService::connect_with_capacity(path.clone(), CONFIGURATION, &CAPACITY)
                    .unwrap();
            client.timeout = Some(Duration::from_millis(500));
            client
                .request_retaining("get", json!({}), Some(resource.clone()))
                .unwrap();
            seen_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            drop(client);
        }
        drop(resource);
        assert!(weak.upgrade().is_some());
        assert!(
            matches!(ConfigurationService::connect_with_capacity(path.clone(),CONFIGURATION,&CAPACITY),Err(error) if error.contains("capacity"))
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while CAPACITY.active.load(Ordering::Acquire) != 0 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(TICK);
        }
        assert!(weak.upgrade().is_none());
        drop(ConfigurationService::connect_with_capacity(path, CONFIGURATION, &CAPACITY).unwrap());
        finish_tx.send(()).unwrap();
        owner.join().unwrap();
    }
}
