#include "service.h"
#include <Preferences.h>
#include <WiFi.h>

namespace {
Companion face;
Mode mode = Mode::Setup;
String message;
bool configured = false, busy = false, verified = false, pendingPress = false;
uint32_t entered = 0, lastFrame = 0, pressAt = 0, lastWifi = 0;
size_t samples = 0, checked = 0;
int peak = 0;
float meter = 0;
char usb[4096];
size_t received = 0;
uint32_t lastByte = 0;
bool ready() {
  return mode == Mode::Ready || mode == Mode::Happy || mode == Mode::Doze;
}

void show(Mode next, const String &line) {
  mode = next;
  entered = millis();
  message = line;
  message.replace("\n", " ");
  message.replace("\r", " ");
  M5.Display.setBrightness(mode == Mode::Doze ? 52 : 140);
  Serial.printf("STATE %s\n", label(mode));
}
void submit(Job job, size_t bytes = 0) {
  Request request{job, bytes};
  if (busy || !xQueueSend(requests, &request, 0))
    return;
  busy = true;
  show(job == Job::Check ? Mode::Linking : Mode::Transcribing,
       job == Job::Check  ? "Checking Familiar"
       : job == Job::Demo ? "Voice self-test"
                          : "One moment...");
}
void stopSpeaking(bool interrupted) {
  M5.Speaker.stop();
  M5.Speaker.end();
  meter = 0;
  show(Mode::Happy, interrupted ? "Stopped" : "Another question?");
}
void handleUpdates() {
  Update update;
  while (xQueueReceive(updates, &update, 0)) {
    busy = !update.done;
    if (update.mode == Mode::Ready)
      verified = true;
    if (update.mode == Mode::Error)
      verified = false;
    if (update.mode == Mode::Speaking) {
      if (!M5.Speaker.begin()) {
        show(Mode::Answer, update.message);
        continue;
      }
      M5.Speaker.setVolume(104);
      if (!M5.Speaker.playRaw(clip.pcm, clip.count, clip.rate, false, 1, 0)) {
        M5.Speaker.end();
        show(Mode::Answer, update.message);
        continue;
      }
      Serial.printf("PLAY %u %u\n", unsigned(clip.count), unsigned(clip.rate));
    }
    show(update.mode, update.message);
  }
}

void startListening() {
  if (!WiFi.isConnected() || !verified) {
    show(Mode::Error, "Tap to reconnect");
    return;
  }
  samples = checked = peak = 0;
  meter = 0;
  if (!M5.Mic.begin()) {
    show(Mode::Error, "Mic unavailable");
    return;
  }
  show(Mode::Listening, "Release to ask");
}
void stopListening(bool failed = false) {
  uint32_t start = millis();
  while (M5.Mic.isRecording() && millis() - start < 300)
    delay(1);
  if (M5.Mic.isRecording())
    failed = true;
  M5.Mic.end();
  if (samples)
    peak = std::max(
        peak, audio::level(reinterpret_cast<int16_t *>(sound + audio::header),
                           samples));
  Serial.printf("CAPTURE %u %d\n", unsigned(samples), peak);
  meter = 0;
  if (failed) {
    show(Mode::Error, "Mic unavailable");
    return;
  }
  if (samples < audio::sampleRate / 3 || peak < 90) {
    show(Mode::Happy, "Hold and speak");
    return;
  }
  submit(Job::Voice, audio::wrap(sound, samples));
}
void recordFrame() {
  auto *pcm = reinterpret_cast<int16_t *>(sound + audio::header);
  const size_t queued = M5.Mic.isRecording();
  const size_t complete = samples - std::min(samples, queued * audio::frame);
  if (complete > checked) {
    int level = audio::level(pcm + checked, complete - checked);
    checked = complete;
    peak = std::max(peak, level);
    meter = std::min(1.f, sqrtf(level / 9500.f));
  }
  if (samples >= audio::limit || millis() - entered >= 15000) {
    stopListening();
    return;
  }
  if (queued < 2) {
    if (!M5.Mic.record(pcm + samples, audio::frame, audio::sampleRate)) {
      stopListening(true);
      return;
    }
    samples += audio::frame;
  }
}
void playFrame() {
  uint32_t age = millis() - entered;
  size_t offset = uint64_t(age) * clip.rate / 1000;
  if (!M5.Speaker.isPlaying() && age > 70) {
    stopSpeaking(false);
    return;
  }
  if (offset < clip.count) {
    int level = audio::level(clip.pcm + offset,
                             std::min(size_t(650), clip.count - offset));
    meter = std::min(1.f, sqrtf(level / 19500.f));
  }
}

void reconnect() {
  if (!WiFi.isConnected()) {
    lastWifi = millis();
    WiFi.reconnect();
    show(Mode::Linking, "Joining Wi-Fi");
  } else
    submit(Job::Check);
}
void tap() {
  if (mode == Mode::Speaking) {
    stopSpeaking(true);
    return;
  }
  if (busy)
    return;
  if (mode == Mode::Error && configured) {
    reconnect();
    return;
  }
  if (mode == Mode::Doze)
    show(Mode::Ready, "Hold to talk");
  else if (ready())
    show(Mode::Happy, "Hi! Hold to talk");
}
void touch() {
  auto detail = M5.Touch.getDetail();
  if (detail.wasPressed()) {
    if (ready() && !busy) {
      pendingPress = true;
      pressAt = millis();
    } else
      tap();
  }
  if (pendingPress) {
    if (!detail.isPressed()) {
      pendingPress = false;
      tap();
    } else if (millis() - pressAt >= 160) {
      pendingPress = false;
      if (ready() && !busy)
        startListening();
    }
  }
  if (mode == Mode::Listening) {
    if (detail.isPressed())
      recordFrame();
    else
      stopListening();
  }
}

void connection() {
  if (!configured || busy || mode == Mode::Speaking || mode == Mode::Listening)
    return;
  if (!WiFi.isConnected()) {
    verified = false;
    if (mode != Mode::Linking && mode != Mode::Error)
      show(Mode::Linking, "Joining Wi-Fi");
    if (mode == Mode::Linking && millis() - entered > 15000)
      show(Mode::Error, "Wi-Fi lost. Tap to retry");
    if (millis() - lastWifi > 30000) {
      WiFi.reconnect();
      lastWifi = millis();
    }
  } else if (mode == Mode::Linking ||
             (mode == Mode::Error && millis() - entered > 15000)) {
    submit(Job::Check);
  }
}

void command() {
  if (!strcmp(usb, "info")) {
    Serial.printf("FAMILIAR %s board=%d state=%s wifi=%d verified=%d mic=%d "
                  "speaker=%d touch=%d rtc=%d psram=%u heap=%u busy=%d "
                  "lcd=%dx%d rotation=%u\n",
                  FAMILIAR_VERSION, int(M5.getBoard()), label(mode),
                  int(WiFi.isConnected()), verified, int(M5.Mic.isEnabled()),
                  int(M5.Speaker.isEnabled()), int(M5.Touch.isEnabled()),
                  int(M5.Rtc.isEnabled()), ESP.getPsramSize(),
                  ESP.getFreeHeap(), busy, M5.Display.width(),
                  M5.Display.height(), unsigned(M5.Display.getRotation()));
    return;
  }
  if (mode == Mode::Listening || busy) {
    Serial.println("BUSY");
    return;
  }
  if (!strcmp(usb, "screen")) {
    face.screenshot();
    return;
  }
  if (!strcmp(usb, "tap")) {
    tap();
    Serial.println("OK");
    return;
  }
  if (mode == Mode::Speaking) {
    Serial.println("BUSY");
    return;
  }
  if (!strcmp(usb, "doze") && ready()) {
    show(Mode::Doze, "Tap to wake");
    Serial.println("OK");
    return;
  }
  if (!strcmp(usb, "demo") && ready() && verified) {
    submit(Job::Demo);
    Serial.println("OK");
    return;
  }
  if (!strncmp(usb, "setup ", 6) && provision(usb + 6)) {
    memset(usb, 0, sizeof usb);
    Serial.println("SAVED");
    delay(300);
    ESP.restart();
  }
  Serial.println("REJECTED");
}
void serialInput() {
  if (received && millis() - lastByte > 3000) {
    memset(usb, 0, sizeof usb);
    received = 0;
  }
  while (Serial.available()) {
    int c = Serial.read();
    if (c < 0)
      return;
    lastByte = millis();
    if (c == '\n') {
      if (received && received < sizeof usb) {
        usb[received] = 0;
        command();
      }
      memset(usb, 0, sizeof usb);
      received = 0;
    } else if (c != '\r' && received < sizeof usb)
      usb[received++] = char(c);
  }
}
} // namespace

void setup() {
  Serial.setRxBufferSize(8192);
  Serial.setTxBufferSize(4096);
  Serial.begin(115200);
  auto cfg = M5.config();
  cfg.serial_baudrate = 0;
  cfg.internal_imu = false;
  M5.begin(cfg);
  // The CoreS3 panel is already landscape at rotation zero. Its native
  // orientation must match the 320 x 240 canvas and touch coordinates.
  M5.Display.setRotation(0);
  M5.Speaker.end();
  M5.Mic.end();
  sound = (uint8_t *)ps_malloc(audio::capacity);
  requests = xQueueCreate(1, sizeof(Request));
  updates = xQueueCreate(4, sizeof(Update));
  if (!sound || !face.begin() || !requests || !updates ||
      xTaskCreatePinnedToCore(serviceTask, "familiar", 16384, nullptr, 1,
                              nullptr, 0) != pdPASS) {
    M5.Display.fillScreen(TFT_BLACK);
    M5.Display.drawString("Memory error", 10, 100);
    for (;;) {
      Serial.printf("ERROR MEMORY psram=%u heap=%u audio=%d\n",
                    ESP.getPsramSize(), ESP.getFreeHeap(),
                    int(sound != nullptr));
      delay(1000);
    }
  }
  configured = loadSettings();
  if (!configured) {
    show(Mode::Setup, "Set up over USB");
    return;
  }
  if (M5.Rtc.isEnabled())
    M5.Rtc.setSystemTimeFromRtc();
  WiFi.persistent(false);
  WiFi.mode(WIFI_STA);
  WiFi.setAutoReconnect(true);
  WiFi.begin(settings.ssid, settings.pass);
  lastWifi = millis();
  show(Mode::Linking, "Joining Wi-Fi");
}
void loop() {
  M5.update();
  handleUpdates();
  touch();
  if (mode == Mode::Speaking)
    playFrame();
  connection();
  serialInput();
  uint32_t now = millis();
  if ((mode == Mode::Happy && now - entered > 3500) ||
      (mode == Mode::Answer && !busy && now - entered > 18000))
    show(Mode::Ready, "Hold to talk");
  if (mode == Mode::Ready && !pendingPress && now - entered > 30000)
    show(Mode::Doze, "Tap to wake");
  if (now - lastFrame >= (mode == Mode::Doze ? 110 : 60)) {
    lastFrame = now;
    face.render(mode, now - entered, message, meter,
                verified && WiFi.isConnected());
  }
  delay(2);
}
