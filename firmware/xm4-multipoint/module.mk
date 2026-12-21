# Include from a GCC application project after setting XM4_MP_DIR to this directory.
ifndef XM4_MP_DIR
$(error Set XM4_MP_DIR to the multipoint source directory)
endif
C_FILES += $(XM4_MP_DIR)/xm4_le_mp.c $(XM4_MP_DIR)/xm4_profile.c $(XM4_MP_DIR)/xm4_board.c $(XM4_MP_DIR)/xm4_service.c
