#include "service.h"
#include "spoken.h"
#include <ArduinoJson.h>
#include <HTTPClient.h>
#include <Preferences.h>
#include <WiFiClientSecure.h>
#include <mbedtls/base64.h>
#include <mbedtls/sha1.h>
#include <sys/time.h>

Settings settings{};
uint8_t *sound = nullptr;
audio::Clip clip;
StopLatch stopLatch;
Capture capture;
std::atomic<bool> liveCaptions{false};
std::atomic<uint8_t> fastVoices{0}, activeAssistant{0};
QueueHandle_t requests, updates;
std::atomic<bool> scopedDevice{false}, agentsRead{false}, imagesEnabled{false};
std::atomic<uint32_t> attentionAt{0}, watchAt{0};
TaskHandle_t attentionWorker = nullptr;

namespace {
char conversation[37]{};
bool fastVoice = false, voiceDialog = false;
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
// Keep the exact review text with its ticket, independently of the speech
// segments. The UI waits for the completed reply before enabling any input.
bool offerReview(const JsonDocument &doc) {
  if (doc["action_id"].isNull())
    return true;
  const char *id = doc["action_id"];
  const char *key = doc["action_preview"].isNull() ? "text" : "action_preview";
  const char *text = doc[key];
  if (!ActionTicket::valid(id) ||
      doc["action_id"].as<JsonString>().size() != 36 || !text || !*text ||
      strlen(text) > 450 || strlen(text) != doc[key].as<JsonString>().size())
    return false;
  Update e{};
  e.mode = Mode::Review;
  e.action.editable = doc["editable"] | false;
  e.action.received = millis();
  copyField(e.action.id, id);
  copyField(e.message, text);
  return xQueueSend(updates, &e, portMAX_DELAY) == pdTRUE;
}
#include "listen.inc"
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
         bool wavIn = false, uint8_t *binaryOut = nullptr,
         size_t capacity = audio::capacity) {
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
  const bool action = !strncmp(path, "/v1/actions/", 12);
  const bool watch = !strncmp(path, "/v1/watches/", 12);
  http.setTimeout(action || watch ? 15000 : 64000);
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
    size_t cap = binaryOut ? capacity : jsonLimit;
    failure = "Reply too large";
    if (size > 0 && size_t(size) <= cap) {
      Sink sink(binaryOut ? binaryOut : jsonBuffer, cap);
      got = http.writeToStream(&sink);
      if (got != size) {
        failure = "Incomplete response";
        got = 0;
      }
    }
  } else if (watch) {
    failure = body ? "Acknowledgment unconfirmed" : "Notice unavailable";
  } else if (action) {
    failure = status == 404 || status == 410 ? "That request expired"
              : status == 403                ? "Permission denied"
              : status == 409 ? "Request changed. Check before retrying"
                              : "Result unknown. Check before retrying";
  } else if (!strcmp(path, "/v1/images/latest/preview")) {
    failure = status == 202   ? "Still drawing. Check again soon"
              : status == 404 ? "Ask me to draw a picture"
              : status == 502 ? "Drawing failed. Ask again"
                              : "Picture unavailable";
  } else if (status == 401)
    failure = "Check Familiar token";
  else if (status == 429)
    failure = "Busy! Please try again";
  else if (status == 404 && !strncmp(path, "/v1/firmware/", 13))
    failure = "No release published";
  else if (status == 404) {
    conversation[0] = 0;
    activeAssistant.store(0);
    failure = "Chat expired. Try again";
  } else if (status == 504 || status == HTTPC_ERROR_READ_TIMEOUT)
    failure = "Timed out. Try again";
  else if (status > 0)
    failure = "Service unavailable";
  Serial.printf("HTTP %s %d %d\n",
                action  ? "action"
                : watch ? "watch"
                        : path,
                status, got);
  http.end();
  return stopLatch.cancelled() ? 0 : got;
}
int post(const char *path, JsonDocument &doc, uint8_t *speech = nullptr,
         size_t capacity = audio::capacity) {
  String payload;
  serializeJson(doc, payload);
  return call(path, (const uint8_t *)payload.c_str(), payload.length(), false,
              speech, capacity);
}

bool speak(const char *line, const Profile &profile, uint8_t *buffer = sound,
           audio::Clip &out = clip, size_t capacity = audio::capacity) {
  StaticJsonDocument<128> doc;
  doc["text"] = line;
  doc["voice"] = profile.id;
  int got = post("/v1/audio/speech", doc, buffer, capacity);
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

// Avoid waiting for the AP's power-save delivery interval while receiving
// interactive speech. Restore the old policy even on Stop or network failure.
struct VoiceRadio {
  const wifi_ps_type_t original = WiFi.getSleep();
  VoiceRadio() { WiFi.setSleep(false); }
  ~VoiceRadio() { WiFi.setSleep(original); }
};

void playAnswer(String &answer, const Request &req, const Profile &profile,
                uint8_t *tail, bool combined, JsonDocument &doc, int got,
                size_t offset) {
  if (!req.choice.volume || answer.isEmpty() || stopLatch.cancelled()) {
    sendUpdate(Mode::Answer,
               answer.isEmpty() ? "No spoken reply" : answer.c_str(), true);
    return;
  }
  size_t cut = 0;
  if (combined) {
    cut = doc["opening_bytes"] | size_t(0);
    if (!spoken::validCut(answer.c_str(), answer.length(), cut) ||
        !audio::parse(sound + offset, got - offset, clip)) {
      sendUpdate(Mode::Answer, answer.c_str(), true);
      return;
    }
    if (cut == answer.length())
      cut = 0;
  } else if (tail)
    cut = speechBreak(answer.c_str(), answer.length());
  sendUpdate(Mode::Answer, answer.c_str());
  String first = cut ? answer.substring(0, cut) : answer;
  if (!combined && !speak(first.c_str(), profile)) {
    sendUpdate(Mode::Answer, answer.c_str(), true);
    return;
  }
  sendUpdate(Mode::Speaking, first.c_str(), !cut, clip);
  if (!cut)
    return;
  // Keep each queued WAV in its own aligned region of the tail buffer.
  // No memory is recycled until playback or cancellation completes.
  size_t used = 0;
  String rest = answer.substring(cut + 1);
  rest.trim();
  for (unsigned i = 0; i < 5; ++i) {
    size_t len = combined && i < 4
                     ? spoken::nextClip(rest.c_str(), rest.length())
                     : rest.length();
    String line = rest.substring(0, len);
    audio::Clip segment;
    if (stopLatch.cancelled() || used >= audio::capacity ||
        !speak(line.c_str(), profile, tail + used, segment,
               audio::capacity - used)) {
      sendUpdate(Mode::Answer, answer.c_str(), true);
      return;
    }
    const auto *end =
        reinterpret_cast<const uint8_t *>(segment.pcm + segment.count);
    used = (size_t(end - tail) + 3) & ~size_t(3);
    rest.remove(0, len);
    rest.trim();
    sendUpdate(Mode::Speaking, line.c_str(), rest.isEmpty(), segment);
    if (rest.isEmpty())
      return;
  }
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
    imagesEnabled.store(doc["image_generation"] | false);
    scopedDevice.store(doc["device"] | false);
    agentsRead.store(doc["agents_read"] | false);
    fastVoice = doc["spoken_turns"] | false;
    voiceDialog = doc["voice_dialog"] | false;
    liveCaptions.store(doc["live_captions"] | false);
    uint8_t available = 0;
    if (doc["quick_voice"] | false) {
      available = 1;
      for (JsonVariant voice : doc["voice_choices"].as<JsonArray>())
        for (size_t i = 1; i < profileCount; ++i)
          if (voice == profiles[i].fastId)
            available |= 1u << i;
    }
    fastVoices.store(available);
    sendUpdate(Mode::Ready, "Hold to talk", true);
    return;
  }
  auto profile = resolveProfile(req.choice, fastVoices.load());
  if (req.job == Job::Notification) {
    const int got = call("/v1/watches/next");
    if (!got || deserializeJson(doc, jsonBuffer, got)) {
      sendUpdate(Mode::Happy, "Notice unavailable", true);
      return;
    }
    const char *text = doc["text"];
    Update e{};
    if (!text || !*text ||
        strlen(text) != doc["text"].as<JsonString>().size() ||
        !copyField(e.message, text)) {
      sendUpdate(Mode::Happy, "Invalid notice", true);
      return;
    }
    if (doc["watch_id"].isNull()) {
      watchAt.store(0);
      sendUpdate(Mode::Happy, text, true);
      return;
    }
    const char *id = doc["watch_id"];
    if (!ActionTicket::valid(id) ||
        doc["watch_id"].as<JsonString>().size() != 36) {
      sendUpdate(Mode::Happy, "Invalid notice", true);
      return;
    }
    e.mode = Mode::Watch;
    e.done = true;
    e.action.received = millis();
    copyField(e.action.id, id);
    xQueueSend(updates, &e, portMAX_DELAY);
    return;
  }
  if (req.job == Job::Confirm || req.job == Job::Cancel ||
      req.job == Job::Acknowledge) {
    if (!ActionTicket::valid(req.action.id) ||
        !req.action.secondsLeft(millis())) {
      sendUpdate(Mode::Happy, "Request expired", true);
      return;
    }
    char path[64];
    if (req.job == Job::Acknowledge)
      snprintf(path, sizeof path, "/v1/watches/%s/ack", req.action.id);
    else
      snprintf(path, sizeof path, "/v1/actions/%s/%s", req.action.id,
               req.job == Job::Confirm ? "confirm" : "cancel");
    // Never repeat a decision after a lost response.
    int got = call(path, reinterpret_cast<const uint8_t *>("{}"), 2);
    if (!got) {
      sendUpdate(Mode::Answer, failure, true);
      return;
    }
    const char *text = deserializeJson(doc, jsonBuffer, got)
                           ? nullptr
                           : doc["text"].as<const char *>();
    if (req.job == Job::Acknowledge && text && *text)
      watchAt.store(0);
    sendUpdate(Mode::Answer,
               text && *text ? text : "Result unknown. Check before retrying",
               true);
    return;
  }
  if (req.job == Job::Picture) {
    // The request queue gives this task exclusive use of the audio buffer
    // until the UI consumes the update. Never present a partial frame.
    constexpr size_t bytes = 240 * 240 * sizeof(uint16_t);
    static_assert(bytes <= audio::capacity, "preview must fit");
    int got =
        call("/v1/images/latest/preview", nullptr, 0, false, sound, bytes);
    if (got == bytes)
      sendUpdate(Mode::Picture, "", true);
    else
      sendUpdate(Mode::Happy, got ? "Incomplete picture" : failure, true);
    return;
  }
  if (req.job == Job::Preview) {
    if (speak(profile.preview, profile))
      sendUpdate(Mode::Speaking, profile.preview, true);
    else
      fail("Try again");
    return;
  }
  VoiceRadio radio;
  static uint8_t *tail = nullptr;
  if (req.choice.volume && !tail)
    tail = static_cast<uint8_t *>(ps_malloc(audio::capacity));
  if (req.job == Job::Briefing) {
    int got = call("/v1/agents/briefing");
    if (!got || deserializeJson(doc, jsonBuffer, got) ||
        !doc["briefing"].is<const char *>()) {
      attentionAt.store(0);
      sendUpdate(Mode::Answer, "Status unavailable", true);
      return;
    }
    String answer = passage(doc["briefing"].as<const char *>());
    playAnswer(answer, req, profile, tail, false, doc, got, 0);
    return;
  }
  String transcript;
  const char *prompt = nullptr;
  const bool test =
      req.job == Job::Bench || req.job == Job::Story || req.job == Job::Legacy;
  const bool demo = test || req.job == Job::Demo;
  if (req.job == Job::Stream || test) {
    size_t fixture = 0;
    if (test) {
      // Same synthetic recording on both paths. Never turn on the microphone.
      const char *line =
          req.job == Job::Story
              ? "Tell me a story about a curious fox in three sentences."
              : "What color is the daytime sky? Answer with one word.";
      if (!speak(line, profile) || clip.rate < audio::sampleRate) {
        fail("Test audio failed");
        return;
      }
      size_t count =
          std::min(audio::limit, size_t(uint64_t(clip.count) *
                                        audio::sampleRate / clip.rate));
      auto *pcm = reinterpret_cast<int16_t *>(sound + audio::header);
      for (size_t i = 0; i < count; i++)
        pcm[i] = clip.pcm[uint64_t(i) * clip.rate / audio::sampleRate];
      fixture = count * 2;
      capture.start();
    }
    {
      const bool dialog =
          voiceDialog && req.choice.volume && req.job != Job::Legacy;
      Listener listener;
      if (!listener.listen(transcript, dialog, fixture)) {
        if (test) {
          fail("Voice test failed");
          return;
        }
        Serial.println("VOICE_WAV_FALLBACK");
        transcript = "";
      } else if (dialog) {
        sendUpdate(Mode::Thinking, transcript.c_str());
        if (!listener.reply(profile.id, demo, req.action.id))
          fail("Reply interrupted");
        return;
      }
    }
    while (!capture.released.load())
      delay(4);
    if (stopLatch.cancelled()) {
      fail("Stopped");
      return;
    }
    if (!transcript.isEmpty())
      prompt = transcript.c_str();
    req.bytes = audio::header + capture.complete.load();
  }
  if (req.job == Job::Demo) {
    if (!speak("What color is the daytime sky? Answer with one word.",
               profile)) {
      fail(failure);
      return;
    }
    req.bytes = (uint8_t *)(clip.pcm + clip.count) - sound;
  }
  if (!prompt) {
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
  if (!demo && req.action.id[0])
    question["revise_id"] = req.action.id;
  if (*conversation && !demo)
    question["conversation_id"] = (const char *)conversation;
  // A capability check keeps mute and older deployments on the JSON route.
  // Never retry an uncertain turn on a second route (it might be saved).
  bool combined = fastVoice && req.choice.volume && tail;
  String route = "/v1/turns";
  if (combined) {
    route += "/spoken?voice=";
    route += profile.id;
  }
  int got = post(route.c_str(), question, combined ? sound : nullptr);
  if (!got) {
    fail(failure);
    return;
  }
  size_t offset = combined ? spoken::offset(sound, got) : 0;
  if ((combined && !offset) ||
      deserializeJson(doc, combined ? sound + 4 : jsonBuffer,
                      combined ? offset - 4 : size_t(got)) ||
      !doc["text"].is<const char *>() ||
      !doc["conversation_id"].is<const char *>()) {
    fail("Unexpected reply");
    return;
  }
  if (!demo && !offerReview(doc)) {
    fail("Invalid action preview");
    return;
  }
  if (!demo)
    copyField(conversation, doc["conversation_id"].as<const char *>());
  String answer = combined ? String(doc["text"].as<const char *>())
                           : passage(doc["text"].as<const char *>());
  playAnswer(answer, req, profile, tail, combined, doc, got, offset);
}
} // namespace

// Short independent HTTPS read. Never touch the speech buffers or mark the
// device busy. A delayed or failed poll must not light the panel or play sound.
void attentionTask(void *) {
  for (;;) {
    ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
    Transport tls;
    tls.setHandshakeTimeout(3);
    HTTPClient http;
    const uint32_t started = millis();
    Attention pending{};
    if (WiFi.isConnected() && http.begin(tls, settings.address, settings.port,
                                         "/v1/agents/attention", true)) {
      http.setReuse(false);
      http.setConnectTimeout(2500);
      http.setTimeout(2500);
      http.setFollowRedirects(HTTPC_DISABLE_FOLLOW_REDIRECTS);
      http.addHeader("Authorization", String("Bearer ") + settings.token);
      const int size = http.GET() == 200 ? http.getSize() : -1;
      if (size > 0 && size <= 13) {
        const String reply = http.getString();
        if (reply.length() == size_t(size))
          pending = Attention::parse(reply.c_str(), reply.length());
      }
      http.end();
    }
    attentionAt.store(pending.input ? started : 0);
    watchAt.store(pending.watch ? started : 0);
  }
}

bool changeToken(const char *token) {
  if (strlen(token) < 32 || strlen(token) >= sizeof(settings.token))
    return false;
  for (const char *p = token; *p; ++p)
    if (*p < '!' || *p > '~')
      return false;
  Settings next = settings;
  memset(next.token, 0, sizeof(next.token));
  strcpy(next.token, token);
  Preferences prefs;
  if (!prefs.begin("familiar", false))
    return false;
  bool saved = prefs.putBytes("settings", &next, sizeof(next)) == sizeof(next);
  prefs.end();
  return saved;
}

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
