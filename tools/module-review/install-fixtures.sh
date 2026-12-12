#!/usr/bin/env bash
# Install the public SDK and plugins used by the live coverage checks.
set -euo pipefail

destination=$(realpath -m "${1:?usage: install-fixtures.sh NEW_DIRECTORY}")
mkdir "$destination"
sdk="$destination/sdk"
mkdir "$sdk" "$destination/queue"

download() {
    local url=$1 sha=$2 archive=$3
    curl --fail --location --retry 3 "$url" --output "$archive"
    printf '%s  %s\n' "$sha" "$archive" | sha256sum --check
}

download 'https://github.com/DarrylGamroth/PipeWireAO_jll.jl/releases/download/PipeWireAO-v4.0.12%2B0/PipeWireAO.v4.0.12.x86_64-linux-gnu.tar.gz' \
    3db93b19f58c65917c8c58021ba6b4e873dd3037285e191ad7eec52880a4624c "$destination/sdk.tar.gz"
download 'https://github.com/DarrylGamroth/pipewireao-spa-plugins-core/releases/download/PipeWireAOQueue-v0.1.0%2B0/PipeWireAOQueue.v0.1.0.x86_64-linux-gnu.tar.gz' \
    df0190fd2c25e46b5e316a3e04a992bf444d9de726430e0357fa980a7faebc4e "$destination/queue.tar.gz"
tar -xzf "$destination/sdk.tar.gz" -C "$sdk"
tar -xzf "$destination/queue.tar.gz" -C "$destination/queue"
install -m 755 "$destination/queue/lib/pipewire-ao-0.3/libpipewire-module-queue.so" "$sdk/lib/pipewire-ao-0.3/"

checkout() {
    local repository=$1 commit=$2 directory=$3
    git init --quiet "$directory"
    git -C "$directory" fetch --quiet --depth 1 "https://github.com/DarrylGamroth/$repository.git" "$commit"
    git -C "$directory" checkout --quiet --detach FETCH_HEAD
}
checkout pipewireao-spa-plugins-core 6bb95ba397ce0e15ad1389333c491f7497646dd6 "$destination/core"
checkout pipewireao-spa-plugin-fits e1bceb0bb13070c882388811f603952d6723cb67 "$destination/fits"

export PKG_CONFIG_PATH="$sdk/lib/pkgconfig" LD_LIBRARY_PATH="$sdk/lib"
meson setup "$destination/core-build" "$destination/core" --auto-features=disabled --prefix "$destination/headers"
meson install -C "$destination/core-build" --no-rebuild --tags devel
export PKG_CONFIG_PATH="$destination/headers/share/pkgconfig:$PKG_CONFIG_PATH"
meson setup "$destination/fits-build" "$destination/fits" --auto-features=disabled -Dfits=enabled
meson install -C "$destination/fits-build" --tags fits
test -f "$sdk/lib/spa-ao-0.2/fits/libspa-fits.so"
