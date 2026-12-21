#include "xm4_board.h"

enum Phase { IDLE, PARAMETERS, WAIT_PARAMS, ENABLE, WAIT_ENABLE, ACTIVE,
             DISABLE, WAIT_DISABLE, PENDING, FAULT };
enum { SET_PARAMS=0x2036, SET_ENABLE=0x2039, INVALID_ACL=0xffff };
static struct {
    Xm4BoardState state;
    enum Phase phase;
    uint32_t generation, target;
    uint16_t acl;
    uint8_t reserved, valid, authorized, cancelled;
} link;

static void idle(void) {
    link.phase=IDLE;
    link.generation=link.target=0;
    link.acl=INVALID_ACL;
    link.authorized=link.cancelled=0;
}
void xm4_board_reset(void) { link.valid=0; idle(); }

static int valid_identity(const uint8_t id[7]) {
    if (id[0]>1 || (id[0] && (id[6]&0xc0)!=0xc0)) return 0;
    /* A static random identity needs both a zero and a one among its 46 random bits. */
    unsigned any=0, zeros=0;
    for (unsigned i=1;i<7;i++) {
        unsigned mask=(id[0] && i==6)?0x3fu:0xffu;
        any |= id[i]&mask;
        zeros |= (~id[i])&mask;
    }
    return any!=0 && zeros!=0;
}
static int ready(const Xm4BoardState *s) {
    if (s->set_ready!=1 || s->handle>0xef || s->sid>15 || s->own_type>3)
        return 0;
    if (!valid_identity(s->identity[0]) || !valid_identity(s->identity[1])) return 0;
    for (unsigned i=0;i<7;i++) if (s->identity[0][i]!=s->identity[1][i]) return 1;
    return 0;
}
static int same_bonds(const Xm4BoardState *a,const Xm4BoardState *b) {
    if (a->own_type!=b->own_type || a->sid!=b->sid) return 0;
    for (unsigned n=0;n<2;n++) {
        if (a->links.selected[n]!=b->links.selected[n]) return 0;
        for (unsigned i=0;i<7;i++)
            if (a->identity[n][i]!=b->identity[n][i]) return 0;
    }
    return 1;
}
static void cancel(void) {
    switch (link.phase) {
    case ACTIVE: link.phase=DISABLE; break;
    case WAIT_PARAMS: case WAIT_ENABLE: link.cancelled=1; break;
    case PARAMETERS: case ENABLE: case PENDING: idle(); break;
    default: break;
    }
}
void xm4_board_update(const Xm4BoardState *s) {
    if (!s) { link.valid=0; cancel(); return; }
    if (link.phase!=IDLE) {
        Xm4Plan p=xm4_plan(&s->links,XM4_REFRESH,0);
        if (link.generation!=s->links.generation || !ready(s) || !same_bonds(s,&link.state) ||
            link.reserved!=s->handle || p.action!=XM4_INVITE || p.peer!=link.target)
            cancel();
    }
    link.state=*s;
    link.valid=1;
}
int board_mp_snapshot(Xm4Links *out) {
    if (!link.valid || !out) return 0;
    *out=link.state.links;
    if (!ready(&link.state)) out->controller_can_filter=0;
    return 1;
}
static int expected(uint32_t peer, uint32_t generation) {
    Xm4Links s;
    if (!board_mp_snapshot(&s) || s.generation!=generation) return 0;
    Xm4Plan p=xm4_plan(&s,XM4_REFRESH,0);
    return p.action==XM4_INVITE && p.peer==peer;
}
int board_mp_invite_bond(uint32_t peer, uint32_t generation) {
    if (link.phase!=IDLE || !expected(peer,generation)) return 0;
    link.generation=generation;
    link.target=peer;
    link.reserved=link.state.handle;
    link.phase=PARAMETERS;
    return 1;
}
unsigned xm4_board_next(uint8_t cmd[XM4_HCI_CAPACITY]) {
    if (!cmd) return 0;
    if ((link.phase==PARAMETERS || link.phase==ENABLE) &&
        !expected(link.target,link.generation)) cancel();
    if (link.phase==PARAMETERS) {
        /* Core 5.4 Vol 4 E 7.8.53 v1. Directed, connectable, extended.
           100-120ms, all primary channels, 1M PHY. */
        const Xm4BoardState *s=&link.state;
        const uint8_t *id=s->identity[link.target==s->links.selected[1]];
        cmd[0]=0x36; cmd[1]=0x20; cmd[2]=25; cmd[3]=link.reserved;
        cmd[4]=5; cmd[5]=0;
        cmd[6]=160; cmd[7]=cmd[8]=0;
        cmd[9]=192; cmd[10]=cmd[11]=0;
        cmd[12]=7; cmd[13]=s->own_type;
        for (unsigned i=0;i<7;i++) cmd[14+i]=id[i];
        cmd[21]=0; cmd[22]=0x7f; cmd[23]=1; cmd[24]=0;
        cmd[25]=1; cmd[26]=s->sid; cmd[27]=0;
        link.phase=WAIT_PARAMS;
        return 28;
    }
    if (link.phase!=ENABLE && link.phase!=DISABLE) return 0;
    /* 7.8.56. Limit to this set and ten seconds. Never stop other sets. */
    int on=link.phase==ENABLE;
    cmd[0]=0x39; cmd[1]=0x20; cmd[2]=6; cmd[3]=on;
    cmd[4]=1; cmd[5]=link.reserved;
    cmd[6]=on?0xe8:0; cmd[7]=on?3:0; cmd[8]=0;
    link.phase=on?WAIT_ENABLE:WAIT_DISABLE;
    return 9;
}
int xm4_board_complete(uint16_t op,uint8_t status) {
    if (op==SET_PARAMS && link.phase==WAIT_PARAMS) {
        if (status || link.cancelled) idle();
        else link.phase=ENABLE;
    } else if (op==SET_ENABLE && link.phase==WAIT_ENABLE) {
        if (status) idle();
        else link.phase=link.cancelled?DISABLE:ACTIVE;
    } else if (op==SET_ENABLE && link.phase==WAIT_DISABLE) {
        if (status) link.phase=FAULT;
        else idle();
    } else return 0;
    return 1;
}
void xm4_board_ended(uint8_t set,uint8_t status,uint16_t acl) {
    if (set!=link.reserved) return;
    if (link.phase==DISABLE) { idle(); return; }
    if (link.phase!=ACTIVE) return;
    if (status || acl>0x0eff) { idle(); return; }
    link.acl=acl;
    link.phase=PENDING;
}
int board_mp_admit_second(uint32_t peer,uint32_t generation) {
    if (link.phase!=PENDING || !link.authorized || link.target!=peer ||
        link.generation!=generation || !expected(peer,generation)) return 0;
    /* The serialized owner uses HANDLED to retain the incumbent when it
       registers this ACL. Never send a disconnect for the incumbent here. */
    link.authorized=0;
    return 1;
}
int xm4_board_authorized(uint16_t acl,uint32_t resolved_peer) {
    if (link.phase!=PENDING || link.acl!=acl) return MP_HOLD;
    link.authorized=1;
    int result=resolved_peer==link.target ? xm4_mp_arrival(resolved_peer) : MP_HOLD;
    idle();
    return result==MP_HANDLED ? MP_HANDLED : MP_HOLD;
}
