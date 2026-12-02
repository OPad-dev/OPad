// The asset pack reader (assets/asset_pack.c) against packs a torn or
// hand-made partition can hold: every bound the frames are read through
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "assets/asset_pack.h"
#include "esp_partition.h"

#define PART_SIZE 4096
static uint8_t s_flash[PART_SIZE];
static esp_partition_t s_part = {.size = PART_SIZE, .label = "assets"};
static bool s_present = true;
static int s_mapped;

const esp_partition_t *esp_partition_find_first(esp_partition_type_t type, esp_partition_subtype_t subtype,
                                                const char *label)
{
    (void)type;
    (void)label;
    return s_present && subtype == ASSET_PART_OPAD ? &s_part : NULL;
}

esp_err_t esp_partition_mmap(const esp_partition_t *part, size_t offset, size_t size,
                             esp_partition_mmap_memory_t memory, const void **out_ptr,
                             esp_partition_mmap_handle_t *out_handle)
{
    (void)memory;
    assert(part == &s_part && offset + size <= part->size);
    *out_ptr = s_flash + offset;
    *out_handle = ++s_mapped;
    return ESP_OK;
}

void esp_partition_munmap(esp_partition_mmap_handle_t handle)
{
    (void)handle;
    s_mapped--;
}

#define DATA_AT (sizeof(asset_pack_header_t) + sizeof(asset_pack_entry_t))

static asset_pack_header_t *header(void) { return (asset_pack_header_t *)s_flash; }
static asset_pack_entry_t *entry(void) { return (asset_pack_entry_t *)(s_flash + sizeof(asset_pack_header_t)); }

// One MJPEG entry of two frames right after the table
static void write_good_pack(void)
{
    memset(s_flash, 0xFF, sizeof(s_flash));  // erased flash
    asset_pack_header_t h = {
        .magic = ASSET_PACK_MAGIC,
        .format = ASSET_PACK_FORMAT,
        .header_size = sizeof(asset_pack_header_t),
        .entry_count = 1,
        .entry_size = sizeof(asset_pack_entry_t),
        .pack_size = DATA_AT + 64,
    };
    memcpy(s_flash, &h, sizeof(h));
    asset_pack_entry_t e = {
        .kind = ASSET_KIND_MJPEG,
        .width = 320,
        .height = 240,
        .frame_count = 2,
        .frame_us = 83333,
        .offset = DATA_AT,
        .size = 64,
    };
    strcpy(e.name, "boot");
    memcpy(entry(), &e, sizeof(e));
}

static esp_err_t open_pack(asset_pack_t *p)
{
    esp_err_t err = asset_pack_open(ASSET_PART_OPAD, p);
    // A refused pack leaves nothing mapped; an accepted one stays mapped
    assert(s_mapped == (err == ESP_OK ? 1 : 0));
    s_mapped = 0;
    return err;
}

int main(void)
{
    asset_pack_t p;

    write_good_pack();
    assert(open_pack(&p) == ESP_OK);
    assert(p.entry_count == 1 && asset_pack_data(&p, 0) == s_flash + DATA_AT);
    assert(asset_pack_data(&p, 1) == NULL);
    printf("✓ a well-formed pack opens\n");

    s_present = false;
    assert(open_pack(&p) == ESP_ERR_NOT_FOUND && p.base == NULL);
    s_present = true;
    memset(s_flash, 0xFF, sizeof(s_flash));
    assert(open_pack(&p) == ESP_ERR_NOT_FOUND);
    printf("✓ no partition, or an erased one, is no pack\n");

    write_good_pack();
    header()->format = ASSET_PACK_FORMAT + 1;
    assert(open_pack(&p) == ESP_ERR_INVALID_VERSION);
    write_good_pack();
    header()->entry_size = sizeof(asset_pack_entry_t) + 4;
    assert(open_pack(&p) == ESP_ERR_INVALID_VERSION);
    printf("✓ another format or entry stride is refused\n");

    write_good_pack();
    header()->pack_size = PART_SIZE + 1;
    assert(open_pack(&p) == ESP_ERR_INVALID_SIZE);
    write_good_pack();
    header()->entry_count = 200;  // the table runs past pack_size
    assert(open_pack(&p) == ESP_ERR_INVALID_SIZE);
    printf("✓ a pack or table larger than its space is refused\n");

    write_good_pack();
    entry()->offset = 0xFFFFFF00u;  // offset + size wraps
    entry()->size = 0x200;
    assert(open_pack(&p) == ESP_ERR_INVALID_SIZE);
    write_good_pack();
    entry()->offset = sizeof(asset_pack_header_t);  // inside the table
    assert(open_pack(&p) == ESP_ERR_INVALID_SIZE);
    write_good_pack();
    entry()->size = 65;  // one byte past pack_size
    assert(open_pack(&p) == ESP_ERR_INVALID_SIZE);
    printf("✓ entry data outside the pack is refused\n");

    write_good_pack();
    entry()->frame_count = 17;  // a frame table of 68 bytes in 64
    assert(open_pack(&p) == ESP_ERR_INVALID_SIZE);
    write_good_pack();
    entry()->frame_count = 0;
    assert(open_pack(&p) == ESP_ERR_INVALID_SIZE);
    write_good_pack();
    memset(entry()->name, 'x', sizeof(entry()->name));  // no NUL
    assert(open_pack(&p) == ESP_ERR_INVALID_SIZE);
    write_good_pack();
    entry()->kind = 9;
    assert(open_pack(&p) == ESP_ERR_INVALID_SIZE);
    printf("✓ a malformed entry is refused\n");

    printf("All asset pack tests passed!\n");
    return 0;
}
