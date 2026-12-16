#pragma once
#include <stddef.h>
#include <stdint.h>

struct Profile {
  const char *name, *voice, *id, *preview;
};
constexpr Profile profiles[] = {
    {"Orbit", "Heart", "af_heart", "Orbit here. All systems cozy."},
    {"Moss", "Emma", "bf_emma", "I'm Moss. Let's take the quiet path."},
    {"Ember", "Puck", "am_puck", "I'm Ember! What shall we invent today?"},
    {"Vesper", "Fable", "bm_fable", "Vesper here. The stars are out."},
    {"Pip", "Fenrir", "am_fenrir",
     "Pip the goblin, at your service! Got any snacks?"},
};
constexpr size_t profileCount = sizeof profiles / sizeof profiles[0];

struct Choice {
  uint8_t index = 0;
  uint8_t volume = 5;
  bool quick = false;
  uint16_t packed() const {
    return (uint16_t(volume) << 8) | index | (quick ? 0x8000 : 0);
  }
  static Choice unpack(uint16_t n) {
    Choice c;
    bool quick = n & 0x8000;
    n &= 0x7fff;
    if ((n & 255) < profileCount && (n >> 8) <= 10) {
      c.quick = quick;
      c.index = n & 255;
      c.volume = n >> 8;
    }
    return c;
  }
  void step(int delta) {
    index = (index + int(profileCount) + delta) % profileCount;
  }
  uint8_t gain() const { return volume ? 4 + 20 * volume : 0; }
};

// The gesture recognizer consumes releases only. Recording starts on a
// separate physical hold and clears any pending tap.
class DoubleTap {
  bool armed = false;
  uint32_t last = 0;

public:
  bool pending() const { return armed; }
  void clear() { armed = false; }
  bool waiting(uint32_t now) const { return armed && now - last <= 380; }
  bool release(uint32_t now) {
    const bool twice = waiting(now);
    armed = !twice;
    last = now;
    return twice;
  }
};
