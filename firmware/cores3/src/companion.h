#pragma once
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
  Error
};
const char *label(Mode state);
class Companion {
  M5Canvas image{&M5.Display};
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
  void render(Mode mode, uint32_t age, const String &message, float level,
              bool online, uint8_t index);
  void picker(uint8_t index, uint8_t volume, const char *name,
              const char *voice, const char *notice);
  void firmware(ota::Page page, const String &line);
  void screenshot();
};
