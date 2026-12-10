#ifndef TYPOLOGUE_GGUF_BRIDGE_H
#define TYPOLOGUE_GGUF_BRIDGE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef bool (*typologue_gguf_abort_callback)(void *user_data);

const char *typologue_gguf_version(void);
// The optional callback and its user data are borrowed only for the call.
void *typologue_gguf_load(const char *model_path, int32_t threads,
                         typologue_gguf_abort_callback should_abort, void *user_data);
void typologue_gguf_free(void *model);

// Returns 0 on success, 1 on failure, or 2 on interruption. Successful output
// is length-delimited UTF-8. On failure or interruption *output_size is zero
// and the output buffer is untouched. An optional GBNF grammar uses "root".
// The handle must remain alive until all calls using it have returned.
int32_t typologue_gguf_generate(void *model, const char *prompt, const char *grammar,
                                char *output, size_t output_capacity, size_t *output_size,
                                typologue_gguf_abort_callback should_abort, void *user_data);

#ifdef __cplusplus
}
#endif

#endif
