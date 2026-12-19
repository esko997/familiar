// Optional native inference helper. One unprivileged process, stdio only.
// Each packet is a little-endian uint32 size followed by that many bytes.
#include "c-api.h"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int input(void *buf, uint32_t cap) {
  uint32_t n;
  if (!fread(&n, sizeof n, 1, stdin) || n > cap || fread(buf, 1, n, stdin) != n)
    return -1;
  return (int)n;
}
static int output(const void *buf, uint32_t n) {
  return fwrite(&n, sizeof n, 1, stdout) == 1 &&
         fwrite(buf, 1, n, stdout) == n && fflush(stdout) == 0;
}

static int listen_pcm(void) {
  SherpaOnnxOnlineRecognizerConfig cfg = {0};
  cfg.feat_config.sample_rate = 16000;
  cfg.feat_config.feature_dim = 80;
  cfg.model_config.num_threads = 2;
  cfg.model_config.provider = "cpu";
  cfg.model_config.tokens = "tokens.txt";
  cfg.decoding_method = "greedy_search";
  cfg.model_config.transducer.encoder = "encoder.onnx";
  cfg.model_config.transducer.decoder = "decoder.onnx";
  cfg.model_config.transducer.joiner = "joiner.onnx";
  const SherpaOnnxOnlineRecognizer *model =
      SherpaOnnxCreateOnlineRecognizer(&cfg);
  if (!model)
    return 1;
  const SherpaOnnxOnlineStream *stream = SherpaOnnxCreateOnlineStream(model);
  if (!stream)
    return 1;
  int16_t pcm[4096];
  float frames[8000];
  memset(frames, 0, sizeof frames);
  SherpaOnnxOnlineStreamAcceptWaveform(stream, 16000, frames, 3200);
  for (;;) {
    int n = input(pcm, sizeof pcm);
    if (n < 0 || n % 2)
      break;
    if (n) {
      for (int i = 0; i < n / 2; i++)
        frames[i] = pcm[i] / 32768.f;
      SherpaOnnxOnlineStreamAcceptWaveform(stream, 16000, frames, n / 2);
    } else {
      memset(frames, 0, sizeof frames);
      SherpaOnnxOnlineStreamAcceptWaveform(stream, 16000, frames, 8000);
      SherpaOnnxOnlineStreamInputFinished(stream);
    }
    while (SherpaOnnxIsOnlineStreamReady(model, stream))
      SherpaOnnxDecodeOnlineStream(model, stream);
    const SherpaOnnxOnlineRecognizerResult *res =
        SherpaOnnxGetOnlineStreamResult(model, stream);
    if (!res)
      break;
    int ok = output(res->text, strlen(res->text));
    SherpaOnnxDestroyOnlineRecognizerResult(res);
    if (!ok)
      break;
    if (!n) {
      SherpaOnnxDestroyOnlineStream(stream);
      stream = SherpaOnnxCreateOnlineStream(model);
      if (!stream)
        return 1;
      SherpaOnnxOnlineStreamAcceptWaveform(stream, 16000, frames, 3200);
    }
  }
  SherpaOnnxDestroyOnlineStream(stream);
  SherpaOnnxDestroyOnlineRecognizer(model);
  return 0;
}

static int say(const char *model) {
  SherpaOnnxOfflineTtsConfig cfg = {0};
  cfg.model.num_threads = 2;
  cfg.model.provider = "cpu";
  cfg.max_num_sentences = 1;

  cfg.model.vits.model = model;
  cfg.model.vits.tokens = "tokens.txt";
  cfg.model.vits.data_dir = "espeak-ng-data";
  const SherpaOnnxOfflineTts *tts = SherpaOnnxCreateOfflineTts(&cfg);
  if (!tts)
    return 1;
  unsigned char data[2050];
  int n;
  while ((n = input(data, sizeof data - 1)) > 0) {
    data[n] = 0;
    SherpaOnnxGenerationConfig gen = {0};
    gen.speed = 1.f;
    gen.silence_scale = 1.f;
    gen.sid = 0;
    const SherpaOnnxGeneratedAudio *audio =
        SherpaOnnxOfflineTtsGenerateWithConfig(tts, (char *)data, &gen, NULL,
                                               NULL);
    if (!audio || audio->sample_rate != 22050 || audio->n <= 0 ||
        audio->n > 6000000)
      break;
    int16_t *pcm = malloc(2 * audio->n);
    if (!pcm)
      return 1;
    for (int i = 0; i < audio->n; i++) {
      float v = audio->samples[i];
      pcm[i] = (int16_t)(32767.f * (v > 1 ? 1 : v < -1 ? -1 : v));
    }
    int ok = output(pcm, 2 * audio->n);
    free(pcm);
    SherpaOnnxDestroyOfflineTtsGeneratedAudio(audio);
    if (!ok)
      break;
  }
  SherpaOnnxDestroyOfflineTts(tts);
  return 0;
}
int main(int argc, char **argv) {
  if (argc != 2)
    return 2;
  if (!strcmp(argv[1], "listen"))
    return listen_pcm();
  if (!strcmp(argv[1], "piper"))
    return say("en_US-lessac-medium.onnx");
  if (!strcmp(argv[1], "voice"))
    return say("voice.onnx");
  return 2;
}
