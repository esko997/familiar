#include "picker.h"
#include "service.h"
#include <Preferences.h>
#include <WiFi.h>

namespace {
Companion face;
Idle idle;
Battery battery;
bool panelOff = false, envelopeDrawn = false, watchDrawn = false,
     pictureDrawn = false;
uint32_t lastPoll = 0;
uint32_t lastMotion = 0, lastBattery = 0, releaseAt = 0;
bool timing = false, prequeued = false;
audio::Clip playing, queued;
Choice chosen, draft;
uint8_t restoreVolume = 5;
DoubleTap taps;
ota::Page updatePage = ota::Page::Closed;
String updateLine;
bool menu = false, previewPlaying = false, previewPending = false,
     discardPreview = false;
uint32_t previewStart = 0;
const char *notice = "";
void tap();
Mode mode = Mode::Setup;
String message, queuedText;
ActionTicket action{}, editing{};
String reviewText;
ReviewButtons reviewButtons;
size_t reviewStart = 0, reviewNext = 0;
unsigned reviewSeconds = 0;
bool configured = false, busy = false, verified = false, pendingPress = false;
uint32_t entered = 0, lastFrame = 0, pressAt = 0, lastWifi = 0;
bool buffering = false;
size_t samples = 0, checked = 0;
int peak = 0;
float meter = 0;
char usb[4096];
size_t received = 0;
uint32_t lastByte = 0;
bool ready() {
  return mode == Mode::Ready || mode == Mode::Happy || mode == Mode::Doze ||
         (mode == Mode::Answer && !busy);
}

void show(Mode next, const String &line) {
  mode = next;
  entered = millis();
  message = line;
  message.replace("\n", " ");
  message.replace("\r", " ");
  if (!panelOff)
    M5.Display.setBrightness(mode == Mode::Doze ? 52 : 140);
  Serial.printf("STATE %s\n", label(mode));
}
void wake(uint32_t now) {
  idle.activity(now);
  if (panelOff) {
    panelOff = false;
    M5.Display.wakeup();
    M5.Display.setBrightness(140);
    lastFrame = now - 120;
    lastBattery = now - 10000;
    face.rest();
    Serial.println("PANEL ON");
  }
  if (mode == Mode::Doze)
    show(Mode::Ready, "Hold to talk");
}

void sense(uint32_t now) {
  if (menu || now - lastMotion < 32)
    return;
  lastMotion = now;
  if (M5.Imu.isEnabled() && M5.Imu.update()) {
    const auto &sample = M5.Imu.getImuData();
    const auto &a = sample.accel;
    const auto &g = sample.gyro;
    if (idle.moved(a.x, a.y, a.z, g.x, g.y, g.z))
      wake(now);
    if (!panelOff)
      face.tilt(now, a.x, a.z, g.z);
  }
}
void submit(Job job, size_t bytes = 0, bool fastTest = false) {
  Request request{job, chosen, bytes, {}};
  if (job == Job::Voice)
    request.action = editing;
  if (fastTest)
    request.choice.quick = true;
  if (busy || !xQueueSend(requests, &request, 0))
    return;
  busy = true;
  if (job != Job::Voice)
    timing = false;
  if (job == Job::Notification) {
    show(Mode::Thinking, "Checking notices...");
    return;
  }
  if (job == Job::Picture) {
    show(Mode::Thinking, "Opening picture...");
    return;
  }
  show(job == Job::Check ? Mode::Linking : Mode::Transcribing,
       job == Job::Check  ? "Checking Familiar"
       : job == Job::Demo ? "Voice self-test"
                          : "One moment...");
}
bool viewingPanel() { return mode == Mode::Review || mode == Mode::Watch; }
void clearReview() {
  action = {};
  reviewText = "";
  taps.clear();
}

void reviewPage(size_t start, bool newPage) {
  reviewStart = start;
  reviewSeconds = action.secondsLeft(millis());
  if (mode == Mode::Watch)
    reviewNext = face.review(message, reviewStart, reviewSeconds,
                             action.id[0] ? "WATCH" : "TEST WATCH",
                             "Acknowledge", "Close");
  else
    reviewNext = face.review(message, reviewStart, reviewSeconds,
                             action.editable ? "HOLD TO EDIT" : action.id[0] ? "REVIEW" : "TEST REVIEW", "Confirm",
                             "Cancel");
  if (newPage)
    reviewButtons.reset(millis());
}

void openReview(Mode panel = Mode::Review) {
  taps.clear();
  // Font2 lacks many Unicode glyphs. Keep unsupported symbols visible as
  // code points so two distinct targets never appear identical by omission.
  String visible;
  const char *source = reviewText.c_str();
  bool complete = source && *source;
  while (complete && *source) {
    char glyph[12];
    source += reviewGlyph(source, glyph);
    complete = visible.concat(glyph);
  }
  if (!complete) {
    clearReview();
    show(Mode::Happy, "Preview unavailable");
    return;
  }
  show(panel, visible);
  reviewText = "";
  reviewPage(0, true);
}

void reviewChoice(ReviewButtons::Key key) {
  const bool watch = mode == Mode::Watch;
  const unsigned seconds = action.secondsLeft(millis());
  if (!seconds) {
    clearReview();
    show(Mode::Happy, watch ? "Notice closed" : "Request expired");
    return;
  }
  if (key == ReviewButtons::Key::None) {
    if (seconds != reviewSeconds)
      reviewPage(reviewStart, false);
    return;
  }
  const bool confirm = key == ReviewButtons::Key::Primary;
  if (confirm && reviewNext) {
    reviewPage(reviewNext, true);
    return;
  }
  // Close leaves the notice pending. A watch ID must never reach the
  // note confirmation or cancellation route, even on a timeout.
  stopLatch.stop(false, millis());
  if (watch && !confirm) {
    clearReview();
    show(Mode::Happy, "Notice closed");
    return;
  }
  const Job job = watch     ? Job::Acknowledge
                  : confirm ? Job::Confirm
                            : Job::Cancel;
  Request request{job, chosen, 0, action};
  clearReview();
  if (!request.action.id[0]) {
    show(Mode::Happy, watch     ? "Test acknowledged"
                      : confirm ? "Test confirmed"
                                : "Test canceled");
    return;
  }
  if (busy || !WiFi.isConnected() || !xQueueSend(requests, &request, 0)) {
    show(Mode::Happy, "No request sent");
    return;
  }
  busy = true;
  show(Mode::Sending, confirm ? "Sending..." : "Canceling...");
}

void stopSpeaking(bool interrupted) {
  M5.Speaker.stop();
  M5.Speaker.end();
  playing = queued = {};
  prequeued = false;
  queuedText = "";
  meter = 0;
  if (!interrupted && action.id[0]) {
    openReview();
    return;
  }
  show(Mode::Happy, interrupted ? "Stopped" : "Another question?");
}
void openPicker() {
  taps.clear();
  pendingPress = false;
  draft = chosen;
  restoreVolume = chosen.volume ? chosen.volume : 5;
  notice = "";
  face.rest();
  menu = true;
  updatePage = ota::Page::Closed;
  entered = millis();
  M5.Display.setBrightness(140);
}
void shortTap() {
  if ((ready() || mode == Mode::Error) && !busy && taps.release(millis()))
    openPicker();
  else if (mode != Mode::Error)
    tap();
}
void stopPreview() {
  if (previewPlaying) {
    M5.Speaker.stop();
    M5.Speaker.end();
  }
  previewPlaying = false;
  if (previewPending)
    discardPreview = true;
  notice = "";
}
void pick(Pick action) {
  if (!menu || action == Pick::None)
    return;
  entered = millis();
  const bool stopping = previewPlaying || previewPending;
  stopPreview();
  switch (action) {
  case Pick::Updates:
    if (busy)
      break;
    if (draft.packed() != chosen.packed()) {
      notice = "Save first";
      break;
    }
    updatePage = ota::Page::Idle;
    updateLine = ota::enabled() ? "Check for updates" : "USB setup required";
    break;
  case Pick::Speed:
    if (fastVoices.load())
      draft.quick = !draft.quick;
    notice = "";
    break;
  case Pick::Mute:
    if (draft.volume) {
      restoreVolume = draft.volume;
      draft.volume = 0;
    } else
      draft.volume = restoreVolume;
    break;
  case Pick::Previous:
    draft.step(-1);
    break;
  case Pick::Next:
    draft.step(1);
    break;
  case Pick::Quieter:
    if (draft.volume)
      --draft.volume;
    break;
  case Pick::Louder:
    if (draft.volume < 10)
      ++draft.volume;
    break;
  case Pick::Preview: {
    if (stopping)
      break;
    if (!draft.volume) {
      notice = "Muted";
      break;
    }
    if (!WiFi.isConnected()) {
      notice = "Offline";
      break;
    }
    Request request{Job::Preview, draft, 0, {}};
    if (xQueueSend(requests, &request, 0)) {
      busy = previewPending = true;
      discardPreview = false;
      notice = "Loading...";
    }
    break;
  }
  case Pick::Save: {
    Preferences prefs;
    if (draft.packed() != chosen.packed() &&
        (!prefs.begin("familiar", false) ||
         prefs.putUShort("choice", draft.packed()) != sizeof(uint16_t))) {
      notice = "Save failed";
      return;
    }
    chosen = draft;
    // Preferences closes its handle when the block exits.
    menu = false;
    if (verified)
      show(Mode::Happy, String(profiles[chosen.index].name) + " selected");
    else
      show(Mode::Linking, "Checking Familiar");
    break;
  }
  case Pick::Cancel:
    updatePage = ota::Page::Closed;
    menu = false;
    if (verified)
      show(Mode::Ready, "Hold to talk");
    else
      show(Mode::Linking, "Checking Familiar");
    break;
  case Pick::None:
    break;
  }
}
bool menuTouch(int x, int y) {
  using ota::Page;
  if (updatePage == Page::Closed) {
    Pick action = pickAt(x, y);
    pick(action);
    return action != Pick::None;
  }
  auto key = updateAt(x, y);
  if (busy || key == UpdateButton::None)
    return false;
  if (key == UpdateButton::Back) {
    updatePage = Page::Closed;
    entered = millis();
    return true;
  }
  const bool installing = updatePage == Page::Available;
  // A second tap on Check must never accidentally approve installation.
  if (installing && millis() - entered < 1000)
    return false;
  entered = millis();
  updatePage = Page::Idle;
  if (!ota::enabled() || !WiFi.isConnected()) {
    updateLine = ota::enabled() ? "Offline" : "USB setup required";
    return true;
  }
  if (installing && M5.Power.getVBUSVoltage() < 4200 &&
      M5.Power.getBatteryLevel() < 30) {
    updateLine = "Connect power first";
    return true;
  }
  Request request{
      installing ? Job::FirmwareInstall : Job::FirmwareCheck, chosen, 0, {}};
  if (xQueueSend(requests, &request, 0)) {
    busy = true;
    updatePage = installing ? Page::Downloading : Page::Checking;
    updateLine = installing ? "Downloading..." : "Checking...";
  } else
    updateLine = "Try again";
  return true;
}
void previewResult(const Update &update) {
  previewPending = false;
  if (discardPreview || !menu)
    return;
  if (update.mode == Mode::Speaking && M5.Speaker.begin()) {
    M5.Speaker.setVolume(draft.gain());
    if (M5.Speaker.playRaw(clip.pcm, clip.count, clip.rate, false, 1, 0)) {
      previewPlaying = true;
      previewStart = millis();
      notice = "Tap to stop";
      return;
    }
    M5.Speaker.end();
  }
  notice = "Try again";
}

bool playSegment(audio::Clip segment) {
  if (!segment.count || !M5.Speaker.playRaw(segment.pcm, segment.count,
                                            segment.rate, false, 1, 0))
    return false;
  if (timing) {
    capture.firstMs.store(millis() - releaseAt);
    Serial.printf("FIRST_AUDIO_MS %u\n", unsigned(capture.firstMs.load()));
    timing = false;
  }
  playing = segment;
  entered = millis();
  Serial.printf("PLAY %u %u\n", unsigned(segment.count),
                unsigned(segment.rate));
  return true;
}
void handleUpdates() {
  Update update;
  // Leave later clips in the worker queue until playback advances.
  while (!queued.count && xQueueReceive(updates, &update, 0)) {
    busy = !update.done;
    if (stopLatch.discard(update.done))
      continue;
    if (update.mode == Mode::Watch) {
      action = update.action;
      reviewText = update.message;
      openReview(Mode::Watch);
      continue;
    }
    if (update.mode == Mode::Review) {
      // Speech may still be queued. No controls until the whole reply ends.
      action = update.action;
      reviewText = update.message;
      continue;
    }
    if (update.mode == Mode::Transcribing) {
      // USB loopback reached the end of the simulated hold.
      releaseAt = capture.releaseMs.load();
      timing = true;
    }
    if (update.mode == Mode::Listening) {
      if (mode == Mode::Listening) {
        face.heard(millis());
        message = update.message;
        if (message.length() > 54)
          message.remove(0, message.length() - 54);
      }
      continue;
    }
    if (update.page != ota::Page::Closed) {
      updateLine = update.message;
      updatePage = update.page;
      entered = millis();
      Serial.printf("UPDATE %u %s\n", unsigned(updatePage), update.message);
      continue;
    }
    if (previewPending) {
      previewResult(update);
      continue;
    }
    if (update.mode == Mode::Ready)
      verified = true;
    if (update.mode == Mode::Error) {
      clearReview();
      verified = false;
    }
    if (mode == Mode::Speaking) {
      // Playback still owns the first buffer. Stash the next clip, or
      // finish the first normally if the second request failed.
      if (update.mode == Mode::Speaking) {
        queued = update.segment;
        queuedText = update.message;
        // Channel 0 has two slots. Only submit when the second is free,
        // so touch and cancellation stay responsive during playback.
        prequeued = M5.Speaker.isPlaying(0) < 2 &&
                    M5.Speaker.playRaw(queued.pcm, queued.count, queued.rate,
                                       false, 1, 0);
      }
      continue;
    }
    if (update.mode == Mode::Speaking) {
      bool started = M5.Speaker.begin();
      if (started)
        M5.Speaker.setVolume(chosen.gain());
      if (!started || !playSegment(update.segment)) {
        M5.Speaker.end();
        if (busy) {
          stopLatch.stop(true, millis());
          clearReview();
          // Keep the full answer on screen if the first clip failed.
          continue;
        }
        show(Mode::Answer, update.message);
        continue;
      }
    }
    if (update.mode == Mode::Picture)
      face.picture(reinterpret_cast<const uint16_t *>(sound));
    show(update.mode, update.message);
  }
  // Mute and text-only responses have no playback finish callback.
  if (action.id[0] && !busy && ready())
    openReview();
}

// Only an eligible physical press opens the mic. Until the hold is
// confirmed, no worker is queued and these samples belong to the UI.
void beginBuffer() {
  pressAt = millis(); // A spoken edit starts its own hold too.
  editing = {};
  samples = checked = peak = 0;
  meter = 0;
  buffering = ready() && verified && WiFi.isConnected() && M5.Mic.begin();
}
void discardBuffer() {
  if (!buffering)
    return;
  // end() stops the recorder and clears queued writes. Waiting for their
  // audio would delay the second tap and collect extra samples after release.
  M5.Mic.end();
  memset(sound + audio::header, 0, samples * sizeof(int16_t));
  samples = checked = peak = 0;
  meter = 0;
  buffering = false;
}
void startListening() {
  if (!WiFi.isConnected() || !verified) {
    discardBuffer();
    show(Mode::Error, "Tap to reconnect");
    return;
  }
  if (!buffering) {
    show(Mode::Error, "Mic unavailable");
    return;
  }
  buffering = false;
  if (liveCaptions.load()) {
    capture.start(checked * sizeof(int16_t));
    Request request{Job::Stream, chosen, 0, editing};
    busy = xQueueSend(requests, &request, 0) == pdTRUE;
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
  if (busy && (failed || samples < audio::sampleRate / 3 || peak < 90)) {
    stopLatch.stop(true, millis());
    capture.finish(0);
  }
  if (failed) {
    show(Mode::Error, "Mic unavailable");
    return;
  }
  if (samples < audio::sampleRate / 3 || peak < 90) {
    show(Mode::Happy, "Hold and speak");
    return;
  }
  releaseAt = start;
  capture.releaseMs.store(start);
  timing = true;
  size_t bytes = audio::wrap(sound, samples);
  if (busy) {
    show(Mode::Transcribing, "Checking words...");
    capture.finish(bytes - audio::header);
  } else
    submit(Job::Voice, bytes);
}
void recordFrame() {
  auto *pcm = reinterpret_cast<int16_t *>(sound + audio::header);
  const size_t queued = M5.Mic.isRecording();
  const size_t complete = samples - std::min(samples, queued * audio::frame);
  if (complete > checked) {
    int level = audio::level(pcm + checked, complete - checked);
    checked = complete;
    if (!buffering && busy)
      capture.complete.store(complete * 2);
    peak = std::max(peak, level);
    meter = std::min(1.f, sqrtf(level / 9500.f));
  }
  if (audio::atLimit(samples, millis() - pressAt)) {
    if (buffering)
      discardBuffer();
    else
      stopListening();
    return;
  }
  if (queued < 2) {
    if (!M5.Mic.record(pcm + samples, audio::frame, audio::sampleRate)) {
      if (buffering)
        discardBuffer();
      else
        stopListening(true);
      return;
    }
    samples += audio::frame;
  }
}
void playFrame() {
  uint32_t age = millis() - entered;
  if (prequeued && queued.count && M5.Speaker.isPlaying(0) < 2) {
    playing = queued;
    queued = {};
    prequeued = false;
    message = queuedText;
    queuedText = "";
    age = 0;
    entered = millis();
  }
  size_t offset = uint64_t(age) * playing.rate / 1000;
  if (!M5.Speaker.isPlaying() && age > 70) {
    if (queued.count) {
      audio::Clip next = queued;
      queued = {};
      if (playSegment(next)) {
        show(Mode::Speaking, queuedText);
        queuedText = "";
        return;
      }
    }
    if (busy) {
      Serial.println("AUDIO_WAIT");
      M5.Speaker.end();
      meter = 0;
      playing = {};
      show(Mode::Answer, message);
    } else
      stopSpeaking(false);
    return;
  }
  if (offset < playing.count) {
    int level = audio::level(playing.pcm + offset,
                             std::min(size_t(650), playing.count - offset));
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
bool canStop() {
  return !menu && (mode == Mode::Speaking ||
                   (busy && (mode == Mode::Transcribing ||
                             mode == Mode::Thinking || mode == Mode::Answer)));
}
void tap() {
  if (mode == Mode::Picture) {
    wake(millis());
    show(Mode::Ready, "Hold to talk");
    return;
  }
  if (canStop()) {
    stopLatch.stop(busy, millis());
    clearReview();
    pendingPress = false;
    if (mode == Mode::Speaking)
      stopSpeaking(true);
    else
      show(Mode::Happy, "Stopped");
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
bool showAlert(uint32_t now, uint32_t at) {
  return !panelOff && !pendingPress && ready() && !busy && !menu && verified &&
         WiFi.isConnected() && agentsRead.load() && at && now - at < 24000;
}
bool showEnvelope(uint32_t now) { return showAlert(now, attentionAt.load()); }
bool showWatch(uint32_t now) { return showAlert(now, watchAt.load()); }
bool showPictureButton() {
  return !panelOff && !pendingPress && ready() && !busy && !menu && verified &&
         WiFi.isConnected() && imagesEnabled.load();
}
void openPicture() {
  taps.clear();
  pictureDrawn = false;
  submit(Job::Picture);
}
void briefing() {
  taps.clear();
  pendingPress = false;
  submit(Job::Briefing);
}
void touch() {
  auto detail = M5.Touch.getDetail();
  if (viewingPanel()) {
    const auto key = reviewButtons.sample(millis(), detail.isPressed(),
                                          detail.wasPressed(), detail.x, detail.y);
    if (key == ReviewButtons::Key::Edit) {
      if (mode == Mode::Review && action.editable && action.secondsLeft(millis()) && !busy) {
        const auto ticket = action;
        clearReview();
        show(Mode::Happy, "Speak your change");
        beginBuffer();
        editing = ticket;
        startListening();
      } else
        reviewChoice(ReviewButtons::Key::None);
    } else
      reviewChoice(key);
    return;
  }
  if (menu) {
    if (detail.wasPressed())
      menuTouch(detail.x, detail.y);
    return;
  }
  if (!pendingPress && detail.wasPressed()) {
    if (stopLatch.swallow(millis()))
      return;
    if (pictureDrawn && showPictureButton() && detail.x < 60 &&
        detail.y >= 30 && detail.y < 85) {
      openPicture();
      return;
    }
    if (watchDrawn && detail.x >= 176 && detail.x < 230 && detail.y < 45) {
      if (showWatch(millis())) {
        taps.clear();
        watchDrawn = false;
        submit(Job::Notification);
      }
      return;
    }
    if (envelopeDrawn && showEnvelope(millis()) && detail.x >= 230 &&
        detail.x < 291 && detail.y < 45) {
      briefing();
      return;
    }
    if ((ready() || mode == Mode::Error) && !busy) {
      pendingPress = true;
      beginBuffer();
    } else
      tap();
  }
  if (pendingPress) {
    auto action = pressAction(millis() - pressAt, detail.isPressed());
    if (action == PressAction::Buffer) {
      if (buffering)
        recordFrame();
      return;
    }
    pendingPress = false;
    if (action == PressAction::Tap) {
      discardBuffer();
      shortTap();
      return;
    }
    taps.clear();
    if (ready() && !busy)
      startListening();
    else {
      discardBuffer();
      if (mode == Mode::Error)
        tap();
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
  if (viewingPanel() || mode == Mode::Picture || pendingPress || menu ||
      !configured || busy || mode == Mode::Speaking || mode == Mode::Listening)
    return;
  if (mode == Mode::Error && taps.pending()) {
    // Leave the double-tap window open before starting a retry.
    if (!taps.waiting(millis())) {
      taps.clear();
      reconnect();
    }
    return;
  }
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
    Serial.printf(
        "FAMILIAR %s board=%d state=%s wifi=%d verified=%d mic=%d "
        "speaker=%d touch=%d rtc=%d psram=%u heap=%u busy=%d "
        "lcd=%dx%d rotation=%u menu=%d selected=%u volume=%u "
        "current=%u level=%u preview=%d "
        "ota=%d page=%u slot=%s pending=%d imu=%d screen=%d battery=%d "
        "usb=%d fast=%d final_ms=%u first_ms=%u power_save=%d device=%d "
        "agents=%d envelope=%d watch=%d images=%d voice=%s\n",
        FAMILIAR_VERSION, int(M5.getBoard()), label(mode),
        int(WiFi.isConnected()), verified, int(M5.Mic.isEnabled()),
        int(M5.Speaker.isEnabled()), int(M5.Touch.isEnabled()),
        int(M5.Rtc.isEnabled()), ESP.getPsramSize(), ESP.getFreeHeap(), busy,
        M5.Display.width(), M5.Display.height(),
        unsigned(M5.Display.getRotation()), menu, chosen.index, chosen.volume,
        menu ? draft.index : chosen.index, menu ? draft.volume : chosen.volume,
        previewPlaying, ota::enabled(), unsigned(updatePage), ota::slot(),
        ota::pending(), M5.Imu.isEnabled(), !panelOff, battery.percent,
        battery.usb, chosen.quick, unsigned(capture.finalMs.load()),
        unsigned(capture.firstMs.load()), int(WiFi.getSleep()),
        scopedDevice.load(), agentsRead.load(), showEnvelope(millis()),
        showWatch(millis()), imagesEnabled.load(),
        resolveProfile(menu ? draft : chosen, fastVoices.load()).id);
    return;
  }
  if (pendingPress) {
    Serial.println("BUSY");
    return;
  }
  if (panelOff)
    wake(millis());
  if (!strcmp(usb, "tap") && canStop()) {
    tap();
    Serial.println("OK");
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
  if (viewingPanel()) {
    const bool watch = mode == Mode::Watch;
    const bool primary = !strcmp(usb, watch ? "ack" : "confirm");
    // USB automation can exercise only the local fixture. Real requests
    // require a fresh physical touch on the device.
    if (action.id[0] || M5.Touch.getDetail().isPressed() ||
        (!primary && strcmp(usb, watch ? "close" : "cancel"))) {
      Serial.println("REJECTED");
      return;
    }
    const uint32_t now = millis();
    reviewButtons.sample(now, true, true, primary ? 230 : 70, 205);
    auto key = reviewButtons.sample(now, false, false, 0, 0);
    reviewChoice(key);
    Serial.println(key == ReviewButtons::Key::None ? "REJECTED" : "OK");
    return;
  }
  if (menu) {
    int x, y;
    if (sscanf(usb, "pick %d %d", &x, &y) == 2 && menuTouch(x, y)) {
      Serial.println("OK");
    } else
      Serial.println("REJECTED");
    return;
  }
  if (!strcmp(usb, "watch") && ready()) {
    action = {};
    action.received = millis();
    reviewText = "The workshop agent is idle. This sample is local. "
                 "No notification will be acknowledged.";
    openReview(Mode::Watch);
    Serial.println("OK");
    return;
  }
  if (!strcmp(usb, "review") && ready()) {
    action = {};
    action.received = millis();
    reviewText = "Append to the LILAC note? Review this local sample. "
                 "No note will be sent or saved.";
    openReview();
    Serial.println("OK");
    return;
  }
  if (!strcmp(usb, "settings") && ready()) {
    taps.clear();
    shortTap();
    shortTap();
    Serial.println("OK");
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
  if (ready() && verified && liveCaptions.load() && chosen.volume) {
    for (const char *cmd : {"bench", "legacy", "story", "bench-fast",
                            "legacy-fast", "story-fast"}) {
      if (strcmp(usb, cmd))
        continue;
      submit(*cmd == 'b'   ? Job::Bench
             : *cmd == 'l' ? Job::Legacy
                           : Job::Story,
             0, strstr(cmd, "-fast") != nullptr);
      Serial.println("OK");
      return;
    }
  }
  if (!strcmp(usb, "demo") && ready() && verified) {
    submit(Job::Demo);
    Serial.println("OK");
    return;
  }
  if (!strcmp(usb, "picture") && showPictureButton()) {
    openPicture();
    Serial.println("OK");
    return;
  }
  if (!strcmp(usb, "briefing") && ready() && verified && agentsRead.load()) {
    briefing();
    Serial.println("OK");
    return;
  }
  if ((!strncmp(usb, "setup ", 6) && provision(usb + 6)) ||
      (configured && !strncmp(usb, "token ", 6) && changeToken(usb + 6))) {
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
  ota::startup();
  auto cfg = M5.config();
  cfg.serial_baudrate = 0;
  cfg.internal_imu = true;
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
    ota::confirm(false);
    M5.Display.fillScreen(TFT_BLACK);
    M5.Display.drawString("Memory error", 10, 100);
    for (;;) {
      Serial.printf("ERROR MEMORY psram=%u heap=%u audio=%d\n",
                    ESP.getPsramSize(), ESP.getFreeHeap(),
                    int(sound != nullptr));
      delay(1000);
    }
  }
  Preferences prefs;
  if (prefs.begin("familiar", true)) {
    chosen = Choice::unpack(prefs.getUShort("choice", chosen.packed()));
    prefs.end();
  }
  idle.activity(millis());
  lastBattery = millis() - 10000;
  configured = loadSettings();
  if (!configured) {
    ota::confirm(false);
    show(Mode::Setup, "Set up over USB");
    return;
  }
  if (M5.Rtc.isEnabled())
    M5.Rtc.setSystemTimeFromRtc();
  xTaskCreatePinnedToCore(attentionTask, "attention", 12288, nullptr, 1,
                          &attentionWorker, 0);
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
  sense(millis());
  if (M5.Touch.getDetail().isPressed())
    wake(millis());
  touch();
  if (mode == Mode::Speaking)
    playFrame();
  connection();
  serialInput();
  uint32_t now = millis();
  if (viewingPanel()) {
    idle.activity(now);
    delay(5);
    return;
  }
  if (mode == Mode::Picture) {
    if (now - entered < 60000) {
      delay(8);
      return;
    }
    tap();
  }
  if (menu) {
    idle.activity(now);
    if (previewPlaying && now - previewStart > 70 && !M5.Speaker.isPlaying())
      stopPreview();
    if (now - entered > 60000 && !busy)
      pick(Pick::Cancel);
    else if (now - lastFrame >= 65) {
      lastFrame = now;
      if (updatePage != ota::Page::Closed)
        face.firmware(updatePage, updateLine);
      else {
        auto available = fastVoices.load();
        auto profile = resolveProfile(draft, available);
        face.picker(draft.index, draft.volume, profile.name, profile.voice,
                    notice, draft.quick, available);
      }
    }
    delay(2);
    return;
  }
  if ((mode == Mode::Happy && now - entered > 3500) ||
      (mode == Mode::Answer && !busy && now - entered > 18000))
    show(Mode::Ready, "Hold to talk");
  // Network retries alone should not relight a sleeping device.
  if (!configured || pendingPress || taps.waiting(now) || ota::pending() ||
      (mode != Mode::Ready && mode != Mode::Doze && mode != Mode::Error &&
       mode != Mode::Linking))
    idle.activity(now);
  auto stage = idle.stage(now);
  if (mode == Mode::Ready && stage == Idle::Stage::Dim)
    show(Mode::Doze, "Lift or tap to wake");
  if (stage == Idle::Stage::Off && !panelOff) {
    M5.Display.sleep();
    panelOff = true;
    watchDrawn = envelopeDrawn = pictureDrawn = false;
    lastPoll = 0;
    attentionAt.store(0);
    watchAt.store(0);
    Serial.println("PANEL OFF");
  }
  if (panelOff) {
    delay(16);
    return;
  }
  if (attentionWorker && verified && agentsRead.load() && ready() && !busy &&
      !pendingPress && WiFi.isConnected() &&
      (!lastPoll || now - lastPoll >= 12000)) {
    lastPoll = now;
    xTaskNotifyGive(attentionWorker);
  }
  if (now - lastBattery >= 10000 && !buffering && mode != Mode::Listening) {
    lastBattery = now;
    battery.update(M5.Power.getBatteryLevel(), M5.Power.getVBUSVoltage());
  }
  if (now - lastFrame >= (mode == Mode::Doze ? 110 : 60)) {
    lastFrame = now;
    envelopeDrawn = showEnvelope(now);
    watchDrawn = showWatch(now);
    pictureDrawn = showPictureButton();
    const uint32_t age = now - (mode == Mode::Listening ? pressAt : entered);
    face.render(mode, age, message, meter,
                verified && WiFi.isConnected(), chosen.index, canStop(),
                battery, envelopeDrawn, watchDrawn, buffering, pictureDrawn);
    // Reaching the loop with a provisioned board and a drawn frame is a
    // local health check. A Wi-Fi or service outage must not cause rollback.
    if (ota::pending())
      ota::confirm(configured && M5.Touch.isEnabled() &&
                   M5.Display.width() == 320 && M5.Display.height() == 240);
  }
  delay(2);
}
