#!/usr/bin/env bash
# Builds the debug firmware (CONFIG_OPAD_HE_DEBUG, firmware/sdkconfig.hedebug):
# the build that records every key press for a bug report and that the app
# installs from Troubleshooting, Report. It is published with every firmware
# release as opad-firmware-debug.bin.
#
# It builds beside the release firmware, in firmware/build-debug with a
# configuration of its own, so neither build's settings reach the other.
# ESP-IDF v5.5.2 must be exported already (idf.py on PATH).
#
#   scripts/build_debug_firmware.sh    -> firmware/build-debug/opad-firmware.bin
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../firmware"

idf.py -B build-debug -D SDKCONFIG=build-debug/sdkconfig \
    -D "SDKCONFIG_DEFAULTS=sdkconfig.defaults;sdkconfig.hedebug" build

# A debug image that is not one records nothing, and a release image that is
# one costs every pad latency: both are checked here, where they are built
grep -qx 'CONFIG_OPAD_HE_DEBUG=y' build-debug/sdkconfig || {
    echo "ERROR: firmware/build-debug was not built as debug firmware" >&2
    exit 1
}
if [ -f sdkconfig ] && grep -qx 'CONFIG_OPAD_HE_DEBUG=y' sdkconfig; then
    echo "ERROR: firmware/sdkconfig, the release build's, has the debug firmware on" >&2
    exit 1
fi
ls -l build-debug/opad-firmware.bin
