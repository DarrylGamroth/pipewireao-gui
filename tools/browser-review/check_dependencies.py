"""Reject native WASM dependencies and desktop dependencies in headless hosts."""

import subprocess
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
WINDOWING = {
    "eframe", "rfd", "gtk", "gtk-sys", "gdk", "gdk-sys", "x11-dl", "x11rb",
    "wayland-client", "wayland-backend", "smithay-client-toolkit", "glutin", "glutin-winit",
}
WASM_FORBIDDEN = (WINDOWING - {"eframe"}) | {
    "pipewireao-gui-native", "pipewire-ao", "pipewire", "libspa-ao", "libspa-ao-sys",
    "libspa", "libspa-sys", "nix", "rustix",
}


def check(manifest, forbidden, *, target=None):
    command = ["cargo", "tree", "--manifest-path", str(manifest), "--locked",
        "--edges", "normal", "--prefix", "none", "--format", "{p}"]
    if target:
        command += ["--target", target]
    result = subprocess.run(command, cwd=ROOT, check=True, capture_output=True, text=True)
    names = {line.split()[0] for line in result.stdout.splitlines() if line.strip()}
    rejected = names & forbidden
    if rejected:
        raise SystemExit(f"Forbidden dependencies in {manifest}: {sorted(rejected)}")
    print(f"{manifest.relative_to(ROOT)}: {len(names)} normal dependencies; exclusions pass")


if __name__ == "__main__":
    for manifest in ["crates/client/Cargo.toml", "tools/browser-review/Cargo.toml",
                     "browser/Cargo.toml"]:
        check(ROOT / manifest, WASM_FORBIDDEN, target="wasm32-unknown-unknown")
    for manifest in ["crates/native/Cargo.toml", "crates/bridge/Cargo.toml",
                     "modules/bridge/Cargo.toml"]:
        check(ROOT / manifest, WINDOWING)
