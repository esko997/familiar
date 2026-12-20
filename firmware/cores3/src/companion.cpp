#include "companion.h"
#include "audio.h"
#include "profiles.h"
#include "service.h"
#include <math.h>

namespace {
constexpr uint32_t ink = 0x0b1431, shade = 0x344366, cream = 0xffefd0,
                   aqua = 0x75ffe0, mint = 0x3ed7d0, orange = 0xff9154,
                   gold = 0xffcc82, violet = 0xb2a0fa;
uint16_t rgb(uint32_t c) { return M5.Display.color565(c >> 16, c >> 8, c); }
const uint32_t skies[][9] = {{0x152345, 0x19284f, 0x1d3059, 0x243966, 0x304475,
                              0x3e5283, 0x5a5890, 0x8b689a, 0xd48a99},
                             {0x10263a, 0x123547, 0x164552, 0x165956, 0x29705b,
                              0x3e8762, 0x77a66b, 0xa9c674, 0xf7d780},
                             {0x251b42, 0x38204b, 0x50214b, 0x6b2547, 0x852e46,
                              0xa33b45, 0xca5147, 0xe9754a, 0xffb155},
                             {0x17143a, 0x22174c, 0x2a1e5b, 0x382561, 0x483974,
                              0x574b90, 0x725997, 0x9974a7, 0xcca2bf},
                             {0x211933, 0x362249, 0x513059, 0x754069, 0x9f526c,
                              0xce6a64, 0xf99360, 0xffc075, 0xffe695}};

} // namespace
const char *label(Mode mode) {
  static const char *names[] = {
      "SETUP",        "LINKING",  "READY",  "DOZING",   "LISTENING",
      "TRANSCRIBING", "THINKING", "ANSWER", "SPEAKING", "READY",
      "OFFLINE",      "PICTURE",  "REVIEW", "SENDING",  "WATCH"};
  return names[unsigned(mode)];
}
bool Companion::begin() {
  image.setColorDepth(16);
  image.setPsram(true);
  if (!image.createSprite(320, 240))
    return false;
  image.setTextWrap(false);
  return true;
}
// Draw on an integer half-resolution grid. Keep the type at native resolution.
void Companion::rect(int x, int y, int w, int h, uint32_t color) {
  if (w > 0 && h > 0)
    image.fillRect(2 * (ox + (flip > 0 ? x : -x - w)), 2 * (oy + y), 2 * w,
                   2 * h, rgb(color));
}
void Companion::bevel(int x, int y, int w, int h, int k, uint32_t color) {
  rect(x + k, y, w - 2 * k, h, color);
  rect(x, y + k, w, h - 2 * k, color);
  if (k > 1) {
    rect(x + 1, y + k - 1, w - 2, h - 2 * k + 2, color);
    rect(x + k - 1, y + 1, w - 2 * k + 2, h - 2, color);
  }
}
void Companion::sparkle(int x, int y, int s, uint32_t color) {
  rect(x - s, y, 2 * s + 1, 1, color);
  rect(x, y - s, 1, 2 * s + 1, color);
}
void Companion::scene(float t, uint8_t index) {
  static_assert(sizeof skies / sizeof skies[0] == profileCount,
                "One sky per companion");
  const auto &sky = skies[index];
  ox = oy = 0;
  flip = 1;
  rect(0, 0, 160, 120, 0x111c38);
  for (int i = 0; i < 9; i++)
    rect(0, 15 + 9 * i, 160, 9, sky[i]);
  ox = -motion.horizontal() / 5;
  for (int i = 0; i < 48; i++) {
    int x = (i * 479 % 157 + 19 * i * i) % 159, y = 17 + (i * 67 % 53);
    if (i % 11 == 0 && sinf(t * 1.8f + i) > .35f)
      sparkle(x, y, 1, cream);
    else
      rect(x, y, 1, 1, i % 3 == 0 ? 0xa5d8ef : 0x677eae);
  }
  bevel(16, 23, 11, 11, 4, 0xffe7b9);
  if (index != 3) {
    bevel(19, 21, 10, 10, 4, sky[1]);
    rect(25, 25, 3, 4, sky[1]);
  }
  ox = 0;
  for (int i = 0; i < 2; i++)
    for (int x = 0; x < 160; x++) {
      const int hill = x + (i + 1) * motion.horizontal() / 3;
      int y = lroundf(79 + 9 * i + 5 * sinf(hill * .092f + i * 9) +
                      3 * cosf(hill * .16f + i) + 2 * sinf(hill * .36f + i));
      rect(x, y, 1, 99 - y, i ? 0x172545 : 0x353b6b);
      if (i && hill % 9 == 0) {
        rect(x, y - 3, 1, 5, 0x172545);
        rect(x - 1, y - 1, 3, 3, 0x172545);
      }
    }
  rect(0, 98, 160, 1, 0x5a7091);
}
#include "creatures.inc"
#include "picker.inc"

void Companion::face(float t, Mode mode, float level, uint8_t index) {
  if (index) {
    creature(index, t, mode, level);
    return;
  }
  const bool sleep = mode == Mode::Doze, hear = mode == Mode::Listening,
             talk = mode == Mode::Speaking,
             think = mode == Mode::Thinking || mode == Mode::Linking ||
                     mode == Mode::Transcribing,
             happy = mode == Mode::Happy || mode == Mode::Answer;
  ox = 80 + motion.horizontal();
  oy = 54 + nod + motion.vertical() +
       lroundf(1.4f * sinf(t * 2.9f) + (talk ? sinf(t * 12) : 0)) +
       (sleep  ? 6
        : hear ? -3
               : 0);
  uint32_t eye = sleep ? violet : hear ? gold : aqua;
  if (!sleep)
    for (int i = 0; i < 3; i++)
      rect(-4 + 4 * i, 33 + (i % 2), 2,
           3 + motion.flap() / 2 + lroundf(sinf(t * 12 + i)),
           i == 1 ? aqua : 0x5aa3c5);
  bevel(-10, 21, 20, 13, 4, ink);
  bevel(-8, 22, 16, 10, 3, 0x8799ae);
  bevel(-13, 15, 26, 16, 4, ink);
  bevel(-11, 16, 22, 13, 3, cream);
  rect(-9, 25, 18, 4, 0xc1b5b0);
  bevel(-6, 21, 12, 6, 2, shade);
  rect(-3, 23, 6, 2, eye);
  for (int s : {-1, 1}) {
    flip = s;
    int wave = happy && s == 1 ? lroundf(3 * sinf(t * 16)) - 13 : hear ? -4 : 0;
    bevel(13, 20 + wave, 9, 9, 3, ink);
    bevel(15, 21 + wave, 5, 6, 2, orange);
    rect(16, 22 + wave, 3, 1, cream);
  }
  oy += sleep ? 3 : hear ? -1 : 0;
  for (int s : {-1, 1}) {
    flip = s;
    int lift = sleep ? -7 : hear ? 4 + nod : s * motion.sway();
    for (int i = 0; i < 13 + lift; i++) {
      int x = 10 + i * 78 / 100, w = 16 - i * 9 / 10;
      rect(x, -13 - i, w, 1, ink);
      if (i < 11 + lift)
        rect(x + 2, -13 - i, std::max(1, w - 4), 1, orange);
      if (i < 7 + lift)
        rect(x + 3, -13 - i, std::max(1, w - 8), 1, gold);
    }
    bevel(22, -8, 11, 19, 3, ink);
    bevel(24, -6, 7, 15, 2, orange);
    rect(28, -4, 2, 9, gold);
    rect(26, 6, 4, 2, 0xc75c41);
  }
  flip = 1;
  bevel(-28, -18, 56, 39, 8, ink);
  bevel(-26, -16, 52, 35, 7, 0xa3a7bd);
  bevel(-26, -16, 52, 32, 7, cream);
  rect(-19, -15, 17, 1, 0xfffdf0);
  bevel(-23, -12, 46, 27, 6, shade);
  bevel(-22, -10, 44, 24, 5, ink);
  rect(-18, -9, 12, 1, 0x293658);
  rect(-20, -7, 2, 1, 0x293658);
  int dir = think           ? 3
            : hear          ? -1
            : motion.gaze() ? motion.gaze()
                            : lroundf(1.4f * sinf(t * 1.5f));
  ox += dir;
  oy -= think ? 2 : 0;
  for (int s : {-1, 1}) {
    int x = s * 10;
    if (sleep || (fmodf(t, 4.6f) > 2.9f && fmodf(t, 4.6f) < 3.04f)) {
      rect(x - 3, 1, 7, 2, eye);
      rect(x - 1, 3, 3, 1, eye);
    } else if (happy) {
      rect(x - 3, -2, 2, 4, eye);
      rect(x + 2, -2, 2, 4, eye);
      rect(x - 2, -4, 5, 2, eye);
    } else {
      bevel(x - 3, -5, 7, hear ? 10 : 9, 2, eye);
      rect(x - 2, -4, 2, 2, 0xffffff);
      rect(x - 1, 2, 3, 1, hear ? orange : mint);
    }
    rect(x - 2 + s * 4, 6, 4, 1, 0xff9684);
  }
  if (talk) {
    int open = 1 + lroundf(5 * level);
    rect(-3, 5, 7, open, eye);
    if (open > 2)
      rect(-2, 6, 5, open - 2, ink);
  } else if (sleep || think)
    rect(-1, 6, 3, 1, eye);
  else {
    rect(-3, 5, 1, 2, eye);
    rect(3, 5, 1, 2, eye);
    rect(-2, 7, 5, 1, eye);
  }
  ox -= dir;
  oy += think ? 2 : 0;
  if (hear || talk)
    for (int s : {-1, 1})
      for (int i = 0; i < 7; i++) {
        int h = 1 + lroundf((sinf(t * 12 + i * 1.7f) + 1) * level *
                            (i % 3 == 0 ? 4 : 6));
        rect(s * (39 + 4 * i) - 1, -h, 2, h * 2, eye);
      }
  if (think)
    for (int i = 0; i < 3; i++)
      bevel(-8 + i * 7, -27 + lroundf(sinf(t * 9 - i)), 4, 4, 1,
            int(t * 5) % 3 == i ? cream : violet);
  if (happy) {
    sparkle(-38, -11, 3, gold);
    sparkle(37, -13, 2, aqua);
    sparkle(43, -6, 1, cream);
  }
  if (sleep)
    for (int i = 0; i < 2; i++) {
      int x = 31 + i * 8, y = -19 - i * 9 + lroundf(1.5f * sinf(t * 2 + i));
      rect(x, y, 5, 1, violet);
      rect(x, y + 4, 5, 1, violet);
      for (int j = 1; j < 4; j++)
        rect(x + 4 - j, y + j, 1, 1, violet);
    }
}

void Companion::caption(const String &text, uint32_t age) {
  image.setTextDatum(middle_center);
  image.setTextColor(rgb(cream));
  if (text.length() <= 24) {
    image.setFont(&fonts::Font0);
    image.setTextSize(2);
    image.drawString(text, 160, 219);
    return;
  }
  image.setTextSize(1);
  image.setFont(&fonts::Font2);
  // 32 printable characters fit even at the widest Font2 advances in typical
  // prose. Break each line by measured width and prefer a space.
  size_t start = 0;
  for (unsigned i = 0; i < 2 * (1 + (age / 3600) % 8); ++i) {
    if (start >= text.length()) {
      if (i % 2)
        continue;
      start = 0;
    }
    size_t end = start, space = start;
    int width = 0;
    while (end < text.length() &&
           width + image.textWidth(text.substring(end, end + 1)) <= 302) {
      if (text[end] == ' ')
        space = end;
      width += image.textWidth(text.substring(end, end + 1));
      end++;
    }
    if (end < text.length() && space > start)
      end = space;
    if (i / 2 == (age / 3600) % 8)
      image.drawString(text.substring(start, end), 160, 209 + 18 * (i % 2));
    start = end;
    while (text[start] == ' ')
      start++;
  }
}
void Companion::render(Mode mode, uint32_t age, const String &text, float level,
                       bool online, uint8_t index, bool canStop,
                       const Battery &battery, bool envelope, bool watch,
                       bool buffering, bool pictures) {
  float t = millis() * .001f;
  uint32_t since = millis() - heardAt;
  nod = mode == Mode::Listening && heardAt && since < 390
            ? lroundf(3.f * sinf(since * .016f) * (1.f - since / 390.f))
            : 0;
  scene(t, index);
  face(t, mode, level, index);
  const bool live = mode == Mode::Listening;
  const uint32_t color = live                  ? gold
                         : mode == Mode::Doze  ? violet
                         : mode == Mode::Error ? orange
                                               : aqua;
  image.fillCircle(13, 14, 4, rgb(color));
  image.setFont(&fonts::Font2);
  image.setTextSize(1);
  image.setTextColor(rgb(color));
  image.setTextDatum(middle_left);
  static const char *routes[] = {"READY", "CODEX", "CLAUDE", "AGY"};
  const auto route = activeAssistant.load();
  image.drawString(mode == Mode::Ready && route < 4 ? routes[route] : label(mode),
                   25, 14);
  // Keep the gauge between the longest mode label and the mic timer.
  const uint32_t cell = battery.usb             ? aqua
                        : battery.percent < 0   ? shade
                        : battery.percent <= 15 ? orange
                        : battery.percent <= 30 ? gold
                                                : mint;
  image.drawRoundRect(140, 7, 28, 14, 3, rgb(cream));
  image.fillRect(169, 11, 2, 6, rgb(cream));
  if (battery.pixels())
    image.fillRect(143, 10, battery.pixels(), 8, rgb(cell));
  if (battery.percent < 0)
    image.fillRect(149, 13, 10, 2, rgb(shade));
  if (battery.usb) {
    image.fillRect(130, 13, 7, 2, rgb(aqua));
    image.fillRect(133, 10, 2, 8, rgb(aqua));
  }
  image.setTextDatum(middle_right);
  image.setTextColor(rgb(live ? gold : 0xc3d3ed));
  String info = canStop ? "TAP TO STOP" : "MIC OFF";
  if (buffering)
    info = "MIC ON  LOCAL";
  else if (live)
    info = "MIC ON  " + String(age / 1000) + " / " +
           String(audio::holdSeconds) + "s";
  if (watch) {
    // Bell and clapper, with a separate touch target from the gold envelope.
    image.fillCircle(202, 5, 3, rgb(aqua));
    image.fillRoundRect(192, 6, 21, 17, 7, rgb(aqua));
    image.fillRect(192, 15, 21, 6, rgb(aqua));
    image.fillRoundRect(189, 20, 27, 4, 2, rgb(aqua));
    image.fillRect(199, 25, 7, 3, rgb(cream));
    image.fillCircle(213, 6, 5, rgb(violet));
  }
  if (envelope) {
    image.fillRoundRect(244, 4, 37, 23, 4, rgb(gold));
    image.drawLine(245, 6, 262, 18, rgb(shade));
    image.drawLine(262, 18, 279, 6, rgb(shade));
    image.drawLine(245, 25, 256, 15, rgb(shade));
    image.drawLine(279, 25, 268, 15, rgb(shade));
    image.fillCircle(280, 6, 5, rgb(orange));
  } else
    image.drawString(info, 285, 14);
  for (int i = 0; i < 3; i++)
    image.fillRect(293 + i * 6, 17 - i * 4, 4, 4 + i * 4,
                   rgb(online ? aqua : shade));
  if (pictures) {
    image.fillRoundRect(11, 42, 36, 30, 4, rgb(cream));
    image.fillRect(14, 45, 30, 22, rgb(shade));
    image.fillCircle(21, 51, 3, rgb(gold));
    image.fillTriangle(20, 66, 34, 51, 43, 66, rgb(aqua));
    image.fillTriangle(14, 66, 23, 57, 32, 66, rgb(mint));
  }
  caption(text, age);
  image.pushSprite(0, 0);
}
void Companion::picture(const uint16_t *pixels) {
  image.fillScreen(rgb(0x090f1c));
  image.pushImage(40, 0, 240, 240, pixels);
  image.drawLine(13, 13, 26, 26, rgb(cream));
  image.drawLine(13, 26, 26, 13, rgb(cream));
  image.pushSprite(0, 0);
}
void Companion::screenshot() {
  uint8_t row[320 * 3];
  Serial.println("RGB 320 240");
  for (int y = 0; y < 240; y++) {
    image.readRectRGB(0, y, 320, 1, row);
    size_t sent = 0;
    uint32_t start = millis();
    while (sent < sizeof(row) && millis() - start < 700) {
      sent += Serial.write(row + sent, sizeof(row) - sent);
      delay(1);
    }
    if (sent != sizeof(row))
      return;
  }
}
