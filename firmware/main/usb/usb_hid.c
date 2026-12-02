#include "usb_hid.h"
#include "usb_descriptors.h"
#include "input/keypad.h"
#include "input/latency_stats.h"
#include "diag/diag.h"
#include "esp_timer.h"
#include "tusb.h"
#include "class/hid/hid_device.h"
#include "esp_log.h"
#include <stdatomic.h>

static const char *TAG = "usb_hid";

static uint8_t s_key1_code = 0x1D; // 'z'
static uint8_t s_key2_code = 0x1B; // 'x'
static uint8_t s_retry_code = 0x35; // '`' / '~' (osu! Quick Retry, the touchscreen)

/*
 * Two keyboard reports, each on its own endpoint: key 1 and the touchscreen
 * key on the keyboard interface, key 2 on the media interface. Key 3 (HE V3)
 * rides on the endpoint the other game key does not use (usb_hid_set_key3):
 * playing Z/C it goes with key 2, X/C with key 1, so two game keys never share
 * an endpoint. A report can
 * only be submitted once the host has collected the one before it on the same
 * endpoint (up to 1 ms); with one endpoint, K2 changing within 1 ms of K1 in a
 * stream waited for that. Now a key only waits on its own previous report
 * (at least one debounce lockout old) or, for key 2, a swipe's media report.
 *
 * Who touches what:
 * - s_key_state[k]: written by the key backend's task (core 0),
 *   s_touch_code and s_touch_mods by the touch task (core 1). Each has that
 *   one writer; every submitter reads them all.
 * - s_key3_route (key 3's usage and link): written by the keypad task (core
 *   0) only while key 3 is up, so it never changes under a held key 3. During a map the touch slot only ever holds
 *   Quick Retry; Alt and swipe keys are sent outside gameplay only.
 * Per report (hid_link_t):
 * - change_seq: bumped by its writers after they change a key, so a submit
 *   that loaded it before reading the keys carries at least that change.
 * - sent_seq: the newest change_seq a submitted report carried, raised by
 *   whichever submit succeeds (keypad task, touch task or the TinyUSB task's
 *   completion). A change is pending while sent_seq is behind change_seq.
 *   Unlike a pending flag, one submitter cannot clear another's change.
 * - pending_edge_us: armed only by the keypad task, taken by whoever delivers.
 * - s_press_sent[k]: the newest press of key k a submitted report carried,
 *   raised by whichever submit succeeds.
 *
 * A link sends its current state, so a press and its release that both land
 * while a report is in flight would collapse into "up": the tap would never
 * reach the host. While a key's latest press is unsent, its report shows it
 * down even if it is already up; that report does not count as delivering
 * the release, which goes out one report later (F1-03).
 */
// Per key: presses so far << 1 | down, in one word so a submitter on either
// core reads a matching pair. One writer, the key backend's task.
static atomic_uint s_key_state[3];
static atomic_uint s_press_sent[3];

#define KEY_DOWN(state)    (((state) & 1u) != 0)
#define KEY_PRESSES(state) ((state) >> 1)
// Key the touchscreen holds down (0 = none), and the modifiers with it
static volatile uint8_t s_touch_code = 0;
static volatile uint8_t s_touch_mods = 0;

typedef struct {
    uint8_t instance;
    uint8_t report_id;
    atomic_uint change_seq;
    atomic_uint sent_seq;
    // Edge time of the oldest key change not yet delivered, for latency stats (0 = none)
    atomic_llong pending_edge_us;
} hid_link_t;

enum { LINK_KEY1_TOUCH = 0, LINK_KEY2, LINK_COUNT };

static hid_link_t s_links[LINK_COUNT] = {
    [LINK_KEY1_TOUCH] = {.instance = HID_INSTANCE_KEYBOARD, .report_id = 0},
    [LINK_KEY2] = {.instance = HID_INSTANCE_MEDIA, .report_id = MEDIA_REPORT_ID_KEYBOARD},
};
// Key 3's usage (low byte) and the link it rides on (high byte), in one word
// so a submitter on either core reads a matching pair
#define KEY3_ROUTE(code, link) ((unsigned)(code) | ((unsigned)(link) << 8))
static atomic_uint s_key3_route = KEY3_ROUTE(0x06, LINK_KEY2); // 'c', with key 2

// a is at or past b, with wrap-around
static inline bool seq_reached(unsigned a, unsigned b)
{
    return (int)(a - b) >= 0;
}

// Raises *v to at least to (wrap-around), whoever else raises it meanwhile
static void raise_seq(atomic_uint *v, unsigned to)
{
    unsigned cur = atomic_load(v);
    while (!seq_reached(cur, to) && !atomic_compare_exchange_weak(v, &cur, to)) {
    }
}

static inline bool press_unsent(int key, unsigned state)
{
    return KEY_PRESSES(state) != atomic_load(&s_press_sent[key]);
}

static void record_pending_latency(hid_link_t *link)
{
    int64_t edge = atomic_exchange(&link->pending_edge_us, 0);
    if (edge) {
        latency_stats_record((uint32_t)(esp_timer_get_time() - edge));
    }
}

esp_err_t usb_hid_init(void)
{
    keypad_config_t cfg;
    keypad_get_config(&cfg);
    s_key1_code = cfg.keycode1;
    s_key2_code = cfg.keycode2;

    ESP_LOGI(TAG, "USB HID keyboard initialized (Key1: 0x%02X, Key2: 0x%02X, Key3: 0x%02X, TouchRetry: 0x%02X)",
             s_key1_code, s_key2_code, (uint8_t)atomic_load(&s_key3_route), s_retry_code);
    return ESP_OK;
}

bool usb_hid_is_ready(void)
{
    return tud_hid_n_ready(HID_INSTANCE_KEYBOARD);
}

static bool try_submit(hid_link_t *link);

void usb_hid_set_keycodes(uint8_t key1_code, uint8_t key2_code)
{
    s_key1_code = key1_code;
    s_key2_code = key2_code;
}

bool usb_hid_set_key3(uint8_t key3_code, uint8_t game_keys)
{
    // Key 3 rides with key 2 unless key 2 is a game key and key 1 is not
    uint8_t link = (game_keys & 0x2) && !(game_keys & 0x1) ? LINK_KEY1_TOUCH : LINK_KEY2;
    unsigned route = KEY3_ROUTE(key3_code, link);
    if (route == atomic_load(&s_key3_route)) {
        return true;
    }
    unsigned key3 = atomic_load(&s_key_state[2]);
    if (KEY_DOWN(key3) || press_unsent(2, key3)) {
        // Held, or its press not sent yet: the caller keeps it staged until
        // key 3 is up and the host has seen it
        return false;
    }
    atomic_store(&s_key3_route, route);
    return true;
}

void usb_hid_set_touch_retry_code(uint8_t code)
{
    s_retry_code = code;
}

// What a report carried: each key's press count (when it rides this link),
// and whether it showed a press whose key is already up
typedef struct {
    unsigned presses[3];
    bool here[3];
    bool stale;
} report_keys_t;

// Whether key k shows as down in a report: down now, or a press not yet
// sent. A key that sends nothing (key 3 with no usage) shows nothing, but its
// presses still count as carried.
static bool key_shown(int k, bool sends, report_keys_t *carried)
{
    unsigned state = atomic_load(&s_key_state[k]);
    bool unsent = press_unsent(k, state);
    carried->presses[k] = KEY_PRESSES(state);
    carried->here[k] = true;
    if (!sends) {
        return false;
    }
    if (unsent && !KEY_DOWN(state)) {
        carried->stale = true;
    }
    return KEY_DOWN(state) || unsent;
}

static bool submit_current_state(hid_link_t *link, report_keys_t *carried)
{
    uint8_t keycodes[6] = {0};
    uint8_t mods = 0;

    uint8_t count = 0;
    unsigned key3_route = atomic_load(&s_key3_route);
    uint8_t key3_code = (uint8_t)key3_route;
    bool key3_here = link == &s_links[key3_route >> 8] && key_shown(2, key3_code != 0, carried);
    if (link == &s_links[LINK_KEY2]) {
        if (key_shown(1, true, carried)) {
            keycodes[count++] = s_key2_code;
        }
        if (key3_here) {
            keycodes[count++] = key3_code;
        }
    } else {
        if (key_shown(0, true, carried)) {
            keycodes[count++] = s_key1_code;
        }
        if (key3_here) {
            keycodes[count++] = key3_code;
        }
        uint8_t touch_code = s_touch_code;
        if (touch_code) {
            keycodes[count++] = touch_code;
        }
        mods = s_touch_mods;
    }

    return tud_hid_n_ready(link->instance) &&
           tud_hid_n_keyboard_report(link->instance, link->report_id, mods, keycodes);
}

// Submits the link's current state. On success marks every change up to the
// one loaded here as delivered; on failure they stay pending and the
// completion of the transfer in flight on that endpoint resends them. A
// report that showed an unsent press of a key already up delivers the press
// only: the release stays pending for the next completion.
static bool try_submit(hid_link_t *link)
{
    unsigned seq = atomic_load(&link->change_seq);
    report_keys_t carried = {0};
    if (!submit_current_state(link, &carried)) {
        return false;
    }
    for (int k = 0; k < 3; k++) {
        if (carried.here[k]) {
            raise_seq(&s_press_sent[k], carried.presses[k]);
        }
    }
    if (!carried.stale) {
        raise_seq(&link->sent_seq, seq);
    }
    return true;
}

static bool change_pending(hid_link_t *link)
{
    return !seq_reached(atomic_load(&link->sent_seq), atomic_load(&link->change_seq));
}

void usb_hid_set_touch_key(uint8_t keycode, uint8_t modifiers)
{
    if (s_touch_code == keycode && s_touch_mods == modifiers) {
        return;
    }
    s_touch_code = keycode;
    s_touch_mods = modifiers;
    hid_link_t *link = &s_links[LINK_KEY1_TOUCH];
    atomic_fetch_add(&link->change_seq, 1);
    try_submit(link);
}

void usb_hid_set_touch_retry(bool pressed)
{
    usb_hid_set_touch_key(pressed ? s_retry_code : 0, 0);
}

bool usb_hid_touch_key_delivered(void)
{
    hid_link_t *link = &s_links[LINK_KEY1_TOUCH];
    return !change_pending(link) && tud_hid_n_ready(link->instance);
}

usb_hid_result_t IRAM_ATTR usb_hid_handle_key_event(uint8_t key_index, bool pressed, int64_t edge_us)
{
    hid_link_t *link;
    int k = key_index <= 2 ? key_index : 0;
    if (k == 2) {
        link = &s_links[atomic_load(&s_key3_route) >> 8];
    } else if (k == 1) {
        link = &s_links[LINK_KEY2];
    } else {
        link = &s_links[LINK_KEY1_TOUCH];
    }
    // Only this task writes it: a press counts one more, a release keeps the count
    unsigned state = atomic_load(&s_key_state[k]);
    unsigned presses = KEY_PRESSES(state) + (pressed && !KEY_DOWN(state) ? 1u : 0u);
    atomic_store(&s_key_state[k], (presses << 1) | (pressed ? 1u : 0u));

    // Counted before trying, so a completion racing with this submit still resends
    unsigned seq = atomic_fetch_add(&link->change_seq, 1) + 1;
    if (try_submit(link)) {
        // This report also carries any earlier change that was waiting
        record_pending_latency(link);
        return USB_HID_SENT;
    }
    if (!tud_ready()) {
        // Unconfigured or suspended: the wait is the host's, not the pad's, so
        // no latency sample. usb_hid_resync sends it once the host is back.
        return USB_HID_HOST_ABSENT;
    }
    int64_t none = 0;
    if (atomic_compare_exchange_strong(&link->pending_edge_us, &none, edge_us) &&
        seq_reached(atomic_load(&link->sent_seq), seq)) {
        // A completion delivered this change between the failed submit and
        // arming the edge: take it back now rather than let it age into the
        // next report's latency. Whoever clears it records it, once.
        int64_t armed = edge_us;
        if (atomic_compare_exchange_strong(&link->pending_edge_us, &armed, 0)) {
            latency_stats_record((uint32_t)(esp_timer_get_time() - edge_us));
        }
    }
    return USB_HID_DEFERRED;
}

// Runs in the TinyUSB task when the host configures the device or resumes it.
// A change made while it read nothing had no transfer in flight whose
// completion would resend it, so it waited for that key's next event: a key
// released then stayed down on the host. Every link resends its state now.
void usb_hid_resync(void)
{
    // Taps made while the host read nothing are not replayed: it gets the
    // state now
    for (int k = 0; k < 3; k++) {
        atomic_store(&s_press_sent[k], KEY_PRESSES(atomic_load(&s_key_state[k])));
    }
    for (int i = 0; i < LINK_COUNT; i++) {
        hid_link_t *link = &s_links[i];
        // Armed before the host left, for a change it never read: not a latency
        atomic_store(&link->pending_edge_us, 0);
        atomic_fetch_add(&link->change_seq, 1);
        try_submit(link);
    }
}

// Runs in the TinyUSB task when the previous report reached the host. A change that
// arrived while the endpoint was busy is sent now instead of being lost (stuck key).
// On the media interface the report done may be a swipe's, which frees the
// endpoint for key 2 just the same.
void tud_hid_report_complete_cb(uint8_t instance, uint8_t const *report, uint16_t len)
{
    (void)report;
    (void)len;
    for (int i = 0; i < LINK_COUNT; i++) {
        hid_link_t *link = &s_links[i];
        // On failure another transfer is in flight, and its completion retries
        if (link->instance == instance && change_pending(link) && try_submit(link)) {
            record_pending_latency(link);
        }
    }
}
