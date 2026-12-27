#!/usr/bin/env bash
# Install the public SDK and plugins used by the live coverage checks.
set -euo pipefail

destination=$(realpath -m "${1:?usage: install-fixtures.sh NEW_DIRECTORY}")
mkdir "$destination"
sdk="$destination/sdk"
# Reuse the verified SDK, including its matching queue module. FITS is
# installed into the private copy, never into the developer's installation.
pkg-config --exact-version=5.0.0 libpipewire-ao-5.0
prefix=$(realpath "$(pkg-config --variable=prefix libpipewire-ao-5.0)")
test -f "$prefix/lib/pipewire-ao-5.0/libpipewire-module-queue.so"
mkdir -p "$sdk"/{bin,include,lib/pkgconfig,share}
cp -a "$prefix"/bin/{pipewire-ao,pwao-*} "$sdk/bin/"
cp -a "$prefix"/include/{pipewire-ao-5.0,spa-ao-5.0} "$sdk/include/"
cp -a "$prefix"/lib/{libpipewire-ao-5.0.so*,pipewire-ao-5.0,spa-ao-5.0} "$sdk/lib/"
cp -a "$prefix"/lib/pkgconfig/{libpipewire-ao-5.0,libspa-ao-5.0}.pc "$sdk/lib/pkgconfig/"
cp -a "$prefix/share/pipewire-ao" "$sdk/share/"

checkout() {
    local repository=$1 commit=$2 directory=$3
    git init --quiet "$directory"
    git -C "$directory" fetch --quiet --depth 1 "https://github.com/DarrylGamroth/$repository.git" "$commit"
    git -C "$directory" checkout --quiet --detach FETCH_HEAD
}
checkout pipewireao-spa-plugins-core 2a058522e3ff45c7bc6b8eebb5304b2fb3ee5ea4 "$destination/core"
checkout pipewireao-spa-plugin-fits a50f447f67585efc4e15a32894a6970ab28285ba "$destination/fits"

export PKG_CONFIG_PATH="$sdk/lib/pkgconfig" LD_LIBRARY_PATH="$sdk/lib"
meson setup "$destination/core-build" "$destination/core" --auto-features=disabled --prefix "$destination/headers"
meson install -C "$destination/core-build" --no-rebuild --tags devel
export PKG_CONFIG_PATH="$destination/headers/share/pkgconfig:$PKG_CONFIG_PATH"
meson setup "$destination/fits-build" "$destination/fits" --auto-features=disabled -Dfits=enabled
meson install -C "$destination/fits-build" --tags fits
test -f "$sdk/lib/spa-ao-5.0/fits/libspa-fits.so"
