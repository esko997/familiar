#pragma once
#include "audio.h"
#include "companion.h"
#include "ota.h"
#include "profiles.h"

struct Settings {
  char ssid[33], pass[65], address[16], name[128], token[257], cert[2048];
  uint16_t port;
};
enum class Job { Check, Voice, Demo, Preview, FirmwareCheck, FirmwareInstall };
struct Request {
  Job job;
  Choice choice;
  size_t bytes;
};
struct Update {
  Mode mode;
  char message[641];
  bool done;
  ota::Page page;
};
extern Settings settings;
extern uint8_t *sound;
extern audio::Clip clip;
extern QueueHandle_t requests, updates;
void serviceTask(void *);
bool loadSettings();
bool provision(char *json);
