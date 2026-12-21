cmake_minimum_required(VERSION 3.21)
project(xm4_multipoint LANGUAGES C ASM)

if(NOT CMAKE_CROSSCOMPILING OR NOT CMAKE_C_COMPILER_ID STREQUAL "GNU")
    message(FATAL_ERROR "Use the ARM GCC toolchain in arm-gcc.cmake")
endif()
execute_process(COMMAND "${CMAKE_C_COMPILER}" -dumpmachine
    OUTPUT_VARIABLE triple OUTPUT_STRIP_TRAILING_WHITESPACE COMMAND_ERROR_IS_FATAL ANY)
if(NOT triple STREQUAL "arm-none-eabi")
    message(FATAL_ERROR "Expected arm-none-eabi, found ${triple}")
endif()

# This xPack toolchain records the build time by default.
set(CMAKE_C_ARCHIVE_CREATE "<CMAKE_AR> qcD <TARGET> <LINK_FLAGS> <OBJECTS>")
set(CMAKE_C_ARCHIVE_APPEND "<CMAKE_AR> qD <TARGET> <LINK_FLAGS> <OBJECTS>")
set(CMAKE_C_ARCHIVE_FINISH "<CMAKE_RANLIB> -D <TARGET>")

add_library(xm4_mp_board STATIC xm4_le_mp.c xm4_profile.c xm4_board.c xm4_service.c)
target_include_directories(xm4_mp_board PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}")
target_compile_features(xm4_mp_board PRIVATE c_std_11)
target_compile_options(xm4_mp_board PRIVATE -Os -Wall -Wextra -Werror -fno-builtin)

if(NOT PROJECT_IS_TOP_LEVEL)
    return()
endif()

include(CTest)
if(BUILD_TESTING)
    find_package(Python3 COMPONENTS Interpreter REQUIRED)
    get_filename_component(tools "${CMAKE_C_COMPILER}" DIRECTORY)
    add_test(NAME arm_service COMMAND "${Python3_EXECUTABLE}"
        "${CMAKE_CURRENT_SOURCE_DIR}/test_service.py" "${tools}" "$<TARGET_FILE:xm4_mp_board>")
endif()

# Use the board project's own startup, memory layout and stack. Do not substitute
# the emulator's addresses or manufacture a raw flash image from the archive.
set(XM4_LINKER_SCRIPT "" CACHE FILEPATH "Board application linker script")
set(XM4_APP_SOURCES "" CACHE STRING "Startup, application and host adapter sources")
set(XM4_APP_INCLUDES "" CACHE STRING "Board and stack header directories")
set(XM4_APP_LIBRARIES "" CACHE STRING "Board and stack libraries")
if(XM4_LINKER_SCRIPT OR XM4_APP_SOURCES OR XM4_APP_LIBRARIES)
    if(NOT EXISTS "${XM4_LINKER_SCRIPT}" OR NOT XM4_APP_SOURCES)
        message(FATAL_ERROR "Application link needs XM4_LINKER_SCRIPT and XM4_APP_SOURCES")
    endif()
    add_executable(main_app ${XM4_APP_SOURCES})
    set_target_properties(main_app PROPERTIES SUFFIX ".elf" LINK_DEPENDS "${XM4_LINKER_SCRIPT}")
    target_include_directories(main_app PRIVATE ${XM4_APP_INCLUDES})
    target_link_libraries(main_app PRIVATE xm4_mp_board ${XM4_APP_LIBRARIES})
    target_link_options(main_app PRIVATE -nostartfiles "-T${XM4_LINKER_SCRIPT}"
        "-Wl,-Map=main_app.map,--no-undefined,--fatal-warnings,--gc-sections")
    add_custom_command(TARGET main_app POST_BUILD
        COMMAND "${CMAKE_COMMAND}" "-DNM=${CMAKE_NM}" "-DELF=$<TARGET_FILE:main_app>"
                -P "${CMAKE_CURRENT_SOURCE_DIR}/check-link.cmake"
        VERBATIM)
else()
    message(STATUS "Component build only. No board startup, host application or linker script supplied.")
endif()
