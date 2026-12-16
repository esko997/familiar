#pragma once

enum class Pick {
  None,
  Previous,
  Next,
  Quieter,
  Louder,
  Preview,
  Save,
  Cancel
};

namespace picker_ui {
// Full touch targets in LCD pixels. The painted keys sit slightly inside.
struct Key {
  Pick action;
  int x, y, w, h;
};
constexpr Key keys[] = {
    {Pick::Previous, 0, 68, 72, 56}, {Pick::Next, 248, 68, 72, 56},
    {Pick::Quieter, 0, 128, 72, 56}, {Pick::Louder, 248, 128, 72, 56},
    {Pick::Cancel, 0, 190, 88, 50},  {Pick::Preview, 92, 190, 136, 50},
    {Pick::Save, 232, 190, 88, 50},
};
} // namespace picker_ui

static inline Pick pickAt(int x, int y) {
  for (const auto &key : picker_ui::keys)
    if (x >= key.x && x < key.x + key.w && y >= key.y && y < key.y + key.h)
      return key.action;
  return Pick::None;
}
