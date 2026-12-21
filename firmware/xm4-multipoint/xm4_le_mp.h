#ifndef XM4_LE_MP_H
#define XM4_LE_MP_H
#include <stdint.h>

/* Invoke from a serialized profile task after normal identity and bond checks.
   A peer ID is a stable, nonzero bond-store identity common to both buds.
   Transient ACL handles, untrusted addresses and names are not peer IDs. */
enum { XM4_DISABLED=0, XM4_ENABLED=1 };
enum { XM4_REFRESH=1, XM4_ARRIVAL=2 };
enum { XM4_STOCK=0, XM4_INVITE=1, XM4_KEEP_BOTH=2, XM4_HOLD=3 };
typedef struct {
    uint32_t generation; /* Changes on every link, bond or role transition */
    uint32_t selected[2]; /* user-selected bonded pair */
    uint32_t connected[2]; /* compact local list */
    uint32_t other_bud[2]; /* compact list from synchronized partner */
    uint8_t enabled, count, other_count;
    uint8_t sync_ready, controller_can_filter, normal_policy_allows;
} Xm4Links;
typedef struct {
    uint32_t generation;
    uint32_t peer;
    uint32_t action;
} Xm4Plan;
/* HOLD means no added invitation and no additional peer. Never drop the
   incumbent in response to a rejected, duplicate or unresolved arrival. */
Xm4Plan xm4_plan(const Xm4Links *s, uint32_t event, uint32_t arrival);
int xm4_current(const Xm4Links *s, const Xm4Plan *p, uint32_t event, uint32_t arrival);
#endif
