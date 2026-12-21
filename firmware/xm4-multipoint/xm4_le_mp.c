#include "xm4_le_mp.h"

static unsigned slot(const Xm4Links *s, uint32_t id) {
    return s->selected[0] == id ? 1u : s->selected[1] == id ? 2u : 0u;
}
static unsigned members(const Xm4Links *s, const uint32_t peers[2], unsigned n) {
    if(n > 2) return 4u;
    unsigned bits = 0;
    for(unsigned i=0;i<n;++i) {
        unsigned bit = slot(s, peers[i]);
        if(!bit || (bits & bit)) return 4u;
        bits |= bit;
    }
    return bits;
}

Xm4Plan xm4_plan(const Xm4Links *s, uint32_t event, uint32_t arrival) {
    Xm4Plan p = {s ? s->generation : 0, 0, XM4_HOLD};
    if(!s || (event != XM4_REFRESH && event != XM4_ARRIVAL)) return p;
    if(s->enabled == XM4_DISABLED || !s->count) {
        p.action = XM4_STOCK;
        return p;
    }
    if(s->enabled != XM4_ENABLED || !s->generation || s->sync_ready != 1 ||
       s->controller_can_filter != 1 || s->normal_policy_allows != 1 ||
       !s->selected[0] || !s->selected[1] || s->selected[0]==s->selected[1]) return p;
    unsigned here=members(s,s->connected,s->count);
    unsigned there=members(s,s->other_bud,s->other_count);
    if(here>2 || there>3) return p;
    /* Both buds must share an incumbent. Allow the other bud to be one
       connection ahead while the second member of a set is connecting. */
    if(!here || (here & there) != here) return p;
    uint32_t wanted=s->selected[here==1u ? 1 : 0];
    if(event==XM4_REFRESH && !arrival) {
        p.action=XM4_INVITE;
        p.peer=wanted;
    } else if(event==XM4_ARRIVAL && arrival==wanted) {
        p.action=XM4_KEEP_BOTH;
        p.peer=wanted;
    }
    return p;
}
int xm4_current(const Xm4Links *s, const Xm4Plan *p, uint32_t event, uint32_t arrival) {
    if(!s || !p || p->generation!=s->generation ||
       (p->action!=XM4_INVITE && p->action!=XM4_KEEP_BOTH)) return 0;
    Xm4Plan now=xm4_plan(s,event,arrival);
    return p->action==now.action && p->peer==now.peer;
}

