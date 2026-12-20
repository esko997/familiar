#pragma once
#include <stddef.h>
#include <stdint.h>
#include <string.h>

namespace audio {
constexpr uint32_t sampleRate = 16000;
constexpr size_t header = 44;
constexpr size_t frame = 640; // 40 ms
constexpr uint32_t holdSeconds = 60;
constexpr size_t limit = holdSeconds * sampleRate;
constexpr size_t capacity = 2 * 1024 * 1024;
static_assert(limit % frame == 0, "record whole mic frames");
static_assert(header + limit * sizeof(int16_t) <= capacity, "WAV must fit");

inline bool atLimit(size_t samples, uint32_t elapsedMs) {
  return samples >= limit || elapsedMs >= holdSeconds * 1000;
}

inline void put(uint8_t *p, uint32_t value) {
  for (unsigned i = 0; i < 4; ++i)
    p[i] = value >> (8 * i);
}
inline uint32_t get(const uint8_t *p) {
  return p[0] | (uint32_t(p[1]) << 8) | (uint32_t(p[2]) << 16) |
         (uint32_t(p[3]) << 24);
}
inline size_t wrap(uint8_t *p, size_t samples) {
  if (!samples || samples > limit)
    return 0;
  memcpy(p, "RIFF....WAVEfmt ....\x01\0\x01\0........\x02\0\x10\0data....",
         header);
  put(p + 4, 36 + samples * 2);
  put(p + 16, 16);
  put(p + 24, sampleRate);
  put(p + 28, sampleRate * 2);
  put(p + 40, samples * 2);
  return header + samples * 2;
}

struct Clip {
  int16_t *pcm = nullptr;
  size_t count = 0;
  uint32_t rate = 0;
};
// Walk padded RIFF chunks. Streaming encoders can use UINT32_MAX for the
// length of the final data chunk. The transport supplies the actual bound.
inline bool parse(uint8_t *p, size_t n, Clip &out) {
  if (n < 44 || memcmp(p, "RIFF", 4) || memcmp(p + 8, "WAVE", 4))
    return false;
  uint32_t rate = 0;
  for (size_t pos = 12; pos + 8 <= n;) {
    uint8_t *tag = p + pos;
    size_t size = get(tag + 4);
    pos += 8;
    if (!memcmp(tag, "data", 4)) {
      if (size == UINT32_MAX)
        size = n - pos;
      if (!rate || !size || (size & 1) || size > n - pos)
        return false;
      out.pcm = reinterpret_cast<int16_t *>(p + pos);
      out.count = size / 2;
      out.rate = rate;
      return true;
    }
    if (size > n - pos)
      return false;
    if (!memcmp(tag, "fmt ", 4)) {
      if (size < 16 || get(p + pos) != 0x00010001 ||
          get(p + pos + 12) != 0x00100002)
        return false;
      rate = get(p + pos + 4);
      if (rate < 8000 || rate > 48000)
        return false;
    }
    pos += size + (size & 1);
  }
  return false;
}

inline int level(const int16_t *pcm, size_t count) {
  int peak = 0;
  for (size_t i = 0; i < count; ++i) {
    int v = pcm[i];
    if (v < 0)
      v = -v;
    if (v > peak)
      peak = v;
  }
  return peak;
}
} // namespace audio
