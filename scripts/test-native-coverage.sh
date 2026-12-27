#!/usr/bin/env bash
# Measure the native workspace through tests and the instrumented live module.
set -euo pipefail

if [[ $# -ne 3 ]]; then
    echo "Usage: $0 LIVE_FIXTURE_SDK BROWSER_ASSETS LCOV_OUTPUT" >&2
    exit 2
fi
fixture_sdk=$(realpath -- "$1")
browser_assets=$(realpath -- "$2")
report=$(realpath -m -- "$3")
cd "$(dirname -- "${BASH_SOURCE[0]}")/.."
host_tools="$PWD/tools/module-review"
build_sdk=$(pkg-config --variable=prefix libpipewire-ao-5.0)
scratch=$(mktemp -d)
trap 'rm -r -- "$scratch"' EXIT
mkdir -m 700 "$scratch/runtime"
export XDG_RUNTIME_DIR="$scratch/runtime" PIPEWIREAO_RUNTIME_DIR="$scratch/runtime"
unset PIPEWIREAO_REMOTE PIPEWIRE_REMOTE
export CARGO_LLVM_COV_TARGET_DIR="${CARGO_LLVM_COV_TARGET_DIR:-$scratch/target}"
export CARGO_TARGET_DIR="$CARGO_LLVM_COV_TARGET_DIR"
export PYTHONDONTWRITEBYTECODE=1
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0

cargo llvm-cov clean --profraw-only
cargo llvm-cov --locked --workspace --no-report
scripts/test-native-registry.sh cargo llvm-cov --locked --workspace --lib --no-report --
PIPEWIREAO_GUI_ENGINEERING_TEST_SDK="$build_sdk" \
    cargo llvm-cov --locked --workspace --lib --no-report -- \
    engineering_live_tests --ignored --test-threads=1
flags=$(pkg-config --cflags --libs libpipewire-ao-5.0)
read -r -a pipewire_flags <<< "$flags"
cc "$host_tools/host.c" "${pipewire_flags[@]}" -o "$scratch/module-host"
cc -shared -fPIC "$host_tools/retire.c" "${pipewire_flags[@]}" -o "$scratch/retire.so"

(
    eval "$(cargo llvm-cov show-env --sh)"
    cargo build --locked -p pipewireao-module-protocol-web -p pipewireao-bridge
    module="$CARGO_LLVM_COV_TARGET_DIR/debug/libpipewire_module_protocol_web.so"
    python3 "$host_tools/smoke.py" "$scratch/module-host" "$module" \
        --bridge "$CARGO_LLVM_COV_TARGET_DIR/debug/pipewireao-bridge" --retiring-module "$scratch/retire.so"
    python3 "$host_tools/live_coverage.py" "$fixture_sdk" "$scratch/module-host" "$module" "$browser_assets"
)

cargo llvm-cov report --workspace --fail-under-lines 90.01
cargo llvm-cov report --workspace --lcov --output-path "$report"
