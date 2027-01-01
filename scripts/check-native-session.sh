#!/usr/bin/env bash
# Compare the pinned corpus and check Rust Status and correction requests in Julia.
set -euo pipefail
cd "$(dirname "$0")/.."
revision=d26b01515e0da06747a38d98550cbbdbebac8d94
work=$(mktemp -d)
trap 'rm -r -- "$work"' EXIT
rtc="$work/rtc"
git init --quiet "$rtc"
git -C "$rtc" fetch --quiet --depth 1 https://github.com/DarrylGamroth/pipewireao-rtc.git "$revision"
git -C "$rtc" checkout --quiet --detach FETCH_HEAD
test "$(git -C "$rtc" rev-parse HEAD)" = "$revision"
for file in index.tsv records.bin; do
    cmp "tests/data/native-session-v1/$file" "$rtc/test/data/native-session-v1/$file"
done

cargo test --locked -p pipewireao-gui-native --lib native_rtc::session::
export RTC_STATUS_POD="$work/status.pod"
cargo test --locked -p pipewireao-gui-native --lib emit_rust_session_status -- --ignored
test -s "$RTC_STATUS_POD"
export RTC_CLOSE_DIR="$work/close"
mkdir "$RTC_CLOSE_DIR"
cargo test --locked -p pipewireao-gui-native --lib emit_recovery_close_requests -- --ignored
test -s "$RTC_CLOSE_DIR/guarded"
julia --startup-file=no --project="$rtc" -e 'using Pkg; Pkg.instantiate(; workspace=true, update_registry=false)'
julia --startup-file=no --project="$rtc" "$rtc/test/native_session_fixtures.jl" \
    --verify-rust "$RTC_STATUS_POD"
julia --startup-file=no --project="$rtc" scripts/check-recovery-close.jl "$RTC_CLOSE_DIR"

# Test native subscription, selection and retained Props on an isolated core.
sdk=$(pkg-config --variable=prefix libpipewire-ao-5.0)
unset PIPEWIRE_REMOTE
export GUI_CONTROLLER_FIXTURE="$work/live"
mkdir -m 700 "$GUI_CONTROLLER_FIXTURE"
export XDG_RUNTIME_DIR="$GUI_CONTROLLER_FIXTURE" PIPEWIREAO_RUNTIME_DIR="$GUI_CONTROLLER_FIXTURE"
export PIPEWIREAO_REMOTE="$GUI_CONTROLLER_FIXTURE/pipewire-ao-0"
mkdir -p "$work/config/pipewire.conf.d"
cp "$sdk/share/pipewire-ao"/{client,pipewire}.conf "$work/config/"
echo 'context.properties = { support.dbus = false }' > "$work/config/pipewire.conf.d/90-test.conf"
export XDG_CONFIG_HOME="$work/config" PIPEWIREAO_CONFIG_DIR="$work/config"
export PIPEWIREAO_MODULE_DIR="$sdk/lib/pipewire-ao-5.0" PIPEWIREAO_SPA_PLUGIN_DIR="$sdk/lib/spa-ao-5.0"
"$sdk/bin/pipewire-ao" &
core=$!
trap 'kill "$core" 2>/dev/null || true; wait "$core" || true; rm -r -- "$work"' EXIT
for _ in {1..100}; do
    [[ -S "$PIPEWIREAO_REMOTE" ]] && break
    sleep 0.05
done
test -S "$PIPEWIREAO_REMOTE"
julia --startup-file=no --project="$rtc" scripts/check-controllers.jl \
    "$PIPEWIREAO_REMOTE" "$core" "$work/rtc.conf" "$(cat /proc/sys/kernel/random/uuid)"
