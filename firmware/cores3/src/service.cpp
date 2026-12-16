#include "service.h"
#include <ArduinoJson.h>
#include <HTTPClient.h>
#include <Preferences.h>
#include <WiFiClientSecure.h>
#include <sys/time.h>

Settings settings{};
uint8_t *sound = nullptr;
audio::Clip clip;
StopLatch stopLatch;
QueueHandle_t requests, updates;

namespace {
char conversation[37]{};
uint8_t *jsonBuffer;
constexpr size_t jsonLimit = 65536;

bool valid(const Settings &cfg) {
  IPAddress ip;
  return cfg.ssid[0] && cfg.pass[0] && cfg.port && cfg.name[0] &&
         ip.fromString(cfg.address) && strlen(cfg.token) >= 32 &&
         !strpbrk(cfg.token, "\r\n ") &&
         strstr(cfg.cert, "-----BEGIN CERTIFICATE-----");
}

template <size_t N> bool copyField(char (&dest)[N], const char *src) {
  if (!src || strlen(src) >= N)
    return false;
  strcpy(dest, src);
  return true;
}

// The transport connects to a fixed address. Verify the provisioned DNS SAN
// against the private trust anchor even on networks without a DNS record.
class Transport final : public WiFiClientSecure {
public:
  using WiFiClientSecure::connect;
  uint8_t connected() override {
    if (stopLatch.cancelled()) {
      stop();
      return 0;
    }
    return WiFiClientSecure::connected();
  }
  int connect(const char *, uint16_t port, int32_t timeout) override {
    IPAddress ip;
    if (!ip.fromString(settings.address))
      return 0;
    _timeout = timeout;
    return WiFiClientSecure::connect(ip, port, settings.name, settings.cert,
                                     nullptr, nullptr);
  }
};

class Sink final : public Stream {
  uint8_t *out;
  size_t availableSpace;

public:
  Sink(uint8_t *dst, size_t cap) : out(dst), availableSpace(cap) {}
  size_t write(const uint8_t *p, size_t n) override {
    if (stopLatch.cancelled() || n > availableSpace)
      return 0;
    memcpy(out, p, n);
    out += n;
    availableSpace -= n;
    return n;
  }
  size_t write(uint8_t c) override { return write(&c, 1); }
  int read() override { return -1; }
  int peek() override { return -1; }
  int available() override { return 0; }
  void flush() override {}
};

void sendUpdate(Mode mode, const char *message, bool done = false,
                audio::Clip segment = {}) {
  Update e{};
  e.mode = mode;
  e.segment = segment;
  e.done = done;
  strlcpy(e.message, message, sizeof e.message);
  xQueueSend(updates, &e, portMAX_DELAY);
}
void firmwareUpdate(ota::Page page, const char *message, bool done = true) {
  Update e{};
  e.page = page;
  e.done = done;
  strlcpy(e.message, message, sizeof e.message);
  xQueueSend(updates, &e, portMAX_DELAY);
}
void fail(const char *message) { sendUpdate(Mode::Error, message, true); }

const char *failure;
int call(const char *path, const uint8_t *body = nullptr, size_t len = 0,
         bool wavIn = false, uint8_t *binaryOut = nullptr) {
  failure = "Wi-Fi disconnected";
  if (stopLatch.cancelled() || !WiFi.isConnected())
    return 0;
  Transport tls;
  tls.setHandshakeTimeout(10);
  HTTPClient http;
  failure = "Check server and TLS";
  if (!http.begin(tls, settings.address, settings.port, path, true))
    return 0;
  http.setReuse(false);
  http.setConnectTimeout(6500);
  http.setTimeout(64000);
  http.setFollowRedirects(HTTPC_DISABLE_FOLLOW_REDIRECTS);
  http.addHeader("Authorization", String("Bearer ") + settings.token);
  if (body)
    http.addHeader("Content-Type", wavIn ? "audio/wav" : "application/json");
  if (stopLatch.cancelled())
    return 0;
  const int status =
      body ? http.POST(const_cast<uint8_t *>(body), len) : http.GET();
  int got = 0;
  if (status == 200) {
    int size = http.getSize();
    size_t cap = binaryOut ? audio::capacity : jsonLimit;
    failure = "Reply too large";
    if (size > 0 && size_t(size) <= cap) {
      Sink sink(binaryOut ? binaryOut : jsonBuffer, cap);
      got = http.writeToStream(&sink);
      if (got != size) {
        failure = "Incomplete response";
        got = 0;
      }
    }
  } else if (status == 401)
    failure = "Check Familiar token";
  else if (status == 429)
    failure = "Busy! Please try again";
  else if (status == 404 && !strncmp(path, "/v1/firmware/", 13))
    failure = "No release published";
  else if (status == 404) {
    conversation[0] = 0;
    failure = "Chat expired. Try again";
  } else if (status == 504 || status == HTTPC_ERROR_READ_TIMEOUT)
    failure = "Timed out. Try again";
  else if (status > 0)
    failure = "Service unavailable";
  Serial.printf("HTTP %s %d %d\n", path, status, got);
  http.end();
  return stopLatch.cancelled() ? 0 : got;
}
int post(const char *path, JsonDocument &doc, uint8_t *speech = nullptr) {
  String payload;
  serializeJson(doc, payload);
  return call(path, (const uint8_t *)payload.c_str(), payload.length(), false,
              speech);
}

bool speak(const char *line, const Profile &profile, uint8_t *buffer = sound,
           audio::Clip &out = clip) {
  StaticJsonDocument<128> doc;
  doc["text"] = line;
  doc["voice"] = profile.id;
  int got = post("/v1/audio/speech", doc, buffer);
  if (!got)
    return false;
  failure = "Unsupported audio";
  return audio::parse(buffer, got, out);
}

// Only speak the first short passage. The complete response remains in
// Familiar.
String passage(const char *raw) {
  String text(raw);
  text.trim();
  text.replace("*", "");
  text.replace("`", "");
  if (text.length() > 450) {
    int end = text.lastIndexOf('.', 449);
    if (end < 100)
      end = text.lastIndexOf(' ', 449);
    if (end < 1) {
      end = 449;
      while (end > 0 && (text[end] & 0xc0) == 0x80)
        --end;
    }
    text.remove(end + (text[end] == '.'));
  }
  return text;
}

void process(Request req) {
  StaticJsonDocument<1024> doc;
  if (req.job == Job::FirmwareCheck) {
    if (!jsonBuffer || !ota::enabled()) {
      firmwareUpdate(ota::Page::Idle, "USB setup required");
      return;
    }
    int got = call("/v1/firmware/cores3");
    char version[24]{};
    const char *error = got ? ota::inspect(jsonBuffer, got, version) : failure;
    if (error)
      firmwareUpdate(ota::Page::Idle, error);
    else
      firmwareUpdate(ota::Page::Available, version);
    return;
  }
  if (req.job == Job::FirmwareInstall) {
    // The voice task owns the PSRAM audio buffer until this job is done.
    int got = call("/v1/firmware/cores3/image", nullptr, 0, false, sound);
    if (!got) {
      firmwareUpdate(ota::Page::Idle, failure);
      return;
    }
    if (!ota::matches(sound, got)) {
      firmwareUpdate(ota::Page::Idle, "Image mismatch");
      return;
    }
    firmwareUpdate(ota::Page::Writing, "Installing...", false);
    if (!ota::install(sound, got)) {
      firmwareUpdate(ota::Page::Idle, "Install failed");
      return;
    }
    firmwareUpdate(ota::Page::Restarting, "Restarting...", false);
    delay(900);
    esp_restart();
    return;
  }
  if (!jsonBuffer) {
    fail("Out of memory");
    return;
  }
  if (req.job == Job::Check) {
    int got = call("/v1/status");
    if (!got) {
      fail(failure);
      return;
    }
    if (deserializeJson(doc, jsonBuffer, got) || doc["name"] != "Familiar" ||
        !doc["transcription_configured"] || !doc["speech_configured"]) {
      fail("Check voice services");
      return;
    }
    sendUpdate(Mode::Ready, "Hold to talk", true);
    return;
  }
  const auto &profile = profiles[req.choice.index];
  if (req.job == Job::Preview) {
    if (speak(profile.preview, profile))
      sendUpdate(Mode::Speaking, profile.preview, true);
    else
      fail("Try again");
    return;
  }
  const char *prompt = nullptr;
  if (req.job == Job::Demo) {
    if (!speak("What color is the daytime sky? Answer with one word.",
               profile)) {
      fail(failure);
      return;
    }
    req.bytes = (uint8_t *)(clip.pcm + clip.count) - sound;
  }
  {
    int got = call("/v1/audio/transcriptions", sound, req.bytes, true);
    if (!got) {
      fail(failure);
      return;
    }
    if (deserializeJson(doc, jsonBuffer, got) ||
        !doc["text"].is<const char *>()) {
      fail("Could you repeat that?");
      return;
    }
    prompt = doc["text"];
    if (!*prompt) {
      fail("Could you repeat that?");
      return;
    }
  }
  sendUpdate(Mode::Thinking, prompt);
  StaticJsonDocument<256> question;
  question["text"] = prompt;
  if (*conversation && req.job != Job::Demo)
    question["conversation_id"] = (const char *)conversation;
  int got = post("/v1/turns", question);
  if (!got) {
    fail(failure);
    return;
  }
  if (deserializeJson(doc, jsonBuffer, got) ||
      !doc["text"].is<const char *>() ||
      !doc["conversation_id"].is<const char *>()) {
    fail("Unexpected reply");
    return;
  }
  if (req.job != Job::Demo)
    copyField(conversation, doc["conversation_id"].as<const char *>());
  String answer = passage(doc["text"].as<const char *>());
  sendUpdate(Mode::Answer, answer.c_str());
  if (!req.choice.volume || answer.isEmpty() || stopLatch.cancelled()) {
    sendUpdate(Mode::Answer,
               answer.isEmpty() ? "No spoken reply" : answer.c_str(), true);
    return;
  }
  // The first WAV can play while the worker synthesizes the remainder.
  // PSRAM for the second WAV is optional and never aliases active playback.
  static uint8_t *tail = nullptr;
  size_t cut = speechBreak(answer.c_str(), answer.length());
  if (cut && !tail)
    tail = static_cast<uint8_t *>(ps_malloc(audio::capacity));
  if (!tail)
    cut = 0;
  String first = cut ? answer.substring(0, cut) : answer;
  if (!speak(first.c_str(), profile)) {
    sendUpdate(Mode::Answer, answer.c_str(), true);
    return;
  }
  sendUpdate(Mode::Speaking, first.c_str(), !cut, clip);
  if (cut) {
    audio::Clip rest;
    if (!stopLatch.cancelled() &&
        speak(answer.c_str() + cut + 1, profile, tail, rest))
      sendUpdate(Mode::Speaking, answer.c_str() + cut + 1, true, rest);
    else
      sendUpdate(Mode::Answer, answer.c_str(), true);
  }
}
} // namespace

bool loadSettings() {
  Preferences prefs;
  if (!prefs.begin("familiar", true))
    return false;
  bool result = prefs.getBytesLength("settings") == sizeof(settings) &&
                prefs.getBytes("settings", &settings, sizeof(settings)) ==
                    sizeof(settings);
  prefs.end();
  return result && valid(settings);
}
bool provision(char *json) {
  StaticJsonDocument<512> doc;
  if (deserializeJson(doc, json))
    return false;
  Settings cfg{};
  cfg.port = doc["port"] | 0;
  time_t now = doc["epoch"] | 0L;
  if (!copyField(cfg.ssid, doc["ssid"]) ||
      !copyField(cfg.pass, doc["password"]) ||
      !copyField(cfg.address, doc["address"]) ||
      !copyField(cfg.name, doc["name"]) ||
      !copyField(cfg.token, doc["token"]) ||
      !copyField(cfg.cert, doc["certificate"]) || !valid(cfg) ||
      now < 1700000000)
    return false;
  Preferences prefs;
  if (!prefs.begin("familiar", false))
    return false;
  bool saved = prefs.putBytes("settings", &cfg, sizeof(cfg)) == sizeof(cfg);
  prefs.end();
  if (!saved)
    return false;
  struct tm utc{};
  gmtime_r(&now, &utc);
  M5.Rtc.setDateTime(&utc);
  return true;
}
void serviceTask(void *) {
  jsonBuffer = (uint8_t *)ps_malloc(jsonLimit);
  for (;;) {
    Request req{};
    if (xQueueReceive(requests, &req, portMAX_DELAY) == pdTRUE)
      process(req);
  }
}
