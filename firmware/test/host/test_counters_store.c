// The real counters/counters.c against an in-memory NVS: a failed write or
// commit keeps the counters dirty and is reported (F5-03), and a sync that
// is not a restore cannot lower Key 3's count (F5-09).
#include <assert.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include "counters/counters.h"
#include "config/nvs_ns.h"
#include "diag/diag.h"
#include "input/key_event.h"
#include "runtime/runtime.h"
#include "nvs_flash.h"
#include "nvs.h"

// --- platform fakes ---------------------------------------------------------

static uint64_t ram_k1, ram_k2, ram_k3;
static opad_state_t state = OPAD_STATE_IDLE;

void key_event_get_lifetime_presses(uint64_t *k1, uint64_t *k2)
{
    *k1 = ram_k1;
    *k2 = ram_k2;
}
void key_event_add_lifetime_presses(uint64_t k1, uint64_t k2)
{
    ram_k1 += k1;
    ram_k2 += k2;
}
uint64_t key_event_get_lifetime_key3(void) { return ram_k3; }
void key_event_add_lifetime_key3(uint64_t k3) { ram_k3 += k3; }
opad_state_t runtime_get_state(void) { return state; }
void diag_record(uint16_t id, uint8_t sev, uint32_t a0, uint32_t a1) { (void)id; (void)sev; (void)a0; (void)a1; }
const char *nvs_ns_name(nvs_ns_id_t id) { (void)id; return "opad"; }
const char *esp_err_to_name(esp_err_t code) { return code == ESP_OK ? "ESP_OK" : "error"; }

// NVS: committed values, values set since the last commit, and failures
typedef struct {
    uint32_t gen;
    uint64_t k1, k2, k3;
    bool has_gen, has_k1, has_k2, has_k3;
} nvs_vals_t;
static nvs_vals_t flash, pending;
static bool fail_set, fail_commit;

esp_err_t nvs_flash_init(void) { return ESP_OK; }
esp_err_t nvs_flash_erase(void) { return ESP_OK; }
esp_err_t nvs_open(const char *name, int mode, nvs_handle_t *h)
{
    (void)name; (void)mode;
    pending = flash;
    *h = 1;
    return ESP_OK;
}
void nvs_close(nvs_handle_t h) { (void)h; }
esp_err_t nvs_commit(nvs_handle_t h)
{
    (void)h;
    if (fail_commit) return ESP_FAIL;
    flash = pending;
    return ESP_OK;
}
esp_err_t nvs_get_u32(nvs_handle_t h, const char *key, uint32_t *out)
{
    (void)h;
    assert(strcmp(key, "generation") == 0);
    if (!flash.has_gen) return ESP_ERR_NVS_NOT_FOUND;
    *out = flash.gen;
    return ESP_OK;
}
esp_err_t nvs_set_u32(nvs_handle_t h, const char *key, uint32_t v)
{
    (void)h;
    assert(strcmp(key, "generation") == 0);
    if (fail_set) return ESP_ERR_NVS_NOT_ENOUGH_SPACE;
    pending.gen = v;
    pending.has_gen = true;
    return ESP_OK;
}
static uint64_t *u64_slot(nvs_vals_t *v, const char *key, bool **has)
{
    if (strcmp(key, "key1_cnt") == 0) { *has = &v->has_k1; return &v->k1; }
    if (strcmp(key, "key2_cnt") == 0) { *has = &v->has_k2; return &v->k2; }
    assert(strcmp(key, "key3_cnt") == 0);
    *has = &v->has_k3;
    return &v->k3;
}
esp_err_t nvs_get_u64(nvs_handle_t h, const char *key, uint64_t *out)
{
    (void)h;
    bool *has;
    uint64_t *slot = u64_slot(&flash, key, &has);
    if (!*has) return ESP_ERR_NVS_NOT_FOUND;
    *out = *slot;
    return ESP_OK;
}
esp_err_t nvs_set_u64(nvs_handle_t h, const char *key, uint64_t v)
{
    (void)h;
    if (fail_set) return ESP_ERR_NVS_NOT_ENOUGH_SPACE;
    bool *has;
    *u64_slot(&pending, key, &has) = v;
    *has = true;
    return ESP_OK;
}

// --- tests ------------------------------------------------------------------

static void boot(void)
{
    ram_k1 = ram_k2 = ram_k3 = 0;
    fail_set = fail_commit = false;
    state = OPAD_STATE_IDLE;
    assert(counters_init() == ESP_OK);
}

static void test_failed_write_stays_dirty(void)
{
    memset(&flash, 0, sizeof(flash));
    boot();
    ram_k1 += 10;
    ram_k3 += 2;
    assert(counters_is_dirty());

    uint32_t writes = counters_get_nvs_writes();
    fail_set = true;
    assert(counters_checkpoint(false) != ESP_OK);
    assert(counters_is_dirty());
    assert(counters_get_nvs_writes() == writes);
    assert(flash.k1 == 0);

    // The next try, with NVS working again, writes and cleans
    fail_set = false;
    assert(counters_checkpoint(false) == ESP_OK);
    assert(!counters_is_dirty());
    assert(flash.k1 == 10 && flash.k3 == 2);
    assert(counters_get_nvs_writes() == writes + 1);
    printf("✓ test_failed_write_stays_dirty passed\n");
}

static void test_failed_commit_stays_dirty(void)
{
    memset(&flash, 0, sizeof(flash));
    boot();
    ram_k2 += 7;
    fail_commit = true;
    assert(counters_checkpoint(false) != ESP_OK);
    assert(counters_is_dirty());
    assert(flash.k2 == 0);
    fail_commit = false;
    assert(counters_checkpoint(false) == ESP_OK);
    assert(!counters_is_dirty() && flash.k2 == 7);
    printf("✓ test_failed_commit_stays_dirty passed\n");
}

static void test_sync_reports_failed_write(void)
{
    memset(&flash, 0, sizeof(flash));
    boot();
    char msg[64] = "";
    fail_set = true;
    // A generation bump alone must stay dirty too, not only the key counts
    assert(counters_sync_from_host(2, 0, 0, NULL, false, msg, sizeof(msg)) != ESP_OK);
    assert(strcmp(msg, "nvs write failed") == 0);
    assert(counters_is_dirty());
    fail_set = false;
    assert(counters_checkpoint(false) == ESP_OK);
    assert(flash.gen == 2);
    assert(!counters_is_dirty());
    printf("✓ test_sync_reports_failed_write passed\n");
}

static void test_sync_cannot_lower_key3_without_restore(void)
{
    memset(&flash, 0, sizeof(flash));
    boot();
    ram_k3 = 50;
    counters_snapshot_t s;
    counters_get(&s);
    char msg[64] = "";
    const uint64_t zero = 0;
    assert(counters_sync_from_host(s.generation, 0, 0, &zero, false, msg, sizeof(msg)) == ESP_ERR_INVALID_ARG);
    assert(strcmp(msg, "non-monotonic") == 0);
    assert(key_event_get_lifetime_key3() == 50);

    // Raising it is a normal sync; lowering it is a restore
    const uint64_t more = 60;
    assert(counters_sync_from_host(s.generation, 0, 0, &more, false, msg, sizeof(msg)) == ESP_OK);
    assert(key_event_get_lifetime_key3() == 60);
    assert(counters_sync_from_host(s.generation, 0, 0, &zero, true, msg, sizeof(msg)) == ESP_OK);
    assert(key_event_get_lifetime_key3() == 0);
    printf("✓ test_sync_cannot_lower_key3_without_restore passed\n");
}

int main(void)
{
    test_failed_write_stays_dirty();
    test_failed_commit_stays_dirty();
    test_sync_reports_failed_write();
    test_sync_cannot_lower_key3_without_restore();
    printf("All counter store tests passed successfully!\n");
    return 0;
}
