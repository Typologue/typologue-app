#include "bridge.h"

#include <chrono>
#include <cstring>
#include <filesystem>
#include <mutex>
#include <string>
#include <utility>
#include <vector>

#include "ctranslate2/translator.h"
#include "sentencepiece_processor.h"
#include "utf8_range.h"

#if defined(__APPLE__)
// Xcode links the app's Rust static library after Cargo has finished.
__asm__(".linker_option \"-lc++\"");
__asm__(".linker_option \"-framework\", \"CoreFoundation\"");
#endif

namespace {
using Clock = std::chrono::steady_clock;

constexpr size_t kMaxInputBytes = 768;
constexpr size_t kMaxTokens = 512;
constexpr size_t kMaxOutputBytes = 8192;

// Bound peak memory to one model even when different language pairs are requested.
std::timed_mutex inference_mutex;
}  // namespace

const char* typologue_translation_version(void) {
  return "CTranslate2 4.9.2 / SentencePiece 0.2.3 / Typologue Mobile CPU int8 greedy v2";
}

int32_t typologue_translate_sentence(const char* model_dir,
                                     const uint8_t* input,
                                     size_t input_len,
                                     uint8_t* output,
                                     size_t output_capacity,
                                     size_t* output_len,
                                     uint32_t timeout_ms) {
  if (output_len == nullptr) {
    return TYPOLOGUE_TRANSLATION_FAILED;
  }
  *output_len = 0;
  if (model_dir == nullptr || *model_dir == '\0' || input == nullptr ||
      input_len == 0 || output == nullptr) {
    return TYPOLOGUE_TRANSLATION_FAILED;
  }
  if (input_len > kMaxInputBytes) {
    return TYPOLOGUE_TRANSLATION_TOO_LARGE;
  }
  const char* input_bytes = reinterpret_cast<const char*>(input);
  if (!utf8_range_IsValid(input_bytes, input_len)) {
    return TYPOLOGUE_TRANSLATION_FAILED;
  }

  const auto deadline = Clock::now() + std::chrono::milliseconds(timeout_ms);
  const auto expired = [deadline] { return Clock::now() >= deadline; };

  try {
    std::unique_lock<std::timed_mutex> guard(inference_mutex, std::defer_lock);
    if (expired() || !guard.try_lock_until(deadline) || expired()) {
      return TYPOLOGUE_TRANSLATION_TIMED_OUT;
    }

    const std::filesystem::path directory(model_dir);
    sentencepiece::SentencePieceProcessor source;
    if (!source.Load((directory / "source.spm").string()).ok()) {
      return TYPOLOGUE_TRANSLATION_FAILED;
    }
    std::vector<std::string> tokens;
    const std::string text(input_bytes, input_len);
    if (!source.Encode(text, &tokens).ok() || tokens.empty()) {
      return TYPOLOGUE_TRANSLATION_FAILED;
    }
    if (tokens.size() > kMaxTokens) {
      return TYPOLOGUE_TRANSLATION_TOO_LARGE;
    }

    sentencepiece::SentencePieceProcessor target;
    if (!target.Load((directory / "target.spm").string()).ok()) {
      return TYPOLOGUE_TRANSLATION_FAILED;
    }
    if (expired()) {
      return TYPOLOGUE_TRANSLATION_TIMED_OUT;
    }

    ctranslate2::ReplicaPoolConfig pool;
    pool.num_threads_per_replica = 2;
    ctranslate2::Translator translator(model_dir, ctranslate2::Device::CPU,
                                       ctranslate2::ComputeType::INT8, {0}, false, pool);
    if (expired()) {
      return TYPOLOGUE_TRANSLATION_TIMED_OUT;
    }

    const auto& model = *translator.get_first_replica().model();
    if (const auto tag = model.config.find("typologue_source_tag"); tag != model.config.end()) {
      const auto& sequence_model =
          dynamic_cast<const ctranslate2::models::SequenceToSequenceModel&>(model);
      auto prefix = tag->get<std::string>();
      if (!sequence_model.get_source_vocabulary().contains(prefix)) {
        return TYPOLOGUE_TRANSLATION_FAILED;
      }
      tokens.insert(tokens.begin(), std::move(prefix));
      if (tokens.size() > kMaxTokens) {
        return TYPOLOGUE_TRANSLATION_TOO_LARGE;
      }
    }

    ctranslate2::TranslationOptions options;
    options.beam_size = 1;
    options.max_input_length = 0;
    options.max_decoding_length = kMaxTokens;
    options.callback = [expired](const ctranslate2::GenerationStepResult&) {
      return expired();
    };
    const auto results = translator.translate_batch({std::move(tokens)}, options);
    if (expired()) {
      return TYPOLOGUE_TRANSLATION_TIMED_OUT;
    }
    const auto& pieces = results.at(0).output();
    if (pieces.size() >= kMaxTokens) {
      return TYPOLOGUE_TRANSLATION_TOO_LARGE;
    }

    std::string translated;
    if (pieces.empty() || !target.Decode(pieces, &translated).ok() || translated.empty()) {
      return TYPOLOGUE_TRANSLATION_FAILED;
    }
    if (expired()) {
      return TYPOLOGUE_TRANSLATION_TIMED_OUT;
    }
    if (translated.size() > kMaxOutputBytes || translated.size() > output_capacity) {
      return TYPOLOGUE_TRANSLATION_TOO_LARGE;
    }
    if (!utf8_range_IsValid(translated.data(), translated.size())) {
      return TYPOLOGUE_TRANSLATION_FAILED;
    }
    std::memcpy(output, translated.data(), translated.size());
    *output_len = translated.size();
    return TYPOLOGUE_TRANSLATION_OK;
  } catch (...) {
    return expired() ? TYPOLOGUE_TRANSLATION_TIMED_OUT : TYPOLOGUE_TRANSLATION_FAILED;
  }
}
