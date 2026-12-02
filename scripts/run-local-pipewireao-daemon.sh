#!/bin/sh
set -eu

unset CDPATH
script_dir=$(cd -- "$(dirname -- "$0")" && pwd -P)
pipewireao_build=$(realpath "${PIPEWIREAO_BUILD:-$script_dir/../../PipeWireAO/build}")
additional_spa_plugins=${PIPEWIREAO_SPA_PLUGIN_DIR:-}
additional_modules=${PIPEWIREAO_MODULE_DIR:-}

export LD_LIBRARY_PATH="$pipewireao_build/src/pipewire${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export PIPEWIREAO_SPA_PLUGIN_DIR="$pipewireao_build/spa/plugins${additional_spa_plugins:+:$additional_spa_plugins}"
export PIPEWIREAO_CONFIG_DIR="$pipewireao_build/src/daemon"
export PIPEWIREAO_MODULE_DIR="$pipewireao_build/src/modules${additional_modules:+:$additional_modules}"

exec "$pipewireao_build/src/daemon/pipewire-ao" \
    -c pipewire.conf \
    -P '{ context.data-loops = [ { loop.name=ordinary loop.class=data.rt loop.idle=eventfd } { loop.name=rtc loop.class=data.rt loop.idle=busy-spin } ] }' \
    "$@"
