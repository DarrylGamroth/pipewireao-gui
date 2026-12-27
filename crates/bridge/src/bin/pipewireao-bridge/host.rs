//! Thin local PipeWire context hosting the existing bridge module.
use pipewire::{
    context::ContextRc, local_module::LocalModule, loop_::Signal, main_loop::MainLoopRc,
};
use pipewireao_bridge::module_args;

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
    let mut module = LocalModule::load(
        &context,
        c"libpipewire-module-protocol-web",
        Some(&arguments),
        None,
    )
    .map_err(|_| {
        format!(
            "cannot load libpipewire-module-protocol-web: {}; check installation and PIPEWIREAO_MODULE_DIR",
            std::io::Error::last_os_error()
        )
    })?;
    let shutdown = main_loop.clone();
    module.on_free(move || shutdown.quit());
    main_loop.run();

    // Normal signals leave the module loaded. Unload it before releasing
    // the context and signal handlers so the workers can finish cleanly.
    let loaded = module.is_loaded();
    drop(module);
    drop(context);
    drop((terminate, interrupt));
    if loaded {
        Ok(())
    } else {
        Err("bridge module stopped unexpectedly; see protocol-web error above".into())
    }
}
