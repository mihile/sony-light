#ifndef XM4_PROFILE_H
#define XM4_PROFILE_H
#include "xm4_le_mp.h"

/* Contract for the board implementation, not names of Sony functions.
 * Run on the serialized Bluetooth task. IDs are resolved bond identities.
 * Snapshot must fill every field and return 1 on success. Include only established peers, excluding pending arrivals.
 * Generation covers both buds, the bond store, role and policy changes.
 * Board operations must reject stale generations, including queued operations.
 * No general advertising fallback is permitted on failure. */
int board_mp_snapshot(Xm4Links *out);
int board_mp_invite_bond(uint32_t peer, uint32_t generation);
int board_mp_admit_second(uint32_t peer, uint32_t generation);

enum { MP_USE_DEFAULT=0, MP_HANDLED=1, MP_HOLD=2 };
/* Reevaluate on authorized set sync, connection and disconnection events.
 * Call arrival only after normal authorization and before replacing a peer.
 * HOLD preserves incumbent links. On arrival it rejects the extra candidate.
 * HANDLED means the board accepted the action, not that audio is streaming. */
int xm4_mp_refresh(void);
int xm4_mp_arrival(uint32_t peer);
#endif

