/* A real controller must supply an H:4 transport, including ISO RX, before bt_enable. */
#define DT_DRV_COMPAT zephyr_xm4_lab_hci
#include <zephyr/drivers/bluetooth.h>
#include <errno.h>
#include "transport.h"

static const struct xm4_radio *radio;

int xm4_radio_bind(const struct xm4_radio *ops)
{
    if (!ops || !ops->open || !ops->send || !ops->pcm ||
        !ops->membership || !ops->exchange || !ops->pair_clock) return -EINVAL;
    if (radio) return -EALREADY;
    radio = ops;
    return 0;
}

int xm4_membership(uint8_t *rank, uint8_t *sirk)
{
    return radio ? radio->membership(rank, sirk) : -ENODEV;
}

int xm4_exchange(const MpStatus *tx, MpStatus *rx)
{
    return radio ? radio->exchange(tx, rx) : -ENODEV;
}

int xm4_pair_clock(uint32_t *now)
{
    return radio ? radio->pair_clock(now) : -ENODEV;
}

static int open_controller(const struct device *dev, bt_hci_recv_t recv)
{
    return radio ? radio->open(dev, recv) : -ENODEV;
}

static int send_packet(const struct device *dev, struct net_buf *buf)
{
    return radio ? radio->send(dev, buf) : -ENODEV;
}

void xm4_pcm(const int16_t *samples, size_t count)
{
    if (radio) radio->pcm(samples, count);
}

static DEVICE_API(bt_hci, driver) = {
    .open = open_controller, .send = send_packet,
};
DEVICE_DT_INST_DEFINE(0, NULL, NULL, NULL, NULL, POST_KERNEL,
                      CONFIG_KERNEL_INIT_PRIORITY_DEVICE, &driver);
