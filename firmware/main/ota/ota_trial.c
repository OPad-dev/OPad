#include "ota/ota_trial.h"
#include "esp_attr.h"
#include "esp_system.h"

#define EXPECT_HELLO_MAGIC 0x0A9E11C0u

// Set by ota_usb_end, kept through esp_restart(); garbage after a power-on
RTC_NOINIT_ATTR static uint32_t s_expect_hello;

void ota_trial_expect_hello(void)
{
    s_expect_hello = EXPECT_HELLO_MAGIC;
}

bool ota_trial_take_expect_hello(void)
{
    bool expect = s_expect_hello == EXPECT_HELLO_MAGIC && esp_reset_reason() == ESP_RST_SW;
    s_expect_hello = 0;
    return expect;
}
