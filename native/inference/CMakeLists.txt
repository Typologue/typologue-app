cmake_minimum_required(VERSION 3.24)
project(typologue_gguf LANGUAGES C CXX)

set(CMAKE_POSITION_INDEPENDENT_CODE ON)
set(CMAKE_MACOSX_BUNDLE OFF)
set(BUILD_SHARED_LIBS OFF)
set(LLAMA_BUILD_COMMON OFF)
set(LLAMA_BUILD_TESTS OFF)
set(LLAMA_BUILD_TOOLS OFF)
set(LLAMA_BUILD_EXAMPLES OFF)
set(LLAMA_BUILD_SERVER OFF)
set(LLAMA_BUILD_APP OFF)
set(LLAMA_OPENSSL OFF)
set(GGML_NATIVE OFF CACHE BOOL "Build for the baseline CPU" FORCE)
set(GGML_OPENMP OFF)
set(GGML_CCACHE OFF)
set(GGML_ACCELERATE OFF)
set(GGML_METAL OFF)
set(GGML_BLAS OFF)
# Keep the Android x86_64 emulator compatible with hosts without AVX or SSE4.2.
set(GGML_SSE42 OFF)
set(GGML_AVX OFF)
set(GGML_AVX2 OFF)
set(GGML_BMI2 OFF)
set(GGML_FMA OFF)
set(GGML_F16C OFF)
if(ANDROID AND ANDROID_ABI STREQUAL "arm64-v8a")
  set(GGML_CPU_ARM_ARCH armv8-a CACHE STRING "Use the Android ARM64 baseline" FORCE)
endif()

add_subdirectory("${LLAMA_CPP_SOURCE}" llama EXCLUDE_FROM_ALL)

if(ANDROID)
  find_library(NDK_CXX_STATIC NAMES c++_static PATHS ${CMAKE_CXX_IMPLICIT_LINK_DIRECTORIES}
    NO_DEFAULT_PATH NO_CMAKE_FIND_ROOT_PATH REQUIRED)
  find_library(NDK_CXX_ABI NAMES c++abi PATHS ${CMAKE_CXX_IMPLICIT_LINK_DIRECTORIES}
    NO_DEFAULT_PATH NO_CMAKE_FIND_ROOT_PATH REQUIRED)
  set(cxx_runtime "${NDK_CXX_STATIC}" "${NDK_CXX_ABI}")
elseif(APPLE)
  if(NOT CMAKE_LIBTOOL)
    message(FATAL_ERROR "Set CMAKE_LIBTOOL to Apple's libtool or llvm-libtool-darwin")
  endif()
  set(darwin_libtool_argument "-DDARWIN_LIBTOOL=${CMAKE_LIBTOOL}")
endif()

# Use CMake's resolved dependency list to assemble an archive while retaining
# individual object members and their exception and unwind metadata.
add_executable(typologue_gguf bridge.cc)
set(merge_script "${CMAKE_CURRENT_SOURCE_DIR}/../translation/merge_archive.cmake")
set_target_properties(typologue_gguf PROPERTIES
  PREFIX "lib"
  SUFFIX ".a"
  POSITION_INDEPENDENT_CODE OFF
  LINK_DEPENDS "${merge_script}"
  CXX_LINKER_LAUNCHER "${CMAKE_COMMAND};-DARCHIVER=${CMAKE_AR};-DSTRIPPER=${CMAKE_STRIP};${darwin_libtool_argument};-P;${merge_script};--")
target_compile_features(typologue_gguf PRIVATE cxx_std_17)
target_compile_options(typologue_gguf PRIVATE -fPIC)
target_link_libraries(typologue_gguf PRIVATE llama ${cxx_runtime})

if(ANDROID)
  add_library(typologue_gguf_link_check MODULE EXCLUDE_FROM_ALL link_check.c)
  target_link_options(typologue_gguf_link_check PRIVATE
    "LINKER:--no-undefined" "LINKER:-z,max-page-size=16384")
  set(link_check_system_libs dl m)
else()
  add_executable(typologue_gguf_link_check EXCLUDE_FROM_ALL link_check.c)
  if(NOT APPLE)
    set(link_check_system_libs stdc++ dl m)
  endif()
endif()
add_dependencies(typologue_gguf_link_check typologue_gguf)
target_link_libraries(typologue_gguf_link_check PRIVATE "$<TARGET_FILE:typologue_gguf>" ${link_check_system_libs})
