/* Prototype for the XM4 2.1.0 and 2.3.1 application task. No radio or flash access.
 * The BLE server must copy a complete write into its task queue, retain the
 * connection identity, and re-check the peer and bud role at execution time.
 * Neither the context nor the function pointers come from the peer. */
#include "ncasm.h"

static int check(const NcContext *c) {
    if (!c || !c->bonded || !c->encrypted || !c->active_le_peer)
        return NC_DENIED;
    return c->coordinator && c->ready && c->set && c->get ? NC_OK : NC_BUSY;
}

static int valid(const uint8_t *p, unsigned size) {
    if (!p || size != NC_VALUE_BYTES || p[0] != 0x68 || p[1] != 0x15 || p[2] != 1 ||
        p[3] > 1 || p[4] > p[3] || p[5] != (p[3] && !p[4] ? 2 : 0) ||
        p[6] > 1 || p[7] < 1 || p[7] > 20)
        return 0;
    return 1;
}

/* One fixed-size write. Keep the native user-setting, L/R sync and acoustic
 * safety logic. Never dispatch arbitrary MDR commands from a BLE client. */
int nc_write(const NcContext *c, const uint8_t *p, unsigned size) {
    int status = check(c);
    if (status) return status;
    if (!valid(p, size)) return NC_INVALID;
    c->set(0x68, p + 1);
    return NC_OK; /* dispatched only */
}

/* Read in a separate task turn, after the audio task processes the event.
 * Use the earbud's observed values. A write acknowledgement is insufficient. */
int nc_read(const NcContext *c, uint8_t *out, unsigned size) {
    int status = check(c);
    if (status) return status;
    if (!out || size < NC_VALUE_BYTES) return NC_INVALID;
    uint8_t enabled = 255, mode = 255, nc = 255, voice = 255, level = 255;
    c->get(&enabled, &mode, &nc, &voice, &level);
    if (enabled > 1 || mode > 1 || nc > 2 || voice > 1 || level < 1 || level > 20)
        return NC_BUSY;
    out[0] = 0x67;
    out[1] = 0x15;
    out[2] = 1;
    out[3] = enabled;
    out[4] = mode;
    out[5] = nc;
    out[6] = voice;
    out[7] = level;
    return NC_OK;
}

int nc_capture(const NcContext *c, const NcAttRequest *r, NcJob *job) {
    int status = check(c);
    if (status) return status;
    if (!r || !job || !r->session || r->offset) return NC_INVALID;
    if (job->opcode) return NC_BUSY;
    if (r->opcode == NC_ATT_WRITE) {
        if (!valid(r->value, r->size)) return NC_INVALID;
        for (unsigned i = 0; i < NC_VALUE_BYTES; ++i) job->data[i] = r->value[i];
    } else if (r->opcode != NC_ATT_READ || r->size) {
        return NC_INVALID;
    }
    job->session = r->session;
    job->opcode = r->opcode;
    return NC_OK;
}

/* Consume once, including on disconnect, role change or invalidation.
 * The platform must pass a fresh context for the current connection. */
int nc_dispatch(const NcContext *current, uint32_t session, NcJob *job,
                uint8_t out[NC_VALUE_BYTES]) {
    if (!job) return NC_INVALID;
    uint8_t op = job->opcode;
    job->opcode = 0;
    if (!session || session != job->session) return NC_DENIED;
    if (op == NC_ATT_READ) return nc_read(current, out, NC_VALUE_BYTES);
    if (op == NC_ATT_WRITE) return nc_write(current, job->data, NC_VALUE_BYTES);
    return NC_INVALID;
}
