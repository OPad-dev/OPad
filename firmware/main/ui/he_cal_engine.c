#include "ui/he_cal_engine.h"
#include "input/he_cal_button.h"
#include "input/he_backend.h"
#include "input/he_cal.h"
#include "input/touch_retry.h"
#include "input/gesture.h"
#include "runtime/runtime.h"
#include "usb/usb_cdc.h"
#include "input/key_event.h"
#include "ui/ui.h"
#include "protocol/protocol.h"
#include "esp_timer.h"
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include <stdatomic.h>
#include <string.h>

static const char *TAG = "he_cal_engine";

// send_progress() casts he_cal_error_t straight to opad_HeCalError
_Static_assert((int)HE_CAL_ERR_NONE == (int)opad_HeCalError_HE_CAL_ERROR_NONE, "HeCalError");
_Static_assert((int)HE_CAL_ERR_REST_NOT_STILL == (int)opad_HeCalError_HE_CAL_ERROR_REST_NOT_STILL, "HeCalError");
_Static_assert((int)HE_CAL_ERR_REST_OUT_OF_RANGE == (int)opad_HeCalError_HE_CAL_ERROR_REST_OUT_OF_RANGE, "HeCalError");
_Static_assert((int)HE_CAL_ERR_REST_PRESSED == (int)opad_HeCalError_HE_CAL_ERROR_REST_PRESSED, "HeCalError");
_Static_assert((int)HE_CAL_ERR_SIGNAL_NOT_RISING == (int)opad_HeCalError_HE_CAL_ERROR_SIGNAL_NOT_RISING, "HeCalError");
_Static_assert((int)HE_CAL_ERR_SPAN_TOO_SMALL == (int)opad_HeCalError_HE_CAL_ERROR_SPAN_TOO_SMALL, "HeCalError");
_Static_assert((int)HE_CAL_ERR_PEAKS_INCONSISTENT == (int)opad_HeCalError_HE_CAL_ERROR_PEAKS_INCONSISTENT, "HeCalError");
_Static_assert((int)HE_CAL_ERR_TOO_FEW_PEAKS == (int)opad_HeCalError_HE_CAL_ERROR_TOO_FEW_PEAKS, "HeCalError");
_Static_assert((int)HE_CAL_ERR_TOO_MANY_PEAKS == (int)opad_HeCalError_HE_CAL_ERROR_TOO_MANY_PEAKS, "HeCalError");

// The drain period: the sample buffer holds 128 ms (he_cal_samples.h)
#define TICK_MS 20
#define TASK_STACK 4096
// Above LVGL (2), so a long render never delays the drain
#define TASK_PRIO (tskIDLE_PRIORITY + 3)
#define SUCCESS_HOLD_US 1000000
#define FAIL_HOLD_US 2000000
#define PROGRESS_EVERY_US 100000
// The boot check for a module or switches that changed (he_cal_rest_drift):
// readings settle first, then DRIFT_SAMPLES ticks are averaged; the hint
// stays up DRIFT_NOTICE_US, only outside maps
#define DRIFT_SETTLE_US (500 * 1000)
#define DRIFT_SAMPLES 5
#define DRIFT_NOTICE_US (10 * 1000 * 1000)

// Recursive: a button release seen in touch_sample starts calibration
static StaticSemaphore_t s_lock_buf;
static SemaphoreHandle_t s_lock;

static he_cal_button_t s_btn_tracker;
static he_cal_runner_t s_runner;
static int64_t s_start_us;
static atomic_bool s_app_capable = false;
static atomic_bool s_host_disconnected = false;
static atomic_bool s_btn_active = false;
static bool s_app_started;
static bool s_disconnect_failed;
static int64_t s_success_until_us;
static int64_t s_fail_until_us;
static const char *s_system_error;
static int64_t s_last_progress_us;
static bool s_touch_down;
static bool s_button_touch_allowed;
// The drift check: samples taken (DRIFT_SAMPLES = done), their sums, and
// until when the hint is up (0 = not shown). Engine task only.
static int s_drift_samples;
static int64_t s_drift_sum[HE_KEYS_MAX];
static int64_t s_drift_notice_until_us;

// False on a pad without the flow (MX, or HE not running)
static bool lock(void)
{
    if (!s_lock) return false;
    xSemaphoreTakeRecursive(s_lock, portMAX_DELAY);
    return true;
}

static void unlock(void)
{
    xSemaphoreGiveRecursive(s_lock);
}

static void send_progress(const he_runner_progress_t *prog, const he_calibration_t results[HE_KEYS_MAX])
{
    opad_HeCalibrationProgress p = opad_HeCalibrationProgress_init_zero;
    switch (prog->stage) {
    case HE_RUNNER_REST:
        p.stage = opad_HeCalStage_HE_CAL_STAGE_REST;
        break;
    case HE_RUNNER_KEY1:
        p.stage = opad_HeCalStage_HE_CAL_STAGE_KEY1;
        break;
    case HE_RUNNER_KEY2:
        p.stage = opad_HeCalStage_HE_CAL_STAGE_KEY2;
        break;
    case HE_RUNNER_KEY3:
        p.stage = opad_HeCalStage_HE_CAL_STAGE_KEY3;
        break;
    case HE_RUNNER_SUCCESS:
        p.stage = opad_HeCalStage_HE_CAL_STAGE_SUCCESS;
        if (results) {
            // As the host knows them, full above rest (he_params.h)
            he_calibration_t r[HE_KEYS_MAX];
            for (int k = 0; k < HE_KEYS_MAX; k++) {
                r[k] = he_cal_rising(&results[k]);
            }
            p.key1_rest = r[0].rest >= 0 ? (uint32_t)r[0].rest : 0;
            p.key1_full = r[0].full >= 0 ? (uint32_t)r[0].full : 0;
            p.key2_rest = r[1].rest >= 0 ? (uint32_t)r[1].rest : 0;
            p.key2_full = r[1].full >= 0 ? (uint32_t)r[1].full : 0;
            if (prog->keys > 2) {
                p.key3_rest = r[2].rest >= 0 ? (uint32_t)r[2].rest : 0;
                p.key3_full = r[2].full >= 0 ? (uint32_t)r[2].full : 0;
            }
        }
        break;
    case HE_RUNNER_FAILED:
        p.stage = opad_HeCalStage_HE_CAL_STAGE_FAILED;
        break;
    default:
        p.stage = opad_HeCalStage_HE_CAL_STAGE_NONE;
        break;
    }
    p.key_index = prog->active_key;
    p.presses_done = prog->presses_done;
    p.error = (opad_HeCalError)prog->error;
    const char *error = s_system_error ? s_system_error : prog->error_desc;
    if (error) {
        strncpy(p.error_message, error, sizeof(p.error_message) - 1);
    }
    // last_raw is -1 until the first sample; 0 means "no reading" to the app
    int32_t raw = prog->active_key >= 1 && prog->active_key <= HE_KEYS_MAX
                      ? prog->last_raw[prog->active_key - 1] : prog->last_raw[0];
    p.raw_value = raw >= 0 ? (uint32_t)raw : 0;

    if (atomic_load(&s_app_capable)) protocol_send_he_calibration_progress(&p);
}

static void send_refusal(const char *reason)
{
    opad_HeCalibrationProgress p = opad_HeCalibrationProgress_init_zero;
    p.stage = opad_HeCalStage_HE_CAL_STAGE_FAILED;
    p.error = opad_HeCalError_HE_CAL_ERROR_NONE;
    if (reason) {
        strncpy(p.error_message, reason, sizeof(p.error_message) - 1);
    }
    protocol_send_he_calibration_progress(&p);
}

static void handle_disconnect_locked(int64_t now_us)
{
    atomic_store(&s_app_capable, false);
    atomic_store(&s_host_disconnected, true);
    if (he_backend_is_calibrating() && s_app_started) {
        he_cal_runner_cancel(&s_runner);
        he_backend_cancel_calibration();
        s_disconnect_failed = true;
        s_fail_until_us = now_us + FAIL_HOLD_US;
        s_app_started = false;
    }
}

// Calibrating: feed what the frames captured, and save a finished run
static void drain_locked(int64_t now_us)
{
    // No on-pad cancel and no walk-away timeout (owner, 2026-10-21; Q1/Q2 in
    // docs/history/2026-10-21-he-calibration-report.md): a step waits for its presses.
    const he_cal_samples_t *samples = he_backend_take_cal_samples();
    if (!samples) return;
    if (samples->lost) s_system_error = "Calibration samples lost";
    bool changed = he_cal_runner_feed_samples(&s_runner, samples);
    if (!changed && now_us - s_last_progress_us < PROGRESS_EVERY_US) return;

    he_runner_progress_t prog;
    if (s_runner.stage == HE_RUNNER_SUCCESS) {
        he_calibration_t saved[HE_KEYS_MAX];
        he_cal_get_all(saved);  // keys the module lacks keep theirs
        esp_err_t err = ESP_FAIL;
        if (he_cal_runner_get_results(&s_runner, saved)) {
            err = he_backend_finish_calibration(saved);
        }
        if (err == ESP_OK) {
            ESP_LOGI(TAG, "Calibration successful: K1=%ld..%ld, K2=%ld..%ld, K3=%ld..%ld",
                     (long)saved[0].rest, (long)saved[0].full,
                     (long)saved[1].rest, (long)saved[1].full,
                     (long)saved[2].rest, (long)saved[2].full);
            he_cal_runner_get_progress(&s_runner, &prog);
            send_progress(&prog, saved);
            s_success_until_us = now_us + SUCCESS_HOLD_US;
        } else {
            s_runner.stage = HE_RUNNER_FAILED;
            s_runner.error = HE_CAL_ERR_NONE;
            s_system_error = "Could not save calibration";
        }
    }
    if (s_runner.stage == HE_RUNNER_FAILED) {
        // Restore previous calibration immediately (or stay locked if none)
        he_backend_cancel_calibration();
        s_fail_until_us = now_us + FAIL_HOLD_US;
        he_cal_runner_get_progress(&s_runner, &prog);
        send_progress(&prog, NULL);
    } else if (s_runner.stage != HE_RUNNER_SUCCESS) {
        he_cal_runner_get_progress(&s_runner, &prog);
        send_progress(&prog, NULL);
    }
    s_last_progress_us = now_us;
}

int he_cal_rest_drift(const int32_t rest_now[HE_KEYS_MAX], const he_calibration_t cal[HE_KEYS_MAX],
                      uint8_t keys)
{
    for (int k = 0; k < keys && k < HE_KEYS_MAX; k++) {
        int32_t d = rest_now[k] - cal[k].rest;
        if (cal[k].valid && (d > HE_CAL_DRIFT_COUNTS || d < -HE_CAL_DRIFT_COUNTS)) return k;
    }
    return -1;
}

// Once after boot, on a calibrated pad at rest. Outside the engine's lock: it
// takes the LVGL one for the notice.
static void drift_check(int64_t now_us)
{
    if (s_drift_notice_until_us > 0) {
        if (now_us >= s_drift_notice_until_us || runtime_get_state() != OPAD_STATE_IDLE ||
            he_backend_is_calibrating()) {
            s_drift_notice_until_us = 0;
            ui_clear_notice();
        }
        return;
    }
    if (s_drift_samples >= DRIFT_SAMPLES || now_us - s_start_us < DRIFT_SETTLE_US) return;
    uint8_t keys = he_backend_key_count();
    he_backend_stats_t st;
    he_backend_get_stats(&st);
    for (int k = 0; k < keys; k++) {
        // No reading, a key in use, a map or a calibration: no verdict at all
        if (st.raw[k] < 0 || key_event_is_down((keypad_key_id_t)k) ||
            runtime_get_state() != OPAD_STATE_IDLE || he_backend_is_calibrating()) {
            s_drift_samples = DRIFT_SAMPLES;
            return;
        }
        s_drift_sum[k] += st.raw[k];
    }
    if (++s_drift_samples < DRIFT_SAMPLES) return;
    int32_t rest_now[HE_KEYS_MAX] = {0};
    for (int k = 0; k < keys; k++) {
        rest_now[k] = (int32_t)(s_drift_sum[k] / DRIFT_SAMPLES);
    }
    he_calibration_t cal[HE_KEYS_MAX];
    he_cal_get_all(cal);
    for (int i = 0; i < HE_KEYS_MAX; i++) {
        // As the readings above are: mirrored for a reversed magnet (he_params.h)
        cal[i] = he_cal_rising(&cal[i]);
    }
    int k = he_cal_rest_drift(rest_now, cal, keys);
    if (k >= 0) {
        ESP_LOGW(TAG, "Key %d rests at %ld, calibrated at %ld: suggesting a recalibration",
                 k + 1, (long)rest_now[k], (long)cal[k].rest);
        ui_show_notice("Keys read differently: recalibrate in the OPad app");
        s_drift_notice_until_us = now_us + DRIFT_NOTICE_US;
    }
}

void he_cal_engine_tick(int64_t now_us)
{
    drift_check(now_us);

    if (!lock()) return;
    if (atomic_load(&s_app_capable) && !usb_cdc_is_connected()) {
        handle_disconnect_locked(now_us);
    }
    bool calibrating = he_backend_is_calibrating();

    // The success screen holds for 1 s; keys unlocked as soon as the save succeeded
    if (s_success_until_us > 0) {
        if (now_us >= s_success_until_us) s_success_until_us = 0;
        unlock();
        return;
    }
    // A failure's reason stays up for 2 s, then a locked pad goes back to the
    // lock screen and an unlocked one (failed recalibration) back to normal
    if (!calibrating && (s_runner.stage == HE_RUNNER_FAILED || s_disconnect_failed)) {
        if (now_us < s_fail_until_us) {
            unlock();
            return;
        }
        s_disconnect_failed = false;
        s_fail_until_us = 0;
        s_system_error = NULL;
        he_cal_runner_cancel(&s_runner);
    }
    if (calibrating) drain_locked(now_us);
    unlock();
}

static void engine_task(void *arg)
{
    (void)arg;
    TickType_t last = xTaskGetTickCount();
    for (;;) {
        he_cal_engine_tick(esp_timer_get_time());
        vTaskDelayUntil(&last, pdMS_TO_TICKS(TICK_MS));
    }
}

esp_err_t he_cal_engine_start(void)
{
    if (s_lock || !he_backend_running()) return ESP_OK;  // no flow on MX
    s_start_us = esp_timer_get_time();
    he_cal_button_init(&s_btn_tracker, HE_CAL_BTN_X, HE_CAL_BTN_Y, HE_CAL_BTN_W, HE_CAL_BTN_H,
                       GESTURE_SWIPE_PX);
    he_cal_runner_init(&s_runner, NULL);
    s_lock = xSemaphoreCreateRecursiveMutexStatic(&s_lock_buf);
    if (xTaskCreatePinnedToCore(engine_task, "he_cal", TASK_STACK, NULL, TASK_PRIO, NULL, 1) != pdPASS) {
        ESP_LOGE(TAG, "No memory for the calibration task");
        return ESP_ERR_NO_MEM;
    }
    ESP_LOGI(TAG, "Hall Effect calibration flow started");
    return ESP_OK;
}

bool he_cal_engine_view(int64_t now_us, he_cal_view_t *out)
{
    if (!s_lock || xSemaphoreTakeRecursive(s_lock, 0) != pdTRUE) return false;
    out->calibrating = he_backend_is_calibrating();
    out->locked = he_backend_is_locked();
    out->success = s_success_until_us > 0;
    out->disconnect_failed = s_disconnect_failed;
    out->failed = !out->calibrating && (s_runner.stage == HE_RUNNER_FAILED || s_disconnect_failed);
    out->app_capable = atomic_load(&s_app_capable);
    out->host_disconnected = atomic_load(&s_host_disconnected);
    out->since_start_us = now_us - s_start_us;
    he_cal_runner_get_progress(&s_runner, &out->prog);
    out->error = s_system_error ? s_system_error : out->prog.error_desc;
    unlock();
    return true;
}

void he_cal_engine_set_button(bool active)
{
    atomic_store(&s_btn_active, active);
}

void he_cal_engine_set_app_capable(bool capable)
{
    atomic_store(&s_app_capable, capable);
    if (!capable || !lock()) return;
    atomic_store(&s_btn_active, false);
    s_button_touch_allowed = false;
    he_cal_button_reset(&s_btn_tracker);
    unlock();
}

void he_cal_engine_on_host_disconnect(void)
{
    if (!lock()) return;
    handle_disconnect_locked(esp_timer_get_time());
    unlock();
}

void he_cal_engine_touch_sample(bool down, int16_t x, int16_t y)
{
    if (!lock()) return;
    if (down && !s_touch_down) {
        s_button_touch_allowed = atomic_load(&s_btn_active);
    }
    s_touch_down = down;
    if (!atomic_load(&s_btn_active)) {
        s_button_touch_allowed = false;
        he_cal_button_reset(&s_btn_tracker);
        unlock();
        return;
    }

    bool click = s_button_touch_allowed && he_cal_button_feed_touch(&s_btn_tracker, down, x, y);
    if (!down) s_button_touch_allowed = false;
    if (click) {
        ESP_LOGI(TAG, "Calibration button touched -> starting calibration");
        he_cal_engine_start_calibration(false);
    }
    unlock();
}

bool he_cal_engine_start_calibration(bool from_app)
{
    if (!lock()) {
        if (from_app) send_refusal("Calibration unavailable");
        return false;
    }
    // Recheck under the engine's lock, as tick/cancel/finish run under it.
    // A click queued before a capable app arrived cannot start the pad flow.
    if (!from_app && (!he_backend_is_locked() || atomic_load(&s_app_capable) ||
                      !atomic_load(&s_btn_active))) {
        unlock();
        return false;
    }
    const char *reason = NULL;
    he_cal_start_check_t chk = he_cal_can_start(
        he_backend_running(),
        runtime_get_state() == OPAD_STATE_IDLE,
        he_backend_is_calibrating(),
        &reason);
    bool touch_reserved = chk == HE_CAL_START_OK && touch_retry_reserve_calibration();
    if (chk == HE_CAL_START_OK && !touch_reserved) reason = "Release the touchscreen first";
    if (!touch_reserved) {
        if (from_app) send_refusal(reason);
        unlock();
        return false;
    }

    he_runner_progress_t prog;
    esp_err_t err = he_backend_start_calibration();
    touch_retry_finish_calibration_start();
    s_success_until_us = 0;
    s_fail_until_us = 0;
    s_disconnect_failed = false;
    s_app_started = from_app;
    s_system_error = NULL;
    s_last_progress_us = esp_timer_get_time();
    atomic_store(&s_btn_active, false);
    he_cal_button_reset(&s_btn_tracker);
    if (err != ESP_OK) {
        he_cal_runner_cancel(&s_runner);
        s_runner.stage = HE_RUNNER_FAILED;
        s_system_error = "Could not pause key reporting";
        s_fail_until_us = esp_timer_get_time() + FAIL_HOLD_US;
        s_app_started = false;
        he_cal_runner_get_progress(&s_runner, &prog);
        send_progress(&prog, NULL);
        unlock();
        return false;
    }
    he_cal_runner_set_keys(&s_runner, he_backend_key_count());
    he_cal_runner_start(&s_runner);
    he_cal_runner_get_progress(&s_runner, &prog);

    send_progress(&prog, NULL);
    unlock();
    return true;
}

void he_cal_engine_cancel_calibration(void)
{
    if (!lock()) return;
    // The app cancels only a run it started (D7): a run started with the
    // pad's own button belongs to the person pressing the keys
    if (he_backend_is_calibrating() && !s_app_started) {
        ESP_LOGI(TAG, "Cancel ignored: the calibration was started on the pad");
        unlock();
        return;
    }
    he_cal_runner_cancel(&s_runner);
    he_backend_cancel_calibration();
    s_success_until_us = 0;
    s_fail_until_us = 0;
    s_disconnect_failed = false;
    s_app_started = false;
    s_system_error = NULL;
    he_runner_progress_t prog;
    he_cal_runner_get_progress(&s_runner, &prog);
    send_progress(&prog, NULL);
    unlock();
}
