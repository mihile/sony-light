#ifndef XM4_SERVICE_H
#define XM4_SERVICE_H
#include "xm4_board.h"

/* Dispatch on the serialized profile task only. These are internal stack
 * callbacks, not a protocol exposed to a remote device. */
typedef struct {
    void (*state_changed)(void);
    void (*command_done)(uint32_t ticket, uint16_t opcode, uint8_t status);
    void (*advertising_ended)(uint8_t set, uint8_t status, uint16_t acl);
    int (*authenticated_arrival)(uint16_t acl, uint32_t resolved_bond);
    void (*controller_reset)(void);
} Xm4Events;

typedef struct {
    /* Bind atomically. Return 1 only once all five handlers are installed. */
    int (*subscribe)(const Xm4Events *);
    /* Current established links, bonds, set ownership and controller status.
     * Do not count a pending candidate as an established link. */
    int (*snapshot)(Xm4BoardState *);
    /* Copy command before returning. Complete asynchronously, with ticket.
     * A zero return means not submitted and no future completion. */
    int (*submit)(const uint8_t *command, unsigned size, uint32_t ticket);
    /* Atomically recheck generation and credentials. Only add the authorized
     * candidate, never replace the incumbent. Return 1 on successful commit.
     * Queue state_changed after every change, including failed authentication. */
    int (*add_secondary)(uint16_t acl, uint32_t bond, uint32_t generation);
} Xm4Host;

/* Once during stack initialization. Host calls must not reenter the service. */
int xm4_service_start(const Xm4Host *host);
#endif
