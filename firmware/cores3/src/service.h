#pragma once
#include "audio.h"
#include "companion.h"
#include "interaction.h"
#include "ota.h"
#include "profiles.h"
#include "review.h"
#include "stream.h"

struct Settings {
  char ssid[33], pass[65], address[16], name[128], token[257], cert[2048];
  uint16_t port;
};
enum class Job {
  Check,
  Voice,
  Stream,
  Demo,
  Briefing,
  Notification,
  Acknowledge,
  Picture,
  Confirm,
  Cancel,
  Bench,
  Legacy,
  Story,
  Preview,
  FirmwareCheck,
  FirmwareInstall
};
struct Request {
  Job job;
  Choice choice;
  size_t bytes;
  ActionTicket action;
};
struct Update {
  Mode mode;
  char message[641];
  bool done;
  ota::Page page;
  audio::Clip segment;
  ActionTicket action;
};
extern Settings settings;
extern uint8_t *sound;
extern audio::Clip clip;
extern StopLatch stopLatch;
extern Capture capture;
extern std::atomic<bool> liveCaptions;
extern std::atomic<uint8_t> fastVoices, activeAssistant;
extern std::atomic<bool> scopedDevice, agentsRead, imagesEnabled;
extern std::atomic<uint32_t> attentionAt, watchAt;
extern TaskHandle_t attentionWorker;
void attentionTask(void *);
bool changeToken(const char *token);
extern QueueHandle_t requests, updates;
void serviceTask(void *);
bool loadSettings();
bool provision(char *json);
