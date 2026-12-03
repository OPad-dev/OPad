// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#include <assert.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>

#include "input/key_counts.h"

/*
 * The key ISR's lock-free 64-bit counters and timestamps (input/key_counts.h,
 * F1-I4): exact values, a 32-bit wrap folded away, and no torn 64-bit read
 * while another thread writes.
 */

static void test_stamp_round_trip(void)
{
    stamp64_t s;
    memset(&s, 0, sizeof(s));
    assert(stamp64_load(&s) == 0);
    const int64_t values[] = {1, 0xFFFFFFFFll, 0x100000000ll, 123456789012345ll, -1, INT64_MAX, INT64_MIN};
    for (size_t i = 0; i < sizeof(values) / sizeof(values[0]); i++) {
        stamp64_store(&s, values[i]);
        assert(stamp64_load(&s) == values[i]);
        assert((atomic_load(&s.seq) & 1u) == 0);
    }
    printf("ok stamp round trip\n");
}

static void test_count_exact_across_wrap(void)
{
    count64_t c;
    memset(&c, 0, sizeof(c));
    count64_add(&c, 5000000000ull);  // a lifetime loaded from NVS
    // The ISR's 32-bit count just short of wrapping, folded there
    atomic_store(&c.count, UINT32_MAX - 2);
    c.folded = UINT32_MAX - 2;
    for (int i = 0; i < 10; i++) {
        count64_inc(&c);  // wraps after 3
    }
    assert(atomic_load(&c.count) == 7);
    assert(count64_fold(&c) == 5000000010ull);
    assert(count64_fold(&c) == 5000000010ull);  // folding twice adds nothing
    // A rebase down (forced sync) is an add mod 2^64; presses since survive
    count64_inc(&c);
    count64_add(&c, (uint64_t)0 - 10);
    assert(count64_fold(&c) == 5000000001ull);
    printf("ok count exact across a 32-bit wrap\n");
}

#define WRITES 2000000
static stamp64_t s_shared;
static atomic_bool s_done;

static void *writer(void *arg)
{
    (void)arg;
    for (int64_t i = 1; i <= WRITES; i++) {
        // hi and lo differ in every write, and a torn pair is not a value written
        stamp64_store(&s_shared, (int64_t)(((uint64_t)i << 32) | (uint32_t)~(uint32_t)i));
    }
    atomic_store(&s_done, true);
    return NULL;
}

static void test_no_torn_read(void)
{
    memset(&s_shared, 0, sizeof(s_shared));
    stamp64_store(&s_shared, (int64_t)(uint32_t)~0u);  // i = 0
    pthread_t t;
    assert(pthread_create(&t, NULL, writer, NULL) == 0);
    long reads = 0;
    uint64_t last_hi = 0;
    while (!atomic_load(&s_done)) {
        uint64_t v = (uint64_t)stamp64_load(&s_shared);
        uint32_t hi = (uint32_t)(v >> 32), lo = (uint32_t)v;
        assert(lo == (uint32_t)~hi);
        assert(hi >= last_hi);  // never goes back
        last_hi = hi;
        reads++;
    }
    pthread_join(t, NULL);
    assert((uint64_t)stamp64_load(&s_shared) >> 32 == WRITES);
    printf("ok no torn read in %ld reads against %d writes\n", reads, WRITES);
}

int main(void)
{
    printf("=== Key counts host tests ===\n");
    test_stamp_round_trip();
    test_count_exact_across_wrap();
    test_no_torn_read();
    printf("All key counts tests passed\n");
    return 0;
}
