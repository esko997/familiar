// Draw the companions in layers, from the far wings to the moving pupils.
// All positions are on the same half-resolution grid as the original face.
void Companion::creature(uint8_t index, float t, Mode mode, float level) {
  const bool moss = index == 1, ember = index == 2, goblin = index == 4;
  const bool sleep = mode == Mode::Doze, hear = mode == Mode::Listening,
             talk = mode == Mode::Speaking,
             think = mode == Mode::Thinking || mode == Mode::Linking ||
                     mode == Mode::Transcribing,
             happy = mode == Mode::Happy || mode == Mode::Answer;
  const float phase = t * (sleep ? 1.8f : happy ? 6.f : 2.6f);
  const int pulse = hear || talk ? lroundf(2 * level) : 0;
  ox = 80 + motion.horizontal();
  oy = 54 + nod + motion.vertical() +
       (sleep  ? 4
        : hear ? -2
               : 0) +
       lroundf((sleep ? 1.f : 1.6f) * sinf(phase)) - (talk ? pulse : 0);
  flip = 1;

  // Rounded silhouettes with a stepped, one-pixel contour. Coalesce adjacent
  // rows of the same width to limit the number of canvas writes.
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

  if (moss) {
    constexpr uint32_t pine = 0x12605b, fern = 0x249873, leaf = 0x62cf79,
                       lime = 0xb1e96b, dew = 0xf0ff9c;
    // A seedling in a green hood, with a pair of dangling roots.
    for (int s : {-1, 1}) {
      flip = s;
      int kick = sleep ? 0 : lroundf(1.5f * sinf(phase + s));
      bevel(5, 25 + kick, 9, 11, 3, ink);
      bevel(7, 26 + kick, 5, 8, 2, fern);
      rect(8, 31 + kick, 3, 3, leaf);
    }
    flip = 1;
    curved(-15, 6, 30, 26, 13, ink);
    curved(-13, 8, 26, 22, 11, pine);
    curved(-8, 15, 16, 14, 7, fern);
    bevel(-3, 22, 6, 5, 2, lime);
    rect(-1, 23, 2, 2, dew);
    for (int s : {-1, 1}) {
      flip = s;
      bevel(3, 13, 12, 10, 4, pine);
      bevel(3, 12, 12, 9, 4, leaf);
      rect(7, 18, 5, 2, lime);

      // The outer end of each leaf pivots about the head. Stagger the
      // movement so the two tips sway independently in the breeze.
      int lift = sleep  ? -6
                 : hear ? 2 + pulse
                        : lroundf(2 * sinf(phase + s)) + s * motion.sway();
      static const uint8_t radius[] = {4,  5,  6,  7,  8,  9,  10, 11,
                                       11, 11, 11, 11, 11, 11, 10, 10,
                                       9,  9,  8,  7,  6,  5,  4,  2};
      for (int i = 0; i < 24; ++i) {
        int y = -11 - i * (16 + lift) / 23;
        int r = radius[i];
        rect(10 + i, y - r, 1, 2 * r + 1, ink);
        if (i < 22) {
          rect(10 + i, y - r + 2, 1, 2 * r - 3, fern);
          rect(10 + i, y - r + 2, 1, r, leaf);
          rect(10 + i, y - r + 2, 1, 2, lime);
          rect(10 + i, y, 1, 2, pine);
          if (i > 8 && i < 18) {
            int vein = i % 5;
            rect(10 + i, y - vein - 1, 1, 2, fern);
            rect(10 + i, y + vein + 1, 1, 2, leaf);
          }
        }
      }
    }
    flip = 1;
    curved(-27, -17, 54, 36, 17, ink);
    curved(-25, -15, 50, 32, 15, fern);
    curved(-24, -15, 48, 27, 13, leaf);
    curved(-22, -14, 43, 22, 11, lime);
    curved(-22, -9, 44, 26, 13, pine);
    curved(-21, -7, 42, 23, 11, 0xf4c998);
    curved(-21, -7, 42, 21, 10, 0xfff3ce);
    for (int s : {-1, 1}) {
      flip = s;
      bool wave = happy && s == 1;
      int x = wave ? 23 : 12, y = wave ? 5 + lroundf(3 * sinf(t * 13)) : 15;
      curved(x, y, 10, 13, 5, ink);
      curved(x + 2, y + 1, 6, 10, 3, fern);
      bevel(x + 2, y + 2, 6, 6, 2, leaf);
      rect(x + 3, y + 3, 3, 2, lime);
    }
    flip = 1;
    // A primrose tucked behind one ear.
    int bloom = sleep ? 2 : lroundf(sinf(phase));
    bevel(-23, -22 + bloom, 8, 14, 3, pine);
    bevel(-26, -19 + bloom, 14, 8, 3, pine);
    bevel(-22, -21 + bloom, 6, 12, 2, 0xff98a0);
    bevel(-25, -18 + bloom, 12, 6, 2, 0xffb8b1);
    bevel(-21, -17 + bloom, 4, 4, 1, 0xffcf45);
    rect(-21, -17 + bloom, 2, 2, cream);
    rect(-8, -12, 6, 2, dew);
    rect(0, -12, 2, 2, dew);
  } else if (ember) {
    constexpr uint32_t ruby = 0x952849, red = 0xdb4147, coral = 0xff6650,
                       apricot = 0xffab5c, honey = 0xffd16c;
    // Scalloped wing membranes, folded down when resting.
    for (int s : {-1, 1}) {
      flip = s;
      int flap = sleep ? 8
                       : lroundf((happy ? 5.f : 3.f) * sinf(t * 5)) - pulse +
                             s * motion.sway() - motion.flap();
      int wing = hear || talk ? 12 : 15;
      for (int i = 0; i < 20; ++i) {
        int top = 13 - i / 2 + flap + (i > 16 ? (i - 16) * 2 : 0);
        int bottom = 24 - i / 5 + flap - (i % 9 < 5 ? i % 9 : 9 - i % 9);
        rect(wing + i, top, 1, bottom - top, ink);
        if (i < 18) {
          rect(wing + i, top + 2, 1, bottom - top - 4, ruby);
          rect(wing + i, top + 2, 1, 3, red);
          rect(wing + i, top + 2, 1, 1, coral);
        }
      }
      rect(wing + 9, 13 + flap, 2, 7, red);
      rect(wing + 11, 11 + flap, 2, 4, red);
      bevel(wing + 13, 4 + flap, 5, 4, 1, apricot);
    }
    flip = 1;
    curved(-16, 7, 32, 26, 13, ink);
    curved(-14, 9, 28, 22, 11, red);
    curved(-9, 12, 18, 19, 9, apricot);
    for (int i = 0; i < 3; ++i)
      bevel(-8 + i, 17 + 5 * i, 16 - 2 * i, 4, 1, honey);
    for (int s : {-1, 1}) {
      flip = s;
      bevel(7, 27, 10, 8, 3, ink);
      bevel(9, 28, 6, 5, 2, coral);
      rect(9, 31, 2, 2, cream);
      rect(12, 31, 2, 2, cream);
      int wave = happy && s == -1 ? 3 : 0;
      bevel(8, 14 + wave, 11, 11, 4, ink);
      bevel(10, 15 + wave, 7, 8, 3, coral);
      rect(11, 21 + wave, 4, 2, apricot);
      // Ivory horns taper backward, away from the central flame.
      for (int i = 0; i < 17; ++i) {
        int x = 10 + i * i / 24, w = 13 - i / 2;
        rect(x, -12 - i, w, 1, ink);
        if (i < 15) {
          rect(x + 2, -12 - i, w - 4, 1, apricot);
          rect(x + 2, -12 - i, w - 6, 1, cream);
        }
      }
      int perk = sleep ? 5 : hear ? -4 : 0;
      for (int i = 0; i < 13; ++i) {
        int y = -7 + perk - i / 2;
        rect(19 + i, y, 1, 16 - i, ink);
        if (i < 11) {
          rect(19 + i, y + 2, 1, 12 - i, red);
          rect(19 + i, y + 2, 1, 3, coral);
        }
      }
    }
    flip = 1;
    int flicker = sleep ? 4 : lroundf(2 * sinf(t * 9)) - pulse;
    bevel(-8, -21, 16, 12, 4, red);
    bevel(-6, -24 + flicker, 12, 14, 4, orange);
    bevel(-4, -27 + flicker, 6, 11, 2, orange);
    rect(-2, -29 + flicker, 3, 5, honey);
    bevel(-4, -22 + flicker, 8, 10, 3, honey);
    rect(-1, -20 + flicker, 3, 5, cream);
    curved(-24, -16, 48, 34, 14, ink);
    curved(-22, -14, 44, 30, 12, red);
    curved(-22, -14, 44, 25, 12, coral);
    rect(-12, -13, 10, 2, apricot);
    for (int s : {-1, 1}) {
      flip = s;
      bevel(14, -8, 4, 3, 1, apricot);
      rect(17, -5, 2, 2, apricot);
      bevel(6, -10, 7, 3, 1, honey);
    }
    flip = 1;
    curved(-15, 3, 30, 16, 8, ink);
    curved(-13, 2, 26, 15, 7, apricot);
    curved(-13, 2, 26, 12, 6, honey);
    rect(-5, 4, 2, 2, ruby);
    rect(3, 4, 2, 2, ruby);
  } else if (goblin) {
    constexpr uint32_t jade = 0x287759, green = 0x77c948, apple = 0xb4ec5a,
                       plum = 0x642961, berry = 0xb84572, peach = 0xffad70;
    // Pip's boots, plum coat and little brass buckle.
    for (int s : {-1, 1}) {
      flip = s;
      int foot = sleep ? 0 : lroundf(sinf(phase + s) * 2);
      bevel(4, 26 + foot, 13, 11, 3, ink);
      bevel(6, 28 + foot, 9, 6, 2, 0x924546);
      rect(9, 29 + foot, 4, 2, peach);
    }
    flip = 1;
    curved(-18, 6, 36, 26, 10, ink);
    bevel(-15, 14, 30, 15, 4, plum);
    rect(-15, 23, 30, 4, ink);
    bevel(-4, 22, 8, 6, 1, gold);
    rect(-2, 24, 4, 2, plum);
    for (int s : {-1, 1}) {
      flip = s;
      int lift = hear ? -4 - pulse - nod : happy ? -6 : motion.sway() * s;
      bevel(12, 17 + lift, 11, 12, 4, ink);
      bevel(14, 18 + lift, 7, 8, 3, green);
      rect(14, 19 + lift, 4, 3, apple);
      // Long pointed ears flex at their roots. One gold hoop.
      int sweep = (sleep  ? 8
                   : hear ? -4 - pulse - nod
                          : lroundf(sinf(phase + s))) +
                  motion.sway() * s;
      for (int i = 0; i < 23; ++i) {
        int top = -7 - i / 2 + sweep * i / 22;
        int h = 20 - i * 18 / 22;
        rect(21 + i, top, 1, h, ink);
        if (i < 20)
          rect(21 + i, top + 2, 1, h - 4, green);
        if (i < 15)
          rect(21 + i, top + 5, 1, h - 9, 0xe78655);
      }
      if (s == 1) {
        int y = -3 + sweep / 2;
        bevel(29, y, 8, 10, 3, ink);
        bevel(30, y + 1, 6, 8, 2, gold);
        rect(32, y + 3, 2, 4, ink);
        rect(30, y + 3, 2, 2, cream);
      }
    }
    flip = 1;
    curved(-27, -20, 54, 40, 16, ink);
    curved(-25, -18, 50, 36, 15, jade);
    curved(-24, -17, 48, 32, 14, green);
    curved(-20, -13, 40, 25, 11, apple);
    // A lopsided berry cap with a stitched patch.
    bevel(-21, -27, 40, 14, 6, ink);
    bevel(-9, -32, 30, 13, 5, ink);
    bevel(9, -30, 16, 13, 4, ink);
    bevel(-18, -25, 36, 10, 4, berry);
    bevel(-7, -30, 25, 11, 4, berry);
    bevel(11, -28, 12, 10, 3, plum);
    rect(-3, -29, 10, 2, 0xff8391);
    bevel(-25, -19, 50, 10, 4, ink);
    bevel(-23, -17, 46, 6, 2, plum);
    rect(-17, -17, 23, 2, berry);
    bevel(-14, -19, 8, 9, 1, peach);
    rect(-11, -18, 2, 7, berry);
    rect(-13, -15, 6, 2, berry);
    // Freckles, lifted eyebrow and a button nose.
    for (int s : {-1, 1}) {
      flip = s;
      rect(15, 3, 2, 2, jade);
      rect(18, 1, 2, 2, jade);
      int brow = (think || hear) && s < 0 ? -9 : -7;
      bevel(7, brow, 9, 3, 1, ink);
    }
    flip = 1;
    bevel(-4, 0, 8, 5, 2, green);
    rect(-2, 1, 3, 2, cream);
    rect(-2, 4, 5, 1, jade);
  } else {
    constexpr uint32_t midnight = 0x322c65, iris = 0x5553a1, dusk = 0x7777d8,
                       mist = 0xd4cdff;
    // A long mantle, a scalloped bib and gold talons.
    curved(-21, -4, 42, 39, 19, ink);
    curved(-19, -2, 38, 35, 17, midnight);
    curved(-15, 1, 30, 31, 15, iris);
    curved(-13, 2, 26, 28, 13, dusk);
    for (int s : {-1, 1}) {
      flip = s;
      bevel(3, 29, 11, 7, 3, ink);
      bevel(5, 30, 3, 5, 1, orange);
      bevel(9, 30, 3, 5, 1, gold);
      bevel(2, 14, 9, 8, 3, mist);
      rect(3, 21, 4, 2, violet);
      rect(4, 24, 3, 1, mist);
      rect(7, 23, 2, 1, mist);
      int flap = sleep   ? 2
                 : happy ? -8 + lroundf(3 * sinf(t * 10))
                         : lroundf(1.5f * sinf(phase)) - pulse;
      int fan = happy ? 5 : hear ? 3 : motion.flap();
      if (!sleep)
        flap += s * motion.sway() - motion.flap();
      curved(13 + fan, 4 + flap, 13, 24, 6, ink);
      curved(15 + fan, 5 + flap, 9, 21, 4, midnight);
      curved(15 + fan, 6 + flap, 9, 14, 4, iris);
      bevel(17 + fan, 19 + flap, 3, 5, 1, dusk);
      bevel(21 + fan, 17 + flap, 2, 5, 1, violet);
      sparkle(19 + fan, 15 + flap, 2, cream);
      // Swept ear tufts with bright inner vanes.
      int lift = sleep ? -6 : hear ? 4 : lroundf(sinf(phase + s));
      for (int i = 0; i < 21; ++i) {
        int y = -17 - i * (12 + lift) / 20;
        int h = 26 - i;
        rect(9 + i, y, 1, h, ink);
        if (i < 19) {
          rect(9 + i, y + 2, 1, h - 4, iris);
          rect(9 + i, y + 2, 1, 2, violet);
          rect(9 + i, y + 4, 1, (18 - i) / 2, dusk);
        }
      }
    }
    flip = 1;
    curved(-29, -20, 58, 38, 18, ink);
    curved(-27, -18, 54, 34, 16, iris);
    curved(-25, -18, 50, 28, 14, dusk);
    // A crescent on the forehead sits between the two facial discs.
    curved(-5, -16, 10, 10, 5, gold);
    curved(-2, -17, 8, 8, 4, dusk);
    sparkle(6, -13, 1, cream);
    for (int s : {-1, 1}) {
      flip = s;
      curved(-2, -10, 27, 26, 13, mist);
      curved(-2, -10, 26, 24, 12, cream);
      bevel(14, -11, 7, 4, 2, cream);
      rect(20, -12, 3, 3, cream);
      rect(22, -13, 2, 3, cream);
    }
    flip = 1;
    bevel(-6, 7, 12, 10, 4, cream);
    rect(-2, 16, 4, 3, cream);
    sparkle(0, 24, 2, gold);
  }

  // Keep the catchlights on the same side as the gaze moves.
  const int gaze = think           ? 2
                   : hear          ? 0
                   : motion.gaze() ? motion.gaze()
                                   : lroundf(sinf(1.4f * t));
  const int eyeY = (ember ? -3 : 1) - (think ? 2 : 0);
  const bool owl = index == 3;
  const uint32_t glow = hear     ? gold
                        : goblin ? 0xffc445
                        : ember  ? 0xffcb58
                                 : aqua;
  const bool blink = fmodf(t + index * .37f, 4.4f) < .15f;
  for (int s : {-1, 1}) {
    int x = s * (owl ? 12 : 10);
    int y = eyeY;
    if (sleep || (blink && !happy)) {
      rect(x - 5, y, 3, 2, ink);
      rect(x + 2, y, 3, 2, ink);
      rect(x - 3, y + 2, 6, 2, ink);
    } else if (happy) {
      rect(x - 5, y, 2, 4, ink);
      rect(x + 3, y, 2, 4, ink);
      rect(x - 4, y - 2, 8, 2, ink);
      rect(x - 2, y - 3, 4, 2, ink);
    } else {
      if (owl) {
        curved(x - 9, y - 8, 18, 18, 9, ink);
        curved(x - 8, y - 7, 16, 16, 8, hear ? orange : 0x7a64c2);
        curved(x - 7, y - 6, 14, 14, 7, hear ? gold : violet);
      }
      x += gaze;
      int w = owl ? 6 : 4;
      int h = owl || hear ? 6 : 5;
      curved(x - w, y - h + 1, 2 * w, 2 * h, w, ink);
      bevel(x - 3, y + h - 3, 6, 3, 1,
            hear    ? orange
            : ember ? 0xbf5a3b
                    : 0x238296);
      rect(x - 2, y + h - 2, 4, 2, glow);
      bevel(x - w + 1, y - h + 2, owl ? 4 : 3, owl ? 4 : 3, 1, 0xffffff);
      rect(x + 1, y - 1, 2, 2, 0xffffff);
    }
    int cheek = s * (owl ? 18 : 16);
    bevel(cheek - 3, (ember ? 3 : 8), 6, 3, 1, ember ? 0xed424e : 0xff9487);
  }
  const int mouth = talk ? lroundf(level * 6) : happy ? 4 : 0;
  if (owl) {
    // The lower beak follows the voice envelope.
    bevel(-4, 5, 8, 6 + mouth, 3, ink);
    bevel(-3, 7 + mouth, 6, 3, 1, orange);
    rect(-1, 10 + mouth, 2, 1, orange);
    bevel(-4, 4, 8, 4, 1, gold);
    rect(-2, 7, 4, 2, orange);
    rect(-1, 9, 2, 1, orange);
  } else {
    int y = ember ? 8 : 6;
    if (mouth) {
      curved(-5, y, 10, 2 + mouth, 1 + mouth / 2, ink);
      if (mouth >= 3)
        bevel(-3, y + mouth - 1, 6, 2, 1, 0xff797f);
    } else if (think || sleep) {
      rect(-2, y + 1, 4, 2, ink);
    } else {
      rect(-5, y, 2, 2, ink);
      rect(3, y, 2, 2, ink);
      rect(-3, y + 1, 6, 2, ink);
    }
    if (goblin && !sleep) {
      for (int s : {-1, 1}) {
        flip = s;
        rect(5, y + 1, 4, 4, ink);
        rect(6, y - 1, 2, 5, cream);
        rect(5, y + 1, 4, 2, cream);
      }
      flip = 1;
    }
    if (ember && !think && !sleep) {
      rect(-5, y + 1, 2, 3, 0xfffced);
      rect(3, y + 1, 2, 3, 0xfffced);
    }
  }

  if (hear || talk) {
    for (int s : {-1, 1}) {
      flip = s;
      for (int i = 0; i < 3; ++i) {
        int h = 1 + lroundf((.7f + .3f * sinf(t * 13 + i * 2)) *
                            (i == 1 ? 9 : 6) * level);
        rect((goblin ? 46 : 33) + 4 * i, -h, 2, h * 2, glow);
        rect((goblin ? 46 : 33) + 4 * i, -h, 2, 1, cream);
      }
    }
    flip = 1;
  } else if (think) {
    for (int i = 0; i < 3; ++i) {
      int y = -32 + lroundf(sinf(t * 8 - i));
      int x = (goblin ? -34 : ember ? 34 : 0) - 8 + 6 * i;
      bevel(x, y, 4, 4, 1, int(t * 5) % 3 == i ? cream : violet);
    }
  } else if (happy) {
    sparkle(-37, -9 + lroundf(2 * sinf(phase)), 3, gold);
    sparkle(36, -14, 2, glow);
    sparkle(40, -6, 1, cream);
  } else if (sleep) {
    for (int i = 0; i < 2; ++i) {
      int x = 33 + 6 * i, y = -28 - i * 8 + lroundf(1.5f * sinf(phase + i));
      rect(x, y, 5, 1, violet);
      rect(x, y + 4, 5, 1, violet);
      for (int j = 1; j < 4; ++j)
        rect(x + 4 - j, y + j, 1, 1, violet);
    }
  }
}
