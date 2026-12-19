#pragma once
#include <atomic>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

// The existing attention check carries only availability flags.
// Ignore unknown or incomplete replies rather than guessing which alert fired.
struct Attention {
  bool input, watch;
  static Attention parse(const char *text, size_t size) {
    if (size == 13 && !memcmp(text, "watch+pending", 13))
      return {true, true};
    return {size == 7 && !memcmp(text, "pending", 7),
            size == 5 && !memcmp(text, "watch", 5)};
  }
};

// The hold must still be down when confirmed. A late release event alone
// never grants the worker access to microphone audio.
enum class PressAction { Buffer, Tap, Hold };
inline PressAction pressAction(uint32_t elapsed, bool down) {
  if (!down)
    return PressAction::Tap;
  return elapsed < 200 ? PressAction::Buffer : PressAction::Hold;
}

// Cancel on the UI thread. Only the worker touches its socket. Its final
// event releases the shared audio buffer for the next turn.
class StopLatch {
  std::atomic<bool> dropping{false};
  bool cooling = false;
  uint32_t lastPress = 0;

public:
  void stop(bool pending, uint32_t now) {
    dropping.store(pending);
    cooling = true;
    lastPress = now;
  }
  bool cancelled() const { return dropping.load(); }
  bool discard(bool done) {
    if (!cancelled())
      return false;
    if (done)
      dropping.store(false);
    return true;
  }
  // Absorb the rest of a flurry of taps so it cannot also open Settings.
  bool swallow(uint32_t now) {
    if (!cooling)
      return false;
    cooling = now - lastPress < 450;
    lastPress = now;
    return cooling;
  }
};

// Split only at a complete sentence. Avoid tiny fragments, dotted initials
// and mid-word splits. A zero return keeps the original one-request path.
inline size_t speechBreak(const char *s, size_t n) {
  if (n < 155)
    return 0;
  // Leave enough playback time to synthesize and fetch the second WAV.
  const size_t earliest = n / 3 > 55 ? n / 3 : 55;
  for (size_t i = earliest; i <= 215 && i + 45 < n; ++i) {
    if (s[i] != '.' && s[i] != '?' && s[i] != '!')
      continue;
    if (s[i] == '.' && (s[i - 2] == '.' || s[i - 2] == ' ' || s[i - 3] == ' ' ||
                        s[i - 4] == ' '))
      continue;
    if (s[i + 1] == ' ' || s[i + 1] == '\n')
      return i + 1;
  }
  return 0;
}
