#include <errno.h>
#include <lc3.h>
#include <zephyr/kernel.h>
#include <zephyr/bluetooth/audio/bap.h>
#include <zephyr/bluetooth/audio/cap.h>
#include <zephyr/bluetooth/audio/lc3.h>
#include <zephyr/bluetooth/audio/pacs.h>
#include <zephyr/bluetooth/byteorder.h>
#include <zephyr/bluetooth/uuid.h>
#include "transport.h"

BUILD_ASSERT(CONFIG_BT_MAX_CONN == 2);
BUILD_ASSERT(!IS_ENABLED(CONFIG_BT_CSIP_SET_MEMBER_TEST_SAMPLE_DATA));
BUILD_ASSERT(IS_ENABLED(CONFIG_ENTROPY_BT_HCI) && !IS_ENABLED(CONFIG_TEST_CSPRNG_GENERATOR));
#define CONTEXTS (BT_AUDIO_CONTEXT_TYPE_MEDIA | BT_AUDIO_CONTEXT_TYPE_UNSPECIFIED)
static struct bt_le_ext_adv *adv;
static atomic_t connected_mask;
static MpPair pair;
static struct k_spinlock guard;
static uint8_t rsi[BT_CSIP_RSI_SIZE];
static struct bt_csip_set_member_svc_inst *member;
static enum bt_audio_location location;

static bool trusted(struct bt_conn *conn)
{
    return conn && bt_conn_get_security(conn) >= BT_SECURITY_L4 &&
           bt_le_bond_exists(BT_ID_DEFAULT, bt_conn_get_dst(conn));
}
static uint8_t authorize_set(struct bt_conn *conn, struct bt_csip_set_member_svc_inst *inst)
{
    return trusted(conn) ? BT_CSIP_READ_SIRK_REQ_RSP_ACCEPT_ENC :
                           BT_CSIP_READ_SIRK_REQ_RSP_REJECT;
}
static struct bt_csip_set_member_cb membership_cb = { .sirk_read_req = authorize_set };

static int register_set(void)
{
    struct bt_csip_set_member_register_param p = {
        .set_size = 2, .lockable = true, .cb = &membership_cb,
    };
    int rc = xm4_membership(&p.rank, p.sirk);
    if (!rc && (p.rank < 1 || p.rank > 2 ||
        !memcmp(p.sirk, (uint8_t[BT_CSIP_SIRK_SIZE]){0}, sizeof p.sirk))) rc = -EINVAL;
    if (!rc) rc = bt_cap_acceptor_register(&p, &member);
    volatile uint8_t *temp = p.sirk;
    for (size_t i = 0; i < sizeof p.sirk; ++i) temp[i] = 0;
    if (rc) return rc;
    pair.local.rank = p.rank;
    location = p.rank == 1 ? BT_AUDIO_LOCATION_FRONT_LEFT : BT_AUDIO_LOCATION_FRONT_RIGHT;
    return bt_csip_set_member_generate_rsi(member, rsi);
}

static void synchronize(struct k_work *work);
static K_WORK_DELAYABLE_DEFINE(pair_update, synchronize);
static void synchronize(struct k_work *work)
{
    MpStatus tx, rx;
    uint32_t now;
    int clock_err = xm4_pair_clock(&now);
    k_spinlock_key_t key = k_spin_lock(&guard);
    if (clock_err) {
        uint8_t rank = pair.local.rank;
        pair = (MpPair){ .local.rank = rank };
        k_spin_unlock(&guard, key);
        k_work_reschedule(&pair_update, K_MSEC(20));
        return;
    }
    mp_select(&pair, now, NULL);
    tx = pair.local;
    k_spin_unlock(&guard, key);
    int rc = xm4_exchange(&tx, &rx);
    key = k_spin_lock(&guard);
    if (rc < 0) pair.valid = false;
    mp_select(&pair, now, rc == 1 ? &rx : NULL);
    k_spin_unlock(&guard, key);
    k_work_reschedule(&pair_update, K_MSEC(20));
}

static void drop_slot(unsigned slot)
{
    k_spinlock_key_t key = k_spin_lock(&guard);
    mp_end(&pair, slot);
    k_spin_unlock(&guard, key);
}
static const struct bt_data ad[] = {
    BT_DATA_BYTES(BT_DATA_FLAGS, BT_LE_AD_GENERAL | BT_LE_AD_NO_BREDR),
    BT_DATA_BYTES(BT_DATA_UUID16_ALL, BT_UUID_16_ENCODE(BT_UUID_ASCS_VAL),
                  BT_UUID_16_ENCODE(BT_UUID_PACS_VAL), BT_UUID_16_ENCODE(BT_UUID_CAS_VAL)),
    BT_CSIP_DATA_RSI(rsi),
    BT_DATA_BYTES(BT_DATA_SVC_DATA16, BT_UUID_16_ENCODE(BT_UUID_CAS_VAL),
                  BT_AUDIO_UNICAST_ANNOUNCEMENT_GENERAL),
    BT_DATA_BYTES(BT_DATA_SVC_DATA16, BT_UUID_16_ENCODE(BT_UUID_ASCS_VAL),
                  BT_AUDIO_UNICAST_ANNOUNCEMENT_GENERAL,
                  BT_BYTES_LIST_LE16(CONTEXTS), 0, 0, 0),
};
static void advertise(struct k_work *work);
static K_WORK_DELAYABLE_DEFINE(advertise_again, advertise);
static void advertise(struct k_work *work)
{
    if (!adv || atomic_get(&connected_mask) == 3) return;
    int rc = bt_le_ext_adv_start(adv, BT_LE_EXT_ADV_START_DEFAULT);
    if (rc == -ENOMEM || rc == -EAGAIN || rc == -EBUSY)
        k_work_reschedule(&advertise_again, K_MSEC(200));
    else if (rc && rc != -EALREADY)
        printk("advertising error %d\n", rc);
}

static void connected(struct bt_conn *conn, uint8_t err)
{
    if (!err) atomic_set_bit(&connected_mask, bt_conn_index(conn));
    k_work_reschedule(&advertise_again, K_MSEC(50));
}
static void disconnected(struct bt_conn *conn, uint8_t reason)
{
    drop_slot(bt_conn_index(conn));
    atomic_clear_bit(&connected_mask, bt_conn_index(conn));
    k_work_reschedule(&advertise_again, K_MSEC(50));
}
static void recycled(void)
{
    if (adv) k_work_reschedule(&advertise_again, K_MSEC(50));
}
BT_CONN_CB_DEFINE(links) = {
    .connected = connected, .disconnected = disconnected, .recycled = recycled,
};

/* One unicast sink per connection. No audio mixing. */
struct sink {
    struct bt_bap_stream stream;
    lc3_decoder_mem_48k_t memory;
    lc3_decoder_t decoder;
    MpId id;
    int octets;
    int16_t pcm[480];
};
static struct sink sinks[2];
static const struct bt_audio_codec_cap lc3_cap = BT_AUDIO_CODEC_CAP_LC3(
    BT_AUDIO_CODEC_CAP_FREQ_48KHZ, BT_AUDIO_CODEC_CAP_DURATION_10,
    BT_AUDIO_CODEC_CAP_CHAN_COUNT_SUPPORT(1), 75, 120, 1, CONTEXTS);
static struct bt_pacs_cap cap = { .codec_cap = &lc3_cap };

static int configure(struct bt_conn *conn, const struct bt_bap_ep *ep,
                     enum bt_audio_dir dir, const struct bt_audio_codec_cfg *cfg,
                     struct bt_bap_stream **out, struct bt_bap_qos_cfg_pref *pref,
                     struct bt_bap_ascs_rsp *rsp)
{
    struct sink *s = &sinks[bt_conn_index(conn)];
    enum bt_audio_location loc;
    int n = bt_audio_codec_cfg_get_octets_per_frame(cfg);
    if (dir != BT_AUDIO_DIR_SINK || cfg->id != BT_HCI_CODING_FORMAT_LC3 ||
        bt_audio_codec_cfg_get_freq(cfg) != BT_AUDIO_CODEC_CFG_FREQ_48KHZ ||
        bt_audio_codec_cfg_get_frame_dur(cfg) != BT_AUDIO_CODEC_CFG_DURATION_10 ||
        bt_audio_codec_cfg_get_frame_blocks_per_sdu(cfg, true) != 1 ||
        bt_audio_codec_cfg_get_chan_allocation(cfg, &loc, true) ||
        (loc && loc != location) || n < 75 || n > 120) {
        *rsp = BT_BAP_ASCS_RSP(BT_BAP_ASCS_RSP_CODE_CONF_UNSUPPORTED,
                               BT_BAP_ASCS_REASON_CODEC_DATA);
        return -EINVAL;
    }
    if (s->stream.conn) {
        *rsp = BT_BAP_ASCS_RSP(BT_BAP_ASCS_RSP_CODE_NO_MEM, BT_BAP_ASCS_REASON_NONE);
        return -EBUSY;
    }
    static const struct bt_bap_qos_cfg_pref q =
        BT_BAP_QOS_CFG_PREF(true, BT_GAP_LE_PHY_2M, 2, 10, 40000, 40000, 40000, 40000);
    s->octets = n;
    *out = &s->stream;
    *pref = q;
    return 0;
}
static int qos(struct bt_bap_stream *stream, const struct bt_bap_qos_cfg *q,
               struct bt_bap_ascs_rsp *rsp)
{
    struct sink *s = CONTAINER_OF(stream, struct sink, stream);
    if (q->interval == 10000 && q->sdu == s->octets) return 0;
    *rsp = BT_BAP_ASCS_RSP(BT_BAP_ASCS_RSP_CODE_CONF_INVALID,
                           q->interval != 10000 ? BT_BAP_ASCS_REASON_INTERVAL :
                                                  BT_BAP_ASCS_REASON_SDU);
    return -EINVAL;
}
static int enable(struct bt_bap_stream *stream, const uint8_t meta[], size_t len,
                  struct bt_bap_ascs_rsp *rsp)
{
    struct sink *s = CONTAINER_OF(stream, struct sink, stream);
    if (!trusted(stream->conn)) {
        *rsp = BT_BAP_ASCS_RSP(BT_BAP_ASCS_RSP_CODE_CONF_REJECTED,
                               BT_BAP_ASCS_REASON_NONE);
        return -EACCES;
    }
    const bt_addr_le_t *id = bt_conn_get_dst(stream->conn);
    s->id.octet[0] = id->type;
    memcpy(&s->id.octet[1], id->a.val, sizeof id->a.val);
    s->decoder = lc3_setup_decoder(10000, 48000, 0, &s->memory);
    if (s->decoder) return 0;
    *rsp = BT_BAP_ASCS_RSP(BT_BAP_ASCS_RSP_CODE_NO_MEM, BT_BAP_ASCS_REASON_NONE);
    return -ENOMEM;
}
static int accept_op(struct bt_bap_stream *stream, struct bt_bap_ascs_rsp *rsp)
{
    return 0;
}
static const struct bt_bap_unicast_server_cb server = {
    .config = configure, .qos = qos, .enable = enable, .start = accept_op,
    .disable = accept_op, .stop = accept_op, .release = accept_op,
};

static void enabled(struct bt_bap_stream *stream)
{
    int rc = bt_bap_stream_start(stream);
    if (rc) printk("start error %d\n", rc);
}
static void stopped(struct bt_bap_stream *stream, uint8_t reason)
{
    struct sink *s = CONTAINER_OF(stream, struct sink, stream);
    drop_slot(s - sinks);
    s->decoder = NULL;
}
static void receive(struct bt_bap_stream *stream, const struct bt_iso_recv_info *info,
                    struct net_buf *buf)
{
    struct sink *s = CONTAINER_OF(stream, struct sink, stream);
    int slot = s - sinks;
    if (!s->decoder || !(info->flags & BT_ISO_FLAGS_VALID) || buf->len != s->octets)
        return;
    if (lc3_decode(s->decoder, buf->data, buf->len, LC3_PCM_FORMAT_S16, s->pcm, 1) < 0)
        return;
    uint32_t now;
    if (xm4_pair_clock(&now)) return;
    k_spinlock_key_t key = k_spin_lock(&guard);
    mp_frame(&pair, slot, s->id, now);
    int active = mp_output(&pair, now);
    k_spin_unlock(&guard, key);
    if (active == slot)
        xm4_pcm(s->pcm, ARRAY_SIZE(s->pcm));
}
static struct bt_bap_stream_ops ops = {
    .enabled = enabled, .stopped = stopped, .recv = receive,
};

int main(void)
{
    static struct bt_bap_unicast_server_register_param param = { 2, 0 };
    const struct bt_pacs_register_param pacs = { .snk_pac = true, .snk_loc = true };
    int rc = bt_enable(NULL);
    if (rc) return rc;
    for (size_t i = 0; i < ARRAY_SIZE(sinks); ++i)
        bt_bap_stream_cb_register(&sinks[i].stream, &ops);
    if ((rc = register_set()) ||
        (rc = bt_pacs_register(&pacs)) ||
        (rc = bt_pacs_set_location(BT_AUDIO_DIR_SINK, location)) ||
        (rc = bt_pacs_cap_register(BT_AUDIO_DIR_SINK, &cap)) ||
        (rc = bt_pacs_set_supported_contexts(BT_AUDIO_DIR_SINK, CONTEXTS)) ||
        (rc = bt_pacs_set_available_contexts(BT_AUDIO_DIR_SINK, CONTEXTS)) ||
        (rc = bt_bap_unicast_server_register(&param)) ||
        (rc = bt_bap_unicast_server_register_cb(&server)) ||
        (rc = bt_le_ext_adv_create(BT_BAP_ADV_PARAM_CONN_QUICK, NULL, &adv)) ||
        (rc = bt_le_ext_adv_set_data(adv, ad, ARRAY_SIZE(ad), NULL, 0)))
        return rc;
    rc = bt_le_ext_adv_start(adv, BT_LE_EXT_ADV_START_DEFAULT);
    if (!rc) k_work_schedule(&pair_update, K_NO_WAIT);
    return rc;
}
