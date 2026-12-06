#pragma once

/*
 * Hall Effect trace firmware, the part with no ESP-IDF in it
 * (CONFIG_OPAD_HE_TRACE, input/he_trace.h): how a frame of readings is packed
 * into the capture buffer, and the counters that say how often the readings
 * alone reverse by a given number of counts.
 *
 * Run on the pad by he_trace.c, on the host by firmware/test/host/he_replay.c
 * (which unpacks a capture) and tested by firmware/test/host/test_he_trace.c.
 *
 * Packing, per frame, key 1 then 2 then 3:
 *   one byte -127..127   the reading's change from that key's one before
 *   0x80, lo, hi         the reading itself (0xFFFF: no reading this frame),
 *                        when there is none before or the change is larger
 * Nothing is lost: unpacking gives back every reading.
 */

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define HE_TRACE_KEYS       3
#define HE_TRACE_FRAME_MAX  9       // bytes one frame can take
#define HE_TRACE_ESCAPE     0x80
#define HE_TRACE_NONE       0xFFFF

typedef struct {
    int32_t last[HE_TRACE_KEYS];  // -1 = none: the next reading is stored whole
} he_trace_codec_t;

static inline void he_trace_codec_init(he_trace_codec_t *c)
{
    for (int k = 0; k < HE_TRACE_KEYS; k++) {
        c->last[k] = -1;
    }
}

/** Pack one frame (raw[k] < 0 = no reading); returns the bytes written to out. */
static inline size_t he_trace_pack(he_trace_codec_t *c, const int32_t raw[HE_TRACE_KEYS],
                                   uint8_t out[HE_TRACE_FRAME_MAX])
{
    size_t n = 0;
    for (int k = 0; k < HE_TRACE_KEYS; k++) {
        int32_t v = raw[k];
        int32_t d = v - c->last[k];
        if (v >= 0 && c->last[k] >= 0 && d >= -127 && d <= 127) {
            out[n++] = (uint8_t)(int8_t)d;
        } else {
            uint16_t whole = v >= 0 ? (uint16_t)v : HE_TRACE_NONE;
            out[n++] = HE_TRACE_ESCAPE;
            out[n++] = (uint8_t)(whole & 0xFF);
            out[n++] = (uint8_t)(whole >> 8);
        }
        c->last[k] = v >= 0 ? v : -1;
    }
    return n;
}

/**
 * Unpack one frame from in[0..len); returns the bytes used, 0 if the frame
 * is cut short or cannot be one (a change with no reading before it).
 */
static inline size_t he_trace_unpack(he_trace_codec_t *c, const uint8_t *in, size_t len,
                                     int32_t raw[HE_TRACE_KEYS])
{
    size_t n = 0;
    for (int k = 0; k < HE_TRACE_KEYS; k++) {
        if (n >= len) {
            return 0;
        }
        uint8_t b = in[n++];
        if (b == HE_TRACE_ESCAPE) {
            if (n + 2 > len) {
                return 0;
            }
            uint16_t whole = (uint16_t)(in[n] | (in[n + 1] << 8));
            n += 2;
            raw[k] = whole == HE_TRACE_NONE ? -1 : (int32_t)whole;
        } else {
            if (c->last[k] < 0) {
                return 0;
            }
            raw[k] = c->last[k] + (int8_t)b;
        }
        c->last[k] = raw[k];
    }
    return n;
}

/*
 * Reversal counter. It follows a reading as rapid trigger does while a key is
 * inside its region (he_rt.c, PRESSED and RT_RELEASED with nothing ending the
 * region): from the highest reading since the last event, an event when the
 * reading is `d` counts or more below it; then from the lowest, an event when
 * it is `d` or more above. On a key nobody moves, every event counted is one
 * rapid trigger at a sensitivity of `d` counts would have sent to the PC.
 */
typedef struct {
    int32_t extreme;
    uint32_t events;
    bool falling;  // following the lowest reading
    bool started;
} he_trace_zz_t;

static inline void he_trace_zz_step(he_trace_zz_t *z, int32_t d, int32_t raw)
{
    if (!z->started) {
        z->started = true;
        z->falling = false;
        z->extreme = raw;
        return;
    }
    if (!z->falling) {
        if (raw > z->extreme) {
            z->extreme = raw;
        } else if (raw <= z->extreme - d) {
            z->falling = true;
            z->extreme = raw;
            z->events++;
        }
    } else {
        if (raw < z->extreme) {
            z->extreme = raw;
        } else if (raw >= z->extreme + d) {
            z->falling = false;
            z->extreme = raw;
            z->events++;
        }
    }
}

// The sensitivities the pad counts for by itself, in counts (he.zz lines)
#define HE_TRACE_ZZ_N 24
static const uint8_t HE_TRACE_ZZ_D[HE_TRACE_ZZ_N] = {
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 28, 32, 40, 48,
};

#ifdef __cplusplus
}
#endif
