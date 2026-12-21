#ifndef XM4_BOARD_H
#define XM4_BOARD_H
#include "xm4_profile.h"

/* One controller per earbud. Calls must be serialized on its Bluetooth task.
   Use only a stack-owned, reserved, initially disabled LE Audio advertising set.
   The host owns its advertising data, privacy configuration and resolving list. */
typedef struct {
    Xm4Links links;
    uint8_t handle, sid, own_type;
    uint8_t identity[2][7]; /* type + identity address in HCI byte order */
    uint8_t set_ready; /* dedicated set, privacy and directed mode confirmed */
} Xm4BoardState;

enum { XM4_HCI_CAPACITY = 28 };
/* Only after controller reset, with no commands in flight. */
void xm4_board_reset(void);
/* Advance generation on changes. NULL invalidates pending work.
   Supply the latest snapshot before each refresh and admission. */
void xm4_board_update(const Xm4BoardState *state);
/* Pull one HCI command without H4 prefix, submit immediately through stack.
   Report submission failures as nonzero status. Only one outstanding command. */
unsigned xm4_board_next(uint8_t packet[XM4_HCI_CAPACITY]);
int xm4_board_complete(uint16_t opcode, uint8_t status);
/* Feed Advertising Set Terminated. The stack must match the connection
   handle and check encryption, identity and authorization before admission. */
void xm4_board_ended(uint8_t set, uint8_t status, uint16_t acl);
int xm4_board_authorized(uint16_t acl, uint32_t resolved_peer);
#endif
