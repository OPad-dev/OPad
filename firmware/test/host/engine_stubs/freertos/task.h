#pragma once
#include "FreeRTOS.h"
// The test drives he_cal_engine_tick itself: the task is never run
static inline BaseType_t xTaskCreatePinnedToCore(void (*fn)(void *), const char *name, uint32_t stack,
                                                 void *arg, int prio, TaskHandle_t *out, int core)
{
    (void)fn; (void)name; (void)stack; (void)arg; (void)prio; (void)out; (void)core;
    return pdPASS;
}
static inline TickType_t xTaskGetTickCount(void) { return 0; }
static inline void vTaskDelayUntil(TickType_t *last, TickType_t ticks) { *last += ticks; }
