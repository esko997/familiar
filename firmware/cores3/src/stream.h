#pragma once
#include <atomic>
#include <stddef.h>
#include <stdint.h>

// The UI publishes only completed microphone frames. The worker never
// modifies the recording, which is also our fallback if the link drops.
struct Capture {
  std::atomic<size_t> complete{0};
  std::atomic<bool> released{false};
  void start() {
    complete.store(0);
    released.store(false);
  }
  void finish(size_t bytes) {
    complete.store(bytes);
    released.store(true);
  }
};

namespace wire {
inline size_t frame(uint8_t *out, uint8_t opcode, const uint8_t *data,
                    size_t len, const uint8_t *mask) {
  if (len > 8192)
    return 0;
  out[0] = 0x80 | opcode;
  size_t i = 2;
  if (len < 126)
    out[1] = 0x80 | len;
  else {
    out[1] = 0xfe;
    out[2] = len >> 8;
    out[3] = len;
    i = 4;
  }
  for (size_t k = 0; k < 4; k++)
    out[i++] = mask[k];
  for (size_t k = 0; k < len; k++)
    out[i++] = data[k] ^ mask[k % 4];
  return i;
}
} // namespace wire
