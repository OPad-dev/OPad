#pragma once

/*
 * Hall Effect calibration lock screen and on-pad calibration screens.
 * docs/specs/v2-hall-effect-decisions.md D4, D7.
 *
 * Draws the flow in ui/he_cal_engine.h, which runs without it: an LVGL
 * timer on core 1 renders a snapshot every 20 ms.
 * - Red lock screen with download URL https://opad.dev/download and Calibrate button.
 * - If calibration-capable host app is connected, shows "Calibrate in the OPad app".
 * - On-pad interactive calibration flow: Rest -> Key 1 (5 presses) -> Key 2 (5 presses) -> Success.
 */

#include <stdbool.h>
#include <stdint.h>
#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

#define OPAD_DOWNLOAD_URL "https://opad.dev/download"

/**
 * @brief Draw the calibration screens (an LVGL timer). Call during UI init,
 * LVGL lock held; the flow itself starts in app_main (he_cal_engine_start).
 */
esp_err_t he_cal_ui_init(void);

#ifdef __cplusplus
}
#endif
