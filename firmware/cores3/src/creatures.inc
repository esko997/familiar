// Draw Inkwell (index 1), the midnight-plum black cat from The Night Shift,
// on the same 160x120 half-resolution pixel grid as Orbit.
void Companion::creature(uint8_t index, float t, Mode mode, float level) {
  (void)index;
  const bool sleep = mode == Mode::Doze, hear = mode == Mode::Listening,
             talk = mode == Mode::Speaking,
             think = mode == Mode::Thinking || mode == Mode::Linking ||
                     mode == Mode::Transcribing,
             happy = mode == Mode::Happy || mode == Mode::Answer;
  const float phase = t * (sleep ? 1.5f : happy ? 5.2f : 2.3f);
  const int pulse = hear || talk ? lroundf(2.f * level) : 0;

  ox = 80 + motion.horizontal();
  oy = 56 + nod + motion.vertical() +
       (sleep  ? 4
        : hear ? -2
               : 0) +
       lroundf((sleep ? 0.8f : 1.2f) * sinf(phase)) - (talk ? pulse / 2 : 0);
  flip = 1;

  // Rounded pixel silhouette with stepped 1px contour (matches Orbit's crisp style).
  auto curved = [&](int x, int y, int w, int h, int r, uint32_t color) {
    int edge = r, start = 0;
    for (int i = 0; i < r; ++i) {
      int dy = 2 * (r - i) - 1;
      int dx = 2 * (r - edge) + 1;
      if (dx * dx + dy * dy <= 4 * r * r) {
        rect(x + edge, y + start, w - 2 * edge, i - start, color);
        rect(x + edge, y + h - i, w - 2 * edge, i - start, color);
        start = i;
        do {
          --edge;
          dx += 2;
        } while (edge > 0 && dx * dx + dy * dy <= 4 * r * r);
      }
    }
    rect(x, y + start, w, h - 2 * start, color);
  };

  // Midnight-plum cat palette inspired by Night Shift Study 04.
  constexpr uint32_t furDeep = 0x18132a, furMid = 0x2a1f45, furSoft = 0x3b2c5c,
                     furRim = 0x5d4785, earIn = 0x7c4a6b, earWarm = 0xa06584,
                     collar = 0x8e2d44, collarHi = 0xb5445b,
                     amberDeep = 0xd4761c, amber = 0xffb338, amberGlow = 0xffe484,
                     nosePink = 0xc97b8e, parchment = 0xf5e5c2,
                     parchShade = 0xd4bb8e, waxRed = 0xc93545, waxHi = 0xf0656f;

  // 1. Curled tail sweeping softly behind Inkwell's right flank.
  {
    const int swish = sleep ? -1 : lroundf(3.f * sinf(phase * 0.9f)) + motion.sway();
    for (int i = 0; i < 16; ++i) {
      float u = i / 15.f;
      int tx = 16 + lroundf(16.f * u + 4.f * sinf(u * 2.4f));
      int ty = 26 - lroundf(20.f * u * u) + (i > 6 ? swish * (i - 6) / 10 : 0);
      int rad = i < 4 ? 4 : i < 12 ? 3 : 2;
      curved(tx - rad - 1, ty - rad - 1, 2 * rad + 2, 2 * rad + 2, rad + 1, ink);
    }
    for (int i = 0; i < 16; ++i) {
      float u = i / 15.f;
      int tx = 16 + lroundf(16.f * u + 4.f * sinf(u * 2.4f));
      int ty = 26 - lroundf(20.f * u * u) + (i > 6 ? swish * (i - 6) / 10 : 0);
      int rad = i < 4 ? 3 : i < 12 ? 2 : 1;
      curved(tx - rad, ty - rad, 2 * rad, 2 * rad, rad, i > 11 ? furRim : furMid);
    }
  }

  // 2. Seated midnight body + subtle moonlight rim light on back/shoulders.
  curved(-19, 8, 38, 28, 12, ink);
  curved(-17, 10, 34, 24, 10, furDeep);
  curved(-15, 11, 29, 21, 9, furMid);
  // Soft chest ruff tuft.
  curved(-9, 13, 18, 14, 6, furSoft);
  rect(-4, 15, 8, 3, furRim);
  rect(-2, 18, 4, 2, furRim);

  // 3. Burgundy collar with brass crescent charm that glows warm when speaking/listening.
  bevel(-13, 11, 26, 5, 1, ink);
  rect(-12, 12, 24, 3, collar);
  rect(-10, 12, 18, 1, collarHi);
  // Brass crescent pendant.
  const uint32_t charm = (hear || talk) ? amberGlow : gold;
  bevel(-3, 14, 6, 6, 2, ink);
  bevel(-2, 15, 4, 4, 1, charm);
  rect(0, 15, 2, 2, (hear || talk) ? 0xffffff : amberDeep);

  // 4. Sealed parchment letter tucked under Inkwell's neat front paws (signature Night Shift detail).
  bevel(-16, 27, 32, 11, 2, ink);
  rect(-15, 28, 30, 9, parchment);
  rect(-15, 35, 30, 2, parchShade);
  // Envelope fold lines.
  for (int i = 0; i < 6; ++i) {
    rect(-14 + i * 2, 29 + i / 2, 2, 1, parchShade);
    rect(12 - i * 2, 29 + i / 2, 2, 1, parchShade);
  }
  // Crimson wax seal in center of letter.
  bevel(-3, 30, 6, 6, 2, ink);
  bevel(-2, 31, 4, 4, 1, waxRed);
  rect(-1, 31, 2, 1, waxHi);

  // Neat front paws resting on the top edge of the sealed letter.
  for (int s : {-1, 1}) {
    flip = s;
    const bool wave = happy && s == 1;
    int px = wave ? 17 : 9;
    int py = wave ? 18 + lroundf(2.f * sinf(t * 14.f)) : 25;
    bevel(px - 4, py, 9, 7, 3, ink);
    bevel(px - 3, py + 1, 7, 5, 2, furMid);
    rect(px - 2, py + 1, 5, 2, wave ? furRim : furSoft);
    rect(px - 1, py + 4, 1, 2, ink);
    rect(px + 1, py + 4, 1, 2, ink);
  }
  flip = 1;

  // 5. Pointed tufted cat ears (smoothly scaled triangles for listening, dozing, and tilt).
  const int headY = sleep ? 3 : hear ? -1 : 0;
  for (int s : {-1, 1}) {
    flip = s;
    // Right ear (s==1) perks slightly extra when listening, just like Night Shift Study 03!
    const int perk = sleep  ? -4
                     : hear ? (s == 1 ? 3 + pulse : 1)
                            : lroundf(sinf(phase + s * 0.7f)) + s * motion.sway();
    const int earH = std::max(10, 15 + perk);
    const int baseW = 15;
    for (int i = 0; i < earH; ++i) {
      int w = std::max(2, (baseW * (earH - i) + earH / 2) / earH);
      int x = 10 + (i * 7) / earH;
      int y = headY - 12 - i;
      rect(x, y, w, 1, ink);
      if (i < earH - 2 && w > 4) {
        rect(x + 2, y, w - 4, 1, furDeep);
        rect(x + 2, y, std::max(1, (w - 4) / 2), 1, furMid);
        rect(x + w - 3, y, 1, 1, furRim);
      }
      if (i > 1 && i < earH - 5 && w > 7) {
        rect(x + 3, y, w - 7, 1, i < 6 ? earWarm : earIn);
      }
    }
    // Soft moonlight pixel right at the ear tip.
    rect(10 + 7, headY - 12 - earH, 2, 1, furRim);
  }
  flip = 1;

  // 6. Cat head silhouette + fluffy cheek ruffs + moonlight crown highlight.
  curved(-24, headY - 17, 48, 31, 13, ink);
  curved(-22, headY - 15, 44, 27, 11, furDeep);
  curved(-21, headY - 15, 42, 24, 10, furMid);
  // Moonlight crown & brow highlight.
  curved(-16, headY - 14, 32, 7, 3, furSoft);
  rect(-11, headY - 14, 14, 1, furRim);
  rect(5, headY - 14, 4, 1, furRim);

  // Fluffy cheek tufts + crisp pale whiskers.
  for (int s : {-1, 1}) {
    flip = s;
    bevel(19, headY + 1, 7, 7, 2, ink);
    bevel(19, headY + 2, 5, 5, 2, furMid);
    rect(21, headY + 3, 2, 2, furSoft);
    // Two delicate whiskers per cheek.
    rect(24, headY + 3, 7, 1, 0x9aa4c4);
    rect(24, headY + 6, 6, 1, 0x7680a4);
  }
  flip = 1;

  // 7. Expressive face: amber-gold cat eyes with vertical slit pupils, pink nose, and subtle mouth.
  const int gaze = think           ? 2
                   : hear          ? 0
                   : motion.gaze() ? motion.gaze()
                                   : lroundf(1.3f * sinf(t * 1.4f));
  const int faceY = headY - (think ? 2 : 0);
  const bool blink = fmodf(t + 0.37f, 4.5f) < 0.14f;

  for (int s : {-1, 1}) {
    const int ex = s * 10;
    const int ey = faceY - 1;
    if (sleep || (blink && !happy)) {
      // Relaxed curved closed cat eyelids.
      rect(ex - 5, ey + 1, 3, 2, ink);
      rect(ex + 2, ey + 1, 3, 2, ink);
      rect(ex - 3, ey + 3, 6, 2, ink);
      rect(ex - 2, ey + 2, 4, 1, furRim);
    } else if (happy) {
      // Cozy content arched eyes (^ ^).
      rect(ex - 5, ey + 1, 2, 3, amberGlow);
      rect(ex + 3, ey + 1, 2, 3, amberGlow);
      rect(ex - 4, ey - 1, 8, 2, amber);
      rect(ex - 2, ey - 2, 4, 2, amberGlow);
    } else {
      const int eh = hear ? 11 : 10;
      curved(ex - 6, ey - 5, 12, eh, 4, ink);
      curved(ex - 5, ey - 4, 10, eh - 2, 3, amberDeep);
      curved(ex - 4, ey - 4, 8, eh - 3, 3, amber);
      rect(ex - 3, ey + eh - 7, 6, 2, amberGlow);
      // Vertical cat slit pupil that leads gaze!
      const int px = ex + gaze;
      const int pw = hear ? 3 : 2;
      rect(px - pw / 2, ey - 3, pw, eh - 4, ink);
      // Crisp white specular catchlight.
      rect(ex - 3 + gaze / 2, ey - 3, 2, 2, 0xffffff);
      rect(ex + 2 + gaze / 2, ey + 1, 1, 1, 0xffffff);
    }
  }

  // Little triangle nose + dainty cat ":3" / speaking mouth.
  const int ny = faceY + 5;
  rect(-2, ny, 4, 2, nosePink);
  rect(-1, ny + 2, 2, 1, ink);
  const int mouth = talk ? lroundf(level * 5.f) : 0;
  if (mouth >= 2) {
    curved(-3, ny + 3, 6, 2 + mouth, 2, ink);
    bevel(-2, ny + 3 + mouth / 2, 4, 2, 1, 0xd86b7a);
  } else if (sleep || think) {
    rect(-2, ny + 3, 4, 1, furRim);
  } else {
    // Classic subtle cat smile.
    rect(-4, ny + 3, 2, 1, furRim);
    rect(-2, ny + 4, 2, 1, furRim);
    rect(0, ny + 4, 2, 1, furRim);
    rect(2, ny + 3, 2, 1, furRim);
  }

  // 8. State accents: golden audio bars, violet thinking pips, happy sparkles, sleep Zs.
  if (hear || talk) {
    for (int s : {-1, 1}) {
      flip = s;
      for (int i = 0; i < 3; ++i) {
        int h = 1 + lroundf((0.65f + 0.35f * sinf(t * 13.f + i * 2.f)) *
                            (i == 1 ? 8.f : 5.f) * level);
        rect(34 + 4 * i, headY - h, 2, h * 2, amber);
        rect(34 + 4 * i, headY - h, 2, 1, amberGlow);
      }
    }
    flip = 1;
  } else if (think) {
    for (int i = 0; i < 3; ++i) {
      int y = headY - 33 + lroundf(sinf(t * 8.f - i));
      int x = -8 + 6 * i;
      bevel(x, y, 4, 4, 1, int(t * 5) % 3 == i ? amberGlow : violet);
    }
  } else if (happy) {
    sparkle(-36, headY - 10 + lroundf(2.f * sinf(phase)), 3, amberGlow);
    sparkle(36, headY - 14, 2, gold);
    sparkle(40, headY - 6, 1, cream);
  } else if (sleep) {
    for (int i = 0; i < 2; ++i) {
      int x = 32 + 6 * i, y = headY - 26 - i * 8 + lroundf(1.5f * sinf(phase + i));
      rect(x, y, 5, 1, violet);
      rect(x, y + 4, 5, 1, violet);
      for (int j = 1; j < 4; ++j)
        rect(x + 4 - j, y + j, 1, 1, violet);
    }
  }
}
