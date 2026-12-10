cmake_minimum_required(VERSION 3.24)
project(typologue_mobile_translation LANGUAGES C CXX)

if(NOT ANDROID AND NOT CMAKE_SYSTEM_NAME STREQUAL "iOS")
  message(FATAL_ERROR "Build the mobile translation archive with an Android or iOS toolchain")
endif()

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)
set(CMAKE_MACOSX_BUNDLE OFF)
set(BUILD_SHARED_LIBS OFF CACHE BOOL "Build static upstream libraries")
set(BUILD_CLI OFF CACHE BOOL "Skip CTranslate2 CLI programs")
set(CPUINFO_BUILD_TOOLS OFF CACHE BOOL "Skip CPU detection CLI programs")
set(WITH_MKL OFF CACHE BOOL "Disable the Intel MKL backend")
set(WITH_RUY ON CACHE BOOL "Use the portable Ruy CPU backend")
set(OPENMP_RUNTIME NONE CACHE STRING "Use the CTranslate2 thread pool")
set(CMAKE_DISABLE_FIND_PACKAGE_OpenMP ON)
set(SPM_ENABLE_SHARED OFF CACHE BOOL "Build SentencePiece statically")
set(SPM_ENABLE_TCMALLOC OFF CACHE BOOL "Use the platform allocator")
set(SPM_ENABLE_LITE OFF CACHE BOOL "Skip the standalone SentencePiece Lite library")

add_subdirectory("${CTRANSLATE2_SOURCE}" ctranslate2 EXCLUDE_FROM_ALL)
add_subdirectory("${SENTENCEPIECE_SOURCE}" sentencepiece EXCLUDE_FROM_ALL)

# The bundled fmt 8 formatter uses non-constexpr operations in two consteval
# format strings under newer Clang C++20 standard libraries.
target_compile_definitions(ctranslate2 PRIVATE FMT_CONSTEVAL=)
# The upstream Ruy configuration unsets PIC before creating the CT2 target.
set_property(TARGET ctranslate2 PROPERTY POSITION_INDEPENDENT_CODE ON)

# Apply mobile compatibility fixes to build-directory copies of the pinned
# sources and leave the upstream checkout untouched.
find_program(PATCH_EXECUTABLE patch REQUIRED)
function(patch_ctranslate2_source relative_source patch_file)
  set(source "${CTRANSLATE2_SOURCE}/${relative_source}")
  set(patch "${CMAKE_CURRENT_SOURCE_DIR}/${patch_file}")
  get_filename_component(source_name "${relative_source}" NAME)
  set(patched_source "${CMAKE_CURRENT_BINARY_DIR}/${source_name}")
  add_custom_command(OUTPUT "${patched_source}"
    COMMAND "${PATCH_EXECUTABLE}" -f -o "${patched_source}" -i "${patch}" "${source}"
    DEPENDS "${source}" "${patch}"
    VERBATIM)
  add_custom_target("patch_${source_name}" DEPENDS "${patched_source}")
  add_dependencies(ctranslate2 "patch_${source_name}")
  get_target_property(ctranslate2_sources ctranslate2 SOURCES)
  list(REMOVE_ITEM ctranslate2_sources "${relative_source}")
  set_property(TARGET ctranslate2 PROPERTY SOURCES ${ctranslate2_sources})
  target_sources(ctranslate2 PRIVATE "${patched_source}")
endfunction()
patch_ctranslate2_source(src/models/whisper.cc ctranslate2-whisper-libcxx.patch)

if(ANDROID)
  patch_ctranslate2_source(src/thread_pool.cc ctranslate2-thread-pool-android.patch)
  find_library(ANDROID_CXX_STATIC NAMES c++_static PATHS ${CMAKE_CXX_IMPLICIT_LINK_DIRECTORIES}
    NO_DEFAULT_PATH NO_CMAKE_FIND_ROOT_PATH REQUIRED)
  find_library(ANDROID_CXX_ABI NAMES c++abi PATHS ${CMAKE_CXX_IMPLICIT_LINK_DIRECTORIES}
    NO_DEFAULT_PATH NO_CMAKE_FIND_ROOT_PATH REQUIRED)
  set(cxx_runtime "${ANDROID_CXX_STATIC}" "${ANDROID_CXX_ABI}")
else()
  if(NOT CMAKE_LIBTOOL)
    message(FATAL_ERROR "Set CMAKE_LIBTOOL to Apple's libtool or llvm-libtool-darwin")
  endif()
  set(darwin_libtool_argument "-DDARWIN_LIBTOOL=${CMAKE_LIBTOOL}")
  # CT2 hardcodes a macOS deployment version in its build file. The explicit
  # Clang target supplied by the iOS build sets the correct platform and version.
  target_compile_options(ctranslate2 PRIVATE -Wno-overriding-option)
endif()

# CMake resolves both libraries' complete static dependency list for this link.
# The launcher combines their objects into the archive consumed by Rust.
add_executable(typologue_mobile_translation bridge.cc)
set(merge_script "${CMAKE_CURRENT_SOURCE_DIR}/merge_archive.cmake")
set_target_properties(typologue_mobile_translation PROPERTIES
  PREFIX "lib"
  SUFFIX ".a"
  POSITION_INDEPENDENT_CODE OFF
  LINK_DEPENDS "${merge_script}"
  CXX_LINKER_LAUNCHER "${CMAKE_COMMAND};-DARCHIVER=${CMAKE_AR};-DSTRIPPER=${CMAKE_STRIP};${darwin_libtool_argument};-P;${merge_script};--")
target_compile_options(typologue_mobile_translation PRIVATE -fPIC)
target_include_directories(typologue_mobile_translation PRIVATE "${SENTENCEPIECE_SOURCE}/src")
target_link_libraries(typologue_mobile_translation PRIVATE
  ctranslate2 sentencepiece-static absl::status utf8_validity ${cxx_runtime})

# A C-only link checks the provider's linkage from the Rust host and its access
# to the C++ runtime. Android loads its Rust engine as a shared object.
if(ANDROID)
  add_library(typologue_mobile_translation_link_check MODULE EXCLUDE_FROM_ALL link_check.c)
  target_link_options(typologue_mobile_translation_link_check PRIVATE "LINKER:--no-undefined")
  set(link_check_system_libs log dl m)
else()
  add_executable(typologue_mobile_translation_link_check EXCLUDE_FROM_ALL link_check.c)
endif()
add_dependencies(typologue_mobile_translation_link_check typologue_mobile_translation)
target_link_libraries(typologue_mobile_translation_link_check PRIVATE
  "$<TARGET_FILE:typologue_mobile_translation>" ${link_check_system_libs})
