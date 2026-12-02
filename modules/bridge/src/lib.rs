//! PipeWire module hosting the browser bridge in the loading process.

mod module;

/// Standard PipeWire module entry point.
///
/// # Safety
/// Called by PipeWire with a live module and optional NUL-terminated arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pipewire__module_init(
    module: *mut pipewire::sys::pw_impl_module,
    args: *const std::ffi::c_char,
) -> std::ffi::c_int {
    unsafe { self::module::init(module, args) }
}
