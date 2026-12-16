#pragma once
#include <stddef.h>
#include <stdint.h>
#include <string.h>

namespace ota {
constexpr size_t headerSize = 128;
enum class Page : uint8_t {
  Closed,
  Idle,
  Checking,
  Available,
  Downloading,
  Writing,
  Restarting
};

// The signed prefix contains a board/format tag, a version, a length and
// the SHA-256 of the entire image. All numeric fields are big endian.
inline uint32_t number(const uint8_t *data) {
  return uint32_t(data[0]) << 24 | uint32_t(data[1]) << 16 |
         uint32_t(data[2]) << 8 | data[3];
}
inline bool wellFormed(const uint8_t *data, size_t len, size_t capacity) {
  if (len != headerSize || memcmp(data, "FAM3OTA1", 8) != 0 || data[8] ||
      !number(data + 8) || number(data + 12) > capacity ||
      number(data + 12) < 256 || data[48] < 8 || data[48] > 72)
    return false;
  for (size_t i = 49 + data[48]; i < len; ++i)
    if (data[i])
      return false;
  return true;
}

bool enabled();
const char *inspect(const uint8_t *data, size_t len, char (&version)[24]);
bool matches(const uint8_t *image, size_t size);
bool install(const uint8_t *image, size_t size);
void startup();
void confirm(bool healthy);
bool pending();
const char *slot();
} // namespace ota
