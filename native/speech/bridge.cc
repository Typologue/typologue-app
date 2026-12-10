#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstddef>
#include <cstdint>

#ifdef TYPOLOGUE_ENABLE_ESPEAK
#include "espeak-ng/espeak_ng.h"
#endif
#include "sherpa-onnx/csrc/offline-tts.h"

namespace sherpa_onnx {
void SetVitsDeadline(std::chrono::steady_clock::time_point deadline);
}

namespace {

int32_t render(const char *model, const char *tokens, const char *lexicon,
               const char *espeak, const char *text, uint8_t *pcm,
               size_t capacity, size_t *bytes, uint32_t *sample_rate,
               uint32_t timeout_ms) noexcept {
  using Clock = std::chrono::steady_clock;
  const auto deadline = Clock::now() + std::chrono::milliseconds(timeout_ms);
  sherpa_onnx::SetVitsDeadline(deadline);
  *bytes = 0;
  *sample_rate = 0;
#ifdef TYPOLOGUE_ENABLE_ESPEAK
  // The native caller serializes speech requests. Release the global frontend
  // before a different staged or installed release can supply its own data.
  struct EspeakSession {
    bool active;
    ~EspeakSession() {
      if (active) espeak_ng_Terminate();
    }
  } session{espeak != nullptr};
#endif
  try {
    sherpa_onnx::OfflineTtsConfig config;
    config.model.vits.model = model;
    config.model.vits.tokens = tokens;
    if (espeak) {
      config.model.vits.data_dir = espeak;
    } else {
      config.model.vits.lexicon = lexicon;
    }
    config.model.provider = "cpu";
    config.model.num_threads = 2;
    if (!config.Validate()) return 1;

    sherpa_onnx::OfflineTts voice(config);
    if (Clock::now() >= deadline) return 2;
    size_t sample_count = 0;
    const auto audio = voice.Generate(text, 0, 1.0f,
        [&](const float *, int32_t count, float) {
          sample_count += static_cast<size_t>(count);
          return sample_count <= capacity / 2 && Clock::now() < deadline;
        });
    if (Clock::now() >= deadline) return 2;
    if (audio.sample_rate < 8000 || audio.sample_rate > 48000 ||
        audio.samples.empty() || audio.samples.size() > capacity / 2) return 1;

    size_t written = 0;
    for (const float value : audio.samples) {
      if (!std::isfinite(value)) return 1;
      const auto signed_sample = static_cast<int16_t>(
          std::round(std::clamp(value, -1.0f, 1.0f) * 32767.0f));
      const auto sample = static_cast<uint16_t>(signed_sample);
      pcm[written++] = static_cast<uint8_t>(sample);
      pcm[written++] = static_cast<uint8_t>(sample >> 8);
    }
    *sample_rate = static_cast<uint32_t>(audio.sample_rate);
    *bytes = written;
    return 0;
  } catch (...) {
    return Clock::now() >= deadline ? 2 : 1;
  }
}

}  // namespace

extern "C" int32_t typologue_render_neural_speech(
    const char *model, const char *tokens, const char *lexicon, const char *text,
    uint8_t *pcm, size_t capacity, size_t *bytes, uint32_t *sample_rate,
    uint32_t timeout_ms) noexcept {
  return render(model, tokens, lexicon, nullptr, text, pcm, capacity, bytes,
                sample_rate, timeout_ms);
}

#ifdef TYPOLOGUE_ENABLE_ESPEAK
extern "C" int32_t typologue_render_neural_speech_espeak(
    const char *model, const char *tokens, const char *data, const char *text,
    uint8_t *pcm, size_t capacity, size_t *bytes, uint32_t *sample_rate,
    uint32_t timeout_ms) noexcept {
  return render(model, tokens, nullptr, data, text, pcm, capacity, bytes,
                sample_rate, timeout_ms);
}
#endif
