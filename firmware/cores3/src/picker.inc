#include "picker.h"
#include "review.h"

void Companion::picker(uint8_t index, uint8_t volume, const char *name,
                       const char *voice, const char *notice, bool quick,
                       bool available) {
  nod = 0;
  const float t = millis() * .001f;
  scene(t, index);
  face(t, Mode::Ready, 0.f, index);
  ox = oy = 0;
  flip = 1;

  const uint32_t accents[] = {aqua, 0xb4f78a, gold, 0xd5b7ff, 0xb4ec5a};
  static_assert(sizeof accents / sizeof accents[0] == profileCount,
                "One accent per companion");
  const uint32_t accent = accents[index];
  const uint32_t panel = 0x1b2b4d, edge = 0x809ac6;
  auto speaker = [&](int x, int y, uint32_t color) {
    rect(x, y - 2, 3, 4, color);
    for (int i = 0; i < 4; ++i)
      rect(x + 3 + i, y - 2 - i, 1, 4 + 2 * i, color);
  };

  // Name and position in the character carousel.
  rect(0, 0, 160, 17, ink);
  bevel(2, 2, 45, 18, 3, accent);
  bevel(3, 3, 43, 16, 2, panel);
  image.setFont(&fonts::Font2);
  image.setTextSize(1);
  image.setTextDatum(middle_center);
  image.setTextColor(rgb(accent));
  image.drawString("Updates", 49, 22);
  image.setTextColor(rgb(cream));
  bevel(111, 2, 47, 18, 3, volume ? gold : edge);
  bevel(112, 3, 45, 16, 2, panel);
  char level[16];
  if (volume)
    snprintf(level, sizeof level, "Volume %u/10", volume);
  else
    strcpy(level, "Muted");
  image.drawString(level, 269, 15);
  image.setTextDatum(middle_center);
  image.setFont(&fonts::Font0);
  image.setTextSize(2);
  image.setTextColor(rgb(cream));
  image.drawString(name, 160, 10);
  for (int i = 0; i < int(profileCount); ++i)
    rect(80 - int(profileCount) * 7 / 2 + 7 * i, 10, 5, 1,
         i == index ? accent : shade);
  if (available) {
    bevel(53, 12, 54, 8, 2, quick ? gold : accent);
    image.setFont(&fonts::Font0);
    image.setTextSize(1);
    image.setTextColor(rgb(ink));
    image.drawString(quick ? "Fast voice" : "Character voice", 160, 32);
  }
  speaker(115, 15, volume ? gold : edge);
  for (int i = 0; i < 10; ++i)
    rect(125 + 3 * i, 12, 2, 5, i < volume ? gold : shade);

  rect(0, 94, 160, 26, ink);
  for (const auto &key : picker_ui::keys) {
    const Pick action = key.action;
    const bool arrow = action == Pick::Previous || action == Pick::Next;
    const bool sound = action == Pick::Quieter || action == Pick::Louder;
    const bool save = action == Pick::Save, preview = action == Pick::Preview;

    // Convert to the scene's 2x grid, leaving clearance around the side keys.
    const int inset = arrow || sound ? 3 : 1;
    const int x = key.x / 2 + inset, y = key.y / 2 + 1;
    const int w = key.w / 2 - 2 * inset, h = key.h / 2 - 2;
    const int cx = x + w / 2, cy = y + h / 2;
    bevel(x, y, w, h, 3, save || preview ? accent : edge);
    if (!save)
      bevel(x + 1, y + 1, w - 2, h - 2, 2, panel);
    rect(x + 3, y + h - 2, w - 6, 1, save ? shade : ink);

    if (arrow) {
      const int direction = action == Pick::Next ? 1 : -1;
      for (int i = -6; i <= 6; ++i)
        rect(cx - 2 + direction * (3 - abs(i)), cy + i, 4, 1, accent);
    } else if (sound) {
      const bool plus = action == Pick::Louder;
      const uint32_t color = (plus ? volume == 10 : volume == 0) ? edge : gold;
      speaker(cx - 10, cy, color);
      rect(cx + 1, cy - 1, 8, 2, color);
      if (plus)
        rect(cx + 4, cy - 4, 2, 8, color);
    } else {
      image.setFont(&fonts::Font0);
      image.setTextSize(2);
      image.setTextColor(rgb(save ? ink : cream));
      if (preview) {
        for (int i = 0; i < 5; ++i)
          rect(cx - 25 + i, cy - 9 + i, 1, 10 - i * 2, accent);
        image.drawString("Preview", 2 * cx + 10, 2 * cy - 8);
        char subtitle[20];
        snprintf(subtitle, sizeof subtitle, "Voice  %s", voice);
        const char *detail = notice && *notice ? notice : subtitle;
        image.setFont(&fonts::Font2);
        image.setTextSize(1);
        if (image.textWidth(detail) > 2 * w - 10)
          image.setFont(&fonts::Font0);
        image.setTextColor(rgb(accent));
        image.drawString(detail, 2 * cx, 2 * cy + 9);
      } else {
        image.drawString(save ? "Save" : "Cancel", 2 * cx, 2 * cy);
      }
    }
  }
  image.pushSprite(0, 0);
}

void Companion::firmware(ota::Page page, const String &line) {
  using ota::Page;
  bool available = page == Page::Available;
  bool locked = !available && page != Page::Idle;
  scene(millis() * .001f, 0);
  bevel(6, 6, 148, 76, 5, shade);
  bevel(7, 7, 146, 74, 5, ink);
  image.setTextDatum(middle_center);
  image.setFont(&fonts::Font0);
  image.setTextSize(2);
  image.setTextColor(rgb(aqua));
  image.drawString("FIRMWARE", 160, 34);
  image.setFont(&fonts::Font2);
  image.setTextSize(1);
  image.setTextColor(rgb(cream));
  image.drawString("Installed   " FAMILIAR_VERSION, 160, 59);
  rect(16, 38, 128, 1, shade);
  image.setFont(&fonts::Font0);
  image.setTextSize(2);
  String status = available ? "New version " + line : line;
  if (image.textWidth(status) > 270) {
    image.setFont(&fonts::Font2);
    image.setTextSize(1);
  }
  image.setTextColor(rgb(available ? gold : cream));
  image.drawString(status, 160, 103);
  image.setFont(&fonts::Font2);
  image.setTextSize(1);
  image.setTextColor(rgb(0xafc8f0));
  image.drawString(locked      ? "Keep power connected"
                   : available ? "Install restarts your companion"
                               : "Updates come from Familiar",
                   160, 138);
  auto key = [&](int x, int w, const char *title, bool primary) {
    bevel(x, 88, w, 29, 4, locked ? shade : primary ? aqua : cream);
    image.setFont(&fonts::Font0);
    image.setTextSize(2);
    image.setTextColor(rgb(locked ? 0xaab9d3 : ink));
    image.drawString(title, 2 * x + w, 205);
  };
  key(3, 60, "Back", false);
  key(71, 86, locked ? "Wait" : available ? "Install" : "Check", true);
  image.pushSprite(0, 0);
}

size_t Companion::review(const String &text, size_t start, unsigned seconds,
                         const char *title, const char *primary,
                         const char *secondary) {
  ox = oy = 0;
  flip = 1;
  image.fillScreen(rgb(ink));
  image.setFont(&fonts::Font0);
  image.setTextSize(2);
  image.setTextDatum(middle_left);
  image.setTextColor(rgb(aqua));
  image.drawString(title, 14, 21);
  char clock[8];
  snprintf(clock, sizeof clock, "%us", seconds);
  image.setTextDatum(middle_right);
  image.setTextColor(rgb(seconds > 10 ? gold : orange));
  image.drawString(clock, 306, 21);

  bevel(4, 20, 152, 67, 4, 0x1b2b4d);
  image.setFont(&fonts::Font2);
  image.setTextSize(1);
  image.setTextColor(rgb(cream));
  image.setTextDatum(middle_left);
  // Long unbroken labels can span lines. Only the last page gets the
  // affirmative action. The input is the display-safe ASCII form.
  for (int row = 0; row < 7 && start < text.length(); ++row) {
    size_t end = start, space = start;
    int width = 0;
    while (end < text.length()) {
      width += image.textWidth(text.substring(end, end + 1));
      if (width > 284 && end > start)
        break;
      if (text[end] == ' ')
        space = end;
      ++end;
    }
    if (end < text.length() && space > start)
      end = space;
    image.drawString(text.substring(start, end), 18, 53 + row * 18);
    start = end;
    while (start < text.length() && text[start] == ' ')
      ++start;
  }
  const bool more = start < text.length();
  image.setFont(&fonts::Font0);
  image.setTextSize(2);
  image.setTextColor(rgb(ink));
  image.setTextDatum(middle_center);
  using B = ReviewButtons;
  auto button = [&](int x, int w, uint32_t color, const char *label) {
    bevel(x / 2, B::top / 2, w / 2, B::height / 2, 4, color);
    image.drawString(label, x + w / 2, B::top + B::height / 2);
  };
  button(B::left, B::leftWidth, cream, secondary);
  button(B::right, B::rightWidth, more ? gold : aqua, more ? "More" : primary);
  image.pushSprite(0, 0);
  return more ? start : 0;
}
