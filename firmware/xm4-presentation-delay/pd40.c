#include "pd40.h"

static uint32_t read_le24(const uint8_t *p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16);
}

bool xm4_prefer_40ms(uint8_t *params, size_t length, const struct xm4_pd_stream *stream) {
    if (!params || length < 17 || !stream || !stream->test_enabled || !stream->lc3_sink ||
        stream->sample_rate_hz != 48000 || stream->frame_us != 10000) {
        return false;
    }
    const uint16_t transport_ms = params[3] | ((uint16_t)params[4] << 8);
    const bool game = stream->octets == 100 && params[2] == 5 && transport_ms == 20;
    const bool media = stream->octets == 120 && params[2] == 13 && transport_ms == 100;
    if ((!game && !media) || read_le24(params + 5) != 20000 ||
        read_le24(params + 8) != 40000 || read_le24(params + 11) != 20000 ||
        read_le24(params + 14) != 40000) {
        return false;
    }
    /* Narrow the preference to the existing upper bound. Leave support for
     * the full 20–40 ms interval and the original QoS validator intact. */
    params[11] = params[14];
    params[12] = params[15];
    params[13] = params[16];
    return true;
}
