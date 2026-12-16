#include "../src/audio.h"
#include "../src/ota.h"
#include "../src/picker.h"
#include "../src/profiles.h"
#include <cassert>
#include <fstream>
#include <vector>

int main(int argc, char **argv) {
  Choice choice;
  assert(choice.index == 0 && choice.volume == 5 && choice.gain() == 104);
  choice.step(-1);
  assert(choice.index == profileCount - 1);
  choice.step(1);
  assert(choice.index == 0);
  for (uint8_t i = 0; i < profileCount; ++i)
    for (uint8_t v = 0; v <= 10; ++v) {
      choice.index = i;
      choice.volume = v;
      assert(Choice::unpack(choice.packed()).packed() == choice.packed());
      assert(bool(choice.gain()) == bool(v));
    }
  assert(Choice::unpack(0xffff).packed() == Choice().packed());
  assert(Choice::unpack(profileCount).packed() == Choice().packed());
  assert(Choice::unpack(11 << 8).packed() == Choice().packed());
  DoubleTap taps;
  assert(!taps.release(0) && taps.waiting(380) && taps.release(380));
  assert(!taps.pending() && !taps.release(400) && !taps.release(781));
  taps.clear();
  assert(!taps.release(790));
  assert(!taps.release(UINT32_MAX - 99) && taps.release(280));
  for (const auto &key : picker_ui::keys) {
    assert(pickAt(key.x, key.y) == key.action);
    assert(pickAt(key.x + key.w - 1, key.y + key.h - 1) == key.action);
    assert(pickAt(key.x + key.w, key.y) != key.action);
    assert(pickAt(key.x, key.y + key.h) != key.action);
  }
  assert(pickAt(160, 110) == Pick::None && pickAt(-1, 215) == Pick::None);
  assert(pickAt(49, 22) == Pick::Updates);
  assert(pickAt(270, 22) == Pick::Mute);
  assert(pickAt(219, 22) == Pick::None);
  assert(pickAt(270, 52) == Pick::None);
  assert(updateAt(200, 200) == UpdateButton::Action);
  assert(updateAt(120, 210) == UpdateButton::Back);
  assert(updateAt(133, 220) == UpdateButton::None);
  assert(updateAt(200, 170) == UpdateButton::None);
  uint8_t manifest[ota::headerSize] = {};
  memcpy(manifest, "FAM3OTA1", 8);
  manifest[11] = 1;
  manifest[14] = 4;
  manifest[48] = 71;
  assert(ota::wellFormed(manifest, 128, 1024));
  assert(!ota::wellFormed(manifest, 128, 1023));
  for (size_t len = 0; len < 128; ++len)
    assert(!ota::wellFormed(manifest, len, 1024));
  for (int i : {0, 8, 12, 48, 127}) {
    manifest[i] ^= 0xff;
    assert(!ota::wellFormed(manifest, 128, 1024));
    manifest[i] ^= 0xff;
  }
  using namespace audio;
  Clip out;
  uint8_t bytes[96] = {};
  assert(!wrap(bytes, 0) && !wrap(bytes, limit + 1));
  assert(wrap(bytes, 8) == 60);
  assert(get(bytes + 4) == 52 && get(bytes + 28) == 32000);
  assert(parse(bytes, 60, out));
  assert(out.count == 8 && out.rate == 16000 &&
         out.pcm == reinterpret_cast<int16_t *>(bytes + 44));
  out.pcm[0] = -32768;
  assert(level(out.pcm, out.count) == 32768);
  for (size_t n = 0; n < 60; n++)
    assert(!parse(bytes, n, out));
  bytes[22] = 2;
  assert(!parse(bytes, 60, out)); // stereo
  wrap(bytes, 8);
  bytes[34] = 8;
  assert(!parse(bytes, 60, out)); // wrong bit depth
  wrap(bytes, 8);
  put(bytes + 40, 15);
  assert(!parse(bytes, 60, out)); // partial sample
  wrap(bytes, 8);
  memmove(bytes + 46, bytes + 36, 24);
  memcpy(bytes + 36, "LIST", 4);
  put(bytes + 40, 1);
  put(bytes + 4, UINT32_MAX);
  put(bytes + 50, UINT32_MAX);
  put(bytes + 24, 24000);
  assert(parse(bytes, 70, out) && out.count == 8 && out.rate == 24000);
  put(bytes + 40, UINT32_MAX);
  assert(!parse(bytes, 70, out));
  if (argc > 1) {
    std::ifstream file(argv[1], std::ios::binary);
    std::vector<uint8_t> data((std::istreambuf_iterator<char>(file)), {});
    assert(parse(data.data(), data.size(), out));
    assert(out.rate == 24000 && out.count && level(out.pcm, out.count) > 100);
  }
}
