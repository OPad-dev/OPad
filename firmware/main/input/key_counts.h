// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

/*
 * 64-bit press counters and timestamps written from the key ISR without a
 * lock (F1-I4). The ESP32-S3 has no 64-bit atomic instructions: GCC turns a
 * 64-bit atomic into an __atomic_*_8 call, which ESP-IDF implements with
 * one critical section shared by every 64-bit atomic on both cores
 * (s_atomic_lock in newlib's stdatomic.c). Here the ISR side only does
 * 32-bit atomic operations, which are lock-free (S32C1I) on internal RAM.
 * Pure C11, host-tested by firmware/test/host/test_key_counts.c.
 *
 * stamp64_t: a 64-bit value with one writer at a time (a seqlock). Readers on
 * any core retry while a write is in flight; the writer never waits.
 *
 * count64_t: a 64-bit counter. The ISR adds to a 32-bit count; readers fold
 * it into the 64-bit base under their own lock (never the ISR's), so the
 * value is exact as long as some reader folds at least once every 2^32
 * increments (the UI reads every 20 ms).
 */

#include <stdatomic.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define KEY_COUNTS_INLINE static inline __attribute__((always_inline))

typedef struct {
    atomic_uint seq;  // odd while a write is in flight
    atomic_uint lo;
    atomic_uint hi;
} stamp64_t;

/** One writer at a time (for a key: its backend, on core 0, in its ISR or critical section). */
KEY_COUNTS_INLINE void stamp64_store(stamp64_t *s, int64_t v)
{
    unsigned seq = atomic_load_explicit(&s->seq, memory_order_relaxed);
    atomic_store_explicit(&s->seq, seq + 1, memory_order_relaxed);
    atomic_thread_fence(memory_order_release);
    atomic_store_explicit(&s->lo, (unsigned)(uint32_t)v, memory_order_relaxed);
    atomic_store_explicit(&s->hi, (unsigned)(uint32_t)((uint64_t)v >> 32), memory_order_relaxed);
    atomic_store_explicit(&s->seq, seq + 2, memory_order_release);
}

KEY_COUNTS_INLINE int64_t stamp64_load(stamp64_t *s)
{
    for (;;) {
        unsigned seq = atomic_load_explicit(&s->seq, memory_order_acquire);
        uint32_t lo = atomic_load_explicit(&s->lo, memory_order_relaxed);
        uint32_t hi = atomic_load_explicit(&s->hi, memory_order_relaxed);
        atomic_thread_fence(memory_order_acquire);
        if (!(seq & 1u) && atomic_load_explicit(&s->seq, memory_order_relaxed) == seq) {
            return (int64_t)(((uint64_t)hi << 32) | lo);
        }
    }
}

typedef struct {
    atomic_uint count;  // increments, mod 2^32: the ISR's only write
    uint32_t folded;    // `count` as of the last fold (reader lock)
    uint64_t base;      // the value as of the last fold (reader lock)
} count64_t;

/** ISR-safe, lock-free. */
KEY_COUNTS_INLINE void count64_inc(count64_t *c)
{
    atomic_fetch_add_explicit(&c->count, 1, memory_order_relaxed);
}

/** The current value. Caller holds the readers' lock. */
KEY_COUNTS_INLINE uint64_t count64_fold(count64_t *c)
{
    uint32_t now = atomic_load_explicit(&c->count, memory_order_relaxed);
    c->base += (uint32_t)(now - c->folded);
    c->folded = now;
    return c->base;
}

/** Add n (mod 2^64, so a "subtraction" works too). Caller holds the readers' lock. */
KEY_COUNTS_INLINE void count64_add(count64_t *c, uint64_t n)
{
    c->base += n;
}

#ifdef __cplusplus
}
#endif
