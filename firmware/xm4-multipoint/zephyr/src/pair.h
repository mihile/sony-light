#pragma once
#include <stdint.h>
#include <stdbool.h>
#include <string.h>

/* Only resolved bonded LE identities are compared. Local connection indices
 * may be reversed on the other earbud. Zero denotes an absent identity. */
typedef struct { uint8_t octet[7]; } MpId;
typedef struct {
    uint32_t start_ms;
    MpId live[2];
    MpId choice;
    uint8_t rank, reserved[2];
} MpStatus;
typedef struct {
    MpStatus local, peer;
    uint32_t frame_at[2], peer_at;
    bool valid, started;
} MpPair;

static inline bool mp_same(MpId a, MpId b)
{
    return memcmp(a.octet, b.octet, sizeof a.octet) == 0;
}
static inline bool mp_present(MpId a)
{
    return !mp_same(a, (MpId){0});
}
static inline bool mp_has(const MpStatus *s, MpId id)
{
    return mp_present(id) && (mp_same(s->live[0], id) != mp_same(s->live[1], id));
}
static inline void mp_end(MpPair *p, unsigned slot)
{
    if (mp_same(p->local.choice, p->local.live[slot]))
        p->local.choice = (MpId){0};
    p->local.live[slot] = (MpId){0};
}
static inline void mp_frame(MpPair *p, unsigned slot, MpId id, uint32_t now)
{
    if (!mp_same(id, p->local.live[slot])) mp_end(p, slot);
    p->local.live[slot] = id;
    p->frame_at[slot] = now;
}

/* Called under the same lock for audio and peer updates. Rank 1 nominates
 * the active source. Rank 2 echoes it only when receiving that source too.
 * A peer status is a fresh message from the current authenticated session. */
static inline int mp_select(MpPair *p, uint32_t now, const MpStatus *fresh)
{
    MpStatus *s = &p->local;
    if (fresh) {
        p->valid = fresh->rank == 3 - s->rank;
        p->peer = *fresh;
        p->peer_at = now;
    }
    /* A newer ISO callback can finish while the status worker is exchanging
     * messages. A small negative delta is not a 49-day timeout. */
    for (unsigned i = 0; i < 2; ++i)
        if ((int32_t)(now - p->frame_at[i]) >= 100) mp_end(p, i);
    if ((int32_t)(now - p->peer_at) >= 150) p->valid = false;
    if (!p->valid || (s->rank != 1 && s->rank != 2)) {
        s->choice = (MpId){0};
        return -1;
    }
    if (s->rank == 2) {
        if (s->start_ms != p->peer.start_ms || !mp_same(s->choice, p->peer.choice))
            p->started = false;
        s->choice = p->peer.choice;
        s->start_ms = p->peer.start_ms;
    }
    if (!mp_has(s, s->choice) || !mp_has(&p->peer, s->choice)) {
        s->choice = (MpId){0};
        if (s->rank == 1) {
            for (unsigned i = 0; i < 2; ++i) {
                if (mp_has(s, s->live[i]) && mp_has(&p->peer, s->live[i])) {
                    s->choice = s->live[i];
                    /* Allow both 20 ms status exchanges to complete before output. */
                    s->start_ms = now + 100;
                    p->started = false;
                    break;
                }
            }
        }
    }
    if (!mp_present(s->choice) || !mp_same(p->peer.choice, s->choice) ||
        s->start_ms != p->peer.start_ms) return -1;
    return mp_same(s->live[0], s->choice) ? 0 : 1;
}

static inline int mp_output(MpPair *p, uint32_t now)
{
    int slot = mp_select(p, now, NULL);
    if (slot < 0) return -1;
    if ((int32_t)(now - p->local.start_ms) >= 0) p->started = true;
    return p->started ? slot : -1;
}
