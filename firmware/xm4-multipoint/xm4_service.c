#include "xm4_service.h"

static Xm4Host host;
static uint32_t sequence, outstanding;
static uint16_t sent_opcode;
static unsigned running, busy, refresh_pending;

static int snapshot(Xm4BoardState *s) {
    int valid = host.snapshot(s) == 1;
    xm4_board_update(valid ? s : 0);
    return valid;
}

/* At most one controller command may be in flight. A state change during
 * a command can invalidate that command. Drain a targeted cancellation
 * before considering a new invitation. */
static void pump(void) {
    if (outstanding) return;
    uint8_t cmd[XM4_HCI_CAPACITY];
    unsigned n = xm4_board_next(cmd);
    if (!n && refresh_pending) {
        refresh_pending = 0;
        if (xm4_mp_refresh() == MP_HANDLED) n = xm4_board_next(cmd);
    }
    if (!n) return;
    if (++sequence == 0) ++sequence;
    outstanding = sequence;
    sent_opcode = (uint16_t)(cmd[0] | ((uint16_t)cmd[1] << 8));
    if (host.submit(cmd, n, outstanding) != 1) {
        outstanding = 0;
        refresh_pending = 0;
        xm4_board_complete(sent_opcode, 0xff);
    }
}
static void changed(void) {
    if (!running || busy) return;
    busy = 1;
    Xm4BoardState s;
    refresh_pending = snapshot(&s);
    pump();
    busy = 0;
}
static void done(uint32_t ticket, uint16_t opcode, uint8_t status) {
    if (!running || busy || !ticket || ticket != outstanding || opcode != sent_opcode) return;
    busy = 1;
    outstanding = 0;
    Xm4BoardState s;
    if (!snapshot(&s) || status) refresh_pending = 0;
    if (xm4_board_complete(opcode, status)) pump();
    busy = 0;
}
static void ended(uint8_t set, uint8_t status, uint16_t acl) {
    if (!running || busy) return;
    busy = 1;
    xm4_board_ended(set, status, acl);
    busy = 0;
}
static int authorized(uint16_t acl, uint32_t bond) {
    if (!running || busy) return MP_HOLD;
    busy = 1;
    Xm4BoardState s;
    int result = MP_HOLD;
    if (snapshot(&s)) {
        if (xm4_board_authorized(acl, bond) == MP_HANDLED &&
            host.add_secondary(acl, bond, s.links.generation) == 1)
            result = MP_HANDLED;
    }
    pump();
    busy = 0;
    return result;
}
static void reset(void) {
    if (!running || busy) return;
    outstanding = refresh_pending = 0;
    xm4_board_reset();
    /* Wait for the owner to provision a fresh advertising set. */
}
static const Xm4Events events = {changed, done, ended, authorized, reset};
int xm4_service_start(const Xm4Host *h) {
    if (running || busy || !h || !h->subscribe || !h->snapshot ||
        !h->submit || !h->add_secondary) return 0;
    busy = 1;
    host = *h;
    xm4_board_reset();
    running = host.subscribe(&events) == 1;
    busy = 0;
    if (running) changed();
    return running;
}
