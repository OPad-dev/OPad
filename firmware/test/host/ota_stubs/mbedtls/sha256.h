#pragma once
// Host-test stand-in: not SHA-256, a byte sum per position that the test
// computes the same way (test_ota_usb.c, digest_of)
#include <stddef.h>
#include <stdint.h>
typedef struct {
    uint8_t sum[32];
    size_t n;
} mbedtls_sha256_context;
void mbedtls_sha256_init(mbedtls_sha256_context *ctx);
int mbedtls_sha256_starts(mbedtls_sha256_context *ctx, int is224);
int mbedtls_sha256_update(mbedtls_sha256_context *ctx, const unsigned char *input, size_t ilen);
int mbedtls_sha256_finish(mbedtls_sha256_context *ctx, unsigned char output[32]);
void mbedtls_sha256_free(mbedtls_sha256_context *ctx);
