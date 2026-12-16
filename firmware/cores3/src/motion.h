#pragma once
#include <math.h>
#include <stdint.h>

// Coordinates use the 160 x 120 drawing grid. Gravity moves the body, the
// eyes lead it, and the ears and wings trail changes in angular velocity.
class Motion {
  uint32_t last = 0;
  float x = 0, y = 0, dx = 0, dy = 0, roll = 0, target = 0, flutter = 0;
  static float limit(float v, float bound) {
    return fmaxf(-bound, fminf(v, bound));
  }

public:
  void step(uint32_t ms, float ax, float az, float gz) {
    if (!isfinite(ax) || !isfinite(az) || !isfinite(gz))
      return;
    float remaining = fminf(0.12f, (ms - last) * .001f);
    last = ms;
    target = fabsf(ax) < .055f ? 0.f : limit(-ax * 13.f, 10.f);
    float spin = limit(gz / 95.f, 1.f);
    float depth = limit(az * 2.f, 2.f);
    flutter = fmaxf(flutter * expf(-remaining * 3.f), fabsf(spin));
    // Bounded integration even after a long frame or a trip to Settings.
    while (remaining > 0.f) {
      const float dt = fminf(.016f, remaining);
      dx += ((target - x) * 80.f - 11.f * dx) * dt;
      dy += ((depth - y - flutter * 2.f) * 95.f - 12.f * dy) * dt;
      x = limit(x + dx * dt, 11.f);
      y = limit(y + dy * dt, 3.f);
      roll += (spin - roll) * (8.f * dt);
      remaining -= dt;
    }
  }
  int horizontal() const { return lroundf(x); }
  int vertical() const { return lroundf(y); }
  int gaze() const { return lroundf(limit(target / 5.f, 2.f)); }
  int sway() const { return lroundf(limit(roll * 3.f - dx * .04f, 3.f)); }
  int flap() const { return lroundf(flutter * 4.f); }
};
