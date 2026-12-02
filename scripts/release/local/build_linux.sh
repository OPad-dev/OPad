#!/usr/bin/env bash
set -euo pipefail

# -----------------------------------------------------------------------------
# Runs inside Dockerfile.linux (started by release_local.sh): the steps of
# release-app.yml's Linux job, writing the staged files to $OUT.
# -----------------------------------------------------------------------------

: "${OUT:?}" "${VERSION:?}"
ESPFLASH_VERSION="${ESPFLASH_VERSION:-4.6.0}"
ESPFLASH_COMMIT="${ESPFLASH_COMMIT:-$(sed -n 's/^ESPFLASH_COMMIT ?= //p' Makefile)}"
export OPAD_REQUIRE_UI_PREVIEW=1

make tosu
make lvgl
export OPAD_LVGL_DIR="$PWD/build/lvgl"

cargo zigbuild --release --locked --bins \
    --manifest-path desktop/Cargo.toml --target x86_64-unknown-linux-gnu.2.31
mkdir -p desktop/target/release
cp desktop/target/x86_64-unknown-linux-gnu/release/{opad-daemon,opad-gui,opadctl,opad-update-helper} desktop/target/release/

# Upstream's Linux espflash needs glibc 2.34; the packages carry one built
# against 2.31, as in CI
if [ ! -x build/espflash/espflash ]; then
    rm -rf build/espflash-src
    git clone --depth 1 --branch "v${ESPFLASH_VERSION}" https://github.com/esp-rs/espflash.git build/espflash-src
    [ "$(git -C build/espflash-src rev-parse HEAD)" = "${ESPFLASH_COMMIT}" ] || \
        { echo "espflash v${ESPFLASH_VERSION} is not at ${ESPFLASH_COMMIT}" >&2; exit 1; }
    (cd build/espflash-src && cargo zigbuild --release --locked -p espflash --target x86_64-unknown-linux-gnu.2.31)
    mkdir -p build/espflash
    install -m 755 build/espflash-src/target/x86_64-unknown-linux-gnu/release/espflash build/espflash/espflash
fi

OPAD_PREBUILT=1 ./scripts/release/build_packages.sh

# The same glibc ceilings the release checks, on what was packaged
scripts/release/assert_glibc.sh 2.31 desktop/target/release/{opad-daemon,opad-gui,opadctl,opad-update-helper} build/espflash/espflash
scripts/release/assert_glibc.sh 2.28 build/tosu/tosu

if [ "${SKIP_TESTS:-0}" != 1 ]; then
    scripts/release/test_packages.sh ubuntu:22.04 debian:12 fedora:43
fi

make notices
make tosu-source
make lazer-calculator-source

# The same names release-app.yml publishes
mkdir -p "$OUT"
cp dist/*.deb "$OUT/OPad-Linux-Debian-Ubuntu-${VERSION}.deb"
cp dist/*.rpm "$OUT/OPad-Linux-Fedora-${VERSION}.rpm"
cp dist/*.AppImage "$OUT/OPad-Linux-${VERSION}.AppImage"
cp dist/Source-*.tar.gz "$OUT/"
