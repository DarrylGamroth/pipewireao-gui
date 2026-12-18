//! Standard local-module ABI and configuration for the standalone bridge workflows.
use pipewire::{
    properties::{Properties, PropertiesBox},
    spa, sys,
};
use pipewireao_bridge::{
    module_args,
    server::{Bridge, Config, Options},
};
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr::NonNull,
};

struct Module {
    hook: spa::sys::spa_hook,
    events: sys::pw_impl_module_events,
    module: *mut sys::pw_impl_module,
    loop_utils: *mut spa::sys::spa_loop_utils,
    exit_source: Option<NonNull<spa::sys::spa_source>>,
    bridge: Option<Bridge>,
}

impl Drop for Module {
    fn drop(&mut self) {
        // The server signals this source on exit, including during cancellation.
        drop(self.bridge.take());
        if let Some(source) = self.exit_source.take() {
            // SAFETY: the host owns this loop and destroys the source on its thread,
            // after joining the only thread that can signal it.
            unsafe { spa::sys::spa_loop_utils_destroy_source(self.loop_utils, source.as_ptr()) };
        }
    }
}

struct ExitEvent {
    loop_utils: *mut spa::sys::spa_loop_utils,
    source: NonNull<spa::sys::spa_source>,
}

// SAFETY: the worker only signals the PipeWire event, which supports cross-thread
// signaling. Module::drop joins that worker before destroying the event source.
unsafe impl Send for ExitEvent {}

impl ExitEvent {
    fn signal(self) {
        // SAFETY: the module keeps both pointers live until the worker has joined.
        let result =
            unsafe { spa::sys::spa_loop_utils_signal_event(self.loop_utils, self.source.as_ptr()) };
        if result < 0 {
            eprintln!(
                "protocol-web: cannot signal listener exit: {}",
                std::io::Error::from_raw_os_error(-result)
            );
        }
    }
}

/// PipeWire owns the module and invokes its destroy hook on the context thread.
/// All Rust work is joined before that hook returns and the library can unload.
pub(super) unsafe fn init(module: *mut sys::pw_impl_module, args: *const c_char) -> c_int {
    if module.is_null() {
        return -libc::EINVAL;
    }
    // SAFETY: The loader supplies a valid optional C string for this call.
    let result = unsafe { start(module, args) };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("protocol-web: {error}");
            -libc::EINVAL
        }
    }
}

unsafe fn start(module: *mut sys::pw_impl_module, args: *const c_char) -> Result<(), String> {
    let properties = if args.is_null() {
        PropertiesBox::new()
    } else {
        // SAFETY: args is the loader-owned NUL-terminated argument string.
        if unsafe { CStr::from_ptr(args) }.to_bytes().len() > module_args::MAX_ARGUMENT_BYTES {
            return Err("Module arguments exceed 64 KiB".into());
        }
        // Use PipeWire's relaxed SPA-JSON property parser, not another grammar.
        let raw = NonNull::new(unsafe {
            sys::pw_properties_new_string_checked(
                args,
                CStr::from_ptr(args).to_bytes().len(),
                std::ptr::null_mut(),
            )
        })
        .ok_or("Invalid module properties")?;
        // SAFETY: this call takes ownership of the new properties allocation.
        unsafe { PropertiesBox::from_raw(raw) }
    };
    let config = Config::from_options(options(&properties)?)?;
    // SAFETY: the loader keeps the module's context and its loop alive through
    // this module's destroy hook.
    let loop_utils = unsafe {
        let context = sys::pw_impl_module_get_context(module);
        let loop_ = sys::pw_context_get_main_loop(context);
        (*loop_).utils
    };
    let mut metadata = PropertiesBox::new();
    metadata.insert("module.author", "PipeWireAO contributors");
    metadata.insert(
        "module.description",
        "Browser observation and optional RTC bridge",
    );
    metadata.insert("module.version", env!("CARGO_PKG_VERSION"));
    let mut state = Box::new(Module {
        // SAFETY: all-zero is the unregistered SPA hook state.
        hook: unsafe { std::mem::zeroed() },
        events: sys::pw_impl_module_events {
            version: sys::PW_VERSION_IMPL_MODULE_EVENTS,
            destroy: Some(destroy),
            free: None,
            initialized: None,
            registered: None,
        },
        module,
        loop_utils,
        exit_source: None,
        bridge: None,
    });
    // SAFETY: the state allocation remains live until the source is destroyed.
    // Its callback runs on the same loop that loads and destroys the module.
    let source = NonNull::new(unsafe {
        spa::sys::spa_loop_utils_add_event(
            loop_utils,
            Some(listener_exited),
            std::ptr::from_mut(state.as_mut()).cast(),
        )
    })
    .ok_or_else(|| {
        format!(
            "Cannot create listener exit event: {}",
            std::io::Error::last_os_error()
        )
    })?;
    state.exit_source = Some(source);
    let exit = ExitEvent { loop_utils, source };
    let bridge = Bridge::configured_with_exit(config, move || exit.signal())?;
    metadata.insert("server.address", format!("tcp:{}", bridge.address()));
    state.bridge = Some(bridge);
    // SAFETY: module is live. The state, events and hook have stable addresses
    // until destroy removes the listener and frees this allocation.
    unsafe {
        sys::pw_impl_module_update_properties(module, &metadata.as_raw().dict);
        sys::pw_impl_module_add_listener(
            module,
            &mut state.hook,
            &state.events,
            std::ptr::from_mut(state.as_mut()).cast(),
        );
    }
    let _ = Box::into_raw(state);
    Ok(())
}

unsafe extern "C" fn listener_exited(data: *mut c_void, _count: u64) {
    // SAFETY: the loop holds this stable allocation until its destroy hook
    // removes the event source. The worker has already finished the runtime.
    let state = unsafe { &mut *data.cast::<Module>() };
    let Some(result) = state.bridge.as_mut().and_then(Bridge::join) else {
        return;
    };
    let error = result
        .err()
        .unwrap_or_else(|| "Bridge listener stopped unexpectedly".into());
    eprintln!("protocol-web: {error}");
    // Defer destruction until the event callback has returned.
    unsafe { sys::pw_impl_module_schedule_destroy(state.module) };
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    // SAFETY: data is the unique live allocation registered above. Remove its
    // hook before releasing either the event record or the bridge workers.
    let state = unsafe { Box::from_raw(data.cast::<Module>()) };
    spa::utils::hook::remove(state.hook);
    drop(state);
    // No panic may cross this extern-C boundary. Rust aborts on an unexpected
    // unwind here rather than returning while module code is still executing.
}

fn options(props: &Properties) -> Result<Options, String> {
    for (key, _) in props.dict().iter() {
        if !module_args::is_property(key) {
            return Err(format!("Unknown module property: {key}"));
        }
    }
    let mut options = Options::default();
    match props.get("auth.mode").unwrap_or("token") {
        "none" if props.get("auth.token-file").is_none() => options.no_auth = true,
        "token" => {
            options.token_file = Some(
                props
                    .get("auth.token-file")
                    .ok_or("auth.token-file is required in token mode")?
                    .into(),
            );
        }
        _ => {
            return Err(
                "auth.mode must be token or none, with a matching token-file policy".into(),
            );
        }
    }
    if let Some(value) = props.get("server.address") {
        options.listen = address(value)?
            .parse()
            .map_err(|_| "invalid listen address")?;
    }
    if let Some(remote) = props.get("remote.name") {
        options.remote = remote.into();
    }
    options.origin = props.get("server.origin").map(str::to_owned);
    options.assets = props.get("assets.path").map(Into::into);
    options.view_config = props.get("view.config").map(Into::into);
    options.allow_insecure_network = boolean(props, "server.allow-insecure-network")?;
    if let Some(seconds) = props.get("history.seconds") {
        options.history_seconds = seconds.parse().map_err(|_| "invalid history seconds")?;
    }
    options.retain_chart_history = boolean(props, "history.retain-charts")?;
    options.allow_rtc_controls = boolean(props, "rtc.allow-controls")?;
    options.allow_engineering_controls = boolean(props, "engineering.allow-controls")?;
    // These select availability only; each connection still verifies and opts in.
    Ok(options)
}

fn boolean(props: &Properties, key: &str) -> Result<bool, String> {
    match props.get(key) {
        Some("true") => Ok(true),
        Some("false") | None => Ok(false),
        _ => Err(format!("{key} must be true or false")),
    }
}

fn address(value: &str) -> Result<String, String> {
    // SAFETY: the parser borrows value only in this function. Both native calls
    // enforce the supplied input/output bounds; the output buffer starts zeroed.
    unsafe {
        let mut iter = std::mem::MaybeUninit::<spa::sys::spa_json>::uninit();
        if spa::sys::spa_json_begin_array(iter.as_mut_ptr(), value.as_ptr().cast(), value.len())
            <= 0
        {
            return Err("server.address must be an array containing one TCP address".into());
        }
        let mut iter = iter.assume_init();
        let mut buffer = [0_i8; 1024];
        if spa::sys::spa_json_get_string(&mut iter, buffer.as_mut_ptr(), buffer.len() as i32) <= 0 {
            return Err("server.address must contain one bounded TCP address".into());
        }
        let result = CStr::from_ptr(buffer.as_ptr())
            .to_str()
            .map_err(|_| "Address is not UTF-8")?
            .to_owned();
        if spa::sys::spa_json_get_string(&mut iter, buffer.as_mut_ptr(), buffer.len() as i32) != 0 {
            return Err("Exactly one server.address is supported".into());
        }
        result
            .strip_prefix("tcp:")
            .map(str::to_owned)
            .ok_or_else(|| "Only TCP server.address is supported".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn props(text: &str) -> PropertiesBox {
        if text.is_empty() {
            return PropertiesBox::new();
        }
        let text = std::ffi::CString::new(text).unwrap();
        unsafe {
            PropertiesBox::from_raw(
                NonNull::new(sys::pw_properties_new_string_checked(
                    text.as_ptr(),
                    text.as_bytes().len(),
                    std::ptr::null_mut(),
                ))
                .unwrap(),
            )
        }
    }
    #[test]
    fn standard_properties_preserve_typed_values_and_require_explicit_profiles() {
        let p = props(
            r#"auth.mode=none server.address=[ "tcp:127.0.0.1:0" ] remote.name=/tmp/private assets.path="/tmp/browser files" view.config="/tmp/operator views.yaml""#,
        );
        let parsed = options(&p).unwrap();
        assert!(parsed.no_auth);
        assert!(parsed.token_file.is_none());
        assert_eq!(
            parsed.listen,
            "127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap()
        );
        assert_eq!(parsed.remote, "/tmp/private");
        assert_eq!(
            parsed.assets.as_deref(),
            Some(std::path::Path::new("/tmp/browser files"))
        );
        assert_eq!(
            parsed.view_config.as_deref(),
            Some(std::path::Path::new("/tmp/operator views.yaml"))
        );
        assert!(!parsed.allow_rtc_controls);
        assert!(!parsed.allow_engineering_controls);
        assert!(!parsed.allow_insecure_network);
        for text in [
            "",
            "auth.mode=none auth.token-file=/tmp/token",
            "auth.mode=other",
            "auth.mode=none native-parity=true",
            "auth.mode=none server.allow-insecure-network=maybe",
            r#"auth.mode=none server.address=["tcp:invalid"]"#,
        ] {
            assert!(options(&props(text)).is_err(), "{text}");
        }
        let token = options(&props("auth.token-file=/tmp/token")).unwrap();
        assert_eq!(
            token.token_file.as_deref(),
            Some(std::path::Path::new("/tmp/token"))
        );
        assert!(!token.no_auth);
    }
    #[test]
    fn profiles_and_origin_map_to_typed_options() {
        let parsed = options(&props(r#"auth.mode=none rtc.allow-controls=true engineering.allow-controls=true server.allow-insecure-network=true server.origin="http://localhost:8080""#)).unwrap();
        assert!(parsed.allow_rtc_controls);
        let recording = options(&props(
            "auth.mode=none history.retain-charts=true history.seconds=12.5",
        ))
        .unwrap();
        assert!(recording.retain_chart_history);
        assert_eq!(recording.history_seconds, 12.5);
        assert!(options(&props("auth.mode=none history.seconds=invalid")).is_err());
        assert!(parsed.allow_engineering_controls);
        assert!(parsed.allow_insecure_network);
        assert_eq!(parsed.origin.as_deref(), Some("http://localhost:8080"));
        let parsed = options(&props("auth.mode=none rtc.allow-controls=false engineering.allow-controls=false server.allow-insecure-network=false")).unwrap();
        assert!(!parsed.allow_rtc_controls);
        assert!(!parsed.allow_engineering_controls);
        assert!(!parsed.allow_insecure_network);
        for value in [
            "auth.mode=none rtc.allow-controls=1",
            "auth.mode=none engineering.allow-controls=perhaps",
        ] {
            assert!(options(&props(value)).is_err());
        }
    }

    #[test]
    fn listener_requires_exactly_one_bounded_tcp_address() {
        assert_eq!(address(r#"["tcp:[::1]:8080"]"#).unwrap(), "[::1]:8080");
        for value in [
            "[]",
            "tcp:127.0.0.1:8080",
            "[tcp:127.0.0.1:1 tcp:127.0.0.1:2]",
            "[unix:/tmp/socket]",
            "[",
            "[{}]",
        ] {
            assert!(address(value).is_err(), "{value}");
        }
    }
}
