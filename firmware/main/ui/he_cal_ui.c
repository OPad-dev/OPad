#include "he_cal_ui.h"
#include "ui/he_cal_engine.h"
#include "input/he_backend.h"
#include "input/he_cal_runner.h"
#include "input/he_cal_policy.h"
#include "ui/core/ui_core.h"
#include "lvgl.h"
#include "esp_timer.h"
#include "esp_log.h"

static const char *TAG = "he_cal_ui";

/*
 * Draws the calibration flow (ui/he_cal_engine.c) from a snapshot, every
 * 20 ms in an LVGL timer. Nothing here drains samples, saves or waits: a
 * busy engine (a start waiting for key reporting) only skips a frame.
 */

#define BOOT_APP_WAIT_US 5000000 // 5 seconds grace period for capable app to connect

static lv_obj_t *s_overlay = NULL;
static lv_obj_t *s_title_label = NULL;
static lv_obj_t *s_prompt_label = NULL;
static lv_obj_t *s_info_label = NULL;
static lv_obj_t *s_btn_obj = NULL;
static lv_obj_t *s_btn_label = NULL;
static lv_obj_t *s_boxes[5] = {NULL};

static void update_boxes_visibility(bool visible, uint8_t count)
{
    for (int i = 0; i < 5; i++) {
        if (!s_boxes[i]) continue;
        if (!visible) {
            lv_obj_add_flag(s_boxes[i], LV_OBJ_FLAG_HIDDEN);
        } else {
            lv_obj_remove_flag(s_boxes[i], LV_OBJ_FLAG_HIDDEN);
            if (i < count) {
                lv_obj_set_style_bg_color(s_boxes[i], lv_color_hex(0x2E7D32), 0); // Green
                lv_obj_set_style_border_color(s_boxes[i], lv_color_hex(0x4CAF50), 0);
            } else {
                lv_obj_set_style_bg_color(s_boxes[i], lv_color_hex(0x2A2A2A), 0); // Gray
                lv_obj_set_style_border_color(s_boxes[i], lv_color_hex(0x555555), 0);
            }
        }
    }
}

// Wording approved by the owner 2026-10-21 (Q3 in
// docs/history/2026-10-21-he-calibration-report.md); they may still adjust it.
static void show_lock_screen(const he_cal_view_t *v)
{
    if (!s_overlay) return;

    he_lock_screen_mode_t mode = he_cal_lock_screen_mode(
        v->app_capable,
        v->host_disconnected,
        v->since_start_us,
        BOOT_APP_WAIT_US);

    lv_obj_set_style_bg_color(s_overlay, lv_color_hex(0x5A1010), 0); // Dark Red
    lv_label_set_text(s_title_label, "Keys not calibrated");
    update_boxes_visibility(false, 0);

    switch (mode) {
    case HE_LOCK_SCREEN_USE_APP:
        lv_label_set_text(s_prompt_label, "Calibrate in the OPad app");
        lv_label_set_text(s_info_label, "on your PC");
        he_cal_engine_set_button(false);
        lv_obj_add_flag(s_btn_obj, LV_OBJ_FLAG_HIDDEN);
        break;
    case HE_LOCK_SCREEN_WAIT_FOR_APP:
        lv_label_set_text(s_prompt_label, "Looking for the OPad app...");
        lv_label_set_text(s_info_label, "");
        he_cal_engine_set_button(false);
        lv_obj_add_flag(s_btn_obj, LV_OBJ_FLAG_HIDDEN);
        break;
    case HE_LOCK_SCREEN_NO_APP_BUTTON:
    default:
        lv_label_set_text(s_prompt_label, "For the best setup, get the app:");
        lv_label_set_text(s_info_label, OPAD_DOWNLOAD_URL);
        he_cal_engine_set_button(true);
        lv_label_set_text(s_btn_label, "Calibrate here");
        lv_obj_remove_flag(s_btn_obj, LV_OBJ_FLAG_HIDDEN);
        break;
    }
}

static void update_calibration_screen(const he_cal_view_t *v)
{
    if (!s_overlay) return;

    if (v->disconnect_failed) {
        lv_obj_set_style_bg_color(s_overlay, lv_color_hex(0x5A1010), 0); // Red
        lv_label_set_text(s_title_label, "Calibration failed");
        lv_label_set_text(s_prompt_label, "The OPad app disconnected");
        lv_label_set_text(s_info_label, "");
        update_boxes_visibility(false, 0);
        lv_label_set_text(s_btn_label, "Try again");
        bool button = v->locked && !v->app_capable;
        if (button) lv_obj_remove_flag(s_btn_obj, LV_OBJ_FLAG_HIDDEN);
        else lv_obj_add_flag(s_btn_obj, LV_OBJ_FLAG_HIDDEN);
        he_cal_engine_set_button(button);
        return;
    }

    const he_runner_progress_t *p = &v->prog;

    lv_obj_set_style_bg_color(s_overlay, lv_color_hex(0x1E1E1E), 0); // Dark Gray

    switch (p->stage) {
    case HE_RUNNER_REST:
        lv_label_set_text(s_title_label, "Calibrating");
        lv_label_set_text(s_prompt_label, p->keys > 2 ? "Take your fingers off all keys"
                                                        : "Take your fingers off both keys");
        lv_label_set_text(s_info_label, "");
        update_boxes_visibility(false, 0);
        lv_obj_add_flag(s_btn_obj, LV_OBJ_FLAG_HIDDEN);
        he_cal_engine_set_button(false);
        break;

    case HE_RUNNER_KEY1:
    case HE_RUNNER_KEY2:
    case HE_RUNNER_KEY3: {
        static const char *const TITLES[] = {"Key 1", "Key 2", "Key 3"};
        static const char *const PROMPTS[] = {"Press key 1 all the way, 5 times",
                                              "Press key 2 all the way, 5 times",
                                              "Press key 3 all the way, 5 times"};
        int k = (int)(p->stage - HE_RUNNER_KEY1);
        lv_label_set_text(s_title_label, TITLES[k]);
        lv_label_set_text(s_prompt_label, PROMPTS[k]);
        lv_label_set_text(s_info_label, "Let it come fully up each time");
        update_boxes_visibility(true, p->presses_done);
        lv_obj_add_flag(s_btn_obj, LV_OBJ_FLAG_HIDDEN);
        he_cal_engine_set_button(false);
        break;
    }

    case HE_RUNNER_SUCCESS:
        lv_obj_set_style_bg_color(s_overlay, lv_color_hex(0x1B381E), 0); // Green Tint
        lv_label_set_text(s_title_label, "Done!");
        lv_label_set_text(s_prompt_label, "Your keys are ready");
        lv_label_set_text(s_info_label, "");
        update_boxes_visibility(false, 0);
        lv_obj_add_flag(s_btn_obj, LV_OBJ_FLAG_HIDDEN);
        he_cal_engine_set_button(false);
        break;

    case HE_RUNNER_FAILED: {
        bool app = v->app_capable || !v->locked;
        lv_obj_set_style_bg_color(s_overlay, lv_color_hex(0x5A1010), 0); // Red
        lv_label_set_text(s_title_label, "Calibration failed");
        lv_label_set_text(s_prompt_label, v->error ? v->error : "Failed");
        update_boxes_visibility(false, 0);
        if (app) {
            lv_label_set_text(s_info_label, "Try again in the OPad app");
            lv_obj_add_flag(s_btn_obj, LV_OBJ_FLAG_HIDDEN);
            he_cal_engine_set_button(false);
        } else {
            lv_label_set_text(s_info_label, "");
            lv_label_set_text(s_btn_label, "Try again");
            lv_obj_remove_flag(s_btn_obj, LV_OBJ_FLAG_HIDDEN);
            he_cal_engine_set_button(true);
        }
        break;
    }

    default:
        break;
    }
}

static void create_overlay_objects(void)
{
    if (s_overlay) return;

    s_overlay = lv_obj_create(lv_layer_top());
    lv_obj_remove_style_all(s_overlay);
    lv_obj_remove_flag(s_overlay, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_size(s_overlay, UI_SCREEN_W, UI_SCREEN_H);
    lv_obj_set_pos(s_overlay, 0, 0);
    lv_obj_set_style_bg_opa(s_overlay, LV_OPA_COVER, 0);

    // Title
    s_title_label = lv_label_create(s_overlay);
    lv_obj_set_style_text_font(s_title_label, &lv_font_montserrat_16, 0);
    lv_obj_set_style_text_color(s_title_label, lv_color_hex(0xFFB74D), 0); // Gold / Accent
    lv_obj_set_style_text_align(s_title_label, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_set_size(s_title_label, UI_SCREEN_W, 24);
    lv_obj_set_pos(s_title_label, 0, 20);

    // Prompt
    s_prompt_label = lv_label_create(s_overlay);
    lv_obj_set_style_text_font(s_prompt_label, &lv_font_montserrat_16, 0);
    lv_obj_set_style_text_color(s_prompt_label, lv_color_white(), 0);
    lv_obj_set_style_text_align(s_prompt_label, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_set_size(s_prompt_label, UI_SCREEN_W, 28);
    lv_obj_set_pos(s_prompt_label, 0, 56);

    // Subtext / URL
    s_info_label = lv_label_create(s_overlay);
    lv_obj_set_style_text_font(s_info_label, &lv_font_montserrat_14, 0);
    lv_obj_set_style_text_color(s_info_label, lv_color_hex(0xCCCCCC), 0);
    lv_obj_set_style_text_align(s_info_label, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_set_size(s_info_label, UI_SCREEN_W, 24);
    lv_obj_set_pos(s_info_label, 0, 88);

    // 5 Press Indicator Boxes (Key 1 & Key 2)
    int start_x = (UI_SCREEN_W - (5 * 32 + 4 * 12)) / 2;
    for (int i = 0; i < 5; i++) {
        lv_obj_t *box = lv_obj_create(s_overlay);
        s_boxes[i] = box;
        lv_obj_remove_style_all(box);
        lv_obj_remove_flag(box, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
        lv_obj_set_size(box, 32, 32);
        lv_obj_set_pos(box, start_x + i * 44, 120);
        lv_obj_set_style_radius(box, 6, 0);
        lv_obj_set_style_border_width(box, 2, 0);
        lv_obj_set_style_bg_opa(box, LV_OPA_COVER, 0);

        lv_obj_t *num = lv_label_create(box);
        lv_obj_set_style_text_font(num, &lv_font_montserrat_14, 0);
        lv_obj_set_style_text_color(num, lv_color_white(), 0);
        lv_obj_set_style_text_align(num, LV_TEXT_ALIGN_CENTER, 0);
        lv_obj_set_size(num, 32, 20);
        lv_obj_set_pos(num, 0, 6);
        lv_label_set_text_fmt(num, "%d", i + 1);
    }
    update_boxes_visibility(false, 0);

    // Button container
    s_btn_obj = lv_obj_create(s_overlay);
    lv_obj_remove_style_all(s_btn_obj);
    lv_obj_remove_flag(s_btn_obj, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_size(s_btn_obj, HE_CAL_BTN_W, HE_CAL_BTN_H);
    lv_obj_set_pos(s_btn_obj, HE_CAL_BTN_X, HE_CAL_BTN_Y);
    lv_obj_set_style_radius(s_btn_obj, 8, 0);
    lv_obj_set_style_bg_color(s_btn_obj, lv_color_hex(0x37474F), 0);
    lv_obj_set_style_bg_opa(s_btn_obj, LV_OPA_COVER, 0);
    lv_obj_set_style_border_color(s_btn_obj, lv_color_hex(0x78909C), 0);
    lv_obj_set_style_border_width(s_btn_obj, 2, 0);

    s_btn_label = lv_label_create(s_btn_obj);
    lv_obj_set_style_text_font(s_btn_label, &lv_font_montserrat_16, 0);
    lv_obj_set_style_text_color(s_btn_label, lv_color_white(), 0);
    lv_obj_set_style_text_align(s_btn_label, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_set_size(s_btn_label, HE_CAL_BTN_W, 24);
    lv_obj_set_pos(s_btn_label, 0, 10);
    lv_label_set_text(s_btn_label, "Calibrate");
}

static void destroy_overlay_objects(void)
{
    he_cal_engine_set_button(false);
    if (s_overlay) {
        lv_obj_delete(s_overlay);
        s_overlay = NULL;
        s_title_label = NULL;
        s_prompt_label = NULL;
        s_info_label = NULL;
        s_btn_obj = NULL;
        s_btn_label = NULL;
        for (int i = 0; i < 5; i++) {
            s_boxes[i] = NULL;
        }
    }
}

// Every 20 ms in the LVGL task (core 1), LVGL lock held
static void he_cal_ui_timer_cb(lv_timer_t *timer)
{
    (void)timer;
    he_cal_view_t v;
    if (!he_cal_engine_view(esp_timer_get_time(), &v)) return;  // busy: next frame

    if (v.success || v.failed) {
        create_overlay_objects();
        update_calibration_screen(&v);
        return;
    }
    if (!v.locked && !v.calibrating) {
        destroy_overlay_objects();
        return;
    }
    create_overlay_objects();
    if (!v.calibrating) {
        show_lock_screen(&v);
        return;
    }
    update_calibration_screen(&v);
}

esp_err_t he_cal_ui_init(void)
{
    if (!he_backend_running()) return ESP_OK; // no calibration screen on MX
    lv_timer_create(he_cal_ui_timer_cb, 20, NULL);
    ESP_LOGI(TAG, "Hall Effect calibration screen initialized");
    return ESP_OK;
}
