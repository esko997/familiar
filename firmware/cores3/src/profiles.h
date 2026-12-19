#pragma once
#include <stddef.h>
#include <stdint.h>

struct Profile {
  const char *name, *voice, *id, *fastVoice, *fastId, *preview;
};
constexpr Profile profiles[] = {
    {"Orbit", "Heart", "af_heart", "Lessac", "piper_lessac",
     "Orbit here. All systems cozy."},
    {"Moss", "Emma", "bf_emma", "Alba", "piper_alba",
     "I'm Moss. Let's take the quiet path."},
    {"Ember", "Puck", "am_puck", "Ryan", "piper_ryan",
     "I'm Ember! What shall we invent today?"},
    {"Vesper", "Fable", "bm_fable", "Alan", "piper_alan",
     "Vesper here. The stars are out."},
    {"Pip", "Fenrir", "am_fenrir", "Joe", "piper_joe",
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

// Bit zero is the original Lessac voice on all Fast-capable servers.
static_assert(profileCount <= 8, "Fast voice availability mask");
inline Profile resolveProfile(Choice choice, uint8_t available) {
  Profile selected = profiles[choice.index];
  if (choice.quick && available) {
    const auto &voice =
        (available & (1u << choice.index)) ? selected : profiles[0];
    selected.voice = voice.fastVoice;
    selected.id = voice.fastId;
  }
  return selected;
}

// A confirmed hold clears the pending tap. Only releases count as taps.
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
