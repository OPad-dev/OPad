// The calibration flow (ui/he_cal_engine.c) runs with no screen at all: no
// LVGL is linked here. An app start, the frames' samples and the 20 ms tick
// are enough to calibrate and save (review F3-02), and the app's Cancel ends
// only a run the app started (F3-05).
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "ui/he_cal_engine.h"
#include "input/he_backend.h"
#include "input/he_cal.h"
#include "input/touch_retry.h"
#include "usb/usb_cdc.h"
#include "protocol/protocol.h"
#include "runtime/runtime.h"
#include "esp_timer.h"

// ---- the pad around the engine ----
static int64_t s_now;
static bool s_calibrating;
static bool s_valid;  // the saved calibration is valid (the pad is unlocked)
static int s_finished, s_cancelled;
static he_calibration_t s_saved[HE_KEYS_MAX];
static opad_HeCalibrationProgress s_last;
static int s_progress_count;

int64_t esp_timer_get_time(void) { return s_now; }
bool he_backend_running(void) { return true; }
uint8_t he_backend_key_count(void) { return 2; }
bool he_backend_is_calibrating(void) { return s_calibrating; }
bool he_backend_is_locked(void) { return !s_valid; }
esp_err_t he_backend_start_calibration(void)
{
    s_calibrating = true;
    return ESP_OK;
}
void he_backend_cancel_calibration(void)
{
    s_calibrating = false;
    s_cancelled++;
}
esp_err_t he_backend_finish_calibration(const he_calibration_t r[HE_KEYS_MAX])
{
    memcpy(s_saved, r, sizeof(s_saved));
    s_calibrating = false;
    s_valid = true;
    s_finished++;
    return ESP_OK;
}
void he_cal_get_all(he_calibration_t out[HE_KEYS_MAX]) { memset(out, 0, sizeof(he_calibration_t) * HE_KEYS_MAX); }
bool touch_retry_reserve_calibration(void) { return true; }
void touch_retry_finish_calibration_start(void) {}
bool usb_cdc_is_connected(void) { return true; }
opad_state_t runtime_get_state(void) { return OPAD_STATE_IDLE; }
esp_err_t protocol_send_he_calibration_progress(const opad_HeCalibrationProgress *p)
{
    s_last = *p;
    s_progress_count++;
    return ESP_OK;
}

// The frames: rest, then five strokes of key 1, then five of key 2, at 4 kHz
#define REST 2080
#define PEAK 2560
static int32_t s_stream[8192][2];
static int s_stream_len, s_stream_pos;
static he_cal_samples_t s_samples;

static void push(int32_t k1, int32_t k2)
{
    assert(s_stream_len < 8192);
    s_stream[s_stream_len][0] = k1;
    s_stream[s_stream_len][1] = k2;
    s_stream_len++;
}

static void build_stream(void)
{
    s_stream_len = s_stream_pos = 0;
    for (int i = 0; i < 400; i++) push(REST, REST);
    for (int key = 0; key < 2; key++) {
        for (int n = 0; n < 5; n++) {
            for (int32_t v = REST; v <= PEAK; v += 30) push(key ? REST : v, key ? v : REST);
            for (int i = 0; i < 12; i++) push(key ? REST : PEAK, key ? PEAK : REST);
            for (int32_t v = PEAK; v >= REST; v -= 30) push(key ? REST : v, key ? v : REST);
            for (int i = 0; i < 40; i++) push(REST, REST);
        }
    }
}

// What the frame ISR captured in the last 20 ms: 80 samples
const he_cal_samples_t *he_backend_take_cal_samples(void)
{
    he_cal_samples_reset(&s_samples);
    for (int i = 0; i < 80 && s_stream_pos < s_stream_len; i++, s_stream_pos++) {
        const int32_t raw[HE_KEYS_MAX] = {s_stream[s_stream_pos][0], s_stream[s_stream_pos][1], 0};
        he_cal_samples_push(&s_samples, raw, 2);
    }
    return &s_samples;
}

static void run_ticks(int n)
{
    for (int i = 0; i < n; i++) {
        s_now += 20000;
        he_cal_engine_tick(s_now);
    }
}

static void test_headless_app_calibration_saves(void)
{
    build_stream();
    he_cal_engine_set_app_capable(true);
    assert(he_cal_engine_start_calibration(true));
    assert(s_calibrating && s_last.stage == opad_HeCalStage_HE_CAL_STAGE_REST);
    run_ticks(s_stream_len / 80 + 2);
    assert(s_finished == 1 && !s_calibrating);
    assert(s_saved[0].valid && s_saved[1].valid);
    assert(s_saved[0].full > s_saved[0].rest && s_saved[1].full > s_saved[1].rest);
    assert(s_last.stage == opad_HeCalStage_HE_CAL_STAGE_SUCCESS);
    he_cal_view_t v;
    assert(he_cal_engine_view(s_now, &v) && v.success && !v.calibrating);
    run_ticks(60);  // the 1 s success hold ends
    assert(he_cal_engine_view(s_now, &v) && !v.success && !v.locked);
    printf("✓ an app calibration runs, saves and reports with no screen\n");
}

static void test_cancel_only_ends_the_apps_run(void)
{
    // The pad's button (shown on the lock screen) starts a run of its own
    s_valid = false;
    he_cal_engine_set_app_capable(false);
    he_cal_engine_set_button(true);
    int16_t x = HE_CAL_BTN_X + 10, y = HE_CAL_BTN_Y + 10;
    he_cal_engine_touch_sample(true, x, y);
    he_cal_engine_touch_sample(false, x, y);
    assert(s_calibrating);
    int cancelled = s_cancelled;
    he_cal_engine_cancel_calibration();
    assert(s_calibrating && s_cancelled == cancelled);
    printf("✓ the app's Cancel leaves a run started on the pad\n");

    // A run the app started is the app's to cancel
    s_calibrating = false;
    he_cal_engine_set_app_capable(true);
    assert(he_cal_engine_start_calibration(true));
    he_cal_engine_cancel_calibration();
    assert(!s_calibrating && s_cancelled == cancelled + 1);
    printf("✓ the app's Cancel ends a run the app started\n");
}

int main(void)
{
    assert(he_cal_engine_start() == ESP_OK);
    test_headless_app_calibration_saves();
    test_cancel_only_ends_the_apps_run();
    printf("All calibration engine tests passed!\n");
    return 0;
}
