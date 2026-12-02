//! Thin local PipeWire context hosting the existing bridge module.
use pipewire::{context::ContextRc, loop_::Signal, main_loop::MainLoopRc, spa, sys};
use pipewireao_bridge::module_args;
use std::{
    cell::Cell,
    ffi::c_void,
    ptr::{self, NonNull},
};

struct ModuleState {
    module: Cell<Option<NonNull<sys::pw_impl_module>>>,
    hook: spa::sys::spa_hook,
    main_loop: MainLoopRc,
}

pub(super) fn run(args: impl Iterator<Item = String>) -> Result<(), String> {
    let Some(arguments) = module_args::module_arguments(args)? else {
        println!("{}", module_args::HELP);
        return Ok(());
    };
    let main_loop = MainLoopRc::new(None).map_err(|e| e.to_string())?;
    // Register before the context/module create workers: they must inherit the
    // blocked signals, leaving process shutdown on this loop's signal sources.
    let weak = main_loop.downgrade();
    let interrupt = main_loop.loop_().add_signal_local(Signal::INT, move || {
        if let Some(main_loop) = weak.upgrade() {
            main_loop.quit();
        }
    });
    let weak = main_loop.downgrade();
    let terminate = main_loop.loop_().add_signal_local(Signal::TERM, move || {
        if let Some(main_loop) = weak.upgrade() {
            main_loop.quit();
        }
    });
    let context = ContextRc::new(
        &main_loop,
        Some(pipewire::properties::properties! { "config.name" => "client.conf" }),
    )
    .map_err(|e| format!("cannot create local module context: {e}"))?;
    // LocalModule at the pinned binding revision has no destruction observer.
    // Keep the same unique ownership here with a free hook so an asynchronously
    // retired module can stop this host after all module workers have joined.
    let module = NonNull::new(unsafe {
        sys::pw_context_load_module(
            context.as_raw_ptr(),
            c"libpipewire-module-protocol-web".as_ptr(),
            arguments.as_ptr(),
            ptr::null_mut(),
        )
    })
    .ok_or_else(|| format!("cannot load libpipewire-module-protocol-web: {}; check installation and PIPEWIREAO_MODULE_DIR", std::io::Error::last_os_error()))?;
    let mut state = Box::new(ModuleState {
        module: Cell::new(Some(module)),
        // SAFETY: all-zero is the unregistered SPA hook state.
        hook: unsafe { std::mem::zeroed() },
        main_loop: main_loop.clone(),
    });
    let events = Box::new(sys::pw_impl_module_events {
        version: sys::PW_VERSION_IMPL_MODULE_EVENTS,
        destroy: None,
        free: Some(module_freed),
        initialized: None,
        registered: None,
    });
    // SAFETY: module is live and both hook and events have stable allocations
    // until the module is freed or this host unregisters the hook below.
    unsafe {
        sys::pw_impl_module_add_listener(
            module.as_ptr(),
            &mut state.hook,
            events.as_ref(),
            ptr::from_mut(state.as_mut()).cast(),
        );
    }
    main_loop.run();
    // Keep the context, signals and loop live until all module work retires.
    let result = if let Some(module) = state.module.take() {
        spa::utils::hook::remove(state.hook);
        // SAFETY: this host is the unique owner and the context remains live.
        // Removing our hook first makes signal-driven shutdown successful.
        unsafe { sys::pw_impl_module_destroy(module.as_ptr()) };
        Ok(())
    } else {
        Err("bridge module stopped unexpectedly; see protocol-web error above".into())
    };
    drop(events);
    drop(state);
    drop(context);
    drop((terminate, interrupt));
    result
}

unsafe extern "C" fn module_freed(data: *mut c_void) {
    // SAFETY: this is the stable allocation registered above. PipeWire removes
    // the listener after the free callback; no module pointer remains valid.
    let state = unsafe { &*data.cast::<ModuleState>() };
    state.module.set(None);
    state.main_loop.quit();
}
