#pragma once
#include <atomic>
#include <stddef.h>
#include <stdint.h>

// The UI publishes only completed microphone frames. The worker never
// modifies the recording, which is also our fallback if the link drops.
struct Capture {
  std::atomic<size_t> complete{0};
  std::atomic<uint32_t> releaseMs{0}, finalMs{0}, firstMs{0};
  std::atomic<bool> released{false};
  void start(size_t readyBytes = 0) {
    complete.store(readyBytes);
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

// Four queued clips, two speaker slots and one producer. xQueueSend
// blocks before the producer can lap a clip that the speaker still owns.
// A pending batch is under 64 KiB plus at most one 8 KiB frame.
struct PlaybackSlots {
  static constexpr size_t size = 65536 + 8192, count = 8;
  size_t index = 0;
  size_t offset() const { return index * size; }
  void advance() { index = (index + 1) % count; }
};
struct PlaybackBuffer {
  size_t used = 0, pending = 0, remaining = 0, target = 8192;
  uint32_t rate = 0;

  bool begin(uint32_t hz, size_t n, size_t capacity) {
    if (remaining || !n || (n & 1) || hz < 8000 || hz > 48000 ||
        used > capacity || n > capacity - used)
      return false;
    remaining = n;
    rate = hz;
    return true;
  }
  bool append(size_t n) {
    if (!n || n > remaining || (n & 1) || n > 8192)
      return false;
    remaining -= n;
    pending += n;
    used += n;
    return true;
  }
  size_t take() {
    if (remaining && pending < target)
      return 0;
    size_t n = pending;
    pending = 0;
    if (used > 8192 && target < 65536)
      target *= 2;
    return n;
  }
};
