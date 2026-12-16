#include "../src/audio.h"
#include <cassert>
#include <fstream>
#include <vector>

int main(int argc, char **argv) {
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
