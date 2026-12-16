// A bounded WebSocket session on the same pinned TLS transport. This endpoint
// sends unfragmented captions only. Unexpected frames fall back to HTTPS.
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
  bool open() {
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
        String("GET /v1/audio/listen HTTP/1.1\r\nHost: ") + settings.address +
        ":" + String(settings.port) +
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
  bool event(bool ended, String &finalText) {
    uint8_t head[2];
    if (!read(head, 2, ended ? 8500 : 1500) || head[0] != 0x81 || head[1] > 126)
      return false;
    size_t count = head[1];
    if (count == 126) {
      if (!read(head, 2))
        return false;
      count = 256 * head[0] + head[1];
    }
    if (count < 2 || count > 2049 || !read(jsonBuffer, count))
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
  bool listen(String &text) {
    if (!open())
      return false;
    size_t sent = 0;
    while (!stopLatch.cancelled()) {
      bool released = capture.released.load();
      size_t ready = capture.complete.load();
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
        return true;
      } else
        delay(3);
      if (tls.available() > 0 && !event(false, text))
        return false;
    }
    return false;
  }
};
