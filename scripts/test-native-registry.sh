#!/usr/bin/env bash
# Run registry integration tests against a fresh SDK daemon.
set -euo pipefail

runtime=$(mktemp -d)
daemon=
cleanup() {
    if [[ -n "$daemon" ]]; then
        kill "$daemon" 2>/dev/null || true
        wait "$daemon" 2>/dev/null || true
    fi
    rm -rf -- "$runtime"
}
trap cleanup EXIT

export XDG_RUNTIME_DIR="$runtime"
export PIPEWIREAO_RUNTIME_DIR="$runtime"
export PIPEWIREAO_REMOTE="$runtime/gui-test"
export PIPEWIREAO_GUI_REGISTRY_TEST_REMOTE="$PIPEWIREAO_REMOTE"
cat > "$runtime/registry.conf" <<'CONFIG'
context.properties = {
    core.daemon = true
    core.name = gui-test
    support.dbus = false
    context.data-loop.library.name = support/libspa-support
}
context.spa-libs = { support.* = support/libspa-support }
context.modules = [
    { name = libpipewire-module-scheduler-v1 }
    { name = libpipewire-module-protocol-native }
    { name = libpipewire-module-profiler }
    { name = libpipewire-module-metadata }
    { name = libpipewire-module-access }
    { name = libpipewire-module-client-node }
    { name = libpipewire-module-link-factory }
    { name = libpipewire-module-spa-node-factory }
]
context.objects = [
    { factory = spa-node-factory args = {
        factory.name = support.node.driver
        node.name = gui-test-node
        node.always-process = true
    } }
    { factory = spa-node-factory args = {
        factory.name = support.node.driver
        node.name = gui-idle-video-source
        media.class = "Video/Source"
    } }
]
CONFIG
pipewire-ao -c "$runtime/registry.conf" > "$runtime/daemon.log" 2>&1 &
daemon=$!
for ((attempt = 0; attempt < 100; attempt++)); do
    [[ -S "$PIPEWIREAO_REMOTE" ]] && break
    kill -0 "$daemon" 2>/dev/null || break
    sleep 0.05
done
if [[ ! -S "$PIPEWIREAO_REMOTE" ]]; then
    cat "$runtime/daemon.log" >&2
    exit 1
fi

# Check the daemon independently of the GUI. Keep the legacy combined
# stream fallback for local runs with older SDKs.
profiler_modes=$(pwao-dump -r "$PIPEWIREAO_REMOTE" | python3 -c '
import json, os, sys
profiler, = (obj for obj in json.load(sys.stdin) if obj["type"] == "PipeWire:Interface:Profiler")
modes = profiler["props"].get("profiler.modes", "trace")
if os.environ.get("GITHUB_ACTIONS") == "true":
    missing = {"latency", "cycles", "frames", "trace"} - set(modes.split(","))
    if missing:
        sys.exit(f"SDK profiler is missing modes {sorted(missing)}, advertised {modes!r}")
print(modes)
')
export PIPEWIREAO_GUI_TEST_PROFILER_MODES="$profiler_modes"

for test in \
    live_profile_events_socket \
    live_profiler_rebind \
    connects_and_receives_the_initial_registry \
    source_commands_reject_replaced_nodes_and_release_retained_resources \
    peer_settings_and_rtc_graph_follow_node_info \
    grouped_first_link_preserves_the_metadata_port_between_presentations \
    observer_survives_transient_client_globals \
    shared_sources_retire_without_stopping_registry_peers \
    sample_socket_keeps_reading_registry_across_subscription_changes
do
    "$@" "$test" --ignored
done
