#ifndef XM4_NC_GATT_H
#define XM4_NC_GATT_H
#include "ncasm.h"

/* Observed 2.3.1 service layout. Verify against the target ADK before use. */
typedef struct {
    uint16_t first, last;
    uint8_t min_key_size;
    const void *const *records;
} NcService;

/* Input and output are distinct, persistent, NULL-terminated arrays.
 * Call once per table at startup, before the stack starts discovery. */
const NcService *const *nc_le_table(const NcService *const *original, unsigned count,
                                   const NcService **storage, unsigned capacity);

/* Implement in the platform project. Resolve the actual ATT opcode and
 * security state from the current transaction, never from the payload.
 * Fail closed if the stack only reports a generic write callback. */
typedef struct {
    NcContext context;
    uint32_t session;
    uint8_t opcode;
} NcPeer;
typedef int (*NcResolver)(uint16_t connection, NcPeer *peer);
/* Install once before starting GATT. No requests are accepted without it. */
void nc_install_resolver(NcResolver resolve);
/* Optional application endpoint for a platform-assigned, authenticated
 * request/reply channel. The platform handles transport framing and routes
 * only messages assigned to this application. Returns reply length or 0. */
unsigned nc_app_message(uint16_t connection, const uint8_t *input, unsigned size,
                        uint8_t output[NC_VALUE_BYTES]);
/* Single audio-task consumer. Provide the currently active session and fresh
 * permissions on each turn. Pass (0, NULL) on teardown. No session ID reuse. */
int nc_audio_tick(uint32_t session, const NcContext *current);
#endif
