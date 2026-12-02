#pragma once

/*
 * SetConfig's merge into the stored settings, out of the protocol handlers so it is
 * pure and host-tested (test/host/test_config_merge.c): zero or absent keeps
 * the current value, a value the pad cannot hold is rejected rather than
 * truncated, and a setting stored with a value newer than the host's
 * revision is kept (device_config_keep_newer_than_host).
 */

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include "config/device_config.h"
#include "protocol/opad.pb.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    device_config_data_t cfg;
    device_config_ext_t ext;
    he_key_settings_t he[HE_KEYS_MAX];
} config_set_t;

/**
 * Merge @p c into @p io (the current settings in, the merged ones out) and
 * validate the result. False with the reason in @p err when the host sent a
 * value the pad rejects; @p io is then undefined.
 */
bool config_merge_set_config(const opad_ConfigPayload *c, uint32_t host_revision,
                             config_set_t *io, char *err, size_t err_len);

#ifdef __cplusplus
}
#endif
