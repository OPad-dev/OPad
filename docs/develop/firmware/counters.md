---
title: Firmware Counters Subsystem
description: Implementation reference for monotonic keypress counters, sync validation rules, atomic delta rebasing, and lazy NVS checkpointing.
sidebar:
  order: 7
---

The counters subsystem persists 64-bit lifetime press counts for Key 1, Key 2, and Key 3 in NVS (`NVS_NS_COUNTERS` / `"opad"`) while keeping all live increments lockless in RAM on Core 0 ([/firmware/main/counters/counters.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/counters/counters.c), [/firmware/main/counters/counter_sync_rules.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/counters/counter_sync_rules.c)).

## Storage & RAM State (`counters.c`)

- Live press totals live in 64-bit counters the key ISR increments without a lock (`count64_t`, [/firmware/main/input/key_counts.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/key_counts.h)) inside [/firmware/main/input/key_event.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/key_event.c) (`s_lifetime_presses[KEY_ID_COUNT]`).
- `counters.c` tracks `s_generation`, `s_last_saved_key1`, `s_last_saved_key2`, `s_last_saved_key3`, and `s_nvs_writes`, persisted under NVS keys `"generation"`, `"key1_cnt"`, `"key2_cnt"`, and `"key3_cnt"` (written only when Key 3 is non-zero or was previously saved).
- A FreeRTOS mutex/semaphore `s_lock` serializes NVS checkpoints and host syncs on Core 1; Core 0 ISRs and key tasks never take `s_lock`.

## Sync Validation (`counter_sync_rules.c`)

Incoming `CounterSyncRequest` values are checked by `counters_validate_sync_acceptance` in [/firmware/main/counters/counter_sync_rules.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/counters/counter_sync_rules.c):

```c
bool counters_validate_sync_acceptance(
    uint32_t current_gen, uint64_t current_k1, uint64_t current_k2, uint64_t current_k3,
    uint32_t host_gen, uint64_t host_k1, uint64_t host_k2, const uint64_t *host_k3,
    bool force, char *err_msg, size_t err_msg_len);
```

Unless `force` is true:
1. `host_gen < current_gen` -> rejected (`"stale generation"`).
2. `host_gen == current_gen` and (`host_k1 < current_k1`, `host_k2 < current_k2`, or a `host_k3` given and `*host_k3 < current_k3`) -> rejected (`"non-monotonic"`). `host_k3` is `NULL` when the sync leaves Key 3's count alone.
3. `host_gen > current_gen` -> accepted unconditionally (supports authorized resets and backup restores).

`counters_sync_from_host` also refuses syncs when `runtime_get_state() != OPAD_STATE_IDLE` (`"not idle"`) or when NVS failed initialization (`"nvs unavailable"`).

## Atomic Delta Rebasing

To preserve taps pressed while a sync message is in flight, `counters_sync_from_host` in [/firmware/main/counters/counters.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/counters/counters.c) takes a snapshot before validation and applies only the difference via `rebase_lifetime_presses` (and `key_event_add_lifetime_key3(*k3 - current.lifetime_key3)` modulo `2^64`):

```text
delta = target - snapshot
RAM_counter += delta
```

Any press accepted between `counters_get(&current)` and `rebase_lifetime_presses` remains counted.

## Lazy Quiescence Checkpointing

`checkpoint_locked` refuses writes whenever `runtime_get_state() != OPAD_STATE_IDLE` and skips writing when the generation and RAM counts match `s_last_saved_generation` and `s_last_saved_key*` (unless `force`). Every `nvs_set_*` and the `nvs_commit` are checked: on an error the `s_last_saved_*` values stay as they were, so the counters stay dirty, and the error is returned. The runtime task then waits for the next quiet period before trying again (`s_checkpoint_failed_us` in [/firmware/main/runtime/runtime.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/runtime/runtime.c)). In `IDLE`, `runtime_supervisor_task` checkpoints when:

- `counters_checkpoint_due()` ([/firmware/main/counters/counter_sync_rules.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/counters/counter_sync_rules.c)) says so: no press on any key, Key 3 included, for `COUNTERS_CHECKPOINT_QUIET_US` (30 s) (`counters_keys_quiet()`). There is no time-based checkpoint while keys are in use;
- a USB suspend requested it (`counters_request_checkpoint()` from `usb_event_handler` in [/firmware/main/app_main.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/app_main.c));
- a host-requested restart is about to run.

A successful host sync writes at once with `checkpoint_locked(true)`; a reset from the host is a sync with a higher generation and `force_restore`. A sync whose write fails answers `success = false` with `"nvs write failed"`. With NVS unavailable (`CONFIG_OPAD_TEST_FAIL_NVS` proves it) counters keep running in RAM only.

How the desktop decides which side's counts win is in [Counters and Ownership](../../explanation/counters-and-ownership.md).
