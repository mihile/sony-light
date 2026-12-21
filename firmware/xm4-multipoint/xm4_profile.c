#include "xm4_profile.h"

static int dispatch(uint32_t op, uint32_t peer) {
    Xm4Links state;
    if (board_mp_snapshot(&state) != 1) return MP_HOLD;
    Xm4Plan p = xm4_plan(&state, op, peer);
    if (p.action == XM4_STOCK) return MP_USE_DEFAULT;
    if (p.action == XM4_HOLD) return MP_HOLD;

    Xm4Links current;
    if (board_mp_snapshot(&current) != 1 ||
        !xm4_current(&current, &p, op, peer)) return MP_HOLD;
    if (op == XM4_REFRESH && p.action == XM4_INVITE)
        return board_mp_invite_bond(p.peer, p.generation) == 1 ? MP_HANDLED : MP_HOLD;
    if (op == XM4_ARRIVAL && p.action == XM4_KEEP_BOTH)
        return board_mp_admit_second(p.peer, p.generation) == 1 ? MP_HANDLED : MP_HOLD;
    return MP_HOLD;
}

int xm4_mp_refresh(void) { return dispatch(XM4_REFRESH, 0); }
int xm4_mp_arrival(uint32_t peer) {
    if (!peer) return MP_HOLD;
    return dispatch(XM4_ARRIVAL, peer);
}

