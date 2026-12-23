// A bounded WebSocket session on the same pinned TLS transport. This endpoint
// uses unfragmented server frames. HTTPS fallback ends at turn submission.
class Listener {
  Transport tls;

  bool read(uint8_t *p, size_t len, uint32_t timeout = 1500) {
    uint32_t start = millis();
    while (len && !stopLatch.cancelled() && millis() - start < timeout) {
      int count = tls.available();
      if (count <= 0) {
        if (!tls.connected())
          return false;
        delay(3);
        continue;
      }
      int n = tls.read(p, std::min(len, size_t(count)));
      if (n <= 0)
        return false;
      p += n;
      len -= n;
    }
    return len == 0;
  }
  String encode(const uint8_t *p, size_t n) {
    unsigned char data[40];
    size_t len = 0;
    if (mbedtls_base64_encode(data, sizeof data, &len, p, n))
      return "";
    data[len] = 0;
    return String(reinterpret_cast<char *>(data));
  }
  bool open(bool dialog) {
    if (!WiFi.isConnected() ||
        !tls.connect(settings.address, settings.port, 2400))
      return false;
    uint8_t nonce[16], digest[20];
    esp_fill_random(nonce, sizeof nonce);
    String key = encode(nonce, sizeof nonce);
    String seed = key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    if (key.isEmpty() ||
        mbedtls_sha1_ret((const uint8_t *)seed.c_str(), seed.length(), digest))
      return false;
    String request =
        String(dialog ? "GET /v1/audio/dialog HTTP/1.1\r\nHost: "
                      : "GET /v1/audio/listen HTTP/1.1\r\nHost: ") +
        settings.address + ":" + String(settings.port) +
        "\r\nUpgrade: websocket\r\nConnection: "
        "Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: " +
        key + "\r\nAuthorization: Bearer " + settings.token + "\r\n\r\n";
    if (tls.print(request) != request.length())
      return false;
    bool accepted = false, upgrade = false, switched = false;
    String header;
    uint32_t start = millis();
    for (unsigned i = 0; i < 4096 && millis() - start < 2500; ++i) {
      uint8_t b;
      if (!read(&b, 1))
        return false;
      if (b == '\r')
        continue;
      if (b != '\n') {
        header += char(b);
        continue;
      }
      if (header.isEmpty())
        return switched && accepted && upgrade;
      if (!switched) {
        if (!header.startsWith("HTTP/1.1 101 "))
          return false;
        switched = true;
      }
      int split = header.indexOf(':');
      if (split > 0) {
        String value = header.substring(split + 1);
        value.trim();
        String name = header.substring(0, split);
        if (name.equalsIgnoreCase("Sec-WebSocket-Accept"))
          accepted = value == encode(digest, sizeof digest);
        if (name.equalsIgnoreCase("Upgrade"))
          upgrade = value.equalsIgnoreCase("websocket");
      }
      header = "";
    }
    return false;
  }
  bool send(uint8_t opcode, const uint8_t *data, size_t n) {
    uint8_t mask[4];
    esp_fill_random(mask, sizeof mask);
    size_t count = wire::frame(jsonBuffer, opcode, data, n, mask);
    return count && tls.write(jsonBuffer, count) == count;
  }
  bool header(uint8_t &kind, size_t &count, uint32_t timeout) {
    uint8_t head[2];
    if (!read(head, 2, timeout) || (head[0] != 0x81 && head[0] != 0x82) ||
        head[1] > 126)
      return false;
    kind = head[0];
    count = head[1];
    if (count == 126) {
      if (!read(head, 2))
        return false;
      count = 256 * head[0] + head[1];
    }
    return count > 0 && count <= 16384;
  }
  bool event(bool ended, String &finalText) {
    uint8_t kind;
    size_t count;
    if (!header(kind, count, ended ? 15000 : 1500) || kind != 0x81 ||
        count < 2 || count > 4097 || !read(jsonBuffer, count))
      return false;
    jsonBuffer[count] = 0;
    const char *line = reinterpret_cast<const char *>(jsonBuffer + 1);
    if (jsonBuffer[0] == 'F' && ended)
      finalText = line;
    else if (jsonBuffer[0] == 'P') {
      if (!ended)
        sendUpdate(Mode::Listening, line);
    } else
      return false;
    return true;
  }

public:
  bool listen(String &text, bool dialog, size_t fixture = 0) {
    if (!open(dialog))
      return false;
    size_t sent = 0;
    uint32_t start = millis();
    while (!stopLatch.cancelled()) {
      bool released = capture.released.load();
      size_t ready = capture.complete.load();
      if (fixture) {
        // USB diagnostic only. Simulate completed 40 ms microphone frames.
        ready = std::min(fixture, size_t((millis() - start) / 40) * 1280);
        released = ready == fixture;
        if (released && !capture.released.load()) {
          capture.releaseMs.store(millis());
          capture.finish(fixture);
          sendUpdate(Mode::Transcribing, "Checking words...");
        }
      }
      if (ready < sent || ready > audio::limit * 2)
        return false;
      size_t n = std::min(size_t(5120), ready - sent);
      if (n == 5120 || (released && n)) {
        if (!send(2, sound + audio::header + sent, n))
          return false;
        sent += n;
      } else if (released) {
        if (!send(1, (const uint8_t *)"end", 3))
          return false;
        while (text.isEmpty())
          if (!event(true, text))
            return false;
        capture.finalMs.store(millis() - capture.releaseMs.load());
        Serial.printf("VOICE_FINAL_MS %u\n", unsigned(capture.finalMs.load()));
        return true;
      } else
        delay(3);
      if (tls.available() > 0 && !event(false, text))
        return false;
    }
    return false;
  }

  // Never retry after sending this command. The answer may already be saved.
  bool reply(const char *voice, bool demo, const char *revision) {
    StaticJsonDocument<256> cmd;
    cmd["streaming"] = true;
    if (!demo && *revision)
      cmd["revise_id"] = revision;
    cmd["voice"] = voice;
    if (!demo && *conversation)
      cmd["conversation_id"] = static_cast<const char *>(conversation);
    String payload;
    serializeJson(cmd, payload);
    if (stopLatch.cancelled() ||
        !send(1, reinterpret_cast<const uint8_t *>(payload.c_str()),
              payload.length()))
      return false;
    PlaybackBuffer buffer;
    static_assert(PlaybackSlots::size * PlaybackSlots::count <= audio::capacity, "playback capacity");
    PlaybackSlots slots;
    String line, answer;
    const uint32_t start = millis();
    while (!stopLatch.cancelled() && millis() - start < 1810000) {
      uint8_t kind;
      size_t count;
      if (!header(kind, count, 95000))
        return false;
      if (kind == 0x82) {
        if (count > 8192)
          return false;
        size_t offset = slots.offset() + buffer.pending;
        if (!buffer.append(count) || !read(sound + offset, count, 4000))
          return false;
        if (!offset)
          Serial.printf("VOICE_PCM_MS %u\n",
                        unsigned(millis() - capture.releaseMs.load()));
        size_t bytes = buffer.take();
        if (bytes) {
          audio::Clip part;
          part.pcm = reinterpret_cast<int16_t *>(sound + slots.offset());
          part.count = bytes / 2;
          part.rate = buffer.rate;
          sendUpdate(Mode::Speaking, line.c_str(), false, part);
          slots.advance();
        }
        continue;
      }
      if (buffer.remaining || count > 16384 || !read(jsonBuffer, count))
        return false;
      if (jsonBuffer[0] == 'D' && count == 1 && !answer.isEmpty()) {
        Serial.printf("VOICE_DONE_MS %u bytes=%u\n",
                      unsigned(millis() - capture.releaseMs.load()),
                      unsigned(buffer.used));
        sendUpdate(Mode::Answer, answer.c_str(), true);
        return true;
      }
      DynamicJsonDocument meta(count + 512);
      if (count < 2 || deserializeJson(meta, jsonBuffer + 1, count - 1) ||
          !meta["text"].is<const char *>())
        return false;
      const char *text = meta["text"];
      if (!*text)
        return false;
      if (jsonBuffer[0] == 'A' && answer.isEmpty()) {
        const char *id = meta["conversation_id"];
        if (!id || strlen(id) != 36 || (!demo && !copyField(conversation, id)))
          return false;
        if (!demo && !offerReview(meta))
          return false;
        if (!demo) {
          const char *route = meta["assistant"] | "";
          activeAssistant.store(!strcmp(route, "codex")    ? 1
                                : !strcmp(route, "claude") ? 2
                                : !strcmp(route, "agy")    ? 3
                                                           : 0);
        }
        // Familiar 0.28+ streams full unclipped answers; bound the tiny LCD caption cleanly.
        if (strlen(text) > 400) {
          answer = String(text).substring(0, 397) + "...";
        } else {
          answer = text;
        }
        sendUpdate(Mode::Answer, answer.c_str());
      } else if (jsonBuffer[0] == 'L' && strlen(text) <= 450 &&
                 buffer.begin(meta["rate"] | 0U, meta["bytes"] | 0U,
                              96U * 1024U * 1024U)) {
        line = text;
      } else
        return false;
    }
    return false;
  }
};
