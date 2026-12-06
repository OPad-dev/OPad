/*
 * Hall Effect key input. docs/specs/v2-hall-effect-decisions.md.
 *
 * The readings come from the module's ADS7028 over SPI (input/he_spi_source.h),
 * one frame every HE_SPI_FRAME_US (50 us, 20 kHz) from a sampler task on core
 * 0. That task steps each key's decision engine with the frame (process_frame)
 * and, when a key changed, reports it itself (publish), as the MX keypad task
 * does. Calibration gets one frame in HE_CAL_EVERY, the 4 kHz stream its
 * sample-count windows are written for.
 *
 * he_task watches health every HE_CHECK_TICKS: a key without a valid reading
 * for HE_STALL_US is released and ignored until readings return; no frames at
 * all for HE_STALL_US releases every key and restarts the source, with a
 * growing back-off. A key released this way must be seen up before it can
 * press again (he_rt_fault), so recovery never presses a key. Calibration is
 * never touched by any of this.
 *
 * Module swaps: with the module unplugged no conversion carries a key's
 * channel, so every key faults as above and he_backend_keys_absent() turns
 * true; the module monitor then pauses the source to read the module ID
 * (he_backend_probe_module). Starting the source again configures the ADC
 * from reset, which is also what brings a module back that was plugged in
 * again or whose ADC browned out.
 *
 * Magnet polarity: a key calibrated with `full` below `rest` (he_params.h)
 * has its readings mirrored before the engine sees them.
 */
#include "he_backend.h"

#ifdef OPAD_HE_INPUT

#include "input/he_spi_frame.h"
#include "input/he_spi_source.h"
#include "input/he_params.h"
#include "config/he_config_record.h"
#include "input/he_cal.h"
#include "input/he_cal_runner.h"
#include "input/he_cal_policy.h"
#include "input/he_cal_barrier.h"
#include "input/he_health.h"
#include "input/he_debug.h"
#include "input/he_trace.h"
#include "input/key_event.h"
#include "input/key_engine.h"
#include "usb/usb_report_barrier.h"
#include "esp_attr.h"
#include "esp_cpu.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "boards/waveshare_esp32s3_touch_lcd_2/board.h"
#include <stdatomic.h>

static const char *TAG = "he";

// Calibration takes every HE_CAL_EVERY-th frame: its 4 kHz
#define HE_CAL_PERIOD_US (1000000 / HE_CAL_SAMPLE_HZ)
_Static_assert(HE_CAL_PERIOD_US % HE_SPI_FRAME_US == 0, "the frame period must divide calibration's");
#define HE_CAL_EVERY (HE_CAL_PERIOD_US / HE_SPI_FRAME_US)

#define HE_CHECK_TICKS (pdMS_TO_TICKS(HE_CHECK_US / 1000) ? pdMS_TO_TICKS(HE_CHECK_US / 1000) : 1)

/*
 * Until the stored settings are applied, the factory defaults
 * (he_config_record.h) build the thresholds. Calibration supplies rest/full;
 * uncalibrated pads stay locked with HE_PARAMS_NEVER.
 *
 * The noise floors, in raw counts, from every reading of one pad replayed
 * through he_rt.c (2026-12-06, scripts/he_trace.py; the decision record's
 * OPEN A has the numbers).
 *
 * min_movement is the sensor's own noise: on an untouched pad the readings
 * never reversed by more than 8 counts, so no sensitivity from 9 up sent a
 * key; 12 is that with half as much again.
 *
 * min_top_reset is how far above its calibrated rest a key nobody presses
 * can read: its rest sat up to 19 counts above the calibration, and a hard
 * press on the key beside it lifts the reading up to 32 more for a few
 * milliseconds. The lowest press point, the two floors added, stays where it
 * was, 64 counts above rest.
 */
static const he_limits_t HE_NOISE_LIMITS = {.min_movement = 12, .min_top_reset = 52};
/*
 * Not a floor: the movement a hard press on another key can make in a key's
 * readings (the largest seen was 39 counts, on the middle key; this is that
 * with a fifth more). A sensitivity below it is used as set, and the app
 * says what it risks.
 */
#define HE_NEIGHBOUR_SHAKE 48
static he_key_settings_t s_key_settings[HE_KEYS_MAX] = {
#define HE_BOOT_SETTINGS { \
    .actuation = HE_CONFIG_DEFAULT_ACTUATION, .release_hyst = HE_CONFIG_DEFAULT_HYSTERESIS, \
    .top_reset = HE_CONFIG_DEFAULT_TOP_RESET, .rt_press = HE_CONFIG_DEFAULT_RT_PRESS, \
    .rt_release = HE_CONFIG_DEFAULT_RT_RELEASE, .bottom_dz = HE_CONFIG_DEFAULT_BOTTOM_DZ}
    HE_BOOT_SETTINGS, HE_BOOT_SETTINGS, HE_BOOT_SETTINGS,
};
static uint8_t s_cal_skip;

// Thresholds that never press: `release` below any reading, so a key never arms
static const he_rt_params_t HE_PARAMS_NEVER = {
    .actuation = INT32_MAX, .release = -1, .top_reset = -1,
    .rt_press = 1, .rt_release = 1, .peak_cap = INT32_MAX,
};

// Pause handshake (he_backend_run_paused: the module probe, the board test):
// the caller asks, he_task releases every key, stops the source and says so, the
// caller does its work, says done, he_task starts it. Only he_task stops and
// starts the source.
typedef enum { PROBE_IDLE, PROBE_ASKED, PROBE_PAUSED, PROBE_DONE } probe_state_t;
// Atomic: the caller gives up on a timeout with a compare-and-swap, so a
// late he_task can never leave it PAUSED with nobody to end the pause (F2-04)
static _Atomic probe_state_t s_probe;
static SemaphoreHandle_t s_probe_ack;
static StaticSemaphore_t s_probe_ack_buf;
static TaskHandle_t s_task;
static volatile bool s_running;

// Shared by the sampler task and he_task (and set_params). Only
// copies and key engine calls happen under it.
static portMUX_TYPE s_lock = portMUX_INITIALIZER_UNLOCKED;
// Each key's thresholds, logical state and edge time (input/key_engine.h)
static key_engine_he_t s_keys;
static he_health_t s_health;
static he_backend_stats_t s_stats = {.raw = {-1, -1, -1}};
// Keys whose readings are mirrored (he_params.h, magnet polarity)
static bool s_mirror[HE_KEYS_MAX];

// s_lock protects the flag and the sampler's buffer. Only the calibration task
// (ui/he_cal_engine.c) swaps/drains; start/cancel are serialized with that
// reader by the engine's lock.
static bool s_calibrating;
static he_cal_samples_t s_cal_buffers[2];
static he_cal_samples_t *s_cal_write = &s_cal_buffers[0];
static he_cal_samples_t *s_cal_read = &s_cal_buffers[1];
// Task-side parameter transactions (settings, start/cancel/finish). Never
// taken by the sampler, he_task or publish; those use only s_lock.
static StaticSemaphore_t s_params_mutex_buf;
static SemaphoreHandle_t s_params_mutex;
static he_cal_barrier_t s_cal_barrier;
// Wake-ups increment the low count; calibration uses the high bit, only
// after suppressing every key.
#define HE_CAL_REPORT_NOTIFY (1u << 31)
#define HE_CAL_REPORT_WAIT_MS 100

static void publish(void);

// One frame's readings through each key's engine, in the sampler task; true
// when a key changed (the caller publishes).
static bool IRAM_ATTR process_frame(const he_frame_t *f, int64_t now)
{
    int32_t seen[HE_KEYS_MAX];  // as the engine sees them: mirrored where the magnet is
    portENTER_CRITICAL_SAFE(&s_lock);
    if (s_stats.frames > 0) {
        int64_t gap = now - s_health.last_frame_us;
        if (gap > 2 * (int64_t)HE_SPI_FRAME_US) {
            s_stats.late_frames++;
            if (gap > HE_STALL_US) {
                s_stats.long_gaps++;
            }
        }
        if (gap > (int64_t)s_stats.max_gap_us) {
            s_stats.max_gap_us = (uint32_t)gap;
        }
    }
    he_health_record_frame(&s_health, now);
    s_stats.frames++;
    s_stats.foreign_words += f->foreign;
    s_stats.railed_samples += f->railed;
    if (__builtin_expect(s_calibrating, 0) && ++s_cal_skip >= HE_CAL_EVERY) {
        s_cal_skip = 0;
        // As the ADC read them: calibration finds the polarity itself
        he_cal_samples_push(s_cal_write, f->raw, HE_KEYS_MAX);
    }
    for (int k = 0; k < HE_KEYS_MAX; k++) {
        int32_t raw = f->raw[k];
        if (raw >= 0 && s_mirror[k]) {
            raw = he_mirror(raw);
        }
        seen[k] = raw;
    }
    he_debug_isr_frame(seen);  // no-op outside the debug build
    he_trace_isr_frame(seen, now);  // no-op outside the trace build
    for (int k = 0; k < HE_KEYS_MAX; k++) {
        if (seen[k] >= 0) {
            s_stats.raw[k] = seen[k];
        }
    }
#ifdef CONFIG_OPAD_HE_DEBUG
    he_rt_state_t from[HE_KEYS_MAX];
    for (int k = 0; k < HE_KEYS_MAX; k++) {
        from[k] = s_keys.rt[k].state;
    }
#endif
    // Health gate, decision, logical state and edge time (input/key_engine.h)
    key_step_t step;
    key_engine_he_frame(&s_keys, &s_health, seen, HE_KEYS_MAX, now, &step);
    for (int k = 0; k < HE_KEYS_MAX; k++) {
        if (!(step.changed & (1u << k))) {
            continue;
        }
#ifdef CONFIG_OPAD_HE_DEBUG
        he_debug_isr_edge((uint8_t)k, s_keys.down[k] ? HE_RT_DOWN : HE_RT_UP, from[k], s_keys.rt[k].state,
                          s_keys.rt[k].extreme, seen[k], now);
#endif
        // Counting rule: only accepted key-downs are counted, at the frame time
        if (step.pressed & (1u << k)) {
            key_event_press_accepted((uint8_t)k, now);
        }
    }
    portEXIT_CRITICAL_SAFE(&s_lock);
    return step.changed != 0;
}

// From the sampler task, every HE_SPI_FRAME_US. A key change is reported
// here, in the sampler task, not handed to he_task.
static void IRAM_ATTR on_spi_frame(const he_frame_t *f, int64_t now)
{
    uint32_t c0 = esp_cpu_get_cycle_count();
    if (process_frame(f, now)) {
        publish();
    }
    uint32_t cycles = esp_cpu_get_cycle_count() - c0;
    portENTER_CRITICAL(&s_lock);
    if (cycles > s_stats.frame_max_cycles) {
        s_stats.frame_max_cycles = cycles;
    }
    portEXIT_CRITICAL(&s_lock);
}

// The frame source. he_task only. Starting it configures the ADC from reset.
static esp_err_t source_start(void)
{
    return he_spi_source_start(board_boot_cable_reversed(), on_spi_frame);
}

static void source_stop(void)
{
    he_spi_source_stop();  // nothing to do when it is not running
}

// Fresh readings from now on: no stall or key fault counted for the time before
static void resync_health(int64_t now)
{
    portENTER_CRITICAL(&s_lock);
    he_health_resync(&s_health, now);
    portEXIT_CRITICAL(&s_lock);
}

static void fault_key_locked(int k, int64_t now)
{
    key_engine_he_fault(&s_keys, (uint8_t)k, now);
}

// What key_event_report was last told, per key. Two tasks publish: the
// sampler task, straight after the frame that changed a key (no hand-over to
// he_task, whose wake-up behind the 20 kHz sampler cost the tail ~100 us), and
// he_task for the releases it makes itself (faults, pauses, calibration).
// s_publish_mutex makes each key change reported once, in order.
static bool s_reported[HE_KEYS_MAX];
static SemaphoreHandle_t s_publish_mutex;
static StaticSemaphore_t s_publish_mutex_buf;

// IRAM like the MX keypad task: from flash, a cache miss while core 1 is busy
// cost the MX path ~170 us (linker.lf)
static void IRAM_ATTR publish(void)
{
    xSemaphoreTake(s_publish_mutex, portMAX_DELAY);
    for (int k = 0; k < HE_KEYS_MAX; k++) {
        portENTER_CRITICAL(&s_lock);
        bool down = s_keys.down[k];
        int64_t edge_us = s_keys.edge_us[k];
        portEXIT_CRITICAL(&s_lock);
        if (down != s_reported[k]) {
            s_reported[k] = down;
            key_event_report((uint8_t)k, down, edge_us);
        }
    }
    xSemaphoreGive(s_publish_mutex);
}

static void publish_calibration_release(void *unused)
{
    (void)unused;
    publish();
}

// True if the source has stopped delivering frames and needs a restart
static bool check_health(int64_t now)
{
    portENTER_CRITICAL(&s_lock);
    he_health_check_result_t res = he_health_check(&s_health, now);
    if (res.adc_stalled) {
        s_stats.stalls++;
        for (int k = 0; k < HE_KEYS_MAX; k++) {
            fault_key_locked(k, now);
        }
    } else {
        for (int k = 0; k < HE_KEYS_MAX; k++) {
            if (res.key_fault_started[k]) {
                s_stats.key_faults++;
                fault_key_locked(k, now);
            }
        }
    }
    portEXIT_CRITICAL(&s_lock);
    return res.adc_stalled;
}

// The pause's side of the handshake; true while the ADC is paused for it
static bool serve_probe(void)
{
    switch (atomic_load(&s_probe)) {
    case PROBE_ASKED: {
        // Source stopped first: a press landing between the fault and the
        // stop would otherwise stay down for the whole pause (F2-03)
        if (s_health.adc_ok) {
            source_stop();  // frees SPI3 for the board test
        }
        // Every key up: nothing is read while paused, and a key held across
        // the pause must be seen up before it presses again
        int64_t now = esp_timer_get_time();
        portENTER_CRITICAL(&s_lock);
        for (int k = 0; k < HE_KEYS_MAX; k++) {
            fault_key_locked(k, now);
        }
        portEXIT_CRITICAL(&s_lock);
        publish();
        probe_state_t asked = PROBE_ASKED;
        if (!atomic_compare_exchange_strong(&s_probe, &asked, PROBE_PAUSED)) {
            // The caller stopped waiting: undo the pause at once
            if (s_health.adc_ok && source_start() != ESP_OK) {
                s_health.adc_ok = false;  // the recovery below retries
            }
            portENTER_CRITICAL(&s_lock);
            he_health_on_probe_done(&s_health, esp_timer_get_time());
            portEXIT_CRITICAL(&s_lock);
            return false;
        }
        xSemaphoreGive(s_probe_ack);
        return true;
    }
    case PROBE_PAUSED:
        return true;
    case PROBE_DONE:
        if (s_health.adc_ok && source_start() != ESP_OK) {
            s_health.adc_ok = false;  // the recovery below retries
        }
        portENTER_CRITICAL(&s_lock);
        he_health_on_probe_done(&s_health, esp_timer_get_time());  // the pause was not a stall
        portEXIT_CRITICAL(&s_lock);
        atomic_store(&s_probe, PROBE_IDLE);
        xSemaphoreGive(s_probe_ack);
        return false;
    case PROBE_IDLE:
        break;
    }
    return false;
}

static void IRAM_ATTR he_task(void *arg)
{
    (void)arg;
    int64_t now = esp_timer_get_time();
    he_health_init(&s_health, now);
    he_health_set_keys(&s_health, HE_KEYS_MAX);

    esp_err_t err = source_start();
    if (err == ESP_OK) {
        s_health.adc_ok = true;
        ESP_LOGI(TAG, "ADS7028 over SPI: one frame every %d us, core %d", HE_SPI_FRAME_US, xPortGetCoreID());
    } else {
        ESP_LOGE(TAG, "ADC setup failed: %s, retrying", esp_err_to_name(err));
        he_health_on_adc_stalled(&s_health, now);
    }
    resync_health(now);

    while (1) {
        uint32_t notifications = ulTaskNotifyTake(pdTRUE, HE_CHECK_TICKS);
        publish();  // releases made below or by a pause, last time round
        if (notifications & HE_CAL_REPORT_NOTIFY) {
            he_cal_barrier_publish(&s_cal_barrier, publish_calibration_release, NULL);
        }

        if (serve_probe()) {
            continue;  // paused: not a stall
        }
        now = esp_timer_get_time();
        if (s_health.adc_ok && check_health(now)) {
            publish();
            he_health_on_adc_stalled(&s_health, now);
        }
        if (he_health_should_retry_adc(&s_health, now)) {
            source_stop();  // may already be stopped
            err = source_start();
            now = esp_timer_get_time();
            portENTER_CRITICAL(&s_lock);
            if (err == ESP_OK) {
                s_stats.restarts++;
            }
            he_health_on_adc_restart_result(&s_health, now, err == ESP_OK);
            portEXIT_CRITICAL(&s_lock);
        } else {
            he_health_step_backoff(&s_health, now);
        }
    }
}

// Thresholds for key k from its settings and calibration, and whether its
// readings are mirrored for them
static void build_params(int k, const he_calibration_t *cal, bool suppress, he_rt_params_t *p, bool *mirror)
{
    he_calibration_t rising = he_cal_rising(cal);
    *mirror = he_cal_falls(cal);
    uint32_t r = he_params_build(&s_key_settings[k], &rising, &HE_NOISE_LIMITS, p);
    if (suppress || HE_PARAMS_FAILED(r)) {
        if (!suppress) {
            ESP_LOGE(TAG, "Thresholds rejected (0x%lx): key %d stays up", (unsigned long)r, k + 1);
        }
        *p = HE_PARAMS_NEVER;
    }
}

esp_err_t he_backend_start(void)
{
    if (s_running) {
        return ESP_ERR_INVALID_STATE;
    }
    s_params_mutex = xSemaphoreCreateRecursiveMutexStatic(&s_params_mutex_buf);
    s_publish_mutex = xSemaphoreCreateMutexStatic(&s_publish_mutex_buf);
    he_calibration_t cal[HE_KEYS_MAX];
    he_cal_get_all(cal);
    bool locked = he_cal_is_locked_decision(true, cal, HE_KEYS_MAX);
    if (locked) {
        ESP_LOGI(TAG, "Locked (a key is uncalibrated): no key presses");
    }
    for (int k = 0; k < HE_KEYS_MAX; k++) {
        he_rt_params_t p;
        build_params(k, &cal[k], locked, &p, &s_mirror[k]);
        he_rt_init(&s_keys.rt[k], &p);
    }
    s_probe_ack = xSemaphoreCreateBinaryStatic(&s_probe_ack_buf);
    s_running = true;
    // Core 0 at the keypad task's priority, above TinyUSB, as the MX key path
    BaseType_t res = xTaskCreatePinnedToCore(he_task, "he_task", 4096, NULL, configMAX_PRIORITIES - 1,
                                             &s_task, 0);
    if (res != pdPASS) {
        s_running = false;
        return ESP_ERR_NO_MEM;
    }
    return ESP_OK;
}

void he_backend_apply_settings(const he_key_settings_t s[HE_KEYS_MAX])
{
    if (s == NULL) {
        return;
    }
    if (s_running) xSemaphoreTakeRecursive(s_params_mutex, portMAX_DELAY);
    for (int k = 0; k < HE_KEYS_MAX; k++) {
        s_key_settings[k] = s[k];
    }
    he_backend_reload_params();
    if (s_running) xSemaphoreGiveRecursive(s_params_mutex);
}

static void set_params(uint8_t key_index, const he_rt_params_t *p);

void he_backend_reload_params(void)
{
    if (!s_running) {
        return;
    }
    xSemaphoreTakeRecursive(s_params_mutex, portMAX_DELAY);
    he_calibration_t cal[HE_KEYS_MAX];
    he_cal_get_all(cal);
    bool suppress = he_cal_is_locked_decision(s_running, cal, HE_KEYS_MAX) || he_backend_is_calibrating();
    bool released = false;
    for (int k = 0; k < HE_KEYS_MAX; k++) {
        he_rt_params_t p;
        bool mirror;
        build_params(k, &cal[k], suppress, &p, &mirror);
        portENTER_CRITICAL(&s_lock);
        if (mirror != s_mirror[k]) {
            // The key was calibrated with the other polarity: every reading so
            // far means something else now. Up, and seen up before it presses
            s_mirror[k] = mirror;
            s_stats.raw[k] = -1;
            fault_key_locked(k, esp_timer_get_time());
            released = true;
        }
        portEXIT_CRITICAL(&s_lock);
        set_params((uint8_t)k, &p);
    }
    if (released && s_task != NULL) {
        xTaskNotifyGive(s_task);  // he_task reports the release
    }
    xSemaphoreGiveRecursive(s_params_mutex);
}

bool he_backend_is_locked(void)
{
    if (!s_running) return false;
    he_calibration_t cal[HE_KEYS_MAX];
    he_cal_get_all(cal);
    return he_cal_is_locked_decision(s_running, cal, HE_KEYS_MAX);
}

bool he_backend_input_suppressed(void)
{
    return he_backend_is_locked() || he_backend_is_calibrating();
}

he_limits_t he_backend_noise_floors(void)
{
    return HE_NOISE_LIMITS;
}

int32_t he_backend_neighbour_shake(void)
{
    return HE_NEIGHBOUR_SHAKE;
}

bool he_backend_is_calibrating(void)
{
    portENTER_CRITICAL(&s_lock);
    bool active = s_calibrating;
    portEXIT_CRITICAL(&s_lock);
    return active;
}

esp_err_t he_backend_start_calibration(void)
{
    if (!s_running || !s_task) return ESP_ERR_INVALID_STATE;
    xSemaphoreTakeRecursive(s_params_mutex, portMAX_DELAY);
    if (he_backend_is_calibrating()) {
        xSemaphoreGiveRecursive(s_params_mutex);
        return ESP_ERR_INVALID_STATE;
    }
    he_cal_samples_reset(s_cal_write);
    he_cal_samples_reset(s_cal_read);
    int64_t now = esp_timer_get_time();
    portENTER_CRITICAL(&s_lock);
    for (int k = 0; k < HE_KEYS_MAX; k++) {
        he_rt_set_params(&s_keys.rt[k], &HE_PARAMS_NEVER, INT32_MAX);
        fault_key_locked(k, now);
    }
    portEXIT_CRITICAL(&s_lock);

    // The reporting task may already hold a pre-lock snapshot. Let it finish
    // and publish both releases, then fence any TinyUSB callback with an old
    // report snapshot. Neither task takes s_params_mutex or the LVGL lock.
    unsigned ticket = he_cal_barrier_request(&s_cal_barrier);
    xTaskNotify(s_task, HE_CAL_REPORT_NOTIFY, eSetBits);
    TickType_t start = xTaskGetTickCount();
    esp_err_t err = ESP_OK;
    while (!he_cal_barrier_done(&s_cal_barrier, ticket)) {
        if ((TickType_t)(xTaskGetTickCount() - start) >= pdMS_TO_TICKS(HE_CAL_REPORT_WAIT_MS)) {
            err = ESP_ERR_TIMEOUT;
            break;
        }
        vTaskDelay(1);
    }
    if (err == ESP_OK) err = usb_report_barrier_wait(HE_CAL_REPORT_WAIT_MS);
    if (err == ESP_OK) {
        portENTER_CRITICAL(&s_lock);
        s_cal_skip = 0;
        s_calibrating = true;
        portEXIT_CRITICAL(&s_lock);
    } else {
        // A late ack only completes its ticket; it never starts capture.
        he_backend_reload_params();
    }
    xSemaphoreGiveRecursive(s_params_mutex);
    return err;
}

void he_backend_cancel_calibration(void)
{
    if (!s_running) return;
    xSemaphoreTakeRecursive(s_params_mutex, portMAX_DELAY);
    portENTER_CRITICAL(&s_lock);
    s_calibrating = false;
    portEXIT_CRITICAL(&s_lock);
    he_backend_reload_params();
    xSemaphoreGiveRecursive(s_params_mutex);
}

esp_err_t he_backend_finish_calibration(const he_calibration_t results[HE_KEYS_MAX])
{
    if (!results) {
        return ESP_ERR_INVALID_ARG;
    }
    if (!s_running) return ESP_ERR_INVALID_STATE;
    xSemaphoreTakeRecursive(s_params_mutex, portMAX_DELAY);
    esp_err_t err = he_cal_save(results);
    portENTER_CRITICAL(&s_lock);
    s_calibrating = false;
    portEXIT_CRITICAL(&s_lock);
    he_backend_reload_params();
    xSemaphoreGiveRecursive(s_params_mutex);
    return err;
}

const he_cal_samples_t *he_backend_take_cal_samples(void)
{
    he_cal_samples_reset(s_cal_read);
    portENTER_CRITICAL(&s_lock);
    he_cal_samples_t *ready = s_cal_write;
    s_cal_write = s_cal_read;
    s_cal_read = ready;
    portEXIT_CRITICAL(&s_lock);
    return ready;
}

bool he_backend_running(void)
{
    return s_running;
}

uint8_t he_backend_key_count(void)
{
    return s_running ? HE_KEYS_MAX : 0;
}

// New thresholds for one key. Safe from any task; applied as
// he_rt_set_params describes, so it never presses a key.
static void set_params(uint8_t key_index, const he_rt_params_t *p)
{
    if (key_index >= HE_KEYS_MAX || p == NULL) {
        return;
    }
    portENTER_CRITICAL(&s_lock);
    // No reading yet: treat the key as deep. This reading can predate a fault;
    // he_rt_set_params preserves need_release until a fresh he_rt_step.
    int32_t raw = s_stats.raw[key_index] >= 0 ? s_stats.raw[key_index] : INT32_MAX;
    he_rt_set_params(&s_keys.rt[key_index], p, raw);
    portEXIT_CRITICAL(&s_lock);
    he_debug_params(key_index, p);
}

#ifdef CONFIG_OPAD_HE_DEBUG
void he_backend_debug_params(uint8_t key_index, he_rt_params_t *out)
{
    portENTER_CRITICAL(&s_lock);
    *out = s_keys.rt[key_index < HE_KEYS_MAX ? key_index : 0].p;
    portEXIT_CRITICAL(&s_lock);
}
#endif

bool he_backend_keys_absent(void)
{
    int64_t now = esp_timer_get_time();
    portENTER_CRITICAL(&s_lock);
    bool absent = he_health_keys_absent(&s_health, now);
    portEXIT_CRITICAL(&s_lock);
    return absent;
}

// One caller at a time: the module monitor and the board test (protocol task)
// both pause, so the claim is one compare-and-swap. he_task answers within a
// couple of milliseconds; the timeouts only guard against a stuck task.
#define PROBE_ACK_TICKS pdMS_TO_TICKS(500)

esp_err_t he_backend_run_paused(void (*fn)(void *arg), void *arg)
{
    if (!s_running) {
        return ESP_ERR_INVALID_STATE;
    }
    probe_state_t idle = PROBE_IDLE;
    if (!atomic_compare_exchange_strong(&s_probe, &idle, PROBE_ASKED)) {
        // Another caller is paused, or a pause that timed out is still ending
        return ESP_ERR_INVALID_STATE;
    }
    // An ack left over from a timed-out pause must not stand for this one
    xSemaphoreTake(s_probe_ack, 0);
    xTaskNotifyGive(s_task);
    if (xSemaphoreTake(s_probe_ack, PROBE_ACK_TICKS) != pdTRUE) {
        probe_state_t asked = PROBE_ASKED;
        if (atomic_compare_exchange_strong(&s_probe, &asked, PROBE_IDLE)) {
            return ESP_ERR_TIMEOUT;  // never paused
        }
        // he_task paused just as the wait ran out: its ack is on the way
        xSemaphoreTake(s_probe_ack, PROBE_ACK_TICKS);
    }
    fn(arg);
    atomic_store(&s_probe, PROBE_DONE);
    xTaskNotifyGive(s_task);
    xSemaphoreTake(s_probe_ack, PROBE_ACK_TICKS);
    return ESP_OK;
}

typedef struct {
    int *open_mv;
    int *loaded_mv;
    esp_err_t err;
} probe_args_t;

static void probe_read(void *arg)
{
    probe_args_t *a = arg;
    a->err = board_read_module_id(a->open_mv, a->loaded_mv);
    board_module_id_release();  // the oneshot unit must not outlive the pause
}

esp_err_t he_backend_probe_module(int *out_open_mv, int *out_loaded_mv)
{
    probe_args_t a = {.open_mv = out_open_mv, .loaded_mv = out_loaded_mv, .err = ESP_FAIL};
    esp_err_t err = he_backend_run_paused(probe_read, &a);
    return err != ESP_OK ? err : a.err;
}

void he_backend_get_stats(he_backend_stats_t *out)
{
    if (out == NULL) {
        return;
    }
    he_spi_stats_t spi;
    he_spi_source_get_stats(&spi);
    portENTER_CRITICAL(&s_lock);
    *out = s_stats;
    out->faulted = 0;
    out->mirrored = 0;
    for (int k = 0; k < HE_KEYS_MAX; k++) {
        out->faulted |= (uint8_t)(he_health_is_key_faulted(&s_health, k) << k);
        out->mirrored |= (uint8_t)(s_mirror[k] << k);
    }
    portEXIT_CRITICAL(&s_lock);
    out->crc_errors = spi.crc_errors;
    out->spi_errors = spi.spi_errors;
    out->max_read_us = spi.max_frame_us;
}

#endif  // OPAD_HE_INPUT
