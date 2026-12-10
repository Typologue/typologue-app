# CMake invokes this launcher with the generated Clang link command. Archive
# the listed project objects and libraries, leaving system linkage to Cargo.
set(index 0)
set(inputs)
while(index LESS CMAKE_ARGC)
  set(argument "${CMAKE_ARGV${index}}")
  math(EXPR index "${index} + 1")
  if(argument STREQUAL "-o")
    set(output "${CMAKE_ARGV${index}}")
    math(EXPR index "${index} + 1")
  elseif(argument MATCHES "\\.(a|o)$" AND EXISTS "${argument}")
    list(APPEND inputs "${argument}")
  endif()
endwhile()
if(NOT output OR NOT inputs)
  message(FATAL_ERROR "Could not resolve the mobile translation archive and its inputs")
endif()
get_filename_component(output "${output}" ABSOLUTE)
list(REMOVE_DUPLICATES inputs)

if(DARWIN_LIBTOOL)
  execute_process(COMMAND "${DARWIN_LIBTOOL}" -static -o "${output}.tmp" ${inputs}
    COMMAND_ERROR_IS_FATAL ANY)
  execute_process(COMMAND "${STRIPPER}" -S "${output}.tmp"
    COMMAND_ERROR_IS_FATAL ANY)
  file(RENAME "${output}.tmp" "${output}")
  return()
endif()

file(MAKE_DIRECTORY "${output}.merge")
file(WRITE "${output}.merge/merge.mri" "CREATE combined.a\n")
set(index 0)
foreach(input IN LISTS inputs)
  math(EXPR index "${index} + 1")
  get_filename_component(absolute_input "${input}" ABSOLUTE)
  get_filename_component(extension "${input}" LAST_EXT)
  set(member "${index}${extension}")
  file(CREATE_LINK "${absolute_input}" "${output}.merge/${member}" SYMBOLIC)
  if(extension STREQUAL ".a")
    file(APPEND "${output}.merge/merge.mri" "ADDLIB ${member}\n")
  else()
    file(APPEND "${output}.merge/merge.mri" "ADDMOD ${member}\n")
  endif()
endforeach()
file(APPEND "${output}.merge/merge.mri" "SAVE\nEND\n")
execute_process(COMMAND "${ARCHIVER}" -M
  WORKING_DIRECTORY "${output}.merge"
  INPUT_FILE "${output}.merge/merge.mri"
  COMMAND_ERROR_IS_FATAL ANY)
execute_process(COMMAND "${STRIPPER}" --strip-debug "${output}.merge/combined.a"
  COMMAND_ERROR_IS_FATAL ANY)
file(RENAME "${output}.merge/combined.a" "${output}")
file(REMOVE_RECURSE "${output}.merge")
