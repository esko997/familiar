#pragma once
#include "audio.h"

namespace spoken {
// Four-byte JSON length, padded JSON, then an optional aligned WAV.
// Check bounds before doing pointer arithmetic or parsing in place.
inline size_t offset(const uint8_t *data, size_t count) {
  if (count < 4)
    return 0;
  size_t length = audio::get(data);
  if (!length || length > 4092 || length % 4 || length > count - 4)
    return 0;
  return 4 + length;
}
inline bool validCut(const char *text, size_t total, size_t cut) {
  if (total > 450 || cut > total)
    return false;
  if (cut == total)
    return true;
  return cut && (text[cut] == ' ' || text[cut] == '\n' || text[cut] == '\r' ||
                 text[cut] == '\t');
}
// After a short opening, prefer the next sentence even when it is a
// small fraction of the remaining answer. A comma is a useful pause
// if that sentence would take too long to synthesize.
inline size_t nextClip(const char *s, size_t n) {
  if (n <= 112)
    return n;
  size_t clause = 0;
  for (size_t i = 38; i + 22 < n && i < 178; ++i) {
    if (s[i + 1] != ' ' && s[i + 1] != '\n')
      continue;
    if (s[i] == ',' && i >= 58 && i < 115)
      clause = i + 1;
    if (s[i] != '.' && s[i] != '!' && s[i] != '?')
      continue;
    if (s[i] == '.' && (s[i - 2] == '.' || s[i - 2] == ' ' || s[i - 3] == ' ' ||
                        s[i - 4] == ' '))
      continue;
    return i >= 120 && clause ? clause : i + 1;
  }
  return clause ? clause : n;
}
} // namespace spoken
