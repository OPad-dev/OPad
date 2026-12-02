#pragma once

/*
 * Hall Effect calibration flow, apart from LVGL. docs/specs/v2-hall-effect-decisions.md D7.
 *
 * A small core-1 task drains the frame samples every 20 ms, feeds the runner,
 * saves a finished run and reports progress to the app. It starts on every
 * HE pad, screen or not, so a headless pad (display or LVGL failed at boot)
 * still calibrates from the app instead of staying locked (review F3-02).
 * No NVS write or barrier wait runs under the LVGL lock, and a busy LVGL no
 * longer stops the drain (F3-I2). he_cal_ui.c draws a snapshot of it
 * (he_cal_engine_view) and tells it whether its button is on show.
 *
 * Every function here takes the engine's own lock, never the LVGL one.
 */

#include <stdbool.h>
#include <stdint.h>
#include "esp_err.h"
#include "input/he_cal_runner.h"
#include "input/he_cal_policy.h"

#ifdef __cplusplus
extern "C" {
#endif

// The on-pad button, in screen coordinates (320x240): the engine hit-tests
// touches against it, he_cal_ui.c draws it there
#define HE_CAL_BTN_X 70
#define HE_CAL_BTN_Y 172
#define HE_CAL_BTN_W 180
#define HE_CAL_BTN_H 44

// What the screen shows, taken in one go under the engine's lock
typedef struct {
    bool calibrating;
    bool locked;             // no valid calibration: keys stay off
    bool success;            // the "Done!" hold, 1 s after a save
    bool failed;             // the reason stays up 2 s after a failed attempt
    bool disconnect_failed;  // ...because the app that started it went away
    bool app_capable;        // a calibration-capable app is connected
    bool host_disconnected;  // the app was there and closed the port
    int64_t since_start_us;  // since the engine started (the lock screen waits for an app)
    he_runner_progress_t prog;
    const char *error;       // what failed, or NULL
} he_cal_view_t;

// A calibrated key resting further than this from its calibrated rest (three
// times the stillness the capture accepts, he_cal_capture.c) reads like
// another module, or swapped switches or magnets: the pad suggests
// recalibrating (D7 "may suggest"; review F3-I3). Nothing is locked or reset.
#define HE_CAL_DRIFT_COUNTS (3 * 36)

/**
 * The first key (0-based) of keys whose rest_now is more than
 * HE_CAL_DRIFT_COUNTS from its valid calibration's rest, or -1. Pure.
 */
int he_cal_rest_drift(const int32_t rest_now[HE_KEYS_MAX], const he_calibration_t cal[HE_KEYS_MAX],
                      uint8_t keys);

/** Start the flow on an HE pad (he_backend_running), after he_backend_start. */
esp_err_t he_cal_engine_start(void);

/** One pass of the flow: what the task runs every 20 ms. Exposed for tests. */
void he_cal_engine_tick(int64_t now_us);

/**
 * Snapshot for the screen. Never waits: false while the flow holds its lock
 * (a start waits up to 200 ms for key reporting), and the screen keeps its
 * last frame.
 */
bool he_cal_engine_view(int64_t now_us, he_cal_view_t *out);

/** The screen shows the on-pad "Calibrate here" / "Try again" button. */
void he_cal_engine_set_button(bool active);

/** A calibration-capable app said Hello (or one without it). */
void he_cal_engine_set_app_capable(bool capable);

/**
 * The host closed the port: clears the capable app, cancels a run the app
 * started (keeping the saved calibration), and shows why for 2 s.
 */
void he_cal_engine_on_host_disconnect(void);

/** Touchscreen samples for the on-pad button (touch task). */
void he_cal_engine_touch_sample(bool down, int16_t x, int16_t y);

/**
 * Start calibration (the pad's button or the app). Refused when not an HE
 * pad, outside IDLE, already calibrating, or while the touchscreen is held.
 * A refused app start is answered with a FAILED progress.
 */
bool he_cal_engine_start_calibration(bool from_app);

/**
 * Cancel the run the app started, keeping the saved calibration. A run
 * started with the pad's button is left alone: the app cancels only its own.
 */
void he_cal_engine_cancel_calibration(void);

#ifdef __cplusplus
}
#endif
