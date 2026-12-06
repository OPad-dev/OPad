/*
 * The Hall Effect trace firmware's packing and reversal counters
 * (input/he_trace_core.h): a packed capture unpacks to the same readings, and
 * the counters the pad keeps by itself agree with the decision engine
 * (input/he_rt.c) they stand in for.
 *
 * With a path as its argument it also writes a capture there, for
 * run_tests.sh to replay with he_replay: a key that moves 6 counts peak to
 * peak and no more.
 */
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "../../main/input/he_rt.h"
#include "../../main/input/he_trace_core.h"

static uint32_t s_rng = 12345;

static uint32_t rnd(void)
{
    s_rng = s_rng * 1664525u + 1013904223u;
    return s_rng >> 8;
}

static void test_round_trip(void)
{
    enum { N = 20000 };
    static int32_t in[N][HE_TRACE_KEYS];
    static uint8_t packed[N * HE_TRACE_FRAME_MAX];
    int32_t v[HE_TRACE_KEYS] = {2050, 2100, 1990};
    for (int i = 0; i < N; i++) {
        for (int k = 0; k < HE_TRACE_KEYS; k++) {
            uint32_t r = rnd() % 1000;
            if (r < 3) {
                v[k] = (int32_t)(rnd() % 4096);  // a jump no single byte holds
            } else {
                v[k] += (int32_t)(rnd() % 7) - 3;
            }
            if (v[k] < 0) v[k] = 0;
            if (v[k] > 4095) v[k] = 4095;
            in[i][k] = r >= 995 ? -1 : v[k];  // sometimes no reading
        }
    }
    // The edges of what one byte holds
    in[10][0] = 2000; in[11][0] = 2127; in[12][0] = 2000; in[13][0] = 2128; in[14][0] = 2000;
    in[0][1] = -1;  // a capture that starts with no reading

    he_trace_codec_t enc;
    he_trace_codec_init(&enc);
    size_t len = 0;
    for (int i = 0; i < N; i++) {
        size_t n = he_trace_pack(&enc, in[i], packed + len);
        assert(n >= HE_TRACE_KEYS && n <= HE_TRACE_FRAME_MAX);
        len += n;
    }
    // Quiet keys take about a byte a reading
    assert(len < (size_t)N * HE_TRACE_KEYS * 11 / 10);

    he_trace_codec_t dec;
    he_trace_codec_init(&dec);
    size_t at = 0;
    for (int i = 0; i < N; i++) {
        int32_t out[HE_TRACE_KEYS];
        size_t n = he_trace_unpack(&dec, packed + at, len - at, out);
        assert(n > 0);
        at += n;
        for (int k = 0; k < HE_TRACE_KEYS; k++) {
            assert(out[k] == in[i][k]);
        }
    }
    assert(at == len);

    // A capture cut short, or one that starts with a change, is refused
    int32_t out[HE_TRACE_KEYS];
    he_trace_codec_init(&dec);
    assert(he_trace_unpack(&dec, packed, 2, out) == 0);
    uint8_t change_first[HE_TRACE_KEYS] = {1, 1, 1};
    he_trace_codec_init(&dec);
    assert(he_trace_unpack(&dec, change_first, sizeof(change_first), out) == 0);
    printf("  PASS: a packed capture unpacks to the same readings\n");
}

// The engine with nothing that ends rapid trigger's region, as he_replay runs it
static uint32_t engine_events(const int32_t *raw, int n, int32_t d)
{
    he_rt_key_t key = {
        .p = {.actuation = 0, .release = -1, .top_reset = -1, .rt_press = d, .rt_release = d,
              .peak_cap = INT32_MAX, .rapid_trigger = true, .continuous = true},
        .state = HE_RT_PRESSED,
        .extreme = raw[0],
    };
    uint32_t events = 0;
    for (int i = 1; i < n; i++) {
        events += he_rt_step(&key, raw[i]) != HE_RT_NONE;
    }
    return events;
}

static void test_counters_match_the_engine(void)
{
    enum { N = 200000 };
    static int32_t raw[N];
    int32_t v = 2000;
    for (int i = 0; i < N; i++) {
        // Noise, a slow wander and now and then a spike
        v += (int32_t)(rnd() % 5) - 2;
        if (v < 100) v = 100;
        if (v > 4000) v = 4000;
        raw[i] = v + ((rnd() % 5000) == 0 ? (int32_t)(rnd() % 40) - 20 : 0);
    }
    uint32_t total = 0;
    for (int i = 0; i < HE_TRACE_ZZ_N; i++) {
        he_trace_zz_t z = {0};
        for (int j = 0; j < N; j++) {
            he_trace_zz_step(&z, HE_TRACE_ZZ_D[i], raw[j]);
        }
        assert(z.events == engine_events(raw, N, HE_TRACE_ZZ_D[i]));
        total += z.events;
    }
    assert(total > 1000);  // the trace does move: the comparison is not empty
    printf("  PASS: the pad's reversal counters count what the engine would send\n");
}

static void test_counter_edges(void)
{
    // Exactly `d` counts back is an event, one less is not
    he_trace_zz_t z = {0};
    const int32_t up_down[] = {100, 110, 106, 105, 105, 109, 110};
    for (size_t i = 0; i < sizeof(up_down) / sizeof(up_down[0]); i++) {
        he_trace_zz_step(&z, 5, up_down[i]);
    }
    // 110 -> 105 releases; 105 -> 110 presses
    assert(z.events == 2);
    he_trace_zz_t quiet = {0};
    for (size_t i = 0; i < sizeof(up_down) / sizeof(up_down[0]); i++) {
        he_trace_zz_step(&quiet, 6, up_down[i]);
    }
    assert(quiet.events == 0);
    printf("  PASS: a reversal of exactly the sensitivity counts, one less does not\n");
}

// Three keys that move 6, 6 and 12 counts peak to peak, for he_replay
static int write_capture(const char *path)
{
    FILE *f = fopen(path, "wb");
    if (f == NULL) {
        perror(path);
        return 1;
    }
    he_trace_codec_t enc;
    he_trace_codec_init(&enc);
    for (int i = 0; i < 4000; i++) {
        int32_t tri = i % 12 < 6 ? i % 12 : 12 - i % 12;  // 0..6..0
        int32_t raw[HE_TRACE_KEYS] = {2000 + tri, i == 100 ? -1 : 2100 - tri, 2200 + 2 * tri};
        uint8_t out[HE_TRACE_FRAME_MAX];
        size_t n = he_trace_pack(&enc, raw, out);
        if (fwrite(out, 1, n, f) != n) {
            return 1;
        }
    }
    return fclose(f) == 0 ? 0 : 1;
}

int main(int argc, char **argv)
{
    printf("Hall Effect trace firmware: packing and reversal counters\n");
    test_round_trip();
    test_counters_match_the_engine();
    test_counter_edges();
    if (argc > 1) {
        return write_capture(argv[1]);
    }
    return 0;
}
