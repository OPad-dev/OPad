#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
FW_MAIN="${REPO_ROOT}/firmware/main"
HOST_TEST_DIR="${SCRIPT_DIR}"
BIN_DIR="${HOST_TEST_DIR}/bin"

mkdir -p "${BIN_DIR}"
cleanup() {
    rm -rf "${BIN_DIR}"
}
trap cleanup EXIT

echo "=== Building and Running Firmware Host Unit Tests ==="

# 1. Debounce tests (P0-2)
echo "[1/40] Running test_debounce..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/debounce.c" \
    "${HOST_TEST_DIR}/test_debounce.c" \
    -o "${BIN_DIR}/test_debounce"
"${BIN_DIR}/test_debounce"

# 2. Counter sync rules tests (P1-1 / §13)
echo "[2/40] Running test_counters..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}/counters" \
    "${FW_MAIN}/counters/counter_sync_rules.c" \
    "${HOST_TEST_DIR}/test_counters.c" \
    -o "${BIN_DIR}/test_counters"

# 3. The counters' NVS checkpoints and host sync, against an in-memory NVS
echo "[3/40] Running test_counters_store..."
gcc -Wall -Wextra -Werror -I "${HOST_TEST_DIR}/nvs_stubs" -I "${FW_MAIN}" -I "${FW_MAIN}/counters" \
    "${FW_MAIN}/counters/counters.c" \
    "${FW_MAIN}/counters/counter_sync_rules.c" \
    "${HOST_TEST_DIR}/test_counters_store.c" \
    -o "${BIN_DIR}/test_counters_store"
"${BIN_DIR}/test_counters_store"
"${BIN_DIR}/test_counters"

# 4. Config validation tests (P0-3)
echo "[4/40] Running test_config..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" -I "${FW_MAIN}/config" \
    "${FW_MAIN}/config/config_validate.c" \
    "${FW_MAIN}/config/he_config_record.c" \
    "${HOST_TEST_DIR}/test_config.c" \
    -o "${BIN_DIR}/test_config"
# Again with the bench debug GPIO on one of the header pins
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" -I "${FW_MAIN}/config" \
    -DCONFIG_OPAD_BENCH_DEBUG_GPIO=1 -DCONFIG_OPAD_BENCH_DEBUG_GPIO_NUM=4 \
    "${FW_MAIN}/config/config_validate.c" \
    "${FW_MAIN}/config/he_config_record.c" \
    "${HOST_TEST_DIR}/test_config.c" \
    -o "${BIN_DIR}/test_config_debug_gpio"
"${BIN_DIR}/test_config_debug_gpio"
"${BIN_DIR}/test_config"

# 5. Diag ring buffer tests (P2-1)
echo "[5/40] Running test_diag..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/diag/diag.c" \
    "${HOST_TEST_DIR}/test_diag.c" \
    -o "${BIN_DIR}/test_diag"
"${BIN_DIR}/test_diag"

# 6. Protocol frame parser tests
echo "[6/40] Running test_frame_parser..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" -I "${FW_MAIN}/protocol" \
    "${FW_MAIN}/protocol/frame_parser.c" \
    "${HOST_TEST_DIR}/test_frame_parser.c" \
    -o "${BIN_DIR}/test_frame_parser"
"${BIN_DIR}/test_frame_parser"

# 7. Pad ownership decision tests (W3-2)
echo "[7/40] Running test_owner..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/config/owner.c" \
    "${HOST_TEST_DIR}/test_owner.c" \
    -o "${BIN_DIR}/test_owner"
"${BIN_DIR}/test_owner"

# 8. Key press log (tap rate, issue #2)
echo "[8/40] Running test_press_log..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/press_log.c" \
    "${HOST_TEST_DIR}/test_press_log.c" \
    -o "${BIN_DIR}/test_press_log"
"${BIN_DIR}/test_press_log"

# 9. Touchscreen swipe classifier
echo "[9/40] Running test_gesture..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/gesture.c" \
    "${HOST_TEST_DIR}/test_gesture.c" \
    -o "${BIN_DIR}/test_gesture"
"${BIN_DIR}/test_gesture"

# 10. Swipe feedback labels
echo "[10/40] Running test_swipe_labels..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/swipe_labels.c" \
    "${HOST_TEST_DIR}/test_swipe_labels.c" \
    -o "${BIN_DIR}/test_swipe_labels"
"${BIN_DIR}/test_swipe_labels"

# 11. Hall Effect decision engine and settings builder
echo "[11/40] Running test_he_rt..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/he_rt.c" \
    "${FW_MAIN}/input/he_params.c" \
    "${HOST_TEST_DIR}/test_he_rt.c" \
    -o "${BIN_DIR}/test_he_rt"
"${BIN_DIR}/test_he_rt"

# 12. Input module swapped while powered
echo "[12/40] Running test_module_watch..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/module_watch.c" \
    "${HOST_TEST_DIR}/test_module_watch.c" \
    -o "${BIN_DIR}/test_module_watch"
"${BIN_DIR}/test_module_watch"

# 13. Hall Effect calibration record tests
echo "[13/40] Running test_he_cal..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/he_cal_record.c" \
    "${FW_MAIN}/config/he_config_record.c" \
    "${HOST_TEST_DIR}/test_he_cal.c" \
    -o "${BIN_DIR}/test_he_cal"
"${BIN_DIR}/test_he_cal"

# 14. Hall Effect calibration capture algorithm tests
echo "[14/40] Running test_he_cal_capture..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/he_cal_capture.c" \
    "${HOST_TEST_DIR}/test_he_cal_capture.c" \
    -o "${BIN_DIR}/test_he_cal_capture"
"${BIN_DIR}/test_he_cal_capture"

# 15. Hall Effect health state machine tests
echo "[15/40] Running test_he_health..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/he_health.c" \
    "${FW_MAIN}/input/he_rt.c" \
    "${FW_MAIN}/input/he_params.c" \
    "${HOST_TEST_DIR}/test_he_health.c" \
    -o "${BIN_DIR}/test_he_health"
"${BIN_DIR}/test_he_health"

# 16. Hall Effect calibration button hit tests
echo "[16/40] Running test_he_cal_button..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/he_cal_button.c" \
    "${HOST_TEST_DIR}/test_he_cal_button.c" \
    -o "${BIN_DIR}/test_he_cal_button"
"${BIN_DIR}/test_he_cal_button"

# 17. Hall Effect calibration runner tests
echo "[17/40] Running test_he_cal_runner..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/he_cal_capture.c" \
    "${FW_MAIN}/input/he_cal_runner.c" \
    "${HOST_TEST_DIR}/test_he_cal_runner.c" \
    -o "${BIN_DIR}/test_he_cal_runner"
"${BIN_DIR}/test_he_cal_runner"

# 18. The ISR accumulator and its 20 ms consumer keep the 4 kHz stream
echo "[18/40] Running test_he_cal_sampling..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/he_cal_capture.c" \
    "${FW_MAIN}/input/he_cal_runner.c" \
    "${HOST_TEST_DIR}/test_he_cal_sampling.c" \
    -o "${BIN_DIR}/test_he_cal_sampling"
"${BIN_DIR}/test_he_cal_sampling"

# 19. Real calibration storage transactions with injected NVS failures
echo "[19/40] Running test_he_cal_storage..."
gcc -Wall -Wextra -Werror -pthread -I "${HOST_TEST_DIR}/cal_stubs" -I "${FW_MAIN}" \
    "${FW_MAIN}/input/he_cal_record.c" \
    "${FW_MAIN}/config/he_config_record.c" \
    "${FW_MAIN}/input/he_cal.c" \
    "${HOST_TEST_DIR}/test_he_cal_storage.c" \
    -o "${BIN_DIR}/test_he_cal_storage"
"${BIN_DIR}/test_he_cal_storage"

# 20. Calibration start and contact/release-cleanup interleavings
echo "[20/40] Running test_he_cal_touch_guard..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${HOST_TEST_DIR}/test_he_cal_touch_guard.c" \
    -o "${BIN_DIR}/test_he_cal_touch_guard"
"${BIN_DIR}/test_he_cal_touch_guard"

# 21. HE reporting completes before calibration acknowledgement
echo "[21/40] Running test_he_cal_barrier..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${HOST_TEST_DIR}/test_he_cal_barrier.c" \
    -o "${BIN_DIR}/test_he_cal_barrier"
"${BIN_DIR}/test_he_cal_barrier"

# 22. Real USB fence with a controllable TinyUSB callback FIFO
echo "[22/40] Running test_usb_report_barrier..."
gcc -Wall -Wextra -Werror -I "${HOST_TEST_DIR}/barrier_stubs" -I "${FW_MAIN}" \
    "${FW_MAIN}/usb/usb_report_barrier.c" \
    "${HOST_TEST_DIR}/test_usb_report_barrier.c" \
    -o "${BIN_DIR}/test_usb_report_barrier"
"${BIN_DIR}/test_usb_report_barrier"

# 23. Which input module an ID reading names
echo "[23/40] Running test_module_id..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/module_id.c" \
    "${HOST_TEST_DIR}/test_module_id.c" \
    -o "${BIN_DIR}/test_module_id"
"${BIN_DIR}/test_module_id"

# 24. ADS7028 SPI frame layout
echo "[24/40] Running test_ads7028..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${HOST_TEST_DIR}/test_ads7028.c" \
    -o "${BIN_DIR}/test_ads7028"
"${BIN_DIR}/test_ads7028"

# 25. Hall Effect V3 frame decode (ADS7028 conversions tagged with their AIN)
echo "[25/40] Running test_he_spi_frame..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/he_spi_frame.c" \
    "${HOST_TEST_DIR}/test_he_spi_frame.c" \
    -o "${BIN_DIR}/test_he_spi_frame"
"${BIN_DIR}/test_he_spi_frame"

# 26. Game keys: the key cards, totals and labels
echo "[26/40] Running test_game_keys..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${HOST_TEST_DIR}/test_game_keys.c" \
    -o "${BIN_DIR}/test_game_keys"
"${BIN_DIR}/test_game_keys"

# 27. The osupad* -> opad* NVS namespace copy at boot
echo "[27/40] Running test_nvs_ns..."
gcc -Wall -Wextra -Werror -I "${HOST_TEST_DIR}/nvs_stubs" -I "${FW_MAIN}" \
    "${FW_MAIN}/config/nvs_ns.c" \
    "${HOST_TEST_DIR}/test_nvs_ns.c" \
    -o "${BIN_DIR}/test_nvs_ns"
"${BIN_DIR}/test_nvs_ns"

# 28. A key change while the host reads nothing is resent when it is back
echo "[28/40] Running test_usb_hid..."
gcc -Wall -Wextra -Werror -I "${HOST_TEST_DIR}/hid_stubs" -I "${FW_MAIN}" -I "${FW_MAIN}/usb" \
    "${FW_MAIN}/usb/usb_hid.c" \
    "${HOST_TEST_DIR}/test_usb_hid.c" \
    -o "${BIN_DIR}/test_usb_hid"
"${BIN_DIR}/test_usb_hid"

# 29. The touchscreen key's state machine
echo "[29/40] Running test_touch_fsm..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/touch_fsm.c" \
    "${FW_MAIN}/input/gesture.c" \
    "${HOST_TEST_DIR}/test_touch_fsm.c" \
    -o "${BIN_DIR}/test_touch_fsm"
"${BIN_DIR}/test_touch_fsm"

# 30. An update over USB that finished is not started over before the restart
echo "[30/40] Running test_ota_usb..."
gcc -Wall -Wextra -Werror -I "${HOST_TEST_DIR}/ota_stubs" -I "${FW_MAIN}" \
    -I "${FW_MAIN}/protocol" -I "${FW_MAIN}/protocol/nanopb" \
    "${FW_MAIN}/ota/ota_usb.c" \
    "${HOST_TEST_DIR}/test_ota_usb.c" \
    -o "${BIN_DIR}/test_ota_usb"
"${BIN_DIR}/test_ota_usb"

# 31. SetConfig's merge: zero keeps, wide values are rejected, never truncated
echo "[31/40] Running test_config_merge..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" -I "${FW_MAIN}/config" -I "${FW_MAIN}/protocol/nanopb" \
    "${FW_MAIN}/config/config_from_proto.c" \
    "${FW_MAIN}/config/config_validate.c" \
    "${FW_MAIN}/config/he_config_record.c" \
    "${HOST_TEST_DIR}/test_config_merge.c" \
    -o "${BIN_DIR}/test_config_merge"
"${BIN_DIR}/test_config_merge"

# 32. The asset pack reader refuses every out-of-bounds header, table and entry
echo "[32/40] Running test_asset_pack..."
gcc -Wall -Wextra -Werror -I "${HOST_TEST_DIR}/asset_stubs" -I "${FW_MAIN}" \
    "${FW_MAIN}/assets/asset_pack.c" \
    "${HOST_TEST_DIR}/test_asset_pack.c" \
    -o "${BIN_DIR}/test_asset_pack"
"${BIN_DIR}/test_asset_pack"

# 33. The calibration flow calibrates and saves with no screen linked at all
echo "[33/40] Running test_he_cal_engine..."
gcc -Wall -Wextra -Werror -pthread -DOPAD_HE_INPUT -I "${HOST_TEST_DIR}/engine_stubs" -I "${FW_MAIN}" \
    -I "${FW_MAIN}/protocol/nanopb" \
    "${FW_MAIN}/ui/he_cal_engine.c" \
    "${FW_MAIN}/input/he_cal_runner.c" \
    "${FW_MAIN}/input/he_cal_capture.c" \
    "${FW_MAIN}/input/he_cal_button.c" \
    "${HOST_TEST_DIR}/test_he_cal_engine.c" \
    -o "${BIN_DIR}/test_he_cal_engine"
"${BIN_DIR}/test_he_cal_engine"

# 34. The trial boot keeps an app-installed image only once the app says Hello
echo "[34/40] Running test_ota_trial..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${HOST_TEST_DIR}/test_ota_trial.c" \
    -o "${BIN_DIR}/test_ota_trial"
"${BIN_DIR}/test_ota_trial"

# 35. The key engine: Hall Effect frames to key decisions, the code the pad runs
echo "[35/40] Running test_key_engine..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/key_engine.c" \
    "${FW_MAIN}/input/debounce.c" \
    "${FW_MAIN}/input/he_rt.c" \
    "${FW_MAIN}/input/he_health.c" \
    "${HOST_TEST_DIR}/test_key_engine.c" \
    -o "${BIN_DIR}/test_key_engine"
"${BIN_DIR}/test_key_engine"

# 36. The host message table: known tags and which run only in IDLE
echo "[36/40] Running test_host_dispatch..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" -I "${FW_MAIN}/protocol/nanopb" \
    "${FW_MAIN}/protocol/host_dispatch.c" \
    "${HOST_TEST_DIR}/test_host_dispatch.c" \
    -o "${BIN_DIR}/test_host_dispatch"
"${BIN_DIR}/test_host_dispatch"

# 37. The calibration lock and start policy (D7)
echo "[37/40] Running test_he_cal_policy..."
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${HOST_TEST_DIR}/test_he_cal_policy.c" \
    -o "${BIN_DIR}/test_he_cal_policy"
"${BIN_DIR}/test_he_cal_policy"

# 38. The key ISR's lock-free 64-bit counters and timestamps
echo "[38/40] Running test_key_counts..."
gcc -Wall -Wextra -Werror -O2 -pthread -I "${FW_MAIN}" \
    "${HOST_TEST_DIR}/test_key_counts.c" \
    -o "${BIN_DIR}/test_key_counts"
"${BIN_DIR}/test_key_counts"

# 39. The OPAN decoder never reads outside the file or writes outside the picture
echo "[39/40] Running test_opan..."
gcc -Wall -Wextra -Werror -fsanitize=address,undefined -I "${REPO_ROOT}/firmware/components/opan/include" \
    "${REPO_ROOT}/firmware/components/opan/opan.c" \
    "${HOST_TEST_DIR}/test_opan.c" \
    -o "${BIN_DIR}/test_opan"
"${BIN_DIR}/test_opan"

# 40. The HE trace firmware's packing and reversal counters, and the replay
# tool (scripts/he_trace.py) on a capture the test makes up
echo "[40/40] Running test_he_trace..."
gcc -Wall -Wextra -Werror -fsanitize=address,undefined -I "${FW_MAIN}" \
    "${FW_MAIN}/input/he_rt.c" \
    "${HOST_TEST_DIR}/test_he_trace.c" \
    -o "${BIN_DIR}/test_he_trace"
"${BIN_DIR}/test_he_trace" "${BIN_DIR}/made_up.hetrace"
gcc -Wall -Wextra -Werror -I "${FW_MAIN}" \
    "${FW_MAIN}/input/he_rt.c" \
    "${FW_MAIN}/input/he_params.c" \
    "${HOST_TEST_DIR}/he_replay.c" -lm \
    -o "${BIN_DIR}/he_replay"
# Keys that move 6, 6 and 12 counts: quiet from 7, 7 and 13 counts up
"${BIN_DIR}/he_replay" still "${BIN_DIR}/made_up.hetrace" 16 | tr '\n' ' ' \
    | grep -q 'K1 .* clean 7 K2 .* clean 7 K3 .* clean 13' \
    || { echo "he_replay still: wrong answer"; exit 1; }
"${BIN_DIR}/he_replay" stats "${BIN_DIR}/made_up.hetrace" | grep -q '^K2 readings 3999 none 1 min 2094 max 2100 p2p 6 ' \
    || { echo "he_replay stats: wrong answer"; exit 1; }
echo "  PASS: he_replay replays a capture through the engine"

# A pad's own readings (Hall Effect V3, 2026-12-06, 0.2 s at 20 kHz): key 3
# pressed hard and fast to the bottom, keys 1 and 2 untouched. Calibrated
# rest/full: 2195/2862, 2197/2920, 2197/2903. The floors and the shake are
# HE_NOISE_LIMITS and HE_NEIGHBOUR_SHAKE (input/he_backend.c).
HARD="${HOST_TEST_DIR}/fixtures/he_v3_hard_press.hetrace"
replay() { "${BIN_DIR}/he_replay" engine "${HARD}" "$@" | tail -n 1; }
expect() {
    local what="$1" want="$2"; shift 2
    local got; got="$(replay "$@")"
    [ "${got}" = "${want}" ] || { echo "he_replay ${what}: got '${got}', want '${want}'"; exit 1; }
}
# The hit shakes the untouched keys: key 2's readings reverse by 38 counts,
# key 1's by 18. Rapid trigger inside its region is quiet from 39 and 19,
# under the 48 the pad reports as what another key's press can move.
"${BIN_DIR}/he_replay" still "${HARD}" 48 | tr '\n' ' ' \
    | grep -q 'K1 .* clean 19 K2 .* clean 39 ' \
    || { echo "he_replay still on a hard press: wrong answer"; exit 1; }
# At rest the shake presses nothing, at the lowest settings the floors allow
# (1 % everywhere: press 64 counts above rest, 12 of movement)
for mode in plain rt cont; do
    expect "untouched key 1 (${mode})" "downs 0 ups 0 ends up" 1 2195 2862 10 10 10 10 10 0 "${mode}" 12 52
    expect "untouched key 2 (${mode})" "downs 0 ups 0 ends up" 2 2197 2920 10 10 10 10 10 0 "${mode}" 12 52
done
# ...and below the floors (a key's "allow below the noise floor") it does
expect "untouched key 2 below the floors" "downs 2 ups 2 ends up" 2 2197 2920 10 10 10 10 10 0 cont 0 0
# The key hit is one press without rapid trigger
expect "the hit key, plain" "downs 1 ups 1 ends up" 3 2197 2903 10 10 10 10 10 0 plain 12 52
# With it, the key bounces at the bottom: three presses at 12 counts of
# movement, two at the 32 the floor was before, one from 10 % of the travel,
# and one at any sensitivity once the bottom dead zone covers where it lands
expect "the hit key, rapid trigger at 12 counts" "downs 3 ups 3 ends up" 3 2197 2903 10 10 10 10 10 0 rt 12 52
expect "the hit key, rapid trigger at 32 counts" "downs 2 ups 2 ends up" 3 2197 2903 10 10 10 10 10 0 rt 32 32
expect "the hit key, rapid trigger at 10 %" "downs 1 ups 1 ends up" 3 2197 2903 10 10 10 100 100 0 rt 12 52
expect "the hit key, a 30 % bottom dead zone" "downs 1 ups 1 ends up" 3 2197 2903 10 10 10 10 10 300 rt 12 52
echo "  PASS: a pad's hard press replays as measured"

echo "=== All firmware host unit tests passed! ==="
