#include "../src/audio.h"
#include "../src/idle.h"
#include "../src/interaction.h"
#include "../src/motion.h"
#include "../src/ota.h"
#include "../src/picker.h"
#include "../src/profiles.h"
#include "../src/review.h"
#include "../src/spoken.h"
#include "../src/stream.h"
#include <cassert>
#include <fstream>
#include <vector>

static void reviewTest() {
  Attention attention = Attention::parse("watch+pending", 13);
  assert(attention.watch && attention.input);
  attention = Attention::parse("watch", 5);
  assert(attention.watch && !attention.input);
  attention = Attention::parse("pending", 7);
  assert(!attention.watch && attention.input);
  for (auto value :
       {"", "clear", "unavailable", "watch+", "watch+pen", "watch pending"}) {
    attention = Attention::parse(value, strlen(value));
    assert(!attention.watch && !attention.input);
  }

  assert(ActionTicket::valid("01234567-89AB-4cde-9abc-def012345678"));
  for (const char *bad : {"", "confirm", "01234567-89ab-4cde-9abc-def01234567/",
                          "01234567_89ab-4cde-9abc-def012345678",
                          "01234567-89ab-4cde-9abc-def012345678/confirm"})
    assert(!ActionTicket::valid(bad));
  assert(!ActionTicket::valid(nullptr));

  ActionTicket ticket{};
  const uint32_t start = UINT32_MAX - 250;
  ticket.received = start;
  assert(ticket.secondsLeft(start) == 60);
  assert(ticket.secondsLeft(start + 1000) == 59);
  assert(ticket.secondsLeft(start + 59999) == 1);
  assert(!ticket.secondsLeft(start + 60000));

  using K = ReviewButtons::Key;
  ReviewButtons b;
  b.reset(start);
  // A press carried over from the previous screen cannot submit.
  assert(b.sample(start + 500, true, false, 235, 205) == K::None);
  assert(b.sample(start + 600, false, false, 235, 205) == K::None);
  assert(b.sample(start + 700, true, true, 235, 205) == K::None);
  assert(b.sample(start + 800, false, false, 235, 205) == K::Primary);
  assert(b.sample(start + 810, false, false, 235, 205) == K::None);
  // A fresh More page ignores the second tap of a double tap.
  b.reset(1000);
  b.sample(1350, false, false, 200, 205);
  b.sample(1400, true, true, 200, 205);
  assert(b.sample(1600, false, false, 200, 205) == K::None);
  // Dragging out and back, or pressing between controls, cannot submit.
  b.sample(1700, true, true, 200, 205);
  b.sample(1800, true, false, 65, 205);
  b.sample(1900, true, false, 200, 205);
  assert(b.sample(2000, false, false, 200, 205) == K::None);
  b.sample(2100, true, true, 142, 205);
  assert(b.sample(2200, false, false, 142, 205) == K::None);
  b.sample(2300, true, true, 70, 205);
  assert(b.sample(2400, false, false, 70, 205) == K::Secondary);
  b.sample(2500, true, true, 80, 98);
  assert(b.sample(2700, true, false, 80, 98) == K::None);
  assert(b.sample(2900, true, false, 80, 98) == K::Edit);
  assert(b.sample(3000, false, false, 235, 205) == K::None);
  b.sample(3100, true, true, 100, 85);
  assert(b.sample(3600, true, false, 235, 205) == K::None);
  assert(b.sample(3650, false, false, 235, 205) == K::None);

  char glyph[12];
  assert(reviewGlyph("a", glyph) == 1 && !strcmp(glyph, "a"));
  assert(reviewGlyph("’", glyph) == 3 && !strcmp(glyph, "'"));
  assert(reviewGlyph("é", glyph) == 2 && !strcmp(glyph, "[U+00E9]"));
  assert(reviewGlyph("📖", glyph) == 4 && !strcmp(glyph, "[U+1F4D6]"));
  assert(reviewGlyph("\xe2", glyph) == 1 && !strcmp(glyph, "[?]"));
}

int main(int argc, char **argv) {
  reviewTest();
  uint8_t frame[16]{};
  audio::put(frame, 12);
  assert(spoken::offset(frame, 16) == 16);
  assert(!spoken::offset(frame, 15) && !spoken::offset(frame, 3));
  audio::put(frame, UINT32_MAX);
  assert(!spoken::offset(frame, 16));
  audio::put(frame, 3);
  assert(!spoken::offset(frame, 16));
  assert(spoken::validCut("hi! there", 9, 3));
  assert(spoken::validCut("hi! there", 9, 9));
  assert(!spoken::validCut("hi! there", 9, 2));
  assert(!spoken::validCut("hi! there", 9, 10));
  std::string sentence = "A forager bee returns to the hive and performs a "
                         "figure-eight movement on the comb.";
  std::string rest = sentence + " " + std::string(310, 'x');
  assert(spoken::nextClip(rest.data(), rest.size()) == sentence.size());
  assert(spoken::nextClip(sentence.data(), sentence.size()) == sentence.size());
  rest = std::string(80, 'a') + ", " + std::string(72, 'b') +
         ". More words follow this sentence.";
  assert(spoken::nextClip(rest.data(), rest.size()) == 81);
  for (size_t size = 1; size <= rest.size(); ++size) {
    size_t cut = spoken::nextClip(rest.data(), size);
    assert(cut && spoken::validCut(rest.data(), size, cut));
  }
  Idle idle;
  const uint32_t start = UINT32_MAX - 10000;
  idle.activity(start);
  assert(idle.stage(start + 29999) == Idle::Stage::Awake);
  assert(idle.stage(start + 30000) == Idle::Stage::Dim);
  assert(idle.stage(start + 89999) == Idle::Stage::Dim);
  assert(idle.stage(start + 90000) == Idle::Stage::Off);
  assert(!idle.moved(NAN, 1, 0, 0, 0, 0));
  assert(!idle.moved(0, 1, 0, 0, 0, 0));
  assert(!idle.moved(.02f, .97f, .01f, 1, -2, 0));
  assert(!idle.moved(.09f, 1, 0, 0, 0, 0));
  assert(idle.moved(.14f, 1, 0, 0, 0, 0));
  assert(idle.moved(.14f, 1, 0, 0, -28, 0));
  idle.activity(start + 90001);
  assert(idle.stage(start + 90002) == Idle::Stage::Awake);
  Battery battery;
  battery.update(100, 5000);
  assert(battery.usb && battery.pixels() == 22);
  battery.update(1, 0);
  assert(!battery.usb && battery.pixels() == 1);
  battery.update(255, 0);
  assert(battery.percent == -1 && !battery.pixels());
  StopLatch stop;
  assert(!stop.cancelled() && !stop.swallow(999));
  stop.stop(true, UINT32_MAX - 100);
  assert(stop.cancelled() && stop.swallow(100));
  assert(stop.discard(false) && stop.discard(false) && stop.cancelled());
  assert(stop.discard(true) && !stop.cancelled() && !stop.discard(true));
  assert(stop.swallow(532) && !stop.swallow(982));
  stop.stop(false, 1000);
  assert(!stop.cancelled() && stop.swallow(1010));
  std::string intro =
      "The moon takes just over twenty-seven days to move around Earth.";
  std::string longAnswer =
      intro + " The moon also rotates once during every orbit, which is why "
              "the same side always faces our planet.";
  assert(speechBreak(longAnswer.data(), longAnswer.size()) == intro.size());
  assert(!speechBreak(intro.data(), intro.size()));
  std::string uneven = intro + " " + longAnswer;
  assert(speechBreak(uneven.data(), uneven.size()) == 2 * intro.size() + 1);
  for (const char *part : {"U.S. weather", "Dr. Huang", "3.14", "café"}) {
    std::string line =
        std::string(80, 'a') + " " + part + std::string(100, 'b');
    assert(!speechBreak(line.data(), line.size()));
  }
  Motion m;
  for (uint32_t t = 0; t < 1200; t += 60)
    m.step(t, 0.7f, 0.f, 0.f);
  assert(m.horizontal() < -6 && m.gaze() < 0);
  m.step(1200, 0, 0, 160);
  assert(m.flap() == 4);
  m.step(1230, NAN, 0, 0);
  for (uint32_t t = 1300; t < 4000; t += 110)
    m.step(t, 0, 0, 0);
  assert(!m.horizontal() && !m.vertical() && !m.sway() && !m.flap());
  for (uint32_t t = 4000; t < 10000; t += 60) {
    float sign = (t / 300) % 2 ? 1.f : -1.f;
    m.step(t, sign * 4, sign * 4, sign * 500);
    assert(abs(m.horizontal()) <= 11 && abs(m.vertical()) <= 3 &&
           abs(m.sway()) <= 3);
  }
  PlaybackBuffer batch;
  PlaybackSlots slots;
  for (size_t i = 0; i < 128; i++) {
    assert(slots.offset() == (i % 8) * PlaybackSlots::size);
    slots.advance();
  }
  assert(!batch.append(2) && !batch.begin(0, 128, 256));
  assert(!batch.begin(16000, 15, 256) && !batch.begin(16000, 300, 256));
  assert(batch.begin(22050, 24578, 24580));
  assert(!batch.begin(24000, 10, 24580) && !batch.append(8193));
  assert(batch.append(8192) && batch.take() == 8192);
  assert(batch.append(8192) && batch.take() == 8192);
  assert(batch.append(8192) && batch.take() == 0);
  assert(!batch.append(4) && batch.append(2) && batch.take() == 8194);
  assert(!batch.begin(24000, 4, 24580));
  assert(batch.begin(24000, 2, 24580) && batch.append(2) && batch.take() == 2);
  assert(pressAction(0, true) == PressAction::Buffer);
  assert(pressAction(199, true) == PressAction::Buffer);
  assert(pressAction(199, false) == PressAction::Tap);
  assert(pressAction(200, false) == PressAction::Tap);
  assert(pressAction(200, true) == PressAction::Hold);
  Capture capture;
  capture.start(4 * audio::frame * sizeof(int16_t));
  assert(capture.complete.load() == 5120 && !capture.released.load());
  capture.finish(0);
  capture.start();
  assert(!capture.complete.load() && !capture.released.load());
  capture.finish(5120);
  assert(capture.complete.load() == 5120 && capture.released.load());
  uint8_t key[] = {1, 5, 7, 2};
  uint8_t raw[5120] = {}, encoded[5128] = {};
  assert(wire::frame(encoded, 2, raw, 5120, key) == 5128);
  assert(encoded[0] == 130 && encoded[1] == 254 && encoded[2] == 20 &&
         encoded[3] == 0);
  for (int i = 0; i < 5120; ++i)
    assert(encoded[i + 8] == key[i % 4]);
  assert(wire::frame(encoded, 1, (const uint8_t *)"end", 3, key) == 9);
  assert(encoded[0] == 129 && encoded[1] == 131 && (encoded[6] ^ 1) == 'e');
  Choice fast;
  for (uint8_t i = 0; i < profileCount; ++i) {
    fast.index = i;
    fast.quick = false;
    assert(!strcmp(resolveProfile(fast, 255).id, profiles[i].id));
    fast.quick = true;
    assert(!strcmp(resolveProfile(fast, 0).id, profiles[i].id));
    assert(!strcmp(resolveProfile(fast, 1).id, "piper_lessac"));
    auto resolved = resolveProfile(fast, 1 | (1 << i));
    assert(!strcmp(resolved.name, profiles[i].name));
    assert(!strcmp(resolved.id, profiles[i].fastId));
    for (uint8_t j = 0; j < i; ++j)
      assert(strcmp(resolved.id, profiles[j].fastId));
  }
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
      choice.quick = true;
      assert(Choice::unpack(choice.packed()).quick);
      choice.quick = false;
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
  assert(pickAt(160, 22) == Pick::Speed);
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
  assert(!atLimit(15 * sampleRate, 15000));
  assert(!atLimit(limit - audio::frame, 59999));
  assert(atLimit(limit, 59999) && atLimit(limit - audio::frame, 60000));
  assert(wrap(bytes, limit) == 1920044 && get(bytes + 40) == 1920000);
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
  put(bytes + 24, 22050);
  assert(parse(bytes, 70, out) && out.count == 8 && out.rate == 22050);
  put(bytes + 24, 24000);
  assert(parse(bytes, 70, out) && out.count == 8 && out.rate == 24000);
  put(bytes + 40, UINT32_MAX);
  assert(!parse(bytes, 70, out));
  if (argc > 1) {
    std::ifstream file(argv[1], std::ios::binary);
    std::vector<uint8_t> data((std::istreambuf_iterator<char>(file)), {});
    assert(parse(data.data(), data.size(), out));
    assert((out.rate == 24000 || out.rate == 22050) && out.count &&
           level(out.pcm, out.count) > 100);
  }
}
