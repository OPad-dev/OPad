// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
// What AnimatedGIF.cpp takes from the Arduino core, for an ESP-IDF build: it
// is included ahead of every source of the component (CMakeLists.txt).
// playFrame only calls them to time a frame it is asked to wait for (bSync),
// which gif_player.cpp never asks.
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

static inline long millis(void)
{
    return (long)(esp_timer_get_time() / 1000);
}

static inline void delay(long ms)
{
    vTaskDelay(pdMS_TO_TICKS(ms));
}
