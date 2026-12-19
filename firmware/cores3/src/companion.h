#pragma once
#include "idle.h"
#include "motion.h"
#include "ota.h"
#include <Arduino.h>
#include <M5Unified.h>

enum class Mode {
  Setup,
  Linking,
  Ready,
  Doze,
  Listening,
  Transcribing,
  Thinking,
  Answer,
  Speaking,
  Happy,
  Error,
  Picture,
  Review,
  Sending,
  Watch
};
const char *label(Mode state);
class Companion {
  M5Canvas image{&M5.Display};
  Motion motion;
  uint32_t heardAt = 0;
  int nod = 0;
  int ox = 0, oy = 0, flip = 1;
  void rect(int x, int y, int w, int h, uint32_t color);
  void bevel(int x, int y, int w, int h, int t, uint32_t color);
  void sparkle(int x, int y, int size, uint32_t color);
  void scene(float t, uint8_t index);
  void creature(uint8_t index, float t, Mode mode, float level);
  void face(float t, Mode mode, float level, uint8_t index);
  void caption(const String &text, uint32_t age);

public:
  bool begin();
  void heard(uint32_t now) { heardAt = now; }
  void rest() { motion = Motion{}; }
  void tilt(uint32_t now, float ax, float az, float gz) {
    motion.step(now, ax, az, gz);
  }
  void render(Mode mode, uint32_t age, const String &message, float level,
              bool online, uint8_t index, bool canStop, const Battery &battery,
              bool envelope, bool watch, bool buffering, bool pictures);
  // Draw one page. Return the next text offset, or zero on the last page.
  size_t review(const String &text, size_t start, unsigned seconds,
                const char *title, const char *primary, const char *secondary);
  void picture(const uint16_t *pixels);
  void picker(uint8_t index, uint8_t volume, const char *name,
              const char *voice, const char *notice, bool quick,
              bool available);
  void firmware(ota::Page page, const String &line);
  void screenshot();
};
