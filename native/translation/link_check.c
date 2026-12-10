#include "bridge.h"

const char* typologue_check_translation_link(void) {
  size_t output_len;
  typologue_translate_sentence(NULL, NULL, 0, NULL, 0, &output_len, 0);
  return typologue_translation_version();
}

#if defined(__APPLE__)
int main(void) {
  return typologue_check_translation_link() == NULL;
}
#endif
