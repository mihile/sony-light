#ifndef XM4_PD40_H
#define XM4_PD40_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* Lab build only. Pass a private copy of the Codec Configured state parameters,
 * starting at Framing (after ASE_ID and ASE_State). Only the first 17 bytes
 * are used. The caller must identify an LC3 sink and opt into the test. */
struct xm4_pd_stream {
    uint32_t sample_rate_hz;
    uint32_t frame_us;
    uint16_t octets;
    bool lc3_sink;
    bool test_enabled;
};

bool xm4_prefer_40ms(uint8_t *params, size_t length, const struct xm4_pd_stream *stream);

#endif
