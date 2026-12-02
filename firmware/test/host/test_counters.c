#include <stdio.h>
#include <assert.h>
#include <string.h>
#include <stdbool.h>
#include <stdint.h>

#include "counter_sync_rules.h"

static void test_stale_generation_rejected(void)
{
    char err[64] = {0};
    bool ok = counters_validate_sync_acceptance(5, 100, 100, 0, 4, 200, 200, NULL, false, err, sizeof(err));
    assert(!ok);
    assert(strcmp(err, "stale generation") == 0);
    printf("✓ test_stale_generation_rejected passed\n");
}

static void test_non_monotonic_rejected(void)
{
    char err[64] = {0};
    // K1 decreased
    bool ok = counters_validate_sync_acceptance(5, 100, 100, 0, 5, 99, 100, NULL, false, err, sizeof(err));
    assert(!ok);
    assert(strcmp(err, "non-monotonic") == 0);

    // K2 decreased
    memset(err, 0, sizeof(err));
    ok = counters_validate_sync_acceptance(5, 100, 100, 0, 5, 100, 99, NULL, false, err, sizeof(err));
    assert(!ok);
    assert(strcmp(err, "non-monotonic") == 0);

    printf("✓ test_non_monotonic_rejected passed\n");
}

static void test_monotonic_same_generation_accepted(void)
{
    char err[64] = {0};
    bool ok = counters_validate_sync_acceptance(5, 100, 100, 0, 5, 100, 100, NULL, false, err, sizeof(err));
    assert(ok);

    ok = counters_validate_sync_acceptance(5, 100, 100, 0, 5, 150, 200, NULL, false, err, sizeof(err));
    assert(ok);
    printf("✓ test_monotonic_same_generation_accepted passed\n");
}

static void test_generation_bump_accepted(void)
{
    char err[64] = {0};
    // New generation can have lower counts (reset)
    bool ok = counters_validate_sync_acceptance(5, 100, 100, 0, 6, 0, 0, NULL, false, err, sizeof(err));
    assert(ok);
    printf("✓ test_generation_bump_accepted passed\n");
}

static void test_force_bypasses_validation(void)
{
    char err[64] = {0};
    // Force allows lower generation
    bool ok = counters_validate_sync_acceptance(5, 100, 100, 0, 2, 0, 0, NULL, true, err, sizeof(err));
    assert(ok);

    // Force allows lower counters on same generation
    ok = counters_validate_sync_acceptance(5, 100, 100, 0, 5, 10, 20, NULL, true, err, sizeof(err));
    assert(ok);
    printf("✓ test_force_bypasses_validation passed\n");
}

static void test_key3_lowering_needs_force(void)
{
    char err[64] = {0};
    const uint64_t lower = 10, same = 50, higher = 60;
    // No Key 3 in the sync: its count is not checked
    assert(counters_validate_sync_acceptance(5, 100, 100, 50, 5, 100, 100, NULL, false, err, sizeof(err)));
    assert(!counters_validate_sync_acceptance(5, 100, 100, 50, 5, 100, 100, &lower, false, err, sizeof(err)));
    assert(strcmp(err, "non-monotonic") == 0);
    assert(counters_validate_sync_acceptance(5, 100, 100, 50, 5, 100, 100, &same, false, err, sizeof(err)));
    assert(counters_validate_sync_acceptance(5, 100, 100, 50, 5, 100, 100, &higher, false, err, sizeof(err)));
    // A restore, or a new generation (reset), may lower it
    assert(counters_validate_sync_acceptance(5, 100, 100, 50, 5, 100, 100, &lower, true, err, sizeof(err)));
    assert(counters_validate_sync_acceptance(5, 100, 100, 50, 6, 0, 0, &lower, false, err, sizeof(err)));
    printf("✓ test_key3_lowering_needs_force passed\n");
}

static void test_checkpoint_waits_for_quiet_keys(void)
{
    const int64_t s = 1000000;
    // Nothing changed: never write
    assert(!counters_checkpoint_due(false, 1000 * s, 0, 0));
    // Pressed 10 s ago, written 20 s ago: wait
    assert(!counters_checkpoint_due(true, 100 * s, 90 * s, 80 * s));
    // 30 s of quiet: write
    assert(counters_checkpoint_due(true, 120 * s, 90 * s, 80 * s));
    // Keys never quiet, but the last write is 5 min old: write anyway
    assert(counters_checkpoint_due(true, 400 * s, 399 * s, 100 * s));
    printf("✓ test_checkpoint_waits_for_quiet_keys passed\n");
}

int main(void)
{
    test_stale_generation_rejected();
    test_non_monotonic_rejected();
    test_monotonic_same_generation_accepted();
    test_generation_bump_accepted();
    test_force_bypasses_validation();
    test_key3_lowering_needs_force();
    test_checkpoint_waits_for_quiet_keys();
    printf("All counter sync unit tests passed successfully!\n");
    return 0;
}
