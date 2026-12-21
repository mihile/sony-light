#ifndef SONY_LIGHT_XM4_NCASM_H
#define SONY_LIGHT_XM4_NCASM_H
#include <stdint.h>

typedef struct {
    uint8_t bonded, encrypted, active_le_peer, coordinator, ready;
    void (*set)(unsigned command, const uint8_t *args);
    void (*get)(uint8_t *enabled, uint8_t *mode, uint8_t *nc,
                uint8_t *voice, uint8_t *level);
} NcContext;

enum { NC_OK, NC_DENIED, NC_BUSY, NC_INVALID };

/* Allocate a new service and attribute in the platform GATT database.
 * Require encrypted reads and writes with response. Reject prepare/execute,
 * nonzero offsets and writes without response in the platform adapter. */
#define NC_SERVICE_UUID "55359092-b200-44af-bd68-eed97120a909"
#define NC_VALUE_UUID   "07b23e0e-bcd4-4260-9027-8f5ec0a84be0"
#define NC_VALUE_BYTES 8

int nc_write(const NcContext *c, const uint8_t *p, unsigned size);
int nc_read(const NcContext *c, uint8_t *out, unsigned size);

/* These are local platform inputs. session must be unique per connection
 * lifetime, even when the controller reuses a connection handle. */
enum { NC_ATT_READ = 0x0a, NC_ATT_WRITE = 0x12 };
typedef struct {
    uint32_t session;
    uint16_t offset, size;
    uint8_t opcode;
    const uint8_t *value;
} NcAttRequest;

/* The caller owns a zeroed slot per ATT transaction. Publish by value to
 * the audio task only after nc_capture succeeds. No concurrent access. */
typedef struct {
    uint32_t session;
    uint8_t opcode, data[NC_VALUE_BYTES];
} NcJob;

int nc_capture(const NcContext *c, const NcAttRequest *r, NcJob *job);
int nc_dispatch(const NcContext *current, uint32_t session, NcJob *job,
                uint8_t out[NC_VALUE_BYTES]);
#endif
