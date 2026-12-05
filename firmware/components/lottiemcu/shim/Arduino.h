// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
//
// What LottieMCU takes from Arduino.h, for an ESP-IDF build: the fixed-width
// types, and psramFound() behind its ARDUINO_ARCH_ESP32 allocation path.
#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include "esp_heap_caps.h"

static inline bool psramFound(void)
{
    return heap_caps_get_total_size(MALLOC_CAP_SPIRAM) > 0;
}
