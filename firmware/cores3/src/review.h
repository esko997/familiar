#pragma once
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

// Copied through the queues, never persisted. A blank ID is reserved for the
// on-device display test and cannot be submitted to the service.
struct ActionTicket {
  char id[37];
  uint32_t received;
  bool editable;

  static bool valid(const char *s) {
    if (!s || strlen(s) != 36)
      return false;
    for (size_t i = 0; i < 36; ++i) {
      const char c = s[i];
      if (i == 8 || i == 13 || i == 18 || i == 23) {
        if (c != '-')
          return false;
      } else if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') ||
                   (c >= 'A' && c <= 'F')))
        return false;
    }
    return true;
  }
  unsigned secondsLeft(uint32_t now) const {
    const uint32_t age = now - received;
    return age >= 60000 ? 0 : (60000 - age + 999) / 1000;
  }
};

// A new page always needs a fresh press. A finger already down while the
// preview appeared, a double tap on More or a drag between keys can't submit.
class ReviewButtons {
public:
  enum class Key { None, Secondary, Primary, Edit };
  static constexpr int top = 182, height = 50;
  static constexpr int left = 8, leftWidth = 128, right = 152, rightWidth = 160;

  void reset(uint32_t now) {
    shown = now;
    armed = false;
    pressed = Key::None;
  }
  Key sample(uint32_t now, bool down, bool fresh, int x, int y) {
    if (!down) {
      const Key result = pressed;
      pressed = Key::None;
      armed = now - shown >= 500;
      return result == Key::Edit ? Key::None : result;
    }
    const Key key = hit(x, y);
    if (fresh) {
      pressed = armed ? key : Key::None;
      started = now;
      armed = false;
    } else if (key != pressed)
      pressed = Key::None;
    if (pressed == Key::Edit && now - started >= 360) {
      pressed = Key::None;
      return Key::Edit;
    }
    return Key::None;
  }

private:
  uint32_t started = 0;
  static Key hit(int x, int y) {
    if (x >= 0 && x < 320 && y >= 0 && y < top - 8)
      return Key::Edit;
    if (y < top || y >= top + height)
      return Key::None;
    if (x >= left && x < left + leftWidth)
      return Key::Secondary;
    if (x >= right && x < right + rightWidth)
      return Key::Primary;
    return Key::None;
  }

  uint32_t shown = 0;
  Key pressed = Key::None;
  bool armed = false;
};

// Input is UTF-8 from the authenticated JSON response. Normalize typography
// for the small Latin font and spell out otherwise invisible characters.
inline size_t reviewGlyph(const char *s, char (&out)[12]) {
  const uint8_t lead = s[0];
  if (lead < 128) {
    out[0] = lead >= 32 && lead < 127 ? char(lead) : ' ';
    out[1] = 0;
    return 1;
  }
  const size_t len = lead >= 240 ? 4 : lead >= 224 ? 3 : 2;
  unsigned code = lead & (0x7f >> len);
  for (size_t i = 1; i < len; i++) {
    if ((s[i] & 0xc0) != 0x80) {
      strcpy(out, "[?]");
      return 1;
    }
    code = (code << 6) | (s[i] & 0x3f);
  }
  if (code == 0x2018 || code == 0x2019)
    strcpy(out, "'");
  else if (code == 0x201c || code == 0x201d)
    strcpy(out, "\"");
  else if (code == 0x2013 || code == 0x2014)
    strcpy(out, "-");
  else if (code == 0x2026)
    strcpy(out, "...");
  else
    snprintf(out, sizeof out, "[U+%04X]", code);
  return len;
}
