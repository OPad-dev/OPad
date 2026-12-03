#include "board.h"
#include "esp_log.h"
#include "driver/spi_master.h"
#include "esp_lcd_panel_io.h"
#include "esp_lcd_panel_vendor.h"
#include "esp_lcd_panel_ops.h"
#include "driver/gpio.h"
#include "esp_rom_gpio.h"
#include "esp_rom_sys.h"
#include "soc/gpio_sig_map.h"

static const char *TAG = "board_display";

static esp_lcd_panel_handle_t s_panel_handle = NULL;
static esp_lcd_panel_io_handle_t s_io_handle = NULL;
static bool s_keep_image;

void board_display_keep_image(bool keep)
{
    s_keep_image = keep;
}

esp_lcd_panel_handle_t board_display_get_panel_handle(void)
{
    return s_panel_handle;
}

esp_lcd_panel_io_handle_t board_display_get_io_handle(void)
{
    return s_io_handle;
}

// ---- reads from the panel ------------------------------------------------------------
//
// The board wires no MISO to the panel, but in its serial mode the ST7789
// answers on SDA, the line it is written on. The SPI peripheral cannot read
// back on that pin with esp_lcd's 80 MHz either (reads need <= ~6 MHz), so a
// read unhooks SCLK, SDA and CS from the SPI peripheral, clocks the bits by
// hand and hooks them back.

#define ST7789_RDDID 0x04
#define ST7789_RDSCANL 0x45
#define ST7789_ID 0x858552u

static uint32_t panel_read(uint8_t cmd, int bits)
{
    const int cs = BOARD_LCD_CS_GPIO, clk = BOARD_LCD_SCLK_GPIO, sda = BOARD_LCD_MOSI_GPIO;
    esp_rom_gpio_connect_out_signal(cs, SIG_GPIO_OUT_IDX, false, false);
    esp_rom_gpio_connect_out_signal(clk, SIG_GPIO_OUT_IDX, false, false);
    esp_rom_gpio_connect_out_signal(sda, SIG_GPIO_OUT_IDX, false, false);
    gpio_set_level(clk, 0);
    gpio_set_level(cs, 1);
    gpio_set_direction(cs, GPIO_MODE_OUTPUT);
    gpio_set_direction(clk, GPIO_MODE_OUTPUT);
    gpio_set_direction(sda, GPIO_MODE_OUTPUT);
    gpio_set_level(BOARD_LCD_DC_GPIO, 0);  // command
    gpio_set_level(cs, 0);
    for (int b = 7; b >= 0; b--) {
        gpio_set_level(sda, (cmd >> b) & 1);
        esp_rom_delay_us(1);
        gpio_set_level(clk, 1);
        esp_rom_delay_us(1);
        gpio_set_level(clk, 0);
    }
    gpio_set_direction(sda, GPIO_MODE_INPUT);
    gpio_set_level(BOARD_LCD_DC_GPIO, 1);
    uint32_t v = 0;
    for (int b = 0; b < bits; b++) {
        esp_rom_delay_us(1);
        gpio_set_level(clk, 1);
        esp_rom_delay_us(1);
        v = (v << 1) | (uint32_t)gpio_get_level(sda);
        gpio_set_level(clk, 0);
    }
    gpio_set_level(cs, 1);
    gpio_set_direction(sda, GPIO_MODE_OUTPUT);
    // The panel IO is the bus's only device: CS0
    esp_rom_gpio_connect_out_signal(sda, FSPID_OUT_IDX, false, false);
    esp_rom_gpio_connect_out_signal(clk, FSPICLK_OUT_IDX, false, false);
    esp_rom_gpio_connect_out_signal(cs, FSPICS0_OUT_IDX, false, false);
    return v;
}

bool board_display_read_scanline(uint16_t *line)
{
    static int s_readable = -1;
    if (!s_io_handle) return false;
    if (s_readable < 0) {
        // 24-bit reads start with one dummy clock
        s_readable = (panel_read(ST7789_RDDID, 25) & 0xFFFFFF) == ST7789_ID;
        ESP_LOGI(TAG, "Panel reads %s", s_readable ? "work" : "do not work");
    }
    if (!s_readable) return false;
    // A dummy clock, then the 16-bit line number. Each read answers with the
    // line latched at the read before it (after a pause, a stale value), so
    // the second of two reads in a row is the line ~80 us ago.
    panel_read(ST7789_RDSCANL, 17);
    *line = (uint16_t)(panel_read(ST7789_RDSCANL, 17) & 0x3FF);
    return true;
}

void board_display_sleep(void)
{
    board_backlight_set(0);
    if (s_panel_handle) {
        esp_lcd_panel_disp_on_off(s_panel_handle, false);
    }
}

void board_display_wake(void)
{
    if (s_panel_handle) {
        esp_lcd_panel_disp_on_off(s_panel_handle, true);
    }
}

esp_err_t board_display_init(esp_lcd_panel_io_handle_t *out_io, esp_lcd_panel_handle_t *out_panel)
{
#if defined(CONFIG_OPAD_TEST_FAIL_LCD)
    ESP_LOGW(TAG, "FORCED LCD FAILURE (OPAD_TEST_FAIL_LCD active)");
    return ESP_FAIL;
#endif

    ESP_LOGI(TAG, "Initializing ST7789 display (SCLK=%d, MOSI=%d, CS=%d, DC=%d)...",
             BOARD_LCD_SCLK_GPIO, BOARD_LCD_MOSI_GPIO, BOARD_LCD_CS_GPIO, BOARD_LCD_DC_GPIO);

    // 1. Initialize SPI bus
    spi_bus_config_t buscfg = {
        .sclk_io_num = BOARD_LCD_SCLK_GPIO,
        .mosi_io_num = BOARD_LCD_MOSI_GPIO,
        .miso_io_num = -1,
        .quadwp_io_num = -1,
        .quadhd_io_num = -1,
        .max_transfer_sz = BOARD_LCD_H_RES * 40 * sizeof(uint16_t),
        // Keep LCD DMA transfer interrupts off core 0, which serves the key ISR and USB
        .isr_cpu_id = ESP_INTR_CPU_AFFINITY_1,
    };
    esp_err_t ret = spi_bus_initialize(BOARD_LCD_SPI_HOST, &buscfg, SPI_DMA_CH_AUTO);
    if (ret != ESP_OK && ret != ESP_ERR_INVALID_STATE) {
        ESP_LOGE(TAG, "Failed to initialize SPI bus: %s", esp_err_to_name(ret));
        return ret;
    }

    // 2. Attach LCD to the SPI bus
    esp_lcd_panel_io_handle_t io_handle = NULL;
    esp_lcd_panel_io_spi_config_t io_config = {
        .dc_gpio_num = BOARD_LCD_DC_GPIO,
        .cs_gpio_num = BOARD_LCD_CS_GPIO,
        .pclk_hz = BOARD_LCD_PIXEL_CLOCK_HZ,
        .lcd_cmd_bits = 8,
        .lcd_param_bits = 8,
        .spi_mode = 0,
        .trans_queue_depth = 10,
    };
    ret = esp_lcd_new_panel_io_spi((esp_lcd_spi_bus_handle_t)BOARD_LCD_SPI_HOST, &io_config, &io_handle);
    if (ret != ESP_OK) {
        ESP_LOGE(TAG, "Failed to create LCD panel IO: %s", esp_err_to_name(ret));
        return ret;
    }

    // 3. Configure ST7789 panel
    esp_lcd_panel_handle_t panel_handle = NULL;
    esp_lcd_panel_dev_config_t panel_config = {
        .reset_gpio_num = BOARD_LCD_RST_GPIO,
        // RGB: with BGR, red and blue were swapped on screen (#FF66AA pink showed as purple)
        .rgb_endian = LCD_RGB_ENDIAN_RGB,
        .bits_per_pixel = 16,
    };
    ret = esp_lcd_new_panel_st7789(io_handle, &panel_config, &panel_handle);
    if (ret != ESP_OK) {
        ESP_LOGE(TAG, "Failed to create ST7789 panel: %s", esp_err_to_name(ret));
        return ret;
    }

    // The software reset blanks the panel. Its reset pin is not wired, so a
    // panel that stayed powered through a restart still shows what it last
    // got, and the init below keeps it
    ret = s_keep_image ? ESP_OK : esp_lcd_panel_reset(panel_handle);
    if (ret != ESP_OK) {
        ESP_LOGE(TAG, "Failed to reset panel: %s", esp_err_to_name(ret));
        return ret;
    }

    ret = esp_lcd_panel_init(panel_handle);
    if (ret != ESP_OK) {
        ESP_LOGE(TAG, "Failed to init panel: %s", esp_err_to_name(ret));
        return ret;
    }

    // Waveshare ST7789 configuration: landscape orientation (swap X/Y)
    // FRCTRL2 back to its reset value (~60 Hz): the software reset above is
    // skipped to keep an image up, and a test build once left the panel at
    // ~119 Hz, which this panel shows as grey with lines until reset
    esp_lcd_panel_io_tx_param(io_handle, 0xC6, (uint8_t[]){0x0F}, 1);
    esp_lcd_panel_swap_xy(panel_handle, true);
    esp_lcd_panel_mirror(panel_handle, true, false);
    esp_lcd_panel_invert_color(panel_handle, true);
    esp_lcd_panel_disp_on_off(panel_handle, true);

    s_io_handle = io_handle;
    s_panel_handle = panel_handle;

    if (out_io) {
        *out_io = io_handle;
    }
    if (out_panel) {
        *out_panel = panel_handle;
    }
    ESP_LOGI(TAG, "ST7789 display initialized successfully (%dx%d)", BOARD_LCD_H_RES, BOARD_LCD_V_RES);
    return ESP_OK;
}
