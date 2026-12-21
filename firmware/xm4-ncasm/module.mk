# Include once in the application's GCC makefile before deriving C_OBJS.
# Paths are relative to the SDK root, following the C_FILES convention.
sony_light_nc_path := project/mdr/apps/main_app/src/sony_light_nc
C_FILES += $(sony_light_nc_path)/ncasm.c $(sony_light_nc_path)/gatt.c
