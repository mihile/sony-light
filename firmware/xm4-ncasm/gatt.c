#include "gatt.h"
#include <stddef.h>

enum { FIRST = 0xa310, VALUE = FIRST + 2, READ = 0, WRITE = 1 };
typedef uint32_t (*Callback)(uint8_t, uint16_t, void *, uint16_t, uint16_t);
typedef struct {
    const uint8_t *uuid;
    uint8_t permission, length;
    uint16_t reserved;
} Record;
typedef struct { Record rec; uint8_t value[16]; } Primary;
typedef struct { Record rec; uint8_t value[19]; } Declaration;
typedef struct { Record rec; Callback callback; } Dynamic;
_Static_assert(sizeof(NcService) == 12 && offsetof(NcService, records) == 8, "ARM32 service");
_Static_assert(sizeof(Record) == 8 && offsetof(Dynamic, callback) == 8, "ARM32 record");

static NcResolver resolve_peer;
static uint8_t busy;
static NcJob pending;
static uint32_t observed_session;
static uint8_t observed[NC_VALUE_BYTES];

void nc_install_resolver(NcResolver resolve) {
    resolve_peer = resolve;
}

/* This mailbox holds only copied requests and device observations. Never
 * call the firmware, wait for a task or retain a client buffer under lock. */
static int acquire(void) {
    return !__atomic_test_and_set(&busy, __ATOMIC_ACQUIRE);
}

static void release(void) {
    __atomic_clear(&busy, __ATOMIC_RELEASE);
}

int nc_audio_tick(uint32_t session, const NcContext *current) {
    if (!acquire()) return NC_BUSY;
    NcJob job = pending;
    pending.opcode = 0;
    if (!session || observed_session != session) observed_session = 0;
    release();
    if (!session) return NC_DENIED;

    int status = job.opcode ? nc_dispatch(current, session, &job, NULL) : NC_OK;
    uint8_t latest[NC_VALUE_BYTES];
    int read = nc_read(current, latest, sizeof latest);
    if (!acquire()) return NC_BUSY;
    observed_session = read == NC_OK ? session : 0;
    if (read == NC_OK)
        for (unsigned i = 0; i < NC_VALUE_BYTES; ++i) observed[i] = latest[i];
    release();
    return status == NC_OK ? read : status;
}

static unsigned transfer(const NcPeer *p, const uint8_t *write, uint8_t *out,
                         uint16_t size) {
    NcAttRequest request = {p->session, 0, write ? size : 0,
                            write ? NC_ATT_WRITE : NC_ATT_READ, write};
    NcJob job;
    job.opcode = 0;
    if (nc_capture(&p->context, &request, &job) != NC_OK) return 0;
    if (!acquire()) return 0;
    unsigned result = 0;
    if (observed_session == p->session) {
        if (write && !pending.opcode) {
            pending = job;
            result = NC_VALUE_BYTES;
        } else if (!write && (!size || size >= NC_VALUE_BYTES)) {
            if (size)
                for (unsigned i = 0; i < NC_VALUE_BYTES; ++i) out[i] = observed[i];
            result = NC_VALUE_BYTES;
        }
    }
    release();
    return result;
}

static int resolve(uint16_t connection, uint8_t opcode, NcPeer *p) {
    return resolve_peer && resolve_peer(connection, p) && p->session && p->opcode == opcode;
}

static uint32_t access_value(uint8_t rw, uint16_t connection, void *data,
                             uint16_t size, uint16_t offset) {
    if (offset || rw > WRITE || (!data && (size || rw == WRITE))) return 0;
    NcPeer p;
    if (!resolve(connection, rw == READ ? NC_ATT_READ : NC_ATT_WRITE, &p)) return 0;
    return transfer(&p, rw == WRITE ? data : NULL, data, size);
}

unsigned nc_app_message(uint16_t connection, const uint8_t *input, unsigned size,
                        uint8_t output[NC_VALUE_BYTES]) {
    NcPeer p;
    if (!input || !output || !resolve(connection, NC_ATT_WRITE, &p)) return 0;
    if (size == 2 && input[0] == 0x66 && input[1] == 0x15)
        return transfer(&p, NULL, output, NC_VALUE_BYTES);
    if (size != NC_VALUE_BYTES || !transfer(&p, input, NULL, NC_VALUE_BYTES)) return 0;
    output[0] = 1; /* queued only; client must issue a separate GET */
    return 1;
}

/* UUIDs in ATT byte order. Android uses the display order in ncasm.h. */
#define BASE(x) {0xfb,0x34,0x9b,0x5f,0x80,0,0,0x80,0,0x10,0,0,x,0x28,0,0}
#define NC_BYTES 0xe0,0x4b,0xa8,0xc0,0x5e,0x8f,0x27,0x90,0x60,0x42,0xd4,0xbc,0x0e,0x3e,0xb2,0x07
static const uint8_t primary_type[] = BASE(0);
static const uint8_t declaration_type[] = BASE(3);
static const uint8_t value_type[] = {NC_BYTES};
static const Primary primary = {
    {primary_type, 0x80, 16, 0},
    {0x09,0xa9,0x20,0x71,0xd9,0xee,0x68,0xbd,0xaf,0x44,0,0xb2,0x92,0x90,0x35,0x55}
};
static const Declaration declaration = {
    {declaration_type, 0x80, 19, 0},
    {0x0a, VALUE & 255, VALUE >> 8, NC_BYTES} /* read and write with response */
};
/* Encrypted read/write as defined by the reference MediaTek header.
 * Platform authorization is also mandatory in access_value. */
static const Dynamic value = {{value_type, 0xcc, 0, 0}, access_value};
static const void *const records[] = {&primary, &declaration, &value};
static const NcService service = {FIRST, VALUE, 16, records};

const NcService *const *nc_le_table(const NcService *const *original, unsigned count,
                                   const NcService **storage, unsigned capacity) {
    if (!original || !storage || original == storage || capacity < 2 ||
        count > capacity - 2 || original[count]) return original;
    unsigned previous = 0, le = 0;
    for (unsigned i = 0; i < count; ++i) {
        const NcService *s = original[i];
        if (!s || s->first <= previous || s->last < s->first || s->last >= FIRST ||
            !s->records || !s->records[0]) return original;
        previous = s->last;
        const uint8_t *p = s->records[0];
        if (p[5] == 2 && p[9] == 0x18) {
            if (p[8] == 0x4e) le |= 1; /* ASCS */
            if (p[8] == 0x50) le |= 2; /* PACS */
        }
    }
    if (le != 3) return original;
    for (unsigned i = 0; i < count; ++i) storage[i] = original[i];
    storage[count] = &service;
    storage[count + 1] = NULL;
    return storage;
}
