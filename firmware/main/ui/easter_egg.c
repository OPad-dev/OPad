#include "easter_egg.h"
#include "easter_egg_gif.h"
#include "lvgl.h"
#include "esp_log.h"
#include "esp_heap_caps.h"

static const char *TAG = "easter_egg";
static lv_obj_t *s_gif_obj = NULL;
static bool s_is_active = false;

// The box the GIF fills on the 320x240 screen, whatever its own size
#define EGG_MAX_W 290
#define EGG_MAX_H 220

// LVGL scales (256 = the GIF's own size): shown, and at both ends of the fade
static int32_t s_scale_full;
static int32_t s_scale_small;

void easter_egg_init(void)
{
    // LVGL's second pool, for the GIF decoder; LVGL serves every allocation
    // from both (sdkconfig.defaults, CONFIG_LV_MEM_SIZE_KILOBYTES)
    void *psram_pool = heap_caps_malloc(512 * 1024, MALLOC_CAP_SPIRAM);
    if (psram_pool) {
        lv_mem_add_pool(psram_pool, 512 * 1024);
        ESP_LOGI(TAG, "Allocated 512KB PSRAM pool for LVGL GIF decoding");
    } else {
        ESP_LOGW(TAG, "No PSRAM for the GIF's 512KB pool: the egg shares LVGL's own pool");
    }
}

static void easter_egg_anim_cb(void *var, int32_t val)
{
    lv_obj_t *obj = (lv_obj_t *)var;
    if (!obj || !s_is_active) {
        return;
    }

    // val ranges from 0 to 1000
    // Phase 1 (val 0 -> 200, ~700ms):
    //   Scale: s_scale_small -> s_scale_full
    //   Opacity: 0 -> 255
    // Phase 2 (val 200 -> 800, ~2100ms):
    //   Scale: s_scale_full
    //   Opacity: 255
    // Phase 3 (val 800 -> 1000, ~700ms):
    //   Scale: s_scale_full -> s_scale_small
    //   Opacity: 255 -> 0

    int32_t scale;
    int32_t opa;

    if (val < 200) {
        scale = s_scale_small + ((s_scale_full - s_scale_small) * val) / 200;
        opa = (255 * val) / 200;
    } else if (val > 800) {
        int32_t progress = val - 800; // 0 to 200
        scale = s_scale_full - ((s_scale_full - s_scale_small) * progress) / 200;
        opa = 255 - (255 * progress) / 200;
    } else {
        scale = s_scale_full;
        opa = 255;
    }

    if (scale < s_scale_small) scale = s_scale_small;
    if (scale > s_scale_full) scale = s_scale_full;
    if (opa < 0) opa = 0;
    if (opa > 255) opa = 255;

    lv_image_set_scale(obj, (uint32_t)scale);
    lv_obj_set_style_opa(obj, (lv_opa_t)opa, 0);
}

static void easter_egg_anim_completed_cb(lv_anim_t *a)
{
    (void)a;
    ESP_LOGI(TAG, "Easter egg animation complete, deleting GIF");
    if (s_gif_obj) {
        lv_obj_delete(s_gif_obj);
        s_gif_obj = NULL;
    }
    s_is_active = false;
}

void easter_egg_stop(void)
{
    if (!s_is_active) {
        return;
    }
    if (s_gif_obj) {
        lv_anim_delete(s_gif_obj, easter_egg_anim_cb);
        lv_obj_delete(s_gif_obj);
        s_gif_obj = NULL;
    }
    s_is_active = false;
}

bool easter_egg_is_active(void)
{
    return s_is_active;
}

void easter_egg_trigger(void)
{
    if (s_is_active) {
        ESP_LOGI(TAG, "Easter egg already playing, ignoring trigger");
        return;
    }

    if (!s_easter_egg_gif) {
        ESP_LOGI(TAG, "No easter egg in this firmware (scripts/embed_easter_egg.py)");
        return;
    }

    ESP_LOGI(TAG, "Playing the 67 easter egg");
    lv_obj_t *top_layer = lv_layer_top();
    s_gif_obj = lv_gif_create(top_layer);
    if (!s_gif_obj) {
        ESP_LOGE(TAG, "Failed to create GIF object");
        return;
    }

    lv_gif_set_color_format(s_gif_obj, LV_COLOR_FORMAT_ARGB8888);
    lv_gif_set_src(s_gif_obj, s_easter_egg_gif);

    if (!lv_gif_is_loaded(s_gif_obj)) {
        ESP_LOGE(TAG, "GIF resource failed to load");
        lv_obj_delete(s_gif_obj);
        s_gif_obj = NULL;
        return;
    }

    // Its size, from the GIF's header (checked by embed_easter_egg.py)
    const uint8_t *gif = s_easter_egg_gif->data;
    int32_t w = gif[6] | (gif[7] << 8);
    int32_t h = gif[8] | (gif[9] << 8);
    s_scale_full = LV_MIN(EGG_MAX_W * 256 / w, EGG_MAX_H * 256 / h);
    s_scale_small = s_scale_full * 3 / 4;

    lv_obj_align(s_gif_obj, LV_ALIGN_CENTER, 0, 0);
    lv_image_set_pivot(s_gif_obj, w / 2, h / 2);

    // Start small and completely transparent
    lv_image_set_scale(s_gif_obj, s_scale_small);
    lv_obj_set_style_opa(s_gif_obj, 0, 0);

    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, s_gif_obj);
    lv_anim_set_values(&a, 0, 1000);
    lv_anim_set_duration(&a, 3500); // 3.5 seconds total
    lv_anim_set_exec_cb(&a, easter_egg_anim_cb);
    lv_anim_set_completed_cb(&a, easter_egg_anim_completed_cb);
    lv_anim_start(&a);

    s_is_active = true;
}
