#include "input/he_trace.h"

#ifdef CONFIG_OPAD_HE_TRACE

#include <stdio.h>
#include <string.h>
#include "input/he_backend.h"
#include "input/he_cal.h"
#include "input/he_params.h"
#include "input/he_spi_source.h"
#include "input/he_trace_core.h"
#include "runtime/runtime.h"
#include "esp_attr.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_rom_crc.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"

static const char *TAG = "he_trace";

_Static_assert(HE_TRACE_KEYS == HE_KEYS_MAX, "a frame carries every key");

// PSRAM left for everything started after this (the easter egg's 512 KB)
#define KEEP_FREE   (1024 * 1024)
#define BUFFER_MAX  (6 * 1024 * 1024)
#define BUFFER_MIN  (256 * 1024)
// Bytes of the capture per "he.trd" line: 56 base64 characters after the
// line's 5-digit number and a space, inside LogEvent.message's 63
#define LINE_BYTES  42
// Lines before the bytes: begin, adc, ctx, then a key and a cfg line per key
#define HEAD_LINES  (3 + 2 * HE_TRACE_KEYS)

typedef enum { TR_IDLE, TR_ARMED, TR_CAPTURING, TR_READY } tr_state_t;

// Sampler and tasks
static portMUX_TYPE s_lock = portMUX_INITIALIZER_UNLOCKED;
static uint8_t *s_buf;
static size_t s_cap;
static DRAM_ATTR tr_state_t s_state;
static DRAM_ATTR size_t s_len;
static DRAM_ATTR he_trace_codec_t s_codec;
static DRAM_ATTR uint32_t s_frames, s_late, s_max_gap_us;
static DRAM_ATTR uint32_t s_none[HE_TRACE_KEYS];
static DRAM_ATTR int64_t s_t0, s_t1, s_prev_us;
static DRAM_ATTR he_trace_zz_t s_zz[HE_TRACE_KEYS][HE_TRACE_ZZ_N];
static DRAM_ATTR uint32_t s_zz_frames;

// The CDC task only: what is being sent
static uint32_t s_id;
static bool s_summed;
static uint32_t s_crc;
static size_t s_line;  // next line to send
static opad_state_t s_armed_state;

void IRAM_ATTR he_trace_isr_frame(const int32_t raw[3], int64_t now_us)
{
    portENTER_CRITICAL_SAFE(&s_lock);
    s_zz_frames++;
    for (int k = 0; k < HE_TRACE_KEYS; k++) {
        if (raw[k] < 0) {
            continue;
        }
        for (int i = 0; i < HE_TRACE_ZZ_N; i++) {
            he_trace_zz_step(&s_zz[k][i], HE_TRACE_ZZ_D[i], raw[k]);
        }
    }
    if (s_state == TR_ARMED) {
        s_state = TR_CAPTURING;
        he_trace_codec_init(&s_codec);
        s_len = 0;
        s_frames = 0;
        s_late = 0;
        s_max_gap_us = 0;
        memset(s_none, 0, sizeof(s_none));
        s_t0 = now_us;
        s_prev_us = now_us;
    }
    if (s_state == TR_CAPTURING) {
        uint32_t gap = (uint32_t)(now_us - s_prev_us);
        if (gap > 2 * HE_SPI_FRAME_US) {
            s_late++;
        }
        if (gap > s_max_gap_us) {
            s_max_gap_us = gap;
        }
        s_prev_us = now_us;
        for (int k = 0; k < HE_TRACE_KEYS; k++) {
            s_none[k] += raw[k] < 0;
        }
        s_len += he_trace_pack(&s_codec, raw, s_buf + s_len);
        s_frames++;
        s_t1 = now_us;
        if (s_len + HE_TRACE_FRAME_MAX > s_cap) {
            s_state = TR_READY;
        }
    }
    portEXIT_CRITICAL_SAFE(&s_lock);
}

void he_trace_arm(void)
{
    if (s_buf == NULL) {
        return;
    }
    s_armed_state = runtime_get_state();
    s_summed = false;
    s_line = 0;
    s_id++;
    portENTER_CRITICAL(&s_lock);
    s_state = TR_ARMED;
    portEXIT_CRITICAL(&s_lock);
    he_debug_line("he.trc", 1, "armed %lu", (unsigned long)s_id);
}

void he_trace_second(void)
{
    static uint32_t seconds;
    if (++seconds % 60 != 0) {
        return;
    }
    uint32_t ev[HE_TRACE_KEYS][HE_TRACE_ZZ_N];
    portENTER_CRITICAL(&s_lock);
    uint32_t frames = s_zz_frames;
    for (int k = 0; k < HE_TRACE_KEYS; k++) {
        for (int i = 0; i < HE_TRACE_ZZ_N; i++) {
            ev[k][i] = s_zz[k][i].events;
        }
    }
    portEXIT_CRITICAL(&s_lock);
    // Totals since the pad started, six sensitivities a line, from index i
    // of HE_TRACE_ZZ_D
    he_debug_line("he.zz", 1, "fr %lu", (unsigned long)frames);
    for (int k = 0; k < HE_TRACE_KEYS; k++) {
        for (int i = 0; i < HE_TRACE_ZZ_N; i += 6) {
            he_debug_line("he.zz", 1, "K%d i%d %lx %lx %lx %lx %lx %lx", k + 1, i, (unsigned long)ev[k][i],
                          (unsigned long)ev[k][i + 1], (unsigned long)ev[k][i + 2], (unsigned long)ev[k][i + 3],
                          (unsigned long)ev[k][i + 4], (unsigned long)ev[k][i + 5]);
        }
    }
}

static const char *state_name(opad_state_t s)
{
    switch (s) {
    case OPAD_STATE_IDLE: return "idle";
    case OPAD_STATE_PLAYING: return "playing";
    case OPAD_STATE_COOLDOWN: return "cooldown";
    case OPAD_STATE_SYNC: return "sync";
    default: return "?";
    }
}

static void base64(const uint8_t *in, size_t len, char *out)
{
    static const char abc[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    size_t o = 0;
    for (size_t i = 0; i < len; i += 3) {
        uint32_t v = (uint32_t)in[i] << 16;
        if (i + 1 < len) v |= (uint32_t)in[i + 1] << 8;
        if (i + 2 < len) v |= in[i + 2];
        out[o++] = abc[(v >> 18) & 63];
        out[o++] = abc[(v >> 12) & 63];
        out[o++] = i + 1 < len ? abc[(v >> 6) & 63] : '=';
        out[o++] = i + 2 < len ? abc[v & 63] : '=';
    }
    out[o] = '\0';
}

// Line `i` of the capture (frames, len, t0, t1: as the sampler left them)
static void make_line(size_t i, size_t len, he_debug_line_t *l)
{
    size_t data_lines = (len + LINE_BYTES - 1) / LINE_BYTES;
    memset(l, 0, sizeof(*l));
    l->level = 1;
    l->ms = (uint32_t)(s_t1 / 1000);
    strcpy(l->tag, "he.trc");
    if (i == 0) {
        snprintf(l->msg, sizeof(l->msg), "begin %lu %lu %lu %08lx %lld %lld", (unsigned long)s_id,
                 (unsigned long)s_frames, (unsigned long)len, (unsigned long)s_crc, (long long)s_t0, (long long)s_t1);
    } else if (i == 1) {
        snprintf(l->msg, sizeof(l->msg), "adc late %lu maxgap %lu none %lu %lu %lu", (unsigned long)s_late,
                 (unsigned long)s_max_gap_us, (unsigned long)s_none[0], (unsigned long)s_none[1],
                 (unsigned long)s_none[2]);
    } else if (i == 2) {
        snprintf(l->msg, sizeof(l->msg), "ctx armed %s sent %s", state_name(s_armed_state),
                 state_name(runtime_get_state()));
    } else if (i < 3 + HE_TRACE_KEYS) {
        // As the engine sees the key: rising, whichever way its magnet faces
        uint8_t k = (uint8_t)(i - 3);
        he_calibration_t stored;
        he_cal_get(k, &stored);
        he_calibration_t cal = he_cal_rising(&stored);
        snprintf(l->msg, sizeof(l->msg), "key %u rest %ld full %ld %s %s", k + 1, (long)cal.rest, (long)cal.full,
                 he_cal_falls(&stored) ? "falls" : "rises", cal.valid ? "calibrated" : "factory");
    } else if (i < HEAD_LINES) {
        uint8_t k = (uint8_t)(i - 3 - HE_TRACE_KEYS);
        he_rt_params_t p;
        he_backend_debug_params(k, &p);
        snprintf(l->msg, sizeof(l->msg), "cfg %u act %ld rel %ld top %ld rtp %ld rtr %ld %s", k + 1,
                 (long)p.actuation, (long)p.release, (long)p.top_reset, (long)p.rt_press, (long)p.rt_release,
                 !p.rapid_trigger ? "plain" : p.continuous ? "rt-cont" : "rt");
    } else if (i < HEAD_LINES + data_lines) {
        size_t n = i - HEAD_LINES;
        size_t at = n * LINE_BYTES;
        size_t take = len - at < LINE_BYTES ? len - at : LINE_BYTES;
        strcpy(l->tag, "he.trd");
        int head = snprintf(l->msg, sizeof(l->msg), "%05lx ", (unsigned long)n);
        base64(s_buf + at, take, l->msg + head);
    } else {
        snprintf(l->msg, sizeof(l->msg), "end %lu %lu", (unsigned long)s_id, (unsigned long)data_lines);
    }
}

size_t he_trace_dump_peek(he_debug_line_t *out, size_t max)
{
    portENTER_CRITICAL(&s_lock);
    bool ready = s_state == TR_READY;
    size_t len = s_len;
    portEXIT_CRITICAL(&s_lock);
    if (!ready) {
        return 0;
    }
    if (!s_summed) {
        s_crc = esp_rom_crc32_le(0, s_buf, len);
        s_summed = true;
    }
    size_t total = HEAD_LINES + (len + LINE_BYTES - 1) / LINE_BYTES + 1;
    size_t n = 0;
    while (n < max && s_line + n < total) {
        make_line(s_line + n, len, &out[n]);
        n++;
    }
    return n;
}

void he_trace_dump_commit(size_t n)
{
    s_line += n;
}

void he_trace_start(void)
{
    if (s_buf != NULL) {
        return;
    }
    size_t free_block = heap_caps_get_largest_free_block(MALLOC_CAP_SPIRAM);
    size_t cap = free_block > KEEP_FREE ? free_block - KEEP_FREE : 0;
    if (cap > BUFFER_MAX) {
        cap = BUFFER_MAX;
    }
    uint8_t *buf = cap >= BUFFER_MIN ? heap_caps_malloc(cap, MALLOC_CAP_SPIRAM) : NULL;
    if (buf == NULL) {
        ESP_LOGE(TAG, "No PSRAM for a capture (largest free block %u)", (unsigned)free_block);
        he_debug_line("he.trc", 3, "no buffer: largest free block %u", (unsigned)free_block);
        return;
    }
    portENTER_CRITICAL(&s_lock);
    s_cap = cap;
    s_buf = buf;
    portEXIT_CRITICAL(&s_lock);
    ESP_LOGW(TAG, "Hall Effect TRACE firmware: a %u byte capture buffer", (unsigned)cap);
    he_debug_line("he.trc", 1, "buffer %u", (unsigned)cap);
}

#endif
