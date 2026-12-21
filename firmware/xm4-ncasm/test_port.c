/* Unicorn-only platform fixture. Never included in the component archive. */
#include "gatt.h"

static const NcContext *ctx;
static uint32_t current;
static uint8_t opcode;

static int resolve(uint16_t connection, NcPeer *p) {
    if (connection != 42 || !ctx) return 0;
    p->context = *ctx;
    p->session = current;
    p->opcode = opcode;
    return 1;
}

void lab_peer(const NcContext *c, uint32_t session, uint8_t op) {
    ctx = c;
    current = session;
    opcode = op;
    nc_install_resolver(resolve);
}

int lab_audio_tick(void) {
    return nc_audio_tick(current, ctx);
}
