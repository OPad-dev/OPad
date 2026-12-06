// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
/*
 * DeviceToHost builders: HelloAck, status, the acks, the board test, logs,
 * key presses, calibration progress and the HE debug log, each framed and
 * sent by protocol_send_envelope (protocol_link.c).
 */
#include "esp_attr.h"
#include "protocol.h"
#include "protocol_internal.h"
#include "usb/usb_cdc.h"
#include "boards/waveshare_esp32s3_touch_lcd_2/board.h"
#include "config/device_config.h"
#include "input/keypad.h"
#include "input/key_event.h"
#include "input/he_cal.h"
#include "input/he_backend.h"
#include "input/he_debug.h"
#include "input/he_trace.h"
#include "counters/counters.h"
#include "ui/ui.h"
#include "ui/core/ui_anim.h"
#include "runtime/runtime.h"
#include "input/latency_stats.h"
#include "input/press_log.h"
#include "esp_mac.h"
#include "esp_timer.h"
#include "esp_log.h"
#include "esp_app_desc.h"
#include "ota/ota_usb.h"
#include "esp_ota_ops.h"
#include "diag/diag.h"
#include "diag/board_test.h"
#include "freertos/FreeRTOS.h"
#include "freertos/portmacro.h"
#include <string.h>

static const char *TAG = "protocol";

// UI producers publish the latest progress; only the CDC task frames/writes it.
// This keeps framing state, output sequence and whole-frame TX single-owner.
static portMUX_TYPE s_progress_lock = portMUX_INITIALIZER_UNLOCKED;
static opad_HeCalibrationProgress s_progress;
static bool s_progress_pending;

static void get_device_mac_string(char *buf, size_t max_len)
{
    uint8_t mac[6] = {0};
    esp_read_mac(mac, ESP_MAC_WIFI_STA);
    snprintf(buf, max_len, "OPAD-%02X%02X%02X%02X%02X%02X",
             mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]);
}

static void fill_he_settings(opad_HeKeySettings *o, const he_key_settings_t *k)
{
    o->actuation = k->actuation;
    o->release_hyst = k->release_hyst;
    o->top_reset = k->top_reset;
    o->rt_press = k->rt_press;
    o->rt_release = k->rt_release;
    o->has_bottom_dead_zone = true;
    o->bottom_dead_zone = k->bottom_dz;
    o->has_allow_below_noise_floor = true;
    o->allow_below_noise_floor = k->no_floor;
    o->rt_mode = !k->rapid_trigger ? opad_HeRtMode_HE_RT_MODE_OFF :
        k->continuous ? opad_HeRtMode_HE_RT_MODE_CONTINUOUS :
        opad_HeRtMode_HE_RT_MODE_NORMAL;
}

static void fill_config_payload(opad_ConfigPayload *out, const device_config_data_t *cfg)
{
    out->key1_hid_usage = cfg->key1_usage;
    out->key2_hid_usage = cfg->key2_usage;
    out->debounce_us = cfg->debounce_us;
    out->brightness = cfg->brightness;
    out->display_sleep_seconds = cfg->sleep_s;
    out->gameplay_display_hz = cfg->gameplay_display_hz ? cfg->gameplay_display_hz : 10;
    out->press_color_rgb = 0;
    out->key1_gpio = cfg->key1_gpio;
    out->key2_gpio = cfg->key2_gpio;
    out->swipe_left_action = (opad_SwipeAction)cfg->swipe_left_action;
    out->swipe_right_action = (opad_SwipeAction)cfg->swipe_right_action;
    out->swipe_left_key = cfg->swipe_left_key;
    out->swipe_right_key = cfg->swipe_right_key;
    out->swipe_up_action = (opad_SwipeAction)cfg->swipe_up_action;
    out->swipe_down_action = (opad_SwipeAction)cfg->swipe_down_action;
    out->swipe_up_key = cfg->swipe_up_key;
    out->swipe_down_key = cfg->swipe_down_key;
    out->swipe_up_modifiers = cfg->swipe_mods[0];
    out->swipe_down_modifiers = cfg->swipe_mods[1];
    out->swipe_left_modifiers = cfg->swipe_mods[2];
    out->swipe_right_modifiers = cfg->swipe_mods[3];

    he_key_settings_t he_keys[HE_KEYS_MAX];
    device_config_get_he(he_keys);
    out->has_key1_he = true;
    fill_he_settings(&out->key1_he, &he_keys[0]);
    out->has_key2_he = true;
    fill_he_settings(&out->key2_he, &he_keys[1]);
    out->has_key3_he = true;
    fill_he_settings(&out->key3_he, &he_keys[2]);
    device_config_ext_t ext;
    device_config_get_ext(&ext);
    out->has_key3_hid_usage = true;
    out->key3_hid_usage = ext.key3_usage;
    out->has_game_keys = true;
    out->game_keys = ext.game_keys;
}

static opad_InputModule input_module_to_proto(board_module_type_t m);

esp_err_t protocol_send_hello_ack(uint32_t seq)
{
    counters_snapshot_t snap;
    counters_get(&snap);

    char dev_id[32];
    get_device_mac_string(dev_id, sizeof(dev_id));

    opad_DeviceToHost msg = opad_DeviceToHost_init_zero;
    msg.sequence_number = seq ? seq : protocol_next_sequence();
    const esp_app_desc_t *app_desc = esp_app_get_description();
    msg.which_payload = opad_DeviceToHost_hello_ack_tag;
    msg.payload.hello_ack.protocol_version = opad_ProtocolVersion_PROTOCOL_VERSION_V1;
    strncpy(msg.payload.hello_ack.firmware_version, app_desc->version, sizeof(msg.payload.hello_ack.firmware_version) - 1);
#ifdef CONFIG_OPAD_HE_DEBUG
    // Never mistaken for a release build, in the app or in a bug report
    strncat(msg.payload.hello_ack.firmware_version, "+hedebug",
            sizeof(msg.payload.hello_ack.firmware_version) - 1 - strlen(msg.payload.hello_ack.firmware_version));
#endif
    strncpy(msg.payload.hello_ack.board_profile, "waveshare_esp32s3_touch_lcd_2", sizeof(msg.payload.hello_ack.board_profile) - 1);
    strncpy(msg.payload.hello_ack.device_id, dev_id, sizeof(msg.payload.hello_ack.device_id) - 1);
    msg.payload.hello_ack.counter_generation = snap.generation;
    msg.payload.hello_ack.lifetime_key1 = snap.lifetime_key1;
    msg.payload.hello_ack.lifetime_key2 = snap.lifetime_key2;
    // §W3-2: all zero until a host claims the pad, which is what the host
    // reads as "unclaimed" and claims silently on first connect (§W3-3)
    msg.payload.hello_ack.owner_id.size = OWNER_ID_LEN;
    device_config_get_owner(msg.payload.hello_ack.owner_id.bytes);

    // §U-3a: which of the two OTA slots this image booted from. A pad still on
    // the old single-app layout answers "factory"; the host uses this to tell
    // an OTA-capable pad from one that needs a serial reflash first.
    const esp_partition_t *running = esp_ota_get_running_partition();
    if (running) {
        strncpy(msg.payload.hello_ack.running_partition, running->label,
                sizeof(msg.payload.hello_ack.running_partition) - 1);
    }

    device_config_data_t cfg;
    device_config_get(&cfg);
    msg.payload.hello_ack.has_current_config = true;
    fill_config_payload(&msg.payload.hello_ack.current_config, &cfg);
    // KeyPressBatch is sent while a map is played (issue #2)
    msg.payload.hello_ack.key_press_times = true;
    // Answers run_board_test
    msg.payload.hello_ack.board_test = true;
    // Plays PlayAnimation (issue #3)
    msg.payload.hello_ack.builtin_animations = UI_ANIM_BUILTIN_COUNT;
    msg.payload.hello_ack.restart = true;
    // Shows UI_FLAG_PER_SECOND tap rates in KPS (issue #8)
    msg.payload.hello_ack.tap_rate_per_second = true;
    msg.payload.hello_ack.frame_crc = protocol_link_crc_answer();
    msg.payload.hello_ack.claim_ownership_ack = true;
    // Takes a new image over this connection (ota/ota_usb.c)
    msg.payload.hello_ack.ota_chunk_max = OTA_USB_CHUNK_MAX;
    // Hosts show the key pin settings only without a module (hand-wired)
    msg.payload.hello_ack.input_module = input_module_to_proto(board_boot_module());
#ifdef OPAD_HE_INPUT
    msg.payload.hello_ack.he_input = true;
    msg.payload.hello_ack.he_calibration = he_backend_running();
    msg.payload.hello_ack.he_live = he_backend_running();
    msg.payload.hello_ack.key_count = he_backend_running() ? he_backend_key_count() : keypad_key_count();
#else
    msg.payload.hello_ack.key_count = keypad_key_count();
    msg.payload.hello_ack.he_input = false;
    msg.payload.hello_ack.he_calibration = false;
#endif

    ESP_LOGI(TAG, "Sending HelloAck to host (Firmware: %s, Gen: %lu, Partition: %s, K1: GPIO%lu, K2: GPIO%lu)",
             app_desc->version, (unsigned long)snap.generation,
             msg.payload.hello_ack.running_partition,
             (unsigned long)cfg.key1_gpio, (unsigned long)cfg.key2_gpio);
    return protocol_send_envelope(&msg);
}

esp_err_t protocol_send_status(void)
{
    counters_snapshot_t snap;
    counters_get(&snap);

    opad_DeviceToHost msg = opad_DeviceToHost_init_zero;
    msg.sequence_number = protocol_next_sequence();
    msg.which_payload = opad_DeviceToHost_status_tag;
    msg.payload.status.uptime_seconds = runtime_get_uptime_seconds();
    msg.payload.status.state = (opad_DeviceState)runtime_get_state();
    msg.payload.status.brightness = board_backlight_get();
    msg.payload.status.display_asleep = ui_is_asleep();
    msg.payload.status.lifetime_key1 = snap.lifetime_key1;
    msg.payload.status.lifetime_key2 = snap.lifetime_key2;
    key_event_get_map_presses(&msg.payload.status.map_key1, &msg.payload.status.map_key2);
    msg.payload.status.lifetime_key3 = snap.lifetime_key3;
    msg.payload.status.map_key3 = key_event_get_map_key3();

    latency_stats_t lat;
    latency_stats_get(&lat);
    msg.payload.status.latency_samples = lat.samples;
    msg.payload.status.latency_p50_us = lat.p50_us;
    msg.payload.status.latency_p99_us = lat.p99_us;
    msg.payload.status.latency_p999_us = lat.p999_us;
    msg.payload.status.latency_max_us = lat.max_us;
    msg.payload.status.hid_deferred_reports = lat.deferred_reports;
    msg.payload.status.display_ok = ui_is_ok();
    msg.payload.status.nvs_ok = counters_is_nvs_ok();
    msg.payload.status.nvs_writes = counters_get_nvs_writes();

    if (he_backend_running()) {
        // As the engine sees them: a key whose magnet faces the other way is
        // reported mirrored, with full above rest like every other (he_params.h)
        he_calibration_t cal[HE_KEYS_MAX];
        he_cal_get_all(cal);
        for (int k = 0; k < HE_KEYS_MAX; k++) {
            cal[k] = he_cal_rising(&cal[k]);
        }
        opad_HeCalibrationStatus *hc = &msg.payload.status.he_calibration;
        msg.payload.status.has_he_calibration = true;
        hc->key1_calibrated = cal[0].valid;
        hc->key1_rest = cal[0].rest >= 0 ? (uint32_t)cal[0].rest : 0;
        hc->key1_full = cal[0].full >= 0 ? (uint32_t)cal[0].full : 0;
        hc->key2_calibrated = cal[1].valid;
        hc->key2_rest = cal[1].rest >= 0 ? (uint32_t)cal[1].rest : 0;
        hc->key2_full = cal[1].full >= 0 ? (uint32_t)cal[1].full : 0;
        hc->key3_calibrated = cal[2].valid;
        hc->key3_rest = cal[2].rest >= 0 ? (uint32_t)cal[2].rest : 0;
        hc->key3_full = cal[2].full >= 0 ? (uint32_t)cal[2].full : 0;
        he_backend_stats_t hs;
        he_backend_get_stats(&hs);
        hc->has_health = true;
        hc->health.frames = hs.frames;
        hc->health.late_frames = hs.late_frames;
        hc->health.long_gaps = hs.long_gaps;
        hc->health.max_gap_us = hs.max_gap_us;
        hc->health.crc_errors = hs.crc_errors;
        hc->health.spi_errors = hs.spi_errors;
        hc->health.foreign_words = hs.foreign_words;
        hc->health.railed_samples = hs.railed_samples;
        hc->health.key_faults = hs.key_faults;
        hc->health.stalls = hs.stalls;
        hc->health.restarts = hs.restarts;
        hc->health.max_read_us = hs.max_read_us;
        hc->health.faulted_keys = hs.faulted;
        hc->health.mirrored_keys = hs.mirrored;
        msg.payload.status.he_calibration.is_locked = he_backend_is_locked();
        msg.payload.status.he_calibration.is_calibrating = he_backend_is_calibrating();
        he_limits_t floors = he_backend_noise_floors();
        msg.payload.status.he_calibration.noise_floor_rest = (uint32_t)floors.min_top_reset;
        msg.payload.status.he_calibration.noise_floor_movement = (uint32_t)floors.min_movement;
        msg.payload.status.he_calibration.neighbour_shake = (uint32_t)he_backend_neighbour_shake();
        // he_params_build keeps the press point and shortens what is under it
        msg.payload.status.he_calibration.actuation_kept = true;
    }

    return protocol_send_envelope(&msg);
}

esp_err_t protocol_send_config_ack(uint32_t seq, bool success, const char *text)
{
    device_config_data_t cfg;
    device_config_get(&cfg);

    opad_DeviceToHost msg = opad_DeviceToHost_init_zero;
    msg.sequence_number = seq ? seq : protocol_next_sequence();
    msg.which_payload = opad_DeviceToHost_config_ack_tag;
    msg.payload.config_ack.success = success;
    if (text) {
        strncpy(msg.payload.config_ack.message, text, sizeof(msg.payload.config_ack.message) - 1);
    }
    msg.payload.config_ack.has_current_config = true;
    fill_config_payload(&msg.payload.config_ack.current_config, &cfg);

    return protocol_send_envelope(&msg);
}

void protocol_send_claim_ownership_ack(uint32_t seq, esp_err_t err)
{
    opad_DeviceToHost msg = opad_DeviceToHost_init_zero;
    msg.sequence_number = seq ? seq : protocol_next_sequence();
    msg.which_payload = opad_DeviceToHost_claim_ownership_ack_tag;
    msg.payload.claim_ownership_ack.success = err == ESP_OK;
    const char *text = err == ESP_OK ? "Owner recorded"
                     : err == ESP_ERR_INVALID_STATE ? "Refused: a map is running"
                     : err == ESP_ERR_INVALID_SIZE || err == ESP_ERR_INVALID_ARG ? "Refused: invalid owner id"
                     : "Could not save the owner";
    strncpy(msg.payload.claim_ownership_ack.message, text,
            sizeof(msg.payload.claim_ownership_ack.message) - 1);
    protocol_send_envelope(&msg);
}

esp_err_t protocol_send_counter_sync_resp(uint32_t seq, bool success, const char *msg_text)
{
    counters_snapshot_t snap;
    counters_get(&snap);

    char dev_id[32];
    get_device_mac_string(dev_id, sizeof(dev_id));

    opad_DeviceToHost msg = opad_DeviceToHost_init_zero;
    msg.sequence_number = seq ? seq : protocol_next_sequence();
    msg.which_payload = opad_DeviceToHost_counter_sync_resp_tag;
    msg.payload.counter_sync_resp.success = success;
    if (msg_text && msg_text[0]) {
        strncpy(msg.payload.counter_sync_resp.message, msg_text, sizeof(msg.payload.counter_sync_resp.message) - 1);
    }
    msg.payload.counter_sync_resp.has_synchronized_state = true;
    strncpy(msg.payload.counter_sync_resp.synchronized_state.device_id, dev_id, sizeof(msg.payload.counter_sync_resp.synchronized_state.device_id) - 1);
    msg.payload.counter_sync_resp.synchronized_state.counter_generation = snap.generation;
    msg.payload.counter_sync_resp.synchronized_state.lifetime_key1 = snap.lifetime_key1;
    msg.payload.counter_sync_resp.synchronized_state.lifetime_key2 = snap.lifetime_key2;

    return protocol_send_envelope(&msg);
}

esp_err_t protocol_send_layout_ack(uint32_t seq, uint32_t screen, bool success, const char *text)
{
    opad_DeviceToHost msg = opad_DeviceToHost_init_zero;
    msg.sequence_number = seq ? seq : protocol_next_sequence();
    msg.which_payload = opad_DeviceToHost_layout_ack_tag;
    msg.payload.layout_ack.screen = screen;
    msg.payload.layout_ack.success = success;
    if (text) {
        strncpy(msg.payload.layout_ack.message, text, sizeof(msg.payload.layout_ack.message) - 1);
    }
    return protocol_send_envelope(&msg);
}

esp_err_t protocol_send_detect_pin_resp(uint32_t seq, uint32_t key_id, uint32_t gpio, bool success)
{
    opad_DeviceToHost msg = opad_DeviceToHost_init_zero;
    msg.sequence_number = seq ? seq : protocol_next_sequence();
    msg.which_payload = opad_DeviceToHost_detect_pin_resp_tag;
    msg.payload.detect_pin_resp.key_id = key_id;
    msg.payload.detect_pin_resp.gpio = gpio;
    msg.payload.detect_pin_resp.success = success;
    return protocol_send_envelope(&msg);
}

static opad_InputModule input_module_to_proto(board_module_type_t m)
{
    switch (m) {
    case BOARD_MODULE_PROTOTYPE: return opad_InputModule_INPUT_MODULE_HALL_EFFECT;
    case BOARD_MODULE_HE_V3: return opad_InputModule_INPUT_MODULE_HALL_EFFECT_V3;
    case BOARD_MODULE_MX_V3: return opad_InputModule_INPUT_MODULE_MX_V3;
    default:              return opad_InputModule_INPUT_MODULE_NONE;
    }
}

static void fill_he_adc(const he_adc_test_t *a, opad_BoardTestResult *out)
{
    out->has_he_adc = true;
    opad_HeAdcTest *t = &out->he_adc;
    t->ran = a->ran;
    strncpy(t->message, a->message, sizeof(t->message) - 1);
    t->sclk_hz = a->sclk_hz;
    t->status_after_reset = a->status_after_reset;
    t->status_after_clear = a->status_after_clear;
    t->walk_writes = a->walk_writes;
    t->walk_mismatches = a->walk_mismatches;
    t->walk_wrong_bits = a->walk_wrong_bits;
    t->cal_done = a->cal_done;
    t->status_end = a->status_end;
    for (int i = 0; i < a->speed_count && i < (int)(sizeof(t->speeds) / sizeof(t->speeds[0])); i++) {
        t->speeds[i] = (opad_HeAdcSpeed){
            .sclk_hz = a->speeds[i].sclk_hz,
            .frames = a->speeds[i].frames,
            .errors = a->speeds[i].errors,
        };
        t->speeds_count++;
    }
    for (int i = 0; i < a->channel_count && i < (int)(sizeof(t->channels) / sizeof(t->channels[0])); i++) {
        const he_adc_channel_t *c = &a->channels[i];
        t->channels[i] = (opad_HeAdcChannel){
            .ain = c->ain,
            .samples = c->samples,
            .min = c->min,
            .max = c->max,
            .mean_x16 = c->mean_x16,
            .noise_x100 = c->noise_x100,
        };
        t->channels_count++;
    }
}

esp_err_t protocol_send_board_test(uint32_t seq, const char *refusal)
{
    opad_DeviceToHost msg = opad_DeviceToHost_init_zero;
    msg.sequence_number = seq ? seq : protocol_next_sequence();
    msg.which_payload = opad_DeviceToHost_board_test_tag;
    opad_BoardTestResult *out = &msg.payload.board_test;

    static board_test_result_t r;  // protocol task only; keeps ~250 bytes off its stack
    esp_err_t err = ESP_OK;
    if (refusal) {
        strncpy(out->message, refusal, sizeof(out->message) - 1);
    } else if (runtime_get_state() != OPAD_STATE_IDLE) {
        // It reconfigures pins and ignores key edges for a moment: never in a map
        strncpy(out->message, "not while a map is played", sizeof(out->message) - 1);
    } else if ((err = board_test_run(&r)) != ESP_OK) {
        snprintf(out->message, sizeof(out->message), "test failed to run: %s", esp_err_to_name(err));
    } else {
        out->ran = true;
        out->boot_module = input_module_to_proto(r.boot_module);
        out->module = input_module_to_proto(r.module);
        out->id_mv = r.id_mv;
        out->id_loaded_mv = r.id_loaded_mv;
        out->reverse_probe_mv = -1;  // a prototype cable's probe: no longer run
        out->key1_gpio = r.key1_gpio;
        out->key2_gpio = r.key2_gpio;
        out->keys_enabled = r.keys_enabled;
        out->tested_gpios = r.tested_gpios;
        out->high_with_pullup = r.high_with_pullup;
        out->high_with_pulldown = r.high_with_pulldown;
        out->cable_reversed = r.cable_reversed;
        if (r.he_adc_present) {
            fill_he_adc(&r.he_adc, out);
        }
    }
    return protocol_send_envelope(&msg);
}

esp_err_t protocol_send_log_batch(void)
{
    if (!usb_cdc_is_connected()) {
        return ESP_ERR_INVALID_STATE;
    }

    uint32_t dropped = 0;
    diag_entry_t entries[8];
    size_t count = diag_drain(entries, 8, &dropped);

    // If there was an overflow drop, and we have space in this batch, synthesize an overflow event
    if (dropped > 0 && count < 8) {
        entries[count].timestamp_ms = (uint32_t)(esp_timer_get_time() / 1000);
        entries[count].event_id = DIAG_EVENT_BUFFER_OVERFLOW;
        entries[count].level = 2; // WARN
        entries[count].arg0 = dropped;
        entries[count].arg1 = 0;
        count++;
    }

    if (count == 0) {
        return ESP_OK;
    }

    opad_DeviceToHost msg = opad_DeviceToHost_init_zero;
    msg.sequence_number = protocol_next_sequence();
    msg.which_payload = opad_DeviceToHost_log_batch_tag;
    msg.payload.log_batch.events_count = (pb_size_t)count;

    for (size_t i = 0; i < count; i++) {
        msg.payload.log_batch.events[i].timestamp_ms = entries[i].timestamp_ms;
        msg.payload.log_batch.events[i].level = (opad_LogLevel)entries[i].level;
        msg.payload.log_batch.events[i].event_id = entries[i].event_id;
        msg.payload.log_batch.events[i].arg0 = entries[i].arg0;
        msg.payload.log_batch.events[i].arg1 = entries[i].arg1;
        msg.payload.log_batch.events[i].tag[0] = '\0';
        msg.payload.log_batch.events[i].message[0] = '\0';
    }

    return protocol_send_envelope(&msg);
}

void protocol_drain_diag_logs(void)
{
    if (!usb_cdc_is_connected() || !protocol_host_framing_known()) {
        return;
    }
    if (runtime_get_state() != OPAD_STATE_IDLE) {
        return;
    }

    uint32_t outlier_max = 0;
    uint32_t outlier_count = 0;
    if (latency_stats_drain_outlier(&outlier_max, &outlier_count)) {
        diag_record(DIAG_EVENT_LATENCY_OUTLIER, 2 /* WARN */, outlier_max, outlier_count);
    }

    static int64_t s_last_drain_us = 0;
    int64_t now_us = esp_timer_get_time();
    if (now_us - s_last_drain_us < 1000000) { // 1 second rate limit
        return;
    }
    s_last_drain_us = now_us;

    for (int b = 0; b < 8 && diag_available() > 0; b++) {
        if (protocol_send_log_batch() != ESP_OK) {
            break;
        }
    }
}

void protocol_send_key_presses(void)
{
    // Only a played map's presses are wanted; outside one, or with nobody to
    // send to, they are dropped so the log is empty when the next map starts
    if (!usb_cdc_is_connected() || !protocol_host_framing_known() ||
        runtime_get_state() != OPAD_STATE_PLAYING) {
        press_log_clear();
        return;
    }
    static uint32_t s_dropped;
    while (press_log_pending() > 0) {
        static press_log_entry_t entries[32];  // protocol task only
        size_t n = press_log_drain(entries, 32, &s_dropped);
        opad_DeviceToHost msg = opad_DeviceToHost_init_zero;
        msg.sequence_number = protocol_next_sequence();
        msg.which_payload = opad_DeviceToHost_key_presses_tag;
        opad_KeyPressBatch *batch = &msg.payload.key_presses;
        batch->now_us = (uint64_t)esp_timer_get_time();
        batch->presses_count = (pb_size_t)n;
        for (size_t i = 0; i < n; i++) {
            batch->presses[i].key = entries[i].key;
            batch->presses[i].t_us = (uint64_t)entries[i].t_us;
        }
        batch->dropped = s_dropped;
        if (protocol_send_envelope(&msg) != ESP_OK) {
            // The CDC FIFO is full: these presses are gone, and the host is told
            s_dropped += (uint32_t)n;
            return;
        }
        s_dropped = 0;
    }
}

void protocol_send_ota_status(ota_usb_reply_t r)
{
    opad_DeviceToHost out = opad_DeviceToHost_init_zero;
    out.sequence_number = protocol_next_sequence();
    out.which_payload = opad_DeviceToHost_ota_status_tag;
    out.payload.ota_status.stage = r.stage;
    out.payload.ota_status.written = r.written;
    if (r.message) {
        strncpy(out.payload.ota_status.message, r.message, sizeof(out.payload.ota_status.message) - 1);
    }
    protocol_send_envelope(&out);
}

esp_err_t protocol_send_he_calibration_progress(const opad_HeCalibrationProgress *prog)
{
    if (!prog) {
        return ESP_ERR_INVALID_ARG;
    }
    portENTER_CRITICAL(&s_progress_lock);
    s_progress = *prog;
    s_progress_pending = true;
    portEXIT_CRITICAL(&s_progress_lock);
    return ESP_OK;
}

void protocol_poll_he_calibration(void)
{
    opad_DeviceToHost msg = opad_DeviceToHost_init_zero;
    portENTER_CRITICAL(&s_progress_lock);
    bool pending = s_progress_pending;
    msg.payload.he_calibration_progress = s_progress;
    s_progress_pending = false;
    portEXIT_CRITICAL(&s_progress_lock);
    if (!pending) return;
    msg.sequence_number = protocol_next_sequence();
    msg.which_payload = opad_DeviceToHost_he_calibration_progress_tag;
    if (protocol_send_envelope(&msg) != ESP_OK) {
        portENTER_CRITICAL(&s_progress_lock);
        if (!s_progress_pending) {
            s_progress = msg.payload.he_calibration_progress;
            s_progress_pending = true;
        }
        portEXIT_CRITICAL(&s_progress_lock);
    }
}

void protocol_tx_on_disconnect(void)
{
    portENTER_CRITICAL(&s_progress_lock);
    s_progress_pending = false;
    portEXIT_CRITICAL(&s_progress_lock);
}

#ifdef CONFIG_OPAD_HE_DEBUG
static esp_err_t send_debug_lines(const he_debug_line_t *lines, size_t n)
{
    opad_DeviceToHost msg = opad_DeviceToHost_init_zero;
    msg.sequence_number = protocol_next_sequence();
    msg.which_payload = opad_DeviceToHost_log_batch_tag;
    msg.payload.log_batch.events_count = (pb_size_t)n;
    for (size_t i = 0; i < n; i++) {
        opad_LogEvent *ev = &msg.payload.log_batch.events[i];
        ev->timestamp_ms = lines[i].ms;
        ev->level = (opad_LogLevel)lines[i].level;
        ev->event_id = 0;  // text event: the host shows `message`
        strncpy(ev->tag, lines[i].tag, sizeof(ev->tag) - 1);
        strncpy(ev->message, lines[i].msg, sizeof(ev->message) - 1);
    }
    return protocol_send_envelope(&msg);
}
#endif

void protocol_send_he_debug_logs(void)
{
#ifdef CONFIG_OPAD_HE_DEBUG
    // Debug firmware: in every state, a map included; that is the point of it
    if (!usb_cdc_is_connected() || !protocol_host_framing_known()) {
        return;
    }
    for (int b = 0; b < 8 && he_debug_pending(); b++) {
        he_debug_line_t lines[8];
        size_t n = he_debug_take(lines, 8);
        if (send_debug_lines(lines, n) != ESP_OK) {
            return;
        }
    }
#ifdef CONFIG_OPAD_HE_TRACE
    // A finished capture, as fast as the port takes it. Lines count as sent
    // only once the port has them, so a full port loses none.
    for (int b = 0; b < 24; b++) {
        he_debug_line_t lines[8];
        size_t n = he_trace_dump_peek(lines, 8);
        if (n == 0 || send_debug_lines(lines, n) != ESP_OK) {
            return;
        }
        he_trace_dump_commit(n);
    }
#endif
#endif
}
