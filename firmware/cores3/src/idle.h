#pragma once
#include <math.h>
#include <stdint.h>

// Idle timing is independent of connection retries and animation frames.
class Idle {
  uint32_t active = 0;
  bool seeded = false;
  float x = 0, y = 0, z = 0;

public:
  enum class Stage { Awake, Dim, Off };
  void activity(uint32_t now) { active = now; }
  Stage stage(uint32_t now) const {
    uint32_t age = now - active;
    return age >= 90000 ? Stage::Off : age >= 30000 ? Stage::Dim : Stage::Awake;
  }

  // Compare gravity to a fixed resting orientation, so a slow lift also
  // wakes the screen. A fast twist can trigger even with unchanged gravity.
  bool moved(float ax, float ay, float az, float gx, float gy, float gz) {
    if (!isfinite(ax) || !isfinite(ay) || !isfinite(az) || !isfinite(gx) ||
        !isfinite(gy) || !isfinite(gz))
      return false;
    float dx = ax - x, dy = ay - y, dz = az - z;
    if (seeded && dx * dx + dy * dy + dz * dz < .12f * .12f &&
        gx * gx + gy * gy + gz * gz < 24.f * 24.f)
      return false;
    x = ax;
    y = ay;
    z = az;
    bool changed = seeded;
    seeded = true;
    return changed;
  }
};

struct Battery {
  int percent = -1;
  bool usb = false;
  void update(int level, int millivolts) {
    percent = level >= 0 && level <= 100 ? level : -1;
    usb = millivolts >= 4200;
  }
  int pixels() const { return percent <= 0 ? 0 : (percent * 22 + 99) / 100; }
};
