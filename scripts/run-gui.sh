#!/bin/sh
set -eu

unset CDPATH
script_dir=$(cd -- "$(dirname -- "$0")" && pwd -P)
gui_dir=$(dirname -- "$script_dir")
pipewireao_prefix=${PIPEWIREAO_PREFIX:-/opt/pipewireao}
pipewireao_libdir=
for candidate in "$pipewireao_prefix/lib" "$pipewireao_prefix/lib64" "$pipewireao_prefix"/lib/*; do
  [ -f "$candidate/libpipewire-ao-0.3.so" ] || continue
  if [ -n "$pipewireao_libdir" ]; then
    printf >&2 'Expected one installed PipeWireAO library directory in %s\n' "$pipewireao_prefix"
    exit 1
  fi
  pipewireao_libdir=$candidate
done
if [ -z "$pipewireao_libdir" ]; then
  printf >&2 'No installed PipeWireAO library directory in %s\n' "$pipewireao_prefix"
  exit 1
fi

export PKG_CONFIG_PATH="$pipewireao_libdir/pkgconfig:$pipewireao_prefix/share/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export LD_LIBRARY_PATH="$pipewireao_libdir${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export PIPEWIREAO_SPA_PLUGIN_DIR="${PIPEWIREAO_SPA_PLUGIN_DIR-$pipewireao_libdir/spa-ao-0.2}"
export PIPEWIREAO_MODULE_DIR="${PIPEWIREAO_MODULE_DIR-$pipewireao_libdir/pipewire-ao-0.3}"
export PIPEWIREAO_CONFIG_DIR="${PIPEWIREAO_CONFIG_DIR-$pipewireao_prefix/share/pipewire-ao}"

set -- cargo run --release --manifest-path "$gui_dir/Cargo.toml" -- "$@"
if [ -n "${PIPEWIREAO_GUI_CPUS:-}" ]; then
  set -- taskset --cpu-list "$PIPEWIREAO_GUI_CPUS" "$@"
fi
exec "$@"
