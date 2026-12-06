#pragma once

/*
 * Hall Effect trace firmware (CONFIG_OPAD_HE_TRACE, on top of the HE debug
 * firmware). A measurement build, never published: it records every reading
 * of every key, 20 000 a second, so the noise floors and the reading-to-travel
 * curve come from what a pad really reads
 * (docs/specs/v2-hall-effect-decisions.md, "Reproducing the measurements").
 *
 * A capture: `opadctl latency reset` arms it (the one host message used, so
 * the protocol needs no change), the next frames fill a buffer in PSRAM with
 * nothing sent meanwhile, and when it is full the pad sends it as LogEvents
 * "he.trc" (what was captured) and "he.trd" (the bytes, base64), which
 * opad-daemon writes to he-debug.log. scripts/he_trace.py arms a capture and
 * puts it back together.
 *
 * Between captures it counts, per key, how often the readings alone reverse
 * by 1..48 counts (he_trace_core.h) and logs the totals every minute
 * ("he.zz"): the long untouched run needs no buffer.
 */

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include "sdkconfig.h"
#include "input/he_debug.h"

#ifdef __cplusplus
extern "C" {
#endif

#ifdef CONFIG_OPAD_HE_TRACE

// Task context: allocates the capture buffer
void he_trace_start(void);
// Every frame, under the backend's lock: each key's reading as the engine
// sees it (-1 = none) and the frame's time
void he_trace_isr_frame(const int32_t raw[3], int64_t now_us);
// Start a capture with the next frame; one in progress or waiting to be sent
// is dropped
void he_trace_arm(void);
// Once a second from the debug task: logs the reversal counts each minute
void he_trace_second(void);
// The capture's lines for the host, without taking them: up to `max` from
// where the last commit left off. 0 when there is nothing to send.
size_t he_trace_dump_peek(he_debug_line_t *out, size_t max);
// The first `n` lines of the last peek reached the host
void he_trace_dump_commit(size_t n);

#else

static inline void he_trace_start(void) {}
static inline void he_trace_isr_frame(const int32_t raw[3], int64_t now_us) { (void)raw; (void)now_us; }
static inline void he_trace_arm(void) {}
static inline void he_trace_second(void) {}

#endif

#ifdef __cplusplus
}
#endif
