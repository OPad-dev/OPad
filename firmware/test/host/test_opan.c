// The OPAN decoder (components/opan) against a small animation and against
// files a torn or hand-made asset pack can hold: nothing is read outside
// the file or written outside the picture
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "opan.h"

#define W 4
#define H 3
#define COLOURS 3
#define FRAMES 3

static const uint8_t PALETTE[COLOURS][3] = {{0, 0, 0}, {255, 0, 0}, {8, 132, 255}};
#define BLACK 0x0000
#define RED 0xF800
#define BLUE 0x0C3F  // 8, 132, 255 as 5, 6 and 5 bits

// Frame 0, the whole picture: red, then a row and a half blue, the rest red
static const uint8_t FRAME0[] = {0x80 | 11, 1, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1};
// Frame 1: one pixel of the middle row turns black
static const uint8_t FRAME1[] = {5, 0x80 | 0, 0};
// Frame 2: a long skip, then the last pixel turns blue
static const uint8_t FRAME2[] = {0x00, 11, 0, 0x80 | 0, 2};

static uint8_t s_file[256];
static size_t s_size;
// Canvas with a guard pixel either side: a write outside the picture shows
static uint16_t s_guarded[W * H + 2];
static uint16_t *const s_canvas = s_guarded + 1;
#define GUARD 0xA5A5

static size_t build(void)
{
    const uint8_t *data[FRAMES] = {FRAME0, FRAME1, FRAME2};
    const uint32_t sizes[FRAMES] = {sizeof(FRAME0), sizeof(FRAME1), sizeof(FRAME2)};
    uint32_t table = sizeof(opan_header_t) + sizeof(PALETTE);
    uint32_t at = table + FRAMES * sizeof(opan_frame_t);
    memset(s_file, 0, sizeof(s_file));
    memcpy(s_file + sizeof(opan_header_t), PALETTE, sizeof(PALETTE));
    for (int i = 0; i < FRAMES; i++) {
        opan_frame_t f = {.offset = at, .size = sizes[i], .delay_ms = (uint16_t)(30 + i)};
        memcpy(s_file + table + i * sizeof(f), &f, sizeof(f));
        memcpy(s_file + at, data[i], sizes[i]);
        at += sizes[i];
    }
    opan_header_t h = {
        .magic = OPAN_MAGIC,
        .version = OPAN_VERSION,
        .header_size = sizeof(opan_header_t),
        .width = W,
        .height = H,
        .colours = COLOURS,
        .frame_size = sizeof(opan_frame_t),
        .frame_count = FRAMES,
        .file_size = at,
    };
    memcpy(s_file, &h, sizeof(h));
    assert(at <= sizeof(s_file));
    return at;
}

static void reset_canvas(void)
{
    for (size_t i = 0; i < W * H + 2; i++) s_guarded[i] = GUARD;
}

static void guards_ok(void)
{
    assert(s_guarded[0] == GUARD && s_guarded[W * H + 1] == GUARD);
}

static void test_plays(void)
{
    opan_t a;
    uint16_t first, last;
    s_size = build();
    assert(opan_open(&a, s_file, s_size, false));
    assert(a.width == W && a.height == H && a.frame_count == FRAMES);
    assert(a.palette[0] == BLACK && a.palette[1] == RED && a.palette[2] == BLUE);
    assert(a.palette[COLOURS] == 0);  // past the file's colours: black

    reset_canvas();
    assert(opan_decode(&a, 0, s_canvas, &first, &last));
    assert(first == 0 && last == 2);
    const uint16_t want0[W * H] = {RED, BLUE, BLUE, BLUE, BLUE, BLUE, BLUE, RED, RED, RED, RED, RED};
    assert(memcmp(s_canvas, want0, sizeof(want0)) == 0);

    assert(opan_decode(&a, 1, s_canvas, &first, &last));
    assert(first == 1 && last == 1);
    assert(s_canvas[5] == BLACK && s_canvas[4] == BLUE && s_canvas[6] == BLUE);

    assert(opan_decode(&a, 2, s_canvas, &first, &last));
    assert(first == 2 && last == 2);
    assert(s_canvas[11] == BLUE && s_canvas[10] == RED && s_canvas[5] == BLACK);
    guards_ok();

    assert(!opan_decode(&a, FRAMES, s_canvas, &first, &last));

    // Big-endian colours, as the panel takes them
    assert(opan_open(&a, s_file, s_size, true));
    assert(a.palette[1] == 0x00F8 && a.palette[2] == 0x3F0C);
    printf("ok a three-frame animation decodes, rows and all\n");
}

// A frame whose only command leaves pixels alone writes nothing
static void test_nothing_changes(void)
{
    opan_t a;
    uint16_t first, last;
    s_size = build();
    opan_frame_t f;
    size_t entry = sizeof(opan_header_t) + sizeof(PALETTE) + sizeof(f);
    memcpy(&f, s_file + entry, sizeof(f));
    f.size = 1;  // the skip alone
    memcpy(s_file + entry, &f, sizeof(f));
    assert(opan_open(&a, s_file, s_size, false));
    reset_canvas();
    assert(opan_decode(&a, 1, s_canvas, &first, &last));
    assert(first > last);
    for (int i = 0; i < W * H; i++) assert(s_canvas[i] == GUARD);
    printf("ok a frame that changes nothing reports no rows\n");
}

static void put_header(const opan_header_t *h)
{
    memcpy(s_file, h, sizeof(*h));
}

static void test_refuses_headers(void)
{
    opan_t a;
    opan_header_t good, h;
    s_size = build();
    memcpy(&good, s_file, sizeof(good));

    assert(!opan_open(&a, s_file, sizeof(opan_header_t) - 1, false));  // cut inside the header
    assert(!opan_open(&a, s_file, s_size - 1, false));                 // shorter than it says

#define REFUSED(change)                      \
    do {                                     \
        h = good;                            \
        change;                              \
        put_header(&h);                      \
        assert(!opan_open(&a, s_file, s_size, false)); \
    } while (0)
    REFUSED(h.magic ^= 1);
    REFUSED(h.version = OPAN_VERSION + 1);
    REFUSED(h.header_size = sizeof(opan_header_t) - 1);
    REFUSED(h.frame_size = sizeof(opan_frame_t) - 1);
    REFUSED(h.frame_size = sizeof(opan_frame_t) + 4);
    REFUSED(h.width = 0);
    REFUSED(h.height = 0);
    REFUSED(h.colours = 0);
    REFUSED(h.colours = 257);
    REFUSED(h.frame_count = 0);
    REFUSED(h.frame_count = 0xFFFFFFFFu);  // a table far past the file
    REFUSED(h.header_size = 0xFFFF);
    REFUSED(h.file_size = (uint32_t)s_size + 1);
#undef REFUSED
    put_header(&good);
    assert(opan_open(&a, s_file, s_size, false));

    // A frame that starts inside the table, or ends past the file
    opan_frame_t f, keep;
    size_t entry = sizeof(opan_header_t) + sizeof(PALETTE) + 2 * sizeof(f);
    memcpy(&keep, s_file + entry, sizeof(keep));
    f = keep;
    f.offset = sizeof(opan_header_t);
    memcpy(s_file + entry, &f, sizeof(f));
    assert(!opan_open(&a, s_file, s_size, false));
    f = keep;
    f.size += 1;
    memcpy(s_file + entry, &f, sizeof(f));
    assert(!opan_open(&a, s_file, s_size, false));
    f = keep;
    f.offset = 0xFFFFFFF0u;
    f.size = 0x20;  // wraps in 32 bits
    memcpy(s_file + entry, &f, sizeof(f));
    assert(!opan_open(&a, s_file, s_size, false));
    printf("ok headers and frame tables that point outside the file are refused\n");
}

// One frame of `n` command bytes over a W x H picture: does it decode?
static bool decodes(const uint8_t *commands, uint32_t n)
{
    opan_t a;
    uint16_t first, last;
    s_size = build();
    opan_frame_t f;
    size_t entry = sizeof(opan_header_t) + sizeof(PALETTE);
    memcpy(&f, s_file + entry, sizeof(f));
    assert(n <= sizeof(FRAME0));  // in frame 0's room
    f.size = n;
    memcpy(s_file + entry, &f, sizeof(f));
    memcpy(s_file + f.offset, commands, n);
    assert(opan_open(&a, s_file, s_size, false));
    reset_canvas();
    bool ok = opan_decode(&a, 0, s_canvas, &first, &last);
    guards_ok();
    return ok;
}

static void test_refuses_commands(void)
{
    // To the last pixel and no further
    assert(decodes((const uint8_t[]){11, 0x80 | 0, 1}, 3));
    assert(!decodes((const uint8_t[]){12, 0x80 | 0, 1}, 3));          // a pixel past the picture
    assert(!decodes((const uint8_t[]){13}, 1));                       // a skip past it
    assert(decodes((const uint8_t[]){12}, 1));                        // a skip to its end
    assert(!decodes((const uint8_t[]){0x00, 13, 0}, 3));              // a long skip past it
    assert(!decodes((const uint8_t[]){0x00, 0xFF, 0xFF}, 3));
    assert(!decodes((const uint8_t[]){0x00, 4}, 2));                  // a long skip cut short
    assert(!decodes((const uint8_t[]){0x80 | 3, 1, 1}, 3));           // pixels the frame does not hold
    assert(!decodes((const uint8_t[]){0x80 | 12, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1}, 13));  // 13 pixels in 12
    // A colour the palette does not have reads as black, not as memory
    assert(decodes((const uint8_t[]){0x80 | 0, 200}, 2));
    assert(s_canvas[0] == BLACK);
    printf("ok commands that leave the picture or the frame are refused\n");
}

int main(void)
{
    printf("=== OPAN decoder host tests ===\n");
    test_plays();
    test_nothing_changes();
    test_refuses_headers();
    test_refuses_commands();
    printf("All OPAN decoder tests passed\n");
    return 0;
}
