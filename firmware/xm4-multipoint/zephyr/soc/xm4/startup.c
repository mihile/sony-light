/* Zephyr supplies the Cortex-M reset, .data copy, .bss clear and vector setup.
 * Validate our lab linker bounds before starting devices. No Sony MMIO writes. */
#include <zephyr/devicetree.h>
#include <zephyr/sys/util.h>
#include <zephyr/linker/linker-defs.h>
#include <stdint.h>

#define APP DT_CHOSEN(zephyr_flash)
#define RAM DT_CHOSEN(zephyr_sram)
BUILD_ASSERT(DT_REG_ADDR(APP) == 0x082fe000);
BUILD_ASSERT(DT_REG_ADDR(APP) + DT_REG_SIZE(APP) <= 0x08505e4c);
BUILD_ASSERT(DT_REG_ADDR(RAM) >= 0x142048b0);
BUILD_ASSERT(DT_REG_ADDR(RAM) + DT_REG_SIZE(RAM) <= 0x1424357c);

void soc_early_init_hook(void)
{
    uintptr_t sp;
    __asm__ volatile ("mrs %0, msp" : "=r"(sp));
    if (sp <= DT_REG_ADDR(RAM) || sp > DT_REG_ADDR(RAM) + DT_REG_SIZE(RAM) ||
        (sp & 7u)) {
        __builtin_trap();
    }
}
