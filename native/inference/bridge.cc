#include "bridge.h"

#include "llama.h"

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <memory>
#include <mutex>
#include <string_view>
#include <vector>

// The iOS app links this archive as part of a Rust static library in Xcode.
#if defined(__APPLE__)
__asm__(".linker_option \"-lc++\"");
#endif

namespace {

constexpr int32_t success = 0;
constexpr int32_t failure = 1;
constexpr int32_t interrupted = 2;
constexpr int32_t context_tokens = 1024;
constexpr int32_t prediction_tokens = 128;
constexpr int32_t batch_tokens = 128;
constexpr size_t max_prompt_bytes = 65536;
constexpr size_t max_grammar_bytes = 16384;
constexpr size_t max_output_bytes = 16384;

using ModelPtr = std::unique_ptr<llama_model, decltype(&llama_model_free)>;
using ContextPtr = std::unique_ptr<llama_context, decltype(&llama_free)>;
using BatchPtr = std::unique_ptr<llama_batch_ext, decltype(&llama_batch_ext_free)>;
using SamplerPtr = std::unique_ptr<llama_sampler, decltype(&llama_sampler_free)>;

struct LoadedModel {
    ModelPtr model;
    int32_t threads;
    std::timed_mutex mutex;
};

struct Cancellation {
    typologue_gguf_abort_callback callback;
    void *user_data;
    std::atomic<bool> stopped{false};

    bool poll() {
        if (stopped.load(std::memory_order_relaxed)) {
            return true;
        }
        if (callback && callback(user_data)) {
            stopped.store(true, std::memory_order_relaxed);
            return true;
        }
        return false;
    }

    static bool abort_decode(void *data) {
        return static_cast<Cancellation *>(data)->poll();
    }

    static bool continue_loading(float, void *data) {
        return !abort_decode(data);
    }
};

void log_diagnostic(ggml_log_level level, const char *, void *) {
    // Keep runtime diagnostics separate from model input and output.
    if (level == GGML_LOG_LEVEL_WARN) {
        std::fputs("llama.cpp warning during local inference\n", stderr);
    } else if (level == GGML_LOG_LEVEL_ERROR) {
        std::fputs("llama.cpp error during local inference\n", stderr);
    }
}

bool valid_utf8(std::string_view text) {
    uint32_t scalar = 0;
    uint32_t minimum = 0;
    int remaining = 0;
    for (unsigned char byte : text) {
        if (remaining != 0) {
            if ((byte & 0xc0) != 0x80) {
                return false;
            }
            scalar = (scalar << 6) | (byte & 0x3f);
            if (--remaining == 0 &&
                (scalar < minimum || scalar > 0x10ffff || (scalar >= 0xd800 && scalar <= 0xdfff))) {
                return false;
            }
        } else if (byte < 0x80) {
            if (byte == 0) {
                return false;
            }
        } else if (byte < 0xc2 || byte > 0xf4) {
            return false;
        } else if (byte < 0xe0) {
            scalar = byte & 0x1f;
            minimum = 0x80;
            remaining = 1;
        } else if (byte < 0xf0) {
            scalar = byte & 0x0f;
            minimum = 0x800;
            remaining = 2;
        } else {
            scalar = byte & 0x07;
            minimum = 0x10000;
            remaining = 3;
        }
    }
    return remaining == 0;
}

std::string_view bounded_text(const char *text, size_t limit) {
    size_t length = 0;
    while (length <= limit && text[length] != '\0') {
        ++length;
    }
    if (length > limit) {
        return {};
    }
    const std::string_view result{text, length};
    return valid_utf8(result) ? result : std::string_view{};
}

int32_t decode(llama_context *context, llama_batch_ext *batch, const llama_token *tokens,
               int32_t count, llama_pos position, bool last, Cancellation &cancel) {
    if (cancel.poll()) {
        return interrupted;
    }
    llama_batch_ext_clear(batch);
    for (int32_t index = 0; index < count; ++index, ++position) {
        const int32_t entry = llama_batch_ext_add_token(batch, 0, tokens[index]);
        if (entry < 0 || !llama_batch_ext_set_pos(batch, entry, &position) ||
            !llama_batch_ext_set_output_logits(batch, entry, last && index == count - 1)) {
            return failure;
        }
    }
    const int32_t status = llama_process(context, LLAMA_PROCESS_TYPE_DECODE, batch);
    if (status == 2 || cancel.poll()) {
        return interrupted;
    }
    return status == 0 ? success : failure;
}

bool grammar_allows(llama_sampler *grammar, llama_token token) {
    llama_token_data candidate{token, 0.0f, 0.0f};
    llama_token_data_array choices{&candidate, 1, -1, false};
    llama_sampler_apply(grammar, &choices);
    return std::isfinite(candidate.logit);
}

llama_token sample(llama_context *context, llama_sampler *grammar,
                   std::vector<llama_token_data> &candidates, int32_t vocabulary_size) {
    const float *logits = llama_get_logits_ith(context, -1);
    if (!logits) {
        return LLAMA_TOKEN_NULL;
    }
    llama_token best = LLAMA_TOKEN_NULL;
    for (llama_token token = 0; token < vocabulary_size; ++token) {
        if (std::isfinite(logits[token]) && (best == LLAMA_TOKEN_NULL || logits[token] > logits[best])) {
            best = token;
        }
    }
    if (!grammar || best == LLAMA_TOKEN_NULL) {
        return best;
    }
    // Most tokens of a supported model already conform. Only filter the
    // entire vocabulary when the greedy choice violates the grammar.
    if (grammar_allows(grammar, best)) {
        llama_sampler_accept(grammar, best);
        return best;
    }
    for (llama_token token = 0; token < vocabulary_size; ++token) {
        candidates[token] = {token, logits[token], 0.0f};
    }
    llama_token_data_array choices{candidates.data(), candidates.size(), -1, false};
    llama_sampler_apply(grammar, &choices);
    best = LLAMA_TOKEN_NULL;
    float best_logit = 0.0f;
    for (size_t index = 0; index < choices.size; ++index) {
        const auto &choice = choices.data[index];
        if (std::isfinite(choice.logit) && (best == LLAMA_TOKEN_NULL || choice.logit > best_logit)) {
            best = choice.id;
            best_logit = choice.logit;
        }
    }
    if (best != LLAMA_TOKEN_NULL) {
        llama_sampler_accept(grammar, best);
    }
    return best;
}

bool grammar_complete(llama_sampler *grammar, const llama_vocab *vocab) {
    llama_token end = llama_vocab_eos(vocab);
    if (end == LLAMA_TOKEN_NULL || !llama_vocab_is_eog(vocab, end)) {
        end = llama_vocab_eot(vocab);
        if (end == LLAMA_TOKEN_NULL || !llama_vocab_is_eog(vocab, end)) {
            return false;
        }
    }
    return grammar_allows(grammar, end);
}

int32_t generate(LoadedModel &loaded, std::string_view prompt, const char *grammar_text,
                 char *output, size_t capacity, size_t &written, Cancellation &cancel) {
    std::unique_lock<std::timed_mutex> lock(loaded.mutex, std::defer_lock);
    while (!lock.try_lock_for(std::chrono::milliseconds(10))) {
        if (cancel.poll()) {
            return interrupted;
        }
    }
    if (cancel.poll()) {
        return interrupted;
    }
    const llama_vocab *vocab = llama_model_get_vocab(loaded.model.get());
    const int32_t vocabulary_size = llama_vocab_n_tokens(vocab);
    std::array<llama_token, context_tokens - prediction_tokens> prompt_tokens;
    const int32_t prompt_count = llama_tokenize(vocab, prompt.data(), static_cast<int32_t>(prompt.size()),
                                               prompt_tokens.data(), prompt_tokens.size(), true, true);
    if (prompt_count <= 0 || vocabulary_size <= 0) {
        return failure;
    }

    SamplerPtr grammar(nullptr, llama_sampler_free);
    std::vector<llama_token_data> candidates;
    if (grammar_text) {
        grammar.reset(llama_sampler_init_grammar(vocab, grammar_text, "root"));
        if (!grammar) {
            return failure;
        }
        candidates.resize(vocabulary_size);
    }
    auto params = llama_context_default_params();
    params.n_ctx = context_tokens;
    params.n_batch = batch_tokens;
    params.n_ubatch = batch_tokens;
    params.n_threads = loaded.threads;
    params.n_threads_batch = loaded.threads;
    params.offload_kqv = false;
    params.op_offload = false;
    params.no_perf = true;
    params.abort_callback = Cancellation::abort_decode;
    params.abort_callback_data = &cancel;
    ContextPtr context(llama_init_from_model(loaded.model.get(), params), llama_free);
    if (!context) {
        return failure;
    }
    BatchPtr batch(llama_batch_ext_init(context.get()), llama_batch_ext_free);
    if (!batch) {
        return failure;
    }

    for (int32_t position = 0; position < prompt_count; position += batch_tokens) {
        const int32_t count = std::min(batch_tokens, prompt_count - position);
        const int32_t status = decode(context.get(), batch.get(), prompt_tokens.data() + position,
                                      count, position, position + count == prompt_count, cancel);
        if (status != success) {
            return status;
        }
    }

    std::array<char, max_output_bytes> text;
    const size_t limit = std::min(capacity, text.size());
    size_t size = 0;
    for (int32_t prediction = 0; prediction < prediction_tokens; ++prediction) {
        if (cancel.poll()) {
            return interrupted;
        }
        const llama_token token = sample(context.get(), grammar.get(), candidates, vocabulary_size);
        if (token == LLAMA_TOKEN_NULL) {
            return failure;
        }
        if (llama_vocab_is_eog(vocab, token)) {
            break;
        }
        const int32_t bytes = llama_token_to_piece(vocab, token, text.data() + size,
                                                  static_cast<int32_t>(limit - size), 0, false);
        if (bytes < 0) {
            return failure;
        }
        size += static_cast<size_t>(bytes);
        if (prediction + 1 == prediction_tokens) {
            if (grammar && !grammar_complete(grammar.get(), vocab)) {
                return failure;
            }
            break;
        }
        const int32_t status = decode(context.get(), batch.get(), &token, 1, prompt_count + prediction,
                                      true, cancel);
        if (status != success) {
            return status;
        }
    }
    if (cancel.poll()) {
        return interrupted;
    }
    if (size == 0 || !valid_utf8(std::string_view{text.data(), size})) {
        return failure;
    }
    std::memcpy(output, text.data(), size);
    written = size;
    return success;
}

}  // namespace

extern "C" const char *typologue_gguf_version(void) {
    return "typologue-gguf-1/llama.cpp-1579b02545274244eb159d204218d8dfab37baf0/cpu-greedy-1024-128";
}

extern "C" void *typologue_gguf_load(const char *model_path, int32_t threads,
                                     typologue_gguf_abort_callback should_abort, void *user_data) {
    try {
        Cancellation cancel{should_abort, user_data};
        if (!model_path || !*model_path || threads < 1 || threads > 8 || cancel.poll()) {
            return nullptr;
        }
        static std::once_flag backend;
        std::call_once(backend, [] {
            llama_log_set(log_diagnostic, nullptr);
            llama_backend_init();
        });
        auto params = llama_model_default_params();
        params.n_gpu_layers = 0;
        params.progress_callback = Cancellation::continue_loading;
        params.progress_callback_user_data = &cancel;
        ModelPtr model(llama_model_load_from_file(model_path, params), llama_model_free);
        if (!model || cancel.poll() || !llama_model_has_decoder(model.get()) ||
            llama_model_has_encoder(model.get())) {
            return nullptr;
        }
        return new LoadedModel{std::move(model), threads, {}};
    } catch (...) {
        return nullptr;
    }
}

extern "C" void typologue_gguf_free(void *model) {
    delete static_cast<LoadedModel *>(model);
}

extern "C" int32_t typologue_gguf_generate(void *model, const char *prompt, const char *grammar,
                                            char *output, size_t output_capacity, size_t *output_size,
                                            typologue_gguf_abort_callback should_abort, void *user_data) {
    if (!output_size) {
        return failure;
    }
    *output_size = 0;
    if (!model || !prompt || !output || output_capacity == 0) {
        return failure;
    }
    Cancellation cancel{should_abort, user_data};
    try {
        const auto prompt_text = bounded_text(prompt, max_prompt_bytes);
        if (prompt_text.empty() || (grammar && bounded_text(grammar, max_grammar_bytes).empty())) {
            return failure;
        }
        const int32_t status = generate(*static_cast<LoadedModel *>(model), prompt_text, grammar,
                                        output, output_capacity, *output_size, cancel);
        return status == failure && cancel.poll() ? interrupted : status;
    } catch (...) {
        return cancel.stopped.load(std::memory_order_relaxed) ? interrupted : failure;
    }
}
