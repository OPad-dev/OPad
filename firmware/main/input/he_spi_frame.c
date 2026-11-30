#include "he_spi_frame.h"

void he_spi_frame_decode(const uint16_t *words, uint32_t n, he_frame_t *out)
{
    *out = (he_frame_t){.raw = {-1, -1, -1}};
    for (uint32_t i = 0; i < n; i++) {
        int key = he_spi_key_of_ain(words[i] & 0xFu);
        int32_t v = words[i] >> 4;
        if (key < 0) {
            out->foreign++;
            continue;
        }
        if (v <= 0 || v >= HE_FRAME_RAW_MAX) {
            out->railed++;
            continue;
        }
        out->raw[key] = v;
    }
}
