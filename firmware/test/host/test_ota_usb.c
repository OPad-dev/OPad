// ota_usb.c against stand-ins for the partition, OTA and UI calls: an update
// that finished (DONE) is not started over by a second OtaBegin before the
// restart, which would erase the slot already selected to boot (F7-03).
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "ota/ota_usb.h"
#include "runtime/runtime.h"
#include "esp_ota_ops.h"
#include "mbedtls/sha256.h"
#include "ui/flash_anim.h"
#include "ui/ui.h"

#define SLOT_SIZE (256 * 1024)

static esp_partition_t running = {.size = SLOT_SIZE, .label = "ota_0"};
static esp_partition_t other = {.size = SLOT_SIZE, .label = "ota_1"};
static int erases;
static int writes;
static int restarts;
static void (*restart_hook)(void);
static bool animating;
static int anim_stops;
static opad_state_t state = OPAD_STATE_IDLE;
static int64_t now_us;

const char *esp_err_to_name(esp_err_t err) { (void)err; return "err"; }
void ota_trial_expect_hello(void) {}
int64_t esp_timer_get_time(void) { return now_us; }
esp_err_t esp_partition_erase_range(const esp_partition_t *p, size_t o, size_t n) { (void)p; (void)o; (void)n; erases++; return ESP_OK; }
esp_err_t esp_partition_write(const esp_partition_t *p, size_t o, const void *s, size_t n) { (void)p; (void)o; (void)s; (void)n; writes++; return ESP_OK; }
const esp_partition_t *esp_ota_get_running_partition(void) { return &running; }
const esp_partition_t *esp_ota_get_next_update_partition(const esp_partition_t *s) { (void)s; return &other; }
esp_err_t esp_ota_get_state_partition(const esp_partition_t *p, esp_ota_img_states_t *st) { (void)p; *st = ESP_OTA_IMG_VALID; return ESP_OK; }
esp_err_t esp_ota_set_boot_partition(const esp_partition_t *p) { (void)p; return ESP_OK; }
void mbedtls_sha256_init(mbedtls_sha256_context *c) { memset(c, 0, sizeof(*c)); }
int mbedtls_sha256_starts(mbedtls_sha256_context *c, int is224) { (void)is224; memset(c, 0, sizeof(*c)); return 0; }
int mbedtls_sha256_update(mbedtls_sha256_context *c, const unsigned char *in, size_t n)
{
    for (size_t i = 0; i < n; i++, c->n++) c->sum[c->n % 32] += in[i];
    return 0;
}
int mbedtls_sha256_finish(mbedtls_sha256_context *c, unsigned char out[32]) { memcpy(out, c->sum, 32); return 0; }
void mbedtls_sha256_free(mbedtls_sha256_context *c) { (void)c; }
bool flash_anim_start(void) { animating = true; return true; }
void flash_anim_run(void) {}
void flash_anim_stop(bool for_restart) { (void)for_restart; animating = false; anim_stops++; }
void ui_show_notice(const char *text) { (void)text; }
void ui_clear_notice(void) {}
opad_state_t runtime_get_state(void) { return state; }
void runtime_request_restart_then(void (*before)(void)) { restarts++; restart_hook = before; }

static void digest_of(const uint8_t *data, size_t len, uint8_t out[32])
{
    mbedtls_sha256_context c;
    mbedtls_sha256_starts(&c, 0);
    mbedtls_sha256_update(&c, data, len);
    mbedtls_sha256_finish(&c, out);
}

static uint8_t image[8192];

// A whole update: begin, every chunk, end
static void update_once(void)
{
    uint8_t sha[32];
    digest_of(image, sizeof(image), sha);
    assert(ota_usb_begin(sizeof(image), sha, sizeof(sha)).stage == opad_OtaStage_OTA_STAGE_READY);
    for (uint32_t off = 0; off < sizeof(image); off += 4096) {
        assert(ota_usb_chunk(off, image + off, 4096).stage == opad_OtaStage_OTA_STAGE_WRITTEN);
    }
    assert(ota_usb_end().stage == opad_OtaStage_OTA_STAGE_DONE);
}

int main(void)
{
    for (size_t i = 0; i < sizeof(image); i++) image[i] = (uint8_t)(i * 7 + 3);

    // 1. DONE, then the host (which missed the DONE) begins again before the
    // restart: refused, and the selected slot is neither erased nor written
    update_once();
    assert(restarts == 1);
    int e = erases, w = writes;
    uint8_t sha[32];
    digest_of(image, sizeof(image), sha);
    ota_usb_reply_t r = ota_usb_begin(sizeof(image), sha, sizeof(sha));
    assert(r.stage == opad_OtaStage_OTA_STAGE_ERROR && r.message != NULL);
    assert(ota_usb_chunk(0, image, 4096).stage == opad_OtaStage_OTA_STAGE_ERROR);
    assert(erases == e && writes == w);
    assert(!ota_usb_active());

    // 2. A map starts before the restart: the update screen comes down for
    // it, and the restart (after the map) no longer expects the animation
    assert(animating);
    ota_usb_reply_t out;
    state = OPAD_STATE_PLAYING;
    assert(!ota_usb_poll(&out));
    assert(!animating);
    assert(restart_hook == NULL);
    state = OPAD_STATE_IDLE;
    assert(!ota_usb_poll(&out));

    printf("✓ ota_usb done-state tests passed\n");
    return 0;
}
