#include "ota.h"
#include "audio.h"
#include <Arduino.h>
#include <esp_ota_ops.h>
#include <esp_timer.h>
#include <mbedtls/pk.h>
#include <mbedtls/sha256.h>

#if __has_include("ota_key.h")
#include "ota_key.h"
#else
// A build without an operator-supplied public key is USB-only.
constexpr unsigned char otaKey[] = {0};
#endif

#if !defined(CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE) ||                         \
    !defined(CONFIG_APP_ROLLBACK_ENABLE)
#error "CoreS3 requires OTA rollback support"
#endif

// Override the Arduino core's weak hook. The default accepts a pending
// image before setup(), too early for the display and input self-checks.
extern "C" bool verifyRollbackLater() { return true; }

namespace ota {
namespace {
const char identity[] = "Familiar/CoreS3/" FAMILIAR_VERSION;
uint32_t expectedSize = 0;
uint8_t expectedHash[32];
esp_timer_handle_t deadline = nullptr;

bool authentic(const uint8_t *header) {
  mbedtls_pk_context key;
  mbedtls_pk_init(&key);
  uint8_t hash[32];
  bool ok = mbedtls_sha256_ret(header, 48, hash, 0) == 0 &&
            mbedtls_pk_parse_public_key(&key, otaKey, sizeof otaKey) == 0 &&
            mbedtls_pk_can_do(&key, MBEDTLS_PK_ECDSA) &&
            mbedtls_pk_verify(&key, MBEDTLS_MD_SHA256, hash, sizeof hash,
                              header + 49, header[48]) == 0;
  mbedtls_pk_free(&key);
  return ok;
}
void rollback() {
  esp_ota_mark_app_invalid_rollback_and_reboot();
  esp_restart();
}
} // namespace

bool enabled() { return sizeof otaKey == 91; }
const char *slot() { return esp_ota_get_running_partition()->label; }
bool pending() { return deadline != nullptr; }

void startup() {
  Serial.println(identity);
  esp_ota_img_states_t state;
  if (esp_ota_get_state_partition(esp_ota_get_running_partition(), &state) !=
          ESP_OK ||
      state != ESP_OTA_IMG_PENDING_VERIFY)
    return;
  // Rebooting an unconfirmed image returns to the prior slot, even if
  // Arduino setup or the first frames hang before confirm().
  esp_timer_create_args_t args{};
  args.callback = [](void *) { esp_restart(); };
  args.name = "ota-boot";
  if (esp_timer_create(&args, &deadline) != ESP_OK ||
      esp_timer_start_once(deadline, 30000000ULL) != ESP_OK)
    rollback();
}
void confirm(bool healthy) {
  if (!pending())
    return;
  if (!healthy || esp_ota_mark_app_valid_cancel_rollback() != ESP_OK)
    rollback();
  esp_timer_stop(deadline);
  esp_timer_delete(deadline);
  deadline = nullptr;
  Serial.println("OTA confirmed");
}

const char *inspect(const uint8_t *data, size_t len, char (&version)[24]) {
  expectedSize = 0;
  if (!enabled())
    return "USB setup required";
  if (!wellFormed(data, len, audio::capacity) || !authentic(data))
    return "Invalid signature";
  unsigned a, b, c;
  if (sscanf(FAMILIAR_VERSION, "%u.%u.%u", &a, &b, &c) != 3 || a > 255 ||
      b > 255 || c > 255)
    return "Invalid local version";
  uint32_t current = (a << 16) | (b << 8) | c;
  if (number(data + 8) <= current)
    return "Up to date";
  const esp_partition_t *dest = esp_ota_get_next_update_partition(nullptr);
  if (!dest || dest->size < number(data + 12))
    return "No space for update";
  snprintf(version, sizeof version, "%u.%u.%u", data[9], data[10], data[11]);
  expectedSize = number(data + 12);
  memcpy(expectedHash, data + 16, sizeof expectedHash);
  return nullptr;
}

bool matches(const uint8_t *image, size_t size) {
  uint8_t hash[32];
  return expectedSize && size == expectedSize && image[0] == 0xe9 &&
         image[12] == 9 && image[13] == 0 &&
         mbedtls_sha256_ret(image, size, hash, 0) == 0 &&
         memcmp(hash, expectedHash, sizeof hash) == 0;
}

bool install(const uint8_t *image, size_t size) {
  const esp_partition_t *dest = esp_ota_get_next_update_partition(nullptr);
  if (!dest || dest->address == esp_ota_get_running_partition()->address ||
      dest->size < size || !matches(image, size))
    return false;
  expectedSize = 0;
  esp_ota_handle_t handle;
  if (esp_ota_begin(dest, size, &handle) != ESP_OK)
    return false;
  // Keep the source of each flash write in internal RAM, outside PSRAM.
  uint8_t block[2048];
  for (size_t pos = 0; pos < size; pos += sizeof block) {
    const size_t n = std::min(size - pos, sizeof block);
    memcpy(block, image + pos, n);
    if (esp_ota_write(handle, block, n) != ESP_OK) {
      esp_ota_abort(handle);
      return false;
    }
    delay(1);
  }
  return esp_ota_end(handle) == ESP_OK &&
         esp_ota_set_boot_partition(dest) == ESP_OK;
}
} // namespace ota
