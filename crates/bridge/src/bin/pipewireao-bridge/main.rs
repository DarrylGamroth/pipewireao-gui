//! Standalone PipeWireAO browser bridge module host.

mod host;

fn main() {
    if let Err(error) = host::run(std::env::args().skip(1)) {
        eprintln!("pipewireao-bridge: {error}");
        std::process::exit(1);
    }
}
