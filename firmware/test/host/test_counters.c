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
    const int64_t never[3] = {0, 0, 0};
    const int64_t k1_10s_ago[3] = {90 * s, 0, 0};
    const int64_t k1_30s_ago[3] = {90 * s, 0, 0};
    // Nothing changed: never write
    assert(!counters_checkpoint_due(false, 1000 * s, never, 3));
    // Pressed 10 s ago: wait
    assert(!counters_checkpoint_due(true, 100 * s, k1_10s_ago, 3));
    // 30 s of quiet: write
    assert(counters_checkpoint_due(true, 120 * s, k1_30s_ago, 3));
    // No key pressed since boot counts as quiet, even right after boot
    assert(counters_checkpoint_due(true, 1 * s, never, 3));
    printf("✓ test_checkpoint_waits_for_quiet_keys passed\n");
}

// A player who keeps pressing keys never gets a flash write, however long
// it has been since the last one: no time-based checkpoint (DEC-4)
static void test_checkpoint_never_while_keys_active(void)
{
    const int64_t s = 1000000;
    const int64_t busy[3] = {3599 * s, 3598 * s, 0};
    assert(!counters_checkpoint_due(true, 3600 * s, busy, 3));
    printf("✓ test_checkpoint_never_while_keys_active passed\n");
}

// Key 3 is a key like the others: pressing only it keeps the pad busy
static void test_key3_counts_as_activity(void)
{
    const int64_t s = 1000000;
    const int64_t only_k3[3] = {10 * s, 10 * s, 395 * s};
    assert(!counters_keys_quiet(400 * s, only_k3, 3));
    assert(!counters_checkpoint_due(true, 400 * s, only_k3, 3));
    assert(counters_keys_quiet(425 * s, only_k3, 3));
    printf("✓ test_key3_counts_as_activity passed\n");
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
    test_checkpoint_never_while_keys_active();
    test_key3_counts_as_activity();
    printf("All counter sync unit tests passed successfully!\n");
    return 0;
}
