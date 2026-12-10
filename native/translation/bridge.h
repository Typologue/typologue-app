#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

const char* typologue_translation_version(void);

// Input and output are UTF-8 byte spans. The caller owns both buffers.
// On failure, output_len is set to zero when provided.
enum TypologueTranslationStatus {
  TYPOLOGUE_TRANSLATION_OK = 0,
  TYPOLOGUE_TRANSLATION_FAILED = 1,
  TYPOLOGUE_TRANSLATION_TIMED_OUT = 2,
  TYPOLOGUE_TRANSLATION_TOO_LARGE = 3,
};

int32_t typologue_translate_sentence(const char* model_dir,
                                     const uint8_t* input,
                                     size_t input_len,
                                     uint8_t* output,
                                     size_t output_capacity,
                                     size_t* output_len,
                                     uint32_t timeout_ms);

#ifdef __cplusplus
}
#endif
