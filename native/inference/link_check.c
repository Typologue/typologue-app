#include "bridge.h"

int main(int argc, char **argv) {
  if (argc != 2) {
    return typologue_gguf_version() == NULL;
  }
  void *model = typologue_gguf_load(argv[1], 2, NULL, NULL);
  if (model == NULL) {
    return 1;
  }
  char output[64];
  size_t output_size;
  const int32_t status = typologue_gguf_generate(model, "Say yes.", "root ::= \"yes\"",
                                                 output, sizeof(output), &output_size, NULL, NULL);
  typologue_gguf_free(model);
  return status != 0 || output_size != 3 || output[0] != 'y' || output[1] != 'e' || output[2] != 's';
}
