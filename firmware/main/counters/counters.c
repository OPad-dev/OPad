#include "config/nvs_ns.h"
#include "counters.h"
#include "counter_sync_rules.h"
#include "input/key_event.h"
#include "runtime/runtime.h"
#include "diag/diag.h"
#include "nvs_flash.h"
#include "nvs.h"
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>

static const char *TAG = "counters";
#define NVS_NAMESPACE nvs_ns_name(NVS_NS_COUNTERS)

static uint32_t s_generation = 1;
// What NVS holds: the counters are dirty until a checkpoint has committed them
static uint32_t s_last_saved_generation = 1;
static uint64_t s_last_saved_key1 = 0;
static uint64_t s_last_saved_key2 = 0;
static uint64_t s_last_saved_key3 = 0;
static bool s_initialized = false;
static bool s_counters_nvs_ok = false;
static uint32_t s_nvs_writes = 0;
// Serialises checkpoint/sync/reset between the runtime and protocol tasks
static SemaphoreHandle_t s_lock = NULL;
static atomic_bool s_checkpoint_requested = false;

/*
 * Move the RAM counters from `from` to `to` by adding the difference rather
 * than storing `to`: presses the key ISR counts after `from` was read survive.
 * Unsigned wrap-around makes this work for decreases (forced sync, reset) too.
 */
static void rebase_lifetime_presses(const counters_snapshot_t *from, uint64_t to_k1, uint64_t to_k2)
{
    key_event_add_lifetime_presses(to_k1 - from->lifetime_key1, to_k2 - from->lifetime_key2);
}

static esp_err_t checkpoint_locked(bool force);

bool counters_is_nvs_ok(void)
{
    return s_counters_nvs_ok;
}

uint32_t counters_get_nvs_writes(void)
{
    return s_nvs_writes;
}

void counters_record_nvs_write(void)
{
    s_nvs_writes++;
}

esp_err_t counters_init(void)
{
#if defined(CONFIG_OPAD_TEST_FAIL_NVS) || defined(OPAD_TEST_FAIL_NVS)
    ESP_LOGW(TAG, "FORCED NVS FAILURE (OPAD_TEST_FAIL_NVS active)");
    s_counters_nvs_ok = false;
    return ESP_FAIL;
#endif

    esp_err_t err = nvs_flash_init();
    if (err == ESP_ERR_NVS_NO_FREE_PAGES || err == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        ESP_LOGW(TAG, "Erasing corrupted/outdated NVS flash...");
        diag_record(DIAG_EVENT_NVS_ERASED, 2 /* WARN */, 0, 0);
        esp_err_t erase_err = nvs_flash_erase();
        if (erase_err != ESP_OK) {
            diag_record(DIAG_EVENT_NVS_INIT_FAILED, 3 /* ERROR */, (uint32_t)erase_err, 0);
            ESP_LOGE(TAG, "Failed to erase NVS: %s", esp_err_to_name(erase_err));
            s_counters_nvs_ok = false;
            return erase_err;
        }
        err = nvs_flash_init();
    }
    if (err != ESP_OK) {
        diag_record(DIAG_EVENT_NVS_INIT_FAILED, 3 /* ERROR */, (uint32_t)err, 0);
        ESP_LOGE(TAG, "Failed to initialize NVS flash: %s (continuing with RAM counters)", esp_err_to_name(err));
        s_counters_nvs_ok = false;
        return err;
    }

    nvs_handle_t handle;
    err = nvs_open(NVS_NAMESPACE, NVS_READWRITE, &handle);
    if (err != ESP_OK) {
        diag_record(DIAG_EVENT_NVS_INIT_FAILED, 3 /* ERROR */, (uint32_t)err, 0);
        ESP_LOGE(TAG, "Failed to open NVS namespace '%s': %s (continuing with RAM counters)", NVS_NAMESPACE, esp_err_to_name(err));
        s_counters_nvs_ok = false;
        return err;
    }

    if (!s_lock) {
        s_lock = xSemaphoreCreateMutex();
    }

    // A fresh pad's zeros; if they cannot be written, the next boot reads none
    // and starts from the same zeros, so only a warning
    esp_err_t write_err = ESP_OK;
    err = nvs_get_u32(handle, "generation", &s_generation);
    if (err == ESP_ERR_NVS_NOT_FOUND) {
        s_generation = 1;
        write_err = nvs_set_u32(handle, "generation", s_generation);
    }

    uint64_t k1 = 0;
    err = nvs_get_u64(handle, "key1_cnt", &k1);
    if (err == ESP_ERR_NVS_NOT_FOUND) {
        k1 = 0;
        if (write_err == ESP_OK) {
            write_err = nvs_set_u64(handle, "key1_cnt", k1);
        }
    }

    uint64_t k2 = 0;
    err = nvs_get_u64(handle, "key2_cnt", &k2);
    if (err == ESP_ERR_NVS_NOT_FOUND) {
        k2 = 0;
        if (write_err == ESP_OK) {
            write_err = nvs_set_u64(handle, "key2_cnt", k2);
        }
    }

    // Key 3 (HE V3): written by the first checkpoint that has a press to keep
    uint64_t k3 = 0;
    if (nvs_get_u64(handle, "key3_cnt", &k3) != ESP_OK) {
        k3 = 0;
    }

    if (write_err == ESP_OK) {
        write_err = nvs_commit(handle);
    }
    nvs_close(handle);
    if (write_err != ESP_OK) {
        ESP_LOGW(TAG, "Could not write the initial counters: %s", esp_err_to_name(write_err));
    }

    // Keypad starts with RAM counters at 0. counters_init adds NVS values
    // (key_event_add_lifetime_presses) rather than overwriting, so any keypresses
    // that occurred between HID-ready and counters_init are preserved.
    key_event_add_lifetime_presses(k1, k2);
    key_event_add_lifetime_key3(k3);

    s_last_saved_generation = s_generation;
    s_last_saved_key1 = k1;
    s_last_saved_key2 = k2;
    s_last_saved_key3 = k3;
    s_initialized = true;
    s_counters_nvs_ok = true;

    ESP_LOGI(TAG, "Counters initialized: Gen=%lu, Key1=%llu, Key2=%llu",
             (unsigned long)s_generation,
             (unsigned long long)k1,
             (unsigned long long)k2);
    return ESP_OK;
}

void counters_get(counters_snapshot_t *snapshot)
{
    if (!snapshot) {
        return;
    }

    uint64_t ram_k1 = 0;
    uint64_t ram_k2 = 0;
    key_event_get_lifetime_presses(&ram_k1, &ram_k2);

    snapshot->generation = s_generation;
    snapshot->lifetime_key1 = ram_k1;
    snapshot->lifetime_key2 = ram_k2;
    snapshot->lifetime_key3 = key_event_get_lifetime_key3();
}

esp_err_t counters_sync_from_host(uint32_t generation, uint64_t k1, uint64_t k2, const uint64_t *k3, bool force,
                                  char *err_msg, size_t err_msg_len)
{
    if (runtime_get_state() != OPAD_STATE_IDLE) {
        ESP_LOGW(TAG, "Cannot sync counters while active (state != IDLE)");
        if (err_msg && err_msg_len > 0) {
            snprintf(err_msg, err_msg_len, "not idle");
        }
        return ESP_ERR_INVALID_STATE;
    }

    if (!s_counters_nvs_ok) {
        ESP_LOGW(TAG, "Cannot sync counters: NVS unavailable");
        if (err_msg && err_msg_len > 0) {
            snprintf(err_msg, err_msg_len, "nvs unavailable");
        }
        return ESP_ERR_NOT_SUPPORTED;
    }

    xSemaphoreTake(s_lock, portMAX_DELAY);

    // Monotonicity / generation validation unless forced
    counters_snapshot_t current;
    counters_get(&current);

    if (!counters_validate_sync_acceptance(current.generation, current.lifetime_key1, current.lifetime_key2,
                                           current.lifetime_key3, generation, k1, k2, k3, force, err_msg,
                                           err_msg_len)) {
        xSemaphoreGive(s_lock);
        ESP_LOGW(TAG, "Rejected sync: %s", err_msg ? err_msg : "invalid");
        return ESP_ERR_INVALID_ARG;
    }

    s_generation = generation;
    rebase_lifetime_presses(&current, k1, k2);
    if (k3) {
        key_event_add_lifetime_key3(*k3 - current.lifetime_key3);  // to *k3, modulo 2^64
    }

    if (err_msg && err_msg_len > 0) {
        err_msg[0] = '\0';
    }

    esp_err_t err = checkpoint_locked(true);
    xSemaphoreGive(s_lock);
    if (err != ESP_OK && err_msg && err_msg_len > 0) {
        snprintf(err_msg, err_msg_len, "nvs write failed");
    }
    return err;
}

bool counters_is_dirty(void)
{
    uint64_t k1 = 0, k2 = 0;
    key_event_get_lifetime_presses(&k1, &k2);
    return s_generation != s_last_saved_generation || k1 != s_last_saved_key1 || k2 != s_last_saved_key2 ||
           key_event_get_lifetime_key3() != s_last_saved_key3;
}

void counters_request_checkpoint(void)
{
    atomic_store(&s_checkpoint_requested, true);
}

bool counters_take_checkpoint_request(void)
{
    return atomic_exchange(&s_checkpoint_requested, false);
}

esp_err_t counters_checkpoint(bool force)
{
    if (!s_initialized || !s_counters_nvs_ok) {
        return ESP_OK; // Silently skip write if uninitialized or NVS failed
    }

    xSemaphoreTake(s_lock, portMAX_DELAY);
    esp_err_t err = checkpoint_locked(force);
    xSemaphoreGive(s_lock);
    return err;
}

static esp_err_t checkpoint_locked(bool force)
{

    // STRICT SPEC INVARIANT: Zero flash writes during gameplay and cooldown
    if (runtime_get_state() != OPAD_STATE_IDLE) {
        return ESP_OK; // Silently skip write
    }

    counters_snapshot_t current;
    counters_get(&current);

    if (!force && current.generation == s_last_saved_generation && current.lifetime_key1 == s_last_saved_key1 &&
        current.lifetime_key2 == s_last_saved_key2 && current.lifetime_key3 == s_last_saved_key3) {
        return ESP_OK; // Clean, no writes needed
    }

    nvs_handle_t handle;
    esp_err_t err = nvs_open(NVS_NAMESPACE, NVS_READWRITE, &handle);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "Failed to open NVS for checkpoint: %s", esp_err_to_name(err));
        return err;
    }

    err = nvs_set_u32(handle, "generation", current.generation);
    if (err == ESP_OK) {
        err = nvs_set_u64(handle, "key1_cnt", current.lifetime_key1);
    }
    if (err == ESP_OK) {
        err = nvs_set_u64(handle, "key2_cnt", current.lifetime_key2);
    }
    if (err == ESP_OK && (current.lifetime_key3 != 0 || s_last_saved_key3 != 0)) {
        err = nvs_set_u64(handle, "key3_cnt", current.lifetime_key3);
    }
    if (err == ESP_OK) {
        err = nvs_commit(handle);
    }
    nvs_close(handle);
    if (err != ESP_OK) {
        // Still dirty: the runtime tries again, and nothing claims these were saved
        ESP_LOGE(TAG, "Counters checkpoint failed: %s", esp_err_to_name(err));
        return err;
    }

    s_nvs_writes++;
    s_last_saved_generation = current.generation;
    s_last_saved_key1 = current.lifetime_key1;
    s_last_saved_key2 = current.lifetime_key2;
    s_last_saved_key3 = current.lifetime_key3;

    ESP_LOGI(TAG, "Counters checkpointed to NVS: Gen=%lu, K1=%llu, K2=%llu (total writes=%lu)",
             (unsigned long)current.generation,
             (unsigned long long)current.lifetime_key1,
             (unsigned long long)current.lifetime_key2,
             (unsigned long)s_nvs_writes);
    return ESP_OK;
}

esp_err_t counters_reset(void)
{
    if (runtime_get_state() != OPAD_STATE_IDLE) {
        return ESP_ERR_INVALID_STATE;
    }
    if (!s_counters_nvs_ok) {
        return ESP_ERR_NOT_SUPPORTED;
    }

    xSemaphoreTake(s_lock, portMAX_DELAY);
    counters_snapshot_t current;
    counters_get(&current);
    s_generation++;
    rebase_lifetime_presses(&current, 0, 0);
    key_event_add_lifetime_key3(0 - current.lifetime_key3);  // to 0, modulo 2^64
    esp_err_t err = checkpoint_locked(true);
    xSemaphoreGive(s_lock);
    return err;
}
