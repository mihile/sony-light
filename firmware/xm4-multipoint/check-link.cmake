# Check the linked executable, not the archive. A retained symbol alone does
# not establish that the startup path runs it or that radio operation works.
execute_process(COMMAND "${NM}" --defined-only --extern-only "${ELF}"
    OUTPUT_VARIABLE symbols COMMAND_ERROR_IS_FATAL ANY)
if(NOT symbols MATCHES " T xm4_service_start([\r\n]|$)")
    message(FATAL_ERROR "The application link discarded the multipoint service")
endif()
