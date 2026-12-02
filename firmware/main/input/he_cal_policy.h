// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

/*
 * The Hall Effect calibration lock and start policy
 * (docs/specs/v2-hall-effect-decisions.md D7): when the pad is locked, which
 * lock screen it shows, and when a calibration may start. Pure decisions,
 * inline, host-tested by firmware/test/host/test_he_cal_policy.c. The
 * runner (he_cal_runner.h) only runs a calibration; whether input is
 * suppressed right now is he_backend_input_suppressed().
 */

#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#include "he_params.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef enum {
    HE_LOCK_SCREEN_WAIT_FOR_APP = 0, // Within boot grace window and no capable host yet
    HE_LOCK_SCREEN_USE_APP,          // Calibration-capable host connected ("Calibrate in the OPad app", no button)
    HE_LOCK_SCREEN_NO_APP_BUTTON,    // No capable host after grace window (or host disconnected): red screen + URL + Calibrate button
} he_lock_screen_mode_t;

typedef enum {
    HE_CAL_START_OK = 0,
    HE_CAL_START_REFUSED_NOT_HE,
    HE_CAL_START_REFUSED_NOT_IDLE,
    HE_CAL_START_REFUSED_BUSY,
} he_cal_start_check_t;

/**
 * Is the pad locked waiting for calibration? Locked while the HE backend runs
 * and any of the module's `keys` keys of cal[] has no valid calibration.
 * Never locked on MX (he_running == false).
 */
static inline bool he_cal_is_locked_decision(bool he_running, const he_calibration_t *cal, uint8_t keys)
{
    if (!he_running || !cal) {
        return false;
    }
    for (int k = 0; k < keys && k < HE_KEYS_MAX; k++) {
        if (!cal[k].valid) {
            return true;
        }
    }
    return false;
}

/** Which lock-screen variant to display. */
static inline he_lock_screen_mode_t he_cal_lock_screen_mode(bool capable_host_connected,
                                                            bool host_ever_disconnected,
                                                            int64_t elapsed_since_boot_us,
                                                            int64_t boot_wait_us)
{
    if (capable_host_connected) {
        return HE_LOCK_SCREEN_USE_APP;
    }
    if (host_ever_disconnected || elapsed_since_boot_us >= boot_wait_us) {
        return HE_LOCK_SCREEN_NO_APP_BUTTON;
    }
    return HE_LOCK_SCREEN_WAIT_FOR_APP;
}

/** Can calibration be started right now? `*reason_out` says why not (NULL if it can). */
static inline he_cal_start_check_t he_cal_can_start(bool he_running, bool is_idle, bool already_calibrating,
                                                    const char **reason_out)
{
    if (!he_running) {
        if (reason_out) {
            *reason_out = "Hall Effect backend is not running";
        }
        return HE_CAL_START_REFUSED_NOT_HE;
    }
    if (!is_idle) {
        if (reason_out) {
            *reason_out = "Calibration is only allowed in IDLE";
        }
        return HE_CAL_START_REFUSED_NOT_IDLE;
    }
    if (already_calibrating) {
        if (reason_out) {
            *reason_out = "Calibration is already in progress";
        }
        return HE_CAL_START_REFUSED_BUSY;
    }
    if (reason_out) {
        *reason_out = NULL;
    }
    return HE_CAL_START_OK;
}

#ifdef __cplusplus
}
#endif
