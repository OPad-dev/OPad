/*
 * Replays a capture from the Hall Effect trace firmware (input/he_trace.h)
 * through the pad's own decision engine (input/he_rt.c, input/he_params.c),
 * on the host. scripts/he_trace.py builds and runs it; run_tests.sh runs it
 * on a capture it makes up, so it keeps building.
 *
 *   he_replay stats  FILE                 each key's readings: count, range, mean, noise
 *   he_replay still  FILE [DMAX]          presses and releases rapid trigger would send
 *                                         at a sensitivity of 1..DMAX counts, were the key
 *                                         inside its region for the whole capture
 *   he_replay engine FILE KEY REST FULL ACT HYST TOP RTP RTR BDZ MODE FLOOR_MOVE FLOOR_REST
 *                                         the key's presses and releases with those settings
 *                                         (0.1 % units; MODE plain, rt or cont) and floors
 *                                         (counts; 0 = the key's "allow below the noise floor")
 *   he_replay export FILE OUT             the readings as int16 triplets, -1 = none
 *   he_replay cut    FILE OUT             the part taken, as a capture of its own
 *
 * -s FRAME and -n FRAMES before the command take a part of the capture.
 * FILE holds the capture's bytes as the pad packed them (he_trace_core.h).
 */
#include <inttypes.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "../../main/input/he_params.h"
#include "../../main/input/he_rt.h"
#include "../../main/input/he_trace_core.h"

typedef struct {
    int16_t (*frames)[HE_TRACE_KEYS];
    size_t n;
} trace_t;

static int load(const char *path, size_t start, size_t count, trace_t *t)
{
    FILE *f = fopen(path, "rb");
    if (f == NULL) {
        perror(path);
        return 1;
    }
    fseek(f, 0, SEEK_END);
    long size = ftell(f);
    fseek(f, 0, SEEK_SET);
    uint8_t *bytes = malloc(size > 0 ? (size_t)size : 1);
    if (bytes == NULL || fread(bytes, 1, (size_t)size, f) != (size_t)size) {
        fprintf(stderr, "%s: cannot read\n", path);
        fclose(f);
        return 1;
    }
    fclose(f);
    // A frame takes at least a byte a key
    t->frames = malloc(((size_t)size / HE_TRACE_KEYS + 1) * sizeof(*t->frames));
    t->n = 0;
    he_trace_codec_t c;
    he_trace_codec_init(&c);
    size_t at = 0, seen = 0;
    while (at < (size_t)size) {
        int32_t raw[HE_TRACE_KEYS];
        size_t used = he_trace_unpack(&c, bytes + at, (size_t)size - at, raw);
        if (used == 0) {
            fprintf(stderr, "%s: not a capture at byte %zu\n", path, at);
            return 1;
        }
        at += used;
        if (seen++ < start || (count && t->n >= count)) {
            continue;
        }
        for (int k = 0; k < HE_TRACE_KEYS; k++) {
            t->frames[t->n][k] = (int16_t)raw[k];
        }
        t->n++;
    }
    free(bytes);
    return 0;
}

static int cmd_stats(const trace_t *t)
{
    for (int k = 0; k < HE_TRACE_KEYS; k++) {
        int64_t sum = 0;
        double sq = 0;
        size_t n = 0, none = 0;
        int lo = INT16_MAX, hi = INT16_MIN, step = 0, last = -1;
        for (size_t i = 0; i < t->n; i++) {
            int v = t->frames[i][k];
            if (v < 0) {
                none++;
                last = -1;
                continue;
            }
            n++;
            sum += v;
            sq += (double)v * v;
            if (v < lo) lo = v;
            if (v > hi) hi = v;
            if (last >= 0 && abs(v - last) > step) step = abs(v - last);
            last = v;
        }
        if (n == 0) {
            printf("K%d readings 0 none %zu\n", k + 1, none);
            continue;
        }
        double mean = (double)sum / (double)n;
        double var = sq / (double)n - mean * mean;
        printf("K%d readings %zu none %zu min %d max %d p2p %d mean %.2f sd %.2f step %d\n", k + 1, n, none, lo, hi,
               hi - lo, mean, sqrt(var > 0 ? var : 0), step);
    }
    return 0;
}

// Rapid trigger with nothing that ends its region: a key held inside it
static uint32_t still_events(const trace_t *t, int k, int32_t d)
{
    he_rt_key_t key = {
        .p = {.actuation = 0, .release = -1, .top_reset = -1, .rt_press = d, .rt_release = d,
              .peak_cap = INT32_MAX, .rapid_trigger = true, .continuous = true},
        .state = HE_RT_PRESSED,
    };
    bool started = false;
    uint32_t events = 0;
    for (size_t i = 0; i < t->n; i++) {
        int32_t v = t->frames[i][k];
        if (v < 0) {
            continue;
        }
        if (!started) {
            started = true;
            key.extreme = v;
            continue;
        }
        events += he_rt_step(&key, v) != HE_RT_NONE;
    }
    return events;
}

static int cmd_still(const trace_t *t, int dmax)
{
    for (int k = 0; k < HE_TRACE_KEYS; k++) {
        int clean = 0;
        printf("K%d", k + 1);
        for (int d = 1; d <= dmax; d++) {
            uint32_t e = still_events(t, k, d);
            printf(" %" PRIu32, e);
            if (e != 0) {
                clean = d + 1;
            }
        }
        // The lowest sensitivity from which no setting sends anything; 0 when
        // the last one tried still did
        printf(" clean %d\n", clean > dmax ? 0 : clean ? clean : 1);
    }
    return 0;
}

static int cmd_engine(const trace_t *t, char **a)
{
    int k = atoi(a[0]) - 1;
    if (k < 0 || k >= HE_TRACE_KEYS) {
        fprintf(stderr, "KEY is 1 to %d\n", HE_TRACE_KEYS);
        return 2;
    }
    he_calibration_t cal = {.rest = atoi(a[1]), .full = atoi(a[2]), .valid = true};
    he_key_settings_t s = {
        .actuation = (uint16_t)atoi(a[3]), .release_hyst = (uint16_t)atoi(a[4]), .top_reset = (uint16_t)atoi(a[5]),
        .rt_press = (uint16_t)atoi(a[6]), .rt_release = (uint16_t)atoi(a[7]), .bottom_dz = (uint16_t)atoi(a[8]),
        .rapid_trigger = strcmp(a[9], "plain") != 0, .continuous = strcmp(a[9], "cont") == 0,
    };
    he_limits_t lim = {.min_movement = atoi(a[10]), .min_top_reset = atoi(a[11])};
    if (lim.min_movement == 0 || lim.min_top_reset == 0) {
        s.no_floor = true;
        lim = (he_limits_t){1, 1};
    }
    he_rt_params_t p;
    uint32_t r = he_params_build(&s, &cal, &lim, &p);
    if (HE_PARAMS_FAILED(r)) {
        fprintf(stderr, "thresholds rejected (0x%" PRIx32 ")\n", r);
        return 2;
    }
    printf("params 0x%" PRIx32 " act %" PRId32 " rel %" PRId32 " top %" PRId32 " rtp %" PRId32 " rtr %" PRId32 "\n", r,
           p.actuation - cal.rest, p.release - cal.rest, p.top_reset - cal.rest, p.rt_press, p.rt_release);
    he_rt_key_t key;
    he_rt_init(&key, &p);
    uint32_t downs = 0, ups = 0;
    for (size_t i = 0; i < t->n; i++) {
        int32_t v = t->frames[i][k];
        if (v < 0) {
            continue;
        }
        he_rt_event_t ev = he_rt_step(&key, v);
        if (ev == HE_RT_NONE) {
            continue;
        }
        downs += ev == HE_RT_DOWN;
        ups += ev == HE_RT_UP;
        // Frame, event, reading against rest
        printf("%zu %c %+" PRId32 "\n", i, ev == HE_RT_DOWN ? 'D' : 'U', v - cal.rest);
    }
    printf("downs %" PRIu32 " ups %" PRIu32 " ends %s\n", downs, ups, he_rt_is_down(&key) ? "down" : "up");
    return 0;
}

static int cmd_export(const trace_t *t, const char *out)
{
    FILE *f = fopen(out, "wb");
    if (f == NULL || fwrite(t->frames, sizeof(*t->frames), t->n, f) != t->n) {
        perror(out);
        return 1;
    }
    fclose(f);
    return 0;
}

// The frames taken, packed again from their first one
static int cmd_cut(const trace_t *t, const char *out)
{
    FILE *f = fopen(out, "wb");
    if (f == NULL) {
        perror(out);
        return 1;
    }
    he_trace_codec_t c;
    he_trace_codec_init(&c);
    for (size_t i = 0; i < t->n; i++) {
        int32_t raw[HE_TRACE_KEYS];
        for (int k = 0; k < HE_TRACE_KEYS; k++) {
            raw[k] = t->frames[i][k];
        }
        uint8_t bytes[HE_TRACE_FRAME_MAX];
        size_t n = he_trace_pack(&c, raw, bytes);
        if (fwrite(bytes, 1, n, f) != n) {
            perror(out);
            fclose(f);
            return 1;
        }
    }
    return fclose(f) == 0 ? 0 : 1;
}

int main(int argc, char **argv)
{
    size_t start = 0, count = 0;
    int at = 1;
    while (at + 1 < argc && argv[at][0] == '-') {
        if (strcmp(argv[at], "-s") == 0) {
            start = strtoull(argv[at + 1], NULL, 10);
        } else if (strcmp(argv[at], "-n") == 0) {
            count = strtoull(argv[at + 1], NULL, 10);
        } else {
            break;
        }
        at += 2;
    }
    if (argc - at < 2) {
        fprintf(stderr, "usage: he_replay [-s FRAME] [-n FRAMES] stats|still|engine|export|cut FILE ...\n");
        return 2;
    }
    const char *cmd = argv[at];
    trace_t t;
    if (load(argv[at + 1], start, count, &t) != 0) {
        return 1;
    }
    int rest = argc - at - 2;
    char **a = argv + at + 2;
    if (strcmp(cmd, "stats") == 0) {
        return cmd_stats(&t);
    }
    if (strcmp(cmd, "still") == 0) {
        return cmd_still(&t, rest >= 1 ? atoi(a[0]) : 48);
    }
    if (strcmp(cmd, "engine") == 0 && rest == 12) {
        return cmd_engine(&t, a);
    }
    if (strcmp(cmd, "export") == 0 && rest == 1) {
        return cmd_export(&t, a[0]);
    }
    if (strcmp(cmd, "cut") == 0 && rest == 1) {
        return cmd_cut(&t, a[0]);
    }
    fprintf(stderr, "he_replay: bad command or arguments\n");
    return 2;
}
