// The OPAN decoder (components/opan) against small animations written here
// bit by bit, and against files a torn or hand-made asset pack can hold:
// nothing is read outside the file or written outside the picture
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "opan.h"

#define COLOURS 3
static const uint8_t PALETTE[COLOURS][3] = {{0, 0, 0}, {255, 0, 0}, {8, 132, 255}};
#define BLACK 0x0000
#define RED 0xF800
#define BLUE 0x0C3F  // 8, 132, 255 as 5, 6 and 5 bits

// The orders the files here are written in
#define RANK_K 1
#define SKIP_K 2
#define RUN_K 0

// The order of the files here: colour c is replaced by c ^ rank, so the rank
// of a pixel is its old colour ^ its new one
static uint8_t rank_of(uint8_t old, uint8_t new)
{
    return old ^ new;
}

// A frame's bits, written most significant first
static uint8_t s_bits[4096];
static size_t s_nbits;

static void put_bits(uint32_t v, int n)
{
    for (int i = n - 1; i >= 0; i--) {
        assert(s_nbits < sizeof(s_bits) * 8);
        if (v >> i & 1) s_bits[s_nbits / 8] |= (uint8_t)(0x80 >> s_nbits % 8);
        s_nbits++;
    }
}

// A number in order k, as opan.h says
static void put(uint32_t v, unsigned k)
{
    uint32_t x = v + (1u << k);
    int length = 32 - __builtin_clz(x);
    put_bits(0, length - 1 - (int)k);
    put_bits(x, length);
}

static void bits_start(void)
{
    memset(s_bits, 0, sizeof(s_bits));
    s_nbits = 0;
}

typedef struct {
    const uint8_t *data;
    uint32_t size;
    uint16_t flags;
} frame_t;

static uint8_t s_file[256 * 1024];
static size_t s_size;
static opan_fast_t s_fast;
static uint8_t s_order_copy[OPAN_ORDER_SIZE];

static size_t table_at(void)
{
    return sizeof(opan_header_t) + sizeof(PALETTE) + OPAN_ORDER_SIZE;
}

static size_t build(uint16_t w, uint16_t h, const frame_t *frames, uint32_t count)
{
    uint32_t at = (uint32_t)(table_at() + count * sizeof(opan_frame_t));
    memset(s_file, 0, sizeof(s_file));
    memcpy(s_file + sizeof(opan_header_t), PALETTE, sizeof(PALETTE));
    uint8_t *order = s_file + sizeof(opan_header_t) + sizeof(PALETTE);
    for (int c = 0; c < 256; c++) {
        for (int r = 0; r < 256; r++) order[c * 256 + r] = (uint8_t)(c ^ r);
    }
    for (uint32_t i = 0; i < count; i++) {
        opan_frame_t f = {.offset = at, .size = frames[i].size, .delay_ms = (uint16_t)(30 + i), .flags = frames[i].flags};
        memcpy(s_file + table_at() + i * sizeof(f), &f, sizeof(f));
        assert(at + frames[i].size <= sizeof(s_file));
        memcpy(s_file + at, frames[i].data, frames[i].size);
        at += frames[i].size;
    }
    opan_header_t hd = {
        .magic = OPAN_MAGIC,
        .version = OPAN_VERSION,
        .header_size = sizeof(opan_header_t),
        .width = w,
        .height = h,
        .colours = COLOURS,
        .frame_size = sizeof(opan_frame_t),
        .frame_count = count,
        .file_size = at,
        .rank_k = RANK_K,
        .skip_k = SKIP_K,
        .run_k = RUN_K,
    };
    memcpy(s_file, &hd, sizeof(hd));
    return at;
}

#define W 4
#define H 3
// Frame 0, the whole picture: red, then a row and a half blue, the rest red
static const uint8_t FRAME0[W * H] = {1, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1};
// Canvas with a guard pixel either side: a write outside the picture shows
static uint8_t s_guarded[W * H + 2];
static uint8_t *const s_canvas = s_guarded + 1;
#define GUARD 0xA5

static void reset_canvas(void)
{
    memset(s_guarded, GUARD, sizeof(s_guarded));
}

static void guards_ok(void)
{
    assert(s_guarded[0] == GUARD && s_guarded[W * H + 1] == GUARD);
}

// The 4 x 3 animation: frame 0, and the frame the bits written last make
static void build_small(void)
{
    static uint8_t one[sizeof(s_bits)];
    size_t n = (s_nbits + 7) / 8;
    memcpy(one, s_bits, n);
    const frame_t frames[2] = {{FRAME0, sizeof(FRAME0), OPAN_FRAME_RAW}, {one, (uint32_t)n, 0}};
    s_size = build(W, H, frames, 2);
}

static void test_plays(void)
{
    opan_t a;
    uint16_t first, last;
    static uint8_t f1[8], f2[8];
    // Frame 1: one pixel of the middle row turns black
    bits_start();
    put(5, SKIP_K);
    put(0, RUN_K);
    put(rank_of(2, 0), RANK_K);
    put(6, SKIP_K);  // to the end
    size_t n1 = (s_nbits + 7) / 8;
    memcpy(f1, s_bits, n1);
    // Frame 2: the last pixel turns blue, and nothing follows it
    bits_start();
    put(11, SKIP_K);
    put(0, RUN_K);
    put(rank_of(1, 2), RANK_K);
    size_t n2 = (s_nbits + 7) / 8;
    memcpy(f2, s_bits, n2);
    const frame_t frames[3] = {{FRAME0, sizeof(FRAME0), OPAN_FRAME_RAW}, {f1, (uint32_t)n1, 0}, {f2, (uint32_t)n2, 0}};
    s_size = build(W, H, frames, 3);

    assert(opan_open(&a, s_file, s_size, false));
    assert(a.width == W && a.height == H && a.frame_count == 3);
    assert(a.palette[0] == BLACK && a.palette[1] == RED && a.palette[2] == BLUE);
    assert(a.palette[COLOURS] == 0);  // past the file's colours: black

    for (int copy = 0; copy < 2; copy++) {  // the order read from the file, then from a copy
        opan_prepare(&a, &s_fast, copy ? s_order_copy : NULL);
        reset_canvas();
        assert(opan_decode(&a, &s_fast, 0, s_canvas, &first, &last));
        assert(first == 0 && last == 2);
        assert(memcmp(s_canvas, FRAME0, sizeof(FRAME0)) == 0);

        assert(opan_decode(&a, &s_fast, 1, s_canvas, &first, &last));
        assert(first == 1 && last == 1);
        assert(s_canvas[5] == 0 && s_canvas[4] == 2 && s_canvas[6] == 2);

        assert(opan_decode(&a, &s_fast, 2, s_canvas, &first, &last));
        assert(first == 2 && last == 2);
        assert(s_canvas[11] == 2 && s_canvas[10] == 1 && s_canvas[5] == 0);
        guards_ok();
        assert(!opan_decode(&a, &s_fast, 3, s_canvas, &first, &last));
    }

    uint16_t colours[W * H];
    opan_colours(&a, s_canvas, colours, W * H);
    assert(colours[0] == RED && colours[1] == BLUE && colours[5] == BLACK && colours[11] == BLUE);

    // Big-endian colours, as the panel takes them
    assert(opan_open(&a, s_file, s_size, true));
    assert(a.palette[1] == 0x00F8 && a.palette[2] == 0x3F0C);
    printf("ok a three-frame animation decodes, rows and all\n");
}

// One frame over the 4 x 3 picture, from the bits written last: does it decode?
static bool decodes(void)
{
    opan_t a;
    uint16_t first, last;
    build_small();
    assert(opan_open(&a, s_file, s_size, false));
    opan_prepare(&a, &s_fast, NULL);
    reset_canvas();
    assert(opan_decode(&a, &s_fast, 0, s_canvas, NULL, NULL));
    bool ok = opan_decode(&a, &s_fast, 1, s_canvas, &first, &last);
    guards_ok();
    return ok;
}

// A frame whose only number leaves every pixel alone writes nothing
static void test_nothing_changes(void)
{
    opan_t a;
    uint16_t first, last;
    bits_start();
    put(W * H, SKIP_K);
    build_small();
    assert(opan_open(&a, s_file, s_size, false));
    opan_prepare(&a, &s_fast, NULL);
    reset_canvas();
    assert(opan_decode(&a, &s_fast, 1, s_canvas, &first, &last));
    assert(first > last);
    for (int i = 0; i < W * H; i++) assert(s_canvas[i] == GUARD);
    printf("ok a frame that changes nothing reports no rows\n");
}

static void test_refuses_headers(void)
{
    opan_t a;
    opan_header_t good, hd;
    bits_start();
    put(W * H, SKIP_K);
    build_small();
    memcpy(&good, s_file, sizeof(good));

    assert(!opan_open(&a, s_file, sizeof(opan_header_t) - 1, false));  // cut inside the header
    assert(!opan_open(&a, s_file, s_size - 1, false));                 // shorter than it says

#define REFUSED(change)                                \
    do {                                               \
        hd = good;                                     \
        change;                                        \
        memcpy(s_file, &hd, sizeof(hd));               \
        assert(!opan_open(&a, s_file, s_size, false)); \
    } while (0)
    REFUSED(hd.magic ^= 1);
    REFUSED(hd.version = OPAN_VERSION + 1);
    REFUSED(hd.version = 1);  // the format before the order table
    REFUSED(hd.header_size = sizeof(opan_header_t) - 1);
    REFUSED(hd.frame_size = sizeof(opan_frame_t) - 1);
    REFUSED(hd.frame_size = sizeof(opan_frame_t) + 4);
    REFUSED(hd.width = 0);
    REFUSED(hd.height = 0);
    REFUSED(hd.width = 2048; hd.height = 1024);  // more pixels than a number counts
    REFUSED(hd.colours = 0);
    REFUSED(hd.colours = 257);
    REFUSED(hd.frame_count = 0);
    REFUSED(hd.frame_count = 0xFFFFFFFFu);  // a table far past the file
    REFUSED(hd.header_size = 0xFFFF);
    REFUSED(hd.file_size = (uint32_t)s_size + 1);
    REFUSED(hd.rank_k = OPAN_MAX_K + 1);
    REFUSED(hd.skip_k = OPAN_MAX_K + 1);
    REFUSED(hd.run_k = 255);
#undef REFUSED
    memcpy(s_file, &good, sizeof(good));
    assert(opan_open(&a, s_file, s_size, false));

    opan_frame_t f, keep;
#define FRAME_REFUSED(i, change)                                             \
    do {                                                                     \
        size_t entry = table_at() + (i) * sizeof(f);                         \
        memcpy(&keep, s_file + entry, sizeof(keep));                         \
        f = keep;                                                            \
        change;                                                              \
        memcpy(s_file + entry, &f, sizeof(f));                               \
        assert(!opan_open(&a, s_file, s_size, false));                       \
        memcpy(s_file + entry, &keep, sizeof(keep));                         \
    } while (0)
    FRAME_REFUSED(1, f.offset = sizeof(opan_header_t));  // starts inside the tables
    FRAME_REFUSED(1, f.size += 1);                       // ends past the file
    FRAME_REFUSED(1, f.offset = 0xFFFFFFF0u; f.size = 0x20);  // wraps in 32 bits
    FRAME_REFUSED(1, f.flags = OPAN_FRAME_RAW);          // a whole picture of the wrong size
    FRAME_REFUSED(0, f.flags = 0);                       // a first frame that builds on another
    FRAME_REFUSED(0, f.size -= 1);
#undef FRAME_REFUSED
    assert(opan_open(&a, s_file, s_size, false));
    printf("ok headers and frame tables that point outside the file are refused\n");
}

static void test_refuses_bits(void)
{
    // To the last pixel and no further
    bits_start();
    put(11, SKIP_K);
    put(0, RUN_K);
    put(0, RANK_K);
    assert(decodes());
    bits_start();
    put(12, SKIP_K);  // to the end, then a pixel past the picture: never read
    put(0, RUN_K);
    put(0, RANK_K);
    assert(decodes());
    bits_start();
    put(13, SKIP_K);  // a skip past it
    assert(!decodes());
    bits_start();
    put(100000, SKIP_K);
    assert(!decodes());
    bits_start();
    put(10, SKIP_K);
    put(2, RUN_K);  // three pixels where two are left
    put(0, RANK_K);
    put(0, RANK_K);
    put(0, RANK_K);
    assert(!decodes());
    bits_start();
    put(0, SKIP_K);
    put(11, RUN_K);  // the whole picture in one run
    for (int i = 0; i < 12; i++) put(rank_of(FRAME0[i], 0), RANK_K);
    assert(decodes());
    for (int i = 0; i < W * H; i++) assert(s_canvas[i] == 0);
    bits_start();
    put(0, SKIP_K);
    put(12, RUN_K);  // 13 pixels in 12
    for (int i = 0; i < 13; i++) put(0, RANK_K);
    assert(!decodes());

    // Bits the frame does not hold: a run cut after its first pixel
    bits_start();
    put(0, SKIP_K);
    put(11, RUN_K);
    put(1, RANK_K);
    assert(!decodes());
    // No bits at all, and nothing but zeros: no number
    bits_start();
    assert(!decodes());
    bits_start();
    s_nbits = 64;
    assert(!decodes());
    // A number that ends past the data: the frame holds its zeros only
    bits_start();
    put(300, SKIP_K);
    s_nbits = 8;
    assert(!decodes());

    // A colour past the first OPAN_NEAR of its row, read from the whole order
    bits_start();
    put(0, SKIP_K);
    put(0, RUN_K);
    put(rank_of(FRAME0[0], 200), RANK_K);
    put(11, SKIP_K);
    assert(decodes());
    assert(s_canvas[0] == 200);
    // A rank the order does not have
    bits_start();
    put(0, SKIP_K);
    put(0, RUN_K);
    put(256, RANK_K);
    put(11, SKIP_K);
    assert(!decodes());
    printf("ok bits that leave the picture or the frame are refused\n");
}

// A picture large enough for numbers longer than the tables and the window
// hold at once
static void test_long_numbers(void)
{
    enum { BW = 320, BH = 240, N = BW * BH };
    static uint8_t first_frame[N], canvas[N + 2];
    opan_t a;
    uint16_t first, last;
    memset(first_frame, 1, sizeof(first_frame));
    bits_start();
    put(70000, SKIP_K);
    put(2999, RUN_K);
    for (int i = 0; i < 3000; i++) put(rank_of(1, 2), RANK_K);
    put(N - 73000, SKIP_K);
    size_t n1 = (s_nbits + 7) / 8;
    static uint8_t big[sizeof(s_bits)];
    memcpy(big, s_bits, n1);
    const frame_t frames[2] = {{first_frame, N, OPAN_FRAME_RAW}, {big, (uint32_t)n1, 0}};
    s_size = build(BW, BH, frames, 2);
    assert(opan_open(&a, s_file, s_size, false));
    opan_prepare(&a, &s_fast, s_order_copy);
    memset(canvas, GUARD, sizeof(canvas));
    assert(opan_decode(&a, &s_fast, 0, canvas + 1, &first, &last));
    assert(first == 0 && last == BH - 1);
    assert(opan_decode(&a, &s_fast, 1, canvas + 1, &first, &last));
    assert(first == 70000 / BW && last == 72999 / BW);
    for (int i = 0; i < N; i++) assert(canvas[1 + i] == (i >= 70000 && i < 73000 ? 2 : 1));
    assert(canvas[0] == GUARD && canvas[N + 1] == GUARD);
    printf("ok skips and runs of thousands of pixels decode\n");
}

// Random frames come back as written, and the same files with bytes changed
// never read or write outside (the sanitizers watch)
static void test_random(void)
{
    enum { RW = 16, RH = 9, N = RW * RH };
    static uint8_t first_frame[N], want[N], canvas[N + 2], bits[sizeof(s_bits)];
    opan_t a;
    srand(20261206);
    int refused = 0;
    for (int round = 0; round < 400; round++) {
        for (int i = 0; i < N; i++) want[i] = first_frame[i] = (uint8_t)(rand() % 256);
        bits_start();
        int at = 0;
        while (at < N) {
            int skip = rand() % 12;
            if (skip > N - at) skip = N - at;
            put((uint32_t)skip, SKIP_K);
            at += skip;
            if (at == N) break;
            int run = 1 + rand() % 9;
            if (run > N - at) run = N - at;
            put((uint32_t)run - 1, RUN_K);
            for (int i = 0; i < run; i++, at++) {
                // mostly near colours, now and then any
                uint8_t new = rand() % 4 ? (uint8_t)(want[at] ^ (rand() % 8)) : (uint8_t)(rand() % 256);
                put(rank_of(want[at], new), RANK_K);
                want[at] = new;
            }
        }
        size_t n = (s_nbits + 7) / 8;
        memcpy(bits, s_bits, n);
        const frame_t frames[2] = {{first_frame, N, OPAN_FRAME_RAW}, {bits, (uint32_t)n, 0}};
        s_size = build(RW, RH, frames, 2);
        assert(opan_open(&a, s_file, s_size, false));
        opan_prepare(&a, &s_fast, round & 1 ? s_order_copy : NULL);
        memset(canvas, GUARD, sizeof(canvas));
        assert(opan_decode(&a, &s_fast, 0, canvas + 1, NULL, NULL));
        assert(opan_decode(&a, &s_fast, 1, canvas + 1, NULL, NULL));
        assert(memcmp(canvas + 1, want, N) == 0);

        // The frame's bits changed, and the frame cut short
        size_t data = s_size - n;
        for (int k = 0; k < 20; k++) {
            uint8_t keep[4];
            size_t where = data + (size_t)rand() % n;
            size_t len = n - (where - data) < 4 ? n - (where - data) : 4;
            memcpy(keep, s_file + where, len);
            for (size_t i = 0; i < len; i++) s_file[where + i] = (uint8_t)rand();
            assert(opan_decode(&a, &s_fast, 0, canvas + 1, NULL, NULL));
            if (!opan_decode(&a, &s_fast, 1, canvas + 1, NULL, NULL)) refused++;
            assert(canvas[0] == GUARD && canvas[N + 1] == GUARD);
            memcpy(s_file + where, keep, len);
        }
        opan_frame_t f;
        memcpy(&f, s_file + table_at() + sizeof(f), sizeof(f));
        f.size = (uint32_t)rand() % (uint32_t)n;
        memcpy(s_file + table_at() + sizeof(f), &f, sizeof(f));
        assert(opan_open(&a, s_file, s_size, false));
        assert(opan_decode(&a, &s_fast, 0, canvas + 1, NULL, NULL));
        if (!opan_decode(&a, &s_fast, 1, canvas + 1, NULL, NULL)) refused++;
        assert(canvas[0] == GUARD && canvas[N + 1] == GUARD);
    }
    assert(refused > 400);  // most of them cannot be a frame
    printf("ok 400 random frames decode as written; %d damaged ones were refused, none left the picture\n", refused);
}

int main(void)
{
    printf("=== OPAN decoder host tests ===\n");
    test_plays();
    test_nothing_changes();
    test_refuses_headers();
    test_refuses_bits();
    test_long_numbers();
    test_random();
    printf("All OPAN decoder tests passed\n");
    return 0;
}
