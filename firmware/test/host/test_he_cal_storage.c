#include <assert.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include <pthread.h>
#include <time.h>
#include "input/he_cal.h"
#include "input/he_cal_record.h"
#include "runtime/runtime.h"
#include "nvs.h"
#include "config/nvs_ns.h"

// Only the platform boundary is replaced: tests execute the real he_cal.c
// transactions, validation and publication, backed by in-memory records:
// [namespace: opad_cal, opad_cal3][key: cal_a, cal_b, cal3_a, cal3_b]
static he_cal_record_t store[2][4];
static bool stored[2][4];
static int fail_at; // 1 = open, 2 = set_blob, 3 = commit
static const char *fail_key; // NULL = any key, else only set_blob of this key
static unsigned writes;
static bool exercise_concurrency;
static opad_state_t mode = OPAD_STATE_IDLE;

opad_state_t runtime_get_state(void) { return mode; }
void counters_record_nvs_write(void) { writes++; }

// he_cal.c opens whatever name config/nvs_ns.c gives it; the copy itself is
// tested in test_nvs_ns.c
const char *nvs_ns_name(nvs_ns_id_t id) { return id == NVS_NS_CAL ? "opad_cal" : "opad_cal3"; }

static int key_index(const char *key)
{
    static const char *const KEYS[] = {"cal_a", "cal_b", "cal3_a", "cal3_b"};
    for (int i = 0; i < 4; i++) {
        if (strcmp(key, KEYS[i]) == 0) return i;
    }
    assert(!"unknown calibration key");
    return -1;
}

// handle = access | namespace << 1
esp_err_t nvs_open(const char *name, int access, nvs_handle_t *handle)
{
    int ns = strcmp(name, "opad_cal") == 0 ? 0 : 1;
    assert(ns == 0 || strcmp(name, "opad_cal3") == 0);
    *handle = access | ns << 1;
    return access == NVS_READWRITE && fail_at == 1 ? ESP_FAIL : ESP_OK;
}

esp_err_t nvs_get_blob(nvs_handle_t h, const char *key, void *out, size_t *len)
{
    assert((h & 1) == NVS_READONLY && *len == sizeof(he_cal_record_t));
    int ns = h >> 1, slot = key_index(key);
    if (!stored[ns][slot]) return ESP_FAIL;
    memcpy(out, &store[ns][slot], *len);
    return ESP_OK;
}

esp_err_t nvs_set_blob(nvs_handle_t h, const char *key, const void *in, size_t len)
{
    assert((h & 1) == NVS_READWRITE && len == sizeof(he_cal_record_t));
    if (fail_at == 2 && (!fail_key || strncmp(key, fail_key, strlen(fail_key)) == 0)) return ESP_FAIL;
    // IDF v5.5.2 set_blob writes immediately; commit is currently a no-op
    // for a valid handle (nvs_api.cpp / nvs_handle_simple.cpp).
    int ns = h >> 1, slot = key_index(key);
    memcpy(&store[ns][slot], in, len);
    stored[ns][slot] = true;
    assert(he_cal_record_validate(&store[ns][slot]));
    if (exercise_concurrency) {
        const struct timespec delay = {.tv_nsec = 1000000};
        nanosleep(&delay, NULL); // expose interleaved set_blob/commit transactions
    }
    return ESP_OK;
}

esp_err_t nvs_commit(nvs_handle_t h)
{
    assert((h & 1) == NVS_READWRITE);
    if (fail_at == 3) return ESP_FAIL;
    return ESP_OK;
}

void nvs_close(nvs_handle_t h) { (void)h; }

static void expect_keys(const he_calibration_t expected[HE_KEYS_MAX], int keys)
{
    he_calibration_t got[HE_KEYS_MAX];
    he_cal_get_all(got);
    for (int k = 0; k < keys; k++) {
        assert(got[k].rest == expected[k].rest);
        assert(got[k].full == expected[k].full);
        assert(got[k].valid == expected[k].valid);
    }
}

static void expect_active(const he_calibration_t expected[HE_KEYS_MAX]) { expect_keys(expected, 2); }

static void *save_repeatedly(void *calibration)
{
    for (int i = 0; i < 10; i++) assert(he_cal_save(calibration) == ESP_OK);
    return NULL;
}

int main(void)
{
    const he_calibration_t old[HE_KEYS_MAX] = {{.rest = 2080, .full = 2540, .valid = true},
                                      {.rest = 2090, .full = 2580, .valid = true}};
    const he_calibration_t next[HE_KEYS_MAX] = {{.rest = 2086, .full = 2566, .valid = true},
                                       {.rest = 2087, .full = 2590, .valid = true}};
    assert(he_cal_init() == ESP_OK);
    he_calibration_t uncalibrated[HE_KEYS_MAX];
    he_cal_get_all(uncalibrated);
    assert(!uncalibrated[0].valid && !uncalibrated[1].valid);
    fail_at = 3;
    assert(he_cal_save(old) == ESP_FAIL);
    expect_active(uncalibrated);
    fail_at = 0;
    assert(he_cal_save(old) == ESP_OK);
    expect_active(old);
    assert(writes == 1);

    unsigned expected_writes = 1;
    for (int failure = 1; failure <= 3; failure++) {
        fail_at = failure;
        assert(he_cal_save(next) == ESP_FAIL);
        expect_active(old);
        assert(!he_cal_is_dirty());
        assert(he_cal_flush() == ESP_OK);
        assert(writes == expected_writes);
        assert(he_cal_init() == ESP_OK);
        if (failure == 3) {
            // Defensive injected commit error: RAM stayed old, but set_blob
            // had already persisted a valid newer record. Do not promise
            // rollback across reboot merely because commit returned error.
            expect_active(next);
            fail_at = 0;
            assert(he_cal_save(old) == ESP_OK);
            expected_writes++;
        } else {
            expect_active(old);
        }
    }
    fail_at = 0;
    // A finished run is saved whatever the runtime state: its keys are
    // suppressed until the save returns, and tosu may report a replay or an
    // autoplay map as gameplay mid-run (F3-05)
    mode = OPAD_STATE_PLAYING;
    assert(he_cal_save(old) == ESP_OK);
    assert(writes == ++expected_writes);
    mode = OPAD_STATE_COOLDOWN;
    assert(he_cal_save(next) == ESP_OK);
    assert(writes == ++expected_writes);
    expect_active(next);
    mode = OPAD_STATE_IDLE;
    assert(he_cal_save(next) == ESP_OK);
    assert(writes == ++expected_writes);
    assert(stored[0][0] && stored[0][1]);
    assert(he_cal_init() == ESP_OK);
    expect_active(next);

    // Existing deferred API still flushes once IDLE, serialized with saves.
    mode = OPAD_STATE_PLAYING;
    assert(he_cal_set(old) == ESP_OK && he_cal_is_dirty());
    assert(he_cal_flush() == ESP_OK && writes == expected_writes);
    mode = OPAD_STATE_IDLE;
    assert(he_cal_flush() == ESP_OK && writes == ++expected_writes);
    assert(!he_cal_is_dirty());
    assert(he_cal_init() == ESP_OK);
    expect_active(old);
    uint32_t before_seq = store[0][0].seq > store[0][1].seq ? store[0][0].seq : store[0][1].seq;
    exercise_concurrency = true;
    pthread_t writers[2];
    assert(pthread_create(&writers[0], NULL, save_repeatedly, (void *)old) == 0);
    assert(pthread_create(&writers[1], NULL, save_repeatedly, (void *)next) == 0);
    for (int i = 0; i < 2; i++) assert(pthread_join(writers[i], NULL) == 0);
    assert(writes == expected_writes + 20);
    assert(he_cal_record_validate(&store[0][0]) && he_cal_record_validate(&store[0][1]));
    assert((store[0][0].seq == before_seq + 20 && store[0][1].seq == before_seq + 19) ||
           (store[0][1].seq == before_seq + 20 && store[0][0].seq == before_seq + 19));
    he_calibration_t latest[HE_KEYS_MAX];
    he_cal_get_all(latest);
    assert(he_cal_init() == ESP_OK);
    expect_active(latest);

    // V3: keys 1-2 and key 3 are two record pairs written one after the
    // other. A cut between them must not pair new keys 1-2 with an old key 3
    // (F3-04): the unpaired key 3 loads invalid, so the pad asks to recalibrate.
    exercise_concurrency = false;
    he_cal_use_v3_store();
    assert(he_cal_init() == ESP_OK);
    const he_calibration_t a3[HE_KEYS_MAX] = {{.rest = 2080, .full = 2540, .valid = true},
                                              {.rest = 2090, .full = 2580, .valid = true},
                                              {.rest = 2070, .full = 2560, .valid = true}};
    const he_calibration_t b3[HE_KEYS_MAX] = {{.rest = 2081, .full = 2541, .valid = true},
                                              {.rest = 2091, .full = 2581, .valid = true},
                                              {.rest = 2071, .full = 2561, .valid = true}};
    assert(he_cal_save(a3) == ESP_OK);
    assert(he_cal_init() == ESP_OK);
    expect_keys(a3, 3);
    fail_at = 2;
    fail_key = "cal3_";
    assert(he_cal_save(b3) == ESP_FAIL);
    expect_keys(a3, 3);  // RAM keeps the old calibration
    fail_at = 0;
    fail_key = NULL;
    assert(he_cal_init() == ESP_OK);
    he_calibration_t cut[HE_KEYS_MAX];
    he_cal_get_all(cut);
    expect_active(b3);  // keys 1-2 were persisted
    assert(!cut[2].valid);
    assert(he_cal_save(b3) == ESP_OK);
    assert(he_cal_init() == ESP_OK);
    expect_keys(b3, 3);

    // Records from firmware that left the pairing field at 0 still pair
    // with each other, so an update keeps a V3 pad's calibration
    memset(stored[1], 0, sizeof(stored[1]));
    he_cal_record_pack(&store[1][0], 7, a3);
    const he_calibration_t k3[2] = {a3[2], a3[2]};
    he_cal_record_pack(&store[1][2], 3, k3);
    stored[1][0] = stored[1][2] = true;
    assert(store[1][0].reserved == 0 && store[1][2].reserved == 0);
    assert(he_cal_init() == ESP_OK);
    expect_keys(a3, 3);
    // ...and the next save pairs them under a non-zero generation
    assert(he_cal_save(b3) == ESP_OK);
    assert(store[1][1].reserved != 0 && store[1][1].reserved == store[1][3].reserved);
    assert(he_cal_init() == ESP_OK);
    expect_keys(b3, 3);
    puts("Calibration storage preserves RAM on errors; reboot follows persisted records.");
    return 0;
}
