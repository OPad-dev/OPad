#pragma once
// Host-test stand-in: what ota_usb.c uses (test_ota_usb.c)
typedef int esp_err_t;
#define ESP_OK 0
#define ESP_FAIL -1
#define ESP_ERR_OTA_VALIDATE_FAILED 0x1503
const char *esp_err_to_name(esp_err_t err);
