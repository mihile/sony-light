#pragma once
#include <zephyr/drivers/bluetooth.h>
#include <zephyr/bluetooth/audio/csip.h>
#include "pair.h"
struct xm4_radio {
    int (*open)(const struct device *, bt_hci_recv_t);
    int (*send)(const struct device *, struct net_buf *);
    /* Copy samples synchronously, 48 kHz mono. Never block the BT receive thread. */
    void (*pcm)(const int16_t *, size_t);
    /* Provisioned as a pair, rank 1 left, rank 2 right. */
    int (*membership)(uint8_t *rank, uint8_t sirk[BT_CSIP_SIRK_SIZE]);
    /* Authenticated, ordered, session-scoped TWS link. Copy tx, return 1
     * for a fresh rx, 0 if pending, negative on link loss. Never block. */
    int (*exchange)(const MpStatus *tx, MpStatus *rx);
    /* Nonblocking shared stereo clock in ms. Return 0 only while synchronized. */
    int (*pair_clock)(uint32_t *now);
};
/* Platform supplies static storage before the application thread starts. */
int xm4_radio_bind(const struct xm4_radio *ops);
void xm4_pcm(const int16_t *samples, size_t count);
int xm4_membership(uint8_t *rank, uint8_t *sirk);
int xm4_exchange(const MpStatus *tx, MpStatus *rx);
int xm4_pair_clock(uint32_t *now);
