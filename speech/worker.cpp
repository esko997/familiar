// A single warm, local English Whisper decoder. Frames are length-prefixed,
// little-endian 16 kHz mono PCM in, UTF-8 out. No audio or text on disk.
#include "whisper.h"
#include "ggml-backend.h"
#include <cstdint>
#include <cstdio>
#include <string>
#include <vector>

int main() {
    // CPU inference here is slower than the configured fallback service.
    if (!ggml_backend_dev_by_type(GGML_BACKEND_DEVICE_TYPE_GPU) &&
        !ggml_backend_dev_by_type(GGML_BACKEND_DEVICE_TYPE_IGPU)) return 1;
    auto config = whisper_context_default_params();
    config.use_gpu = true;
    auto *ctx = whisper_init_from_file_with_params("distil.bin", config);
    if (!ctx) return 1;
    auto params = whisper_full_default_params(WHISPER_SAMPLING_GREEDY);
    params.n_threads = 4;
    params.language = "en";
    params.greedy.best_of = 1;
    params.no_context = true;
    params.no_timestamps = true;
    params.print_progress = params.print_realtime = false;
    params.print_timestamps = params.print_special = false;

    uint32_t bytes;
    while (std::fread(&bytes, sizeof(bytes), 1, stdin) == 1) {
        if (bytes < 10666 || bytes > 60 * 16000 * sizeof(int16_t) || bytes % 2) return 2;
        std::vector<int16_t> pcm(bytes / 2);
        if (std::fread(pcm.data(), 1, bytes, stdin) != bytes) return 2;
        std::vector<float> samples;
        samples.reserve(pcm.size());
        for (auto value : pcm) samples.push_back(value / 32768.0f);
        if (whisper_full(ctx, params, samples.data(), int(samples.size()))) return 3;
        std::string text;
        for (int i = 0; i < whisper_full_n_segments(ctx); ++i)
            text += whisper_full_get_segment_text(ctx, i);
        if (text.size() > 4096) return 4;
        uint32_t size = uint32_t(text.size());
        if (std::fwrite(&size, sizeof(size), 1, stdout) != 1 ||
            std::fwrite(text.data(), 1, size, stdout) != size ||
            std::fflush(stdout)) return 5;
    }
    whisper_free(ctx);
    return 0;
}
