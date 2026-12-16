# Familiar on M5Stack CoreS3

Pick a companion to keep you company through a conversation. Each one
has its own animations, landscape colors and voice. The face and side
meters react to audio levels. The board draws the scene and controls the
microphone and speaker. Familiar handles transcription, conversation history,
model calls and speech.

## Use it

1. Wait for **READY**. Hold anywhere on the touchscreen until
   **MIC ON** appears. Speak, then lift your finger. Recording stops
   automatically at 15 seconds.
2. Watch the transcript while Familiar thinks. The board shows a short
   passage of the reply and speaks it. **Tap once** when **TAP TO STOP**
   appears to cancel while waiting or interrupt playback. Extra taps within
   450 ms of a stop tap are ignored so they won't open Settings.
3. Hold again to continue the conversation. A short tap wakes the companion
   or makes it wave. Hold to speak directly from a dark screen.

### Battery and standby

The top bar shows the battery level. On battery power it turns gold at
30% and orange at 15%. A plus indicates external power. A dash means the
level is unavailable. The gauge refreshes about every ten seconds.

After 30 seconds without a touch or movement the companion dozes. At
90 seconds the LCD and backlight switch off and animation stops. Lift,
tilt or tap to wake it. Motion is checked roughly every 32 ms. The board
stays connected to Wi-Fi and keeps the current conversation in memory.
The processor, touch sensor and motion sensor remain active. A tap still
works if the motion sensor is unavailable. Settings, updates, recording
and active responses keep the display awake.

The board keeps its active conversation ID in RAM. Restart to start a new
thread. Use `familiar list` and `familiar history ID` to see the full exchanges.
The microphone is active only during a physical hold. The camera is unused.
With live captions enabled, microphone audio travels to Familiar during the
hold over authenticated WSS. The companion nods when new words appear.
Captions are provisional. Only the transcript returned after release can
start a turn. The board keeps the recording in RAM until then and falls back
to uploading it as a WAV if streaming fails or is unavailable.

Stopping drops any remaining reply on the board. A request that already reached the service may still
finish and appear in history. Wait for the network task to finish before
asking another question.

Tilt the board sideways to shift the companion’s gaze and move the hills
and stars. A gentle twist animates the ears, leaves or wings. Motion stays
on the board and never triggers a recording. Settings stay still. A board
without a working IMU keeps its usual idle and voice animations.

## Choose a companion

**Double-tap** while the companion is idle or dozing. Keep both taps brief.
The arrows cycle through the five companions. The speaker buttons change
volume from 0 to 10. Tap the volume indicator at the top right to mute or
restore the previous level while editing. At zero the screen still shows
the answer. Use **Save** to keep your changes.

| Orbit · Heart | Moss · Emma |
| --- | --- |
| ![A little hovering robot against a blue sky](docs/orbit.png) | ![A forest spirit with leafy ears and a flower](docs/moss.png) |
| **Ember · Puck** | **Vesper · Fable** |
| ![A tiny dragon under a sunset](docs/ember.png) | ![A purple owl under a full moon](docs/vesper.png) |

The four images above are CoreS3 captures from the earlier picker. The fifth
companion is **Pip · Fenrir**, a goblin with a patched cap, one gold hoop
and ears that perk up as you talk. Tap left from Orbit to meet Pip.

![Pip at rest, listening, smiling and asleep](docs/pip.png)

This strip was rendered from the firmware drawing code on a desktop.
The actual display shows one pose at a time with controls and text.

On a server advertising Fast speech, tap **Character voice** at the top
center to switch to **Fast voice**. It uses the same Piper voice for every
companion. Tap again for each character's own voice. **Preview** plays a short
introduction through the speech service. Tap Preview again to stop.
The microphone stays off and previews create no conversation entries.

**Save** remembers the character, voice and volume across restarts.
**Cancel** or a minute of inactivity discards your edits. Changing the
companion keeps the current chat. A fresh install starts with Orbit at
volume 5.

## Install

Use Familiar server 0.3.0 or later for wireless updates. For a new device,
[prepare the signing key](#prepare-a-signing-key) **before** the first USB
build if you want to update over Wi-Fi. Omitting the key builds USB-only
firmware.
Use a CoreS3 with 16 MiB flash and 8 MiB quad-SPI PSRAM, a data-capable USB-C
cable, Python 3 and PlatformIO Core. The commands below run in
`firmware/cores3` on Linux. Select the board's USB serial path explicitly.
Use a stable by-id symlink when available.

```sh
python3 -m venv .venv
. .venv/bin/activate
python -m pip install platformio pyserial
ls /dev/serial/by-id/
export FAMILIAR_PORT=/dev/serial/by-id/REPLACE_WITH_YOUR_BOARD
pio run -e cores3 -j 4
```

Uploading replaces the installed application and partition table. Keep a
verified backup of the previous flash image in a private directory outside
Git. When ready to install, run the build and upload command.

```sh
tools/flash.sh
python tools/device.py --port "$FAMILIAR_PORT" info
```

## Provision over USB

Use a private 2.4 GHz Wi-Fi network with a passphrase. The server needs
both audio providers, a reachable IPv4 address and a TLS certificate with
a DNS subject alternative name. The client connects to the supplied IP and
checks the server name on the certificate. The name need not resolve on
your network. A self-signed certificate can cover both names by including
`IP:ADDRESS,DNS:NAME` in the [certificate setup](../../deploy/README.md#self-signed-https).

Copy the trusted public PEM and private bearer token to the provisioning
workstation over a secure channel. Use the name on the certificate and the
actual HTTPS port. The USB tool prompts for the SSID and hides the password.

```sh
python tools/device.py --port "$FAMILIAR_PORT" setup \
  --address "$ADDRESS" --server-name "$NAME" --server-port "$PORT" \
  --certificate "$HOME/.config/familiar/server.pem" \
  --token-file "$HOME/.config/familiar/client.token"
```

The tool sets the real-time clock from the workstation. After reboot, the
board checks the authenticated status endpoint. Look for `wifi=1 verified=1`
in `info`. Repeat setup after a certificate change, loss of clock time or
network change. A tap retries a failed connection.

**Treat the board as a trusted device.** Credentials persist in unencrypted
NVS and may be recovered by someone with physical access. The token grants
access to the entire Familiar store. Installing new firmware can leave NVS
intact. Rotate credentials if the device is lost and securely wipe the board
before passing it on. Never commit flash dumps, transcripts or private
screenshots. The firmware build and serial status output contain no credentials.

## USB checks

```sh
python tools/device.py --port "$FAMILIAR_PORT" info
python tools/device.py --port "$FAMILIAR_PORT" doze
python tools/device.py --port "$FAMILIAR_PORT" tap
python tools/device.py --port "$FAMILIAR_PORT" screen /tmp/familiar.ppm
python tools/device.py --port "$FAMILIAR_PORT" demo
```

To exercise the menu over USB, run these commands from the idle screen.
They simulate a double-tap, next character, and Cancel.

```sh
python tools/device.py --port "$FAMILIAR_PORT" settings
python tools/device.py --port "$FAMILIAR_PORT" pick 284 96
python tools/device.py --port "$FAMILIAR_PORT" pick 44 215
```

The screenshot command saves a 320 × 240 RGB frame. The demo synthesizes a
short question, transcribes it, asks the model in a separate conversation
and plays the answer aloud. It creates one saved exchange and leaves the
microphone off. Serial control has no command to start a recording.

The following host test covers idle timing, wake thresholds, battery levels,
gestures, cancellation, settings, speech splitting and WAV parsing.
It also accepts a path to a 24 kHz, mono, 16-bit Familiar speech WAV.

```sh
c++ -std=c++11 -Wall -Wextra -Werror test/audio_test.cpp -o .venv/audio-test
.venv/audio-test
```

## Implementation limits

The network task processes one turn at a time. It uses the authenticated
`/v1/audio/transcriptions`, `/v1/turns` and `/v1/audio/speech` routes.
With Familiar 0.6.0 or later and enough free PSRAM, unmuted devices use
[spoken turns](../../README.md#spoken-turns) to fetch the opening audio
and caption together. The device can queue up to five more clips at sentence or clause boundaries.
The serial log reports `FIRST_AUDIO_MS` from release to queuing the first
clip for playback. USB `info` also reports screen, battery and USB status.

With firmware 0.6.0 and a server advertising `live_captions`, the device
uses the [listening socket](../../README.md#live-listening) and sends
160 ms chunks while recording. Input is mono 16 kHz PCM. Playback accepts mono 16-bit PCM WAV up to
2 MiB per clip. With enough free PSRAM, the device splits longer passages
at a sentence boundary and plays the opening while fetching the remainder.
A slow connection or speech service can leave a pause. Short replies use
one request. JSON responses are limited to 64 KiB. The device reads up to the
first 450 UTF-8 bytes of a reply and prefers a sentence boundary. The
built-in fonts work best with English text.

## Firmware updates

Double-tap the screen. Save or discard any pending volume and character
edits first. Choose **Updates → Check**. If a newer signed version appears,
tap **Install** or choose **Back** to keep your current version. Keep power
connected during installation. The board will also accept an install on
battery with at least 30% charge.

![The CoreS3 showing an available firmware update](docs/available.png)
![The settings screen with audio muted](docs/muted.png)

The board restarts after installation. Your Wi-Fi, Familiar access, character
and volume stay in flash. The active thread ID lives in RAM, so the next
question starts a new chat. Existing history stays on the server.

### Prepare a signing key

Run these commands once on the signing workstation from `firmware/cores3`.
Keep a protected backup of the private key. The board only receives the
public key. A lost private key or a change of trust requires USB access.
A device running firmware before 0.3.0 also needs a one-time USB update.

```sh
umask 077
mkdir -p "$HOME/.config/familiar"
key="$HOME/.config/familiar/cores3-signing.pem"
( set -C; openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 > "$key" ) &&
  python3 tools/ota.py prepare "$key"
```

For an existing key, run only the `prepare` command after setting `key`.
The generated `src/ota_key.h` is ignored by Git. A remote builder needs
that header alongside the source. Keep the private key off remote build hosts.
Build and install over USB as described above. Look for `ota=1` in USB
`info`. Do not overwrite OTA slot metadata on a running system as part
of a routine wireless update.

### Publish a new version

1. Increase `FAMILIAR_VERSION` in `platformio.ini` using three integer
   components in the range 0–255. Keep the partition table and bootloader
   compatible. Prepare the same public key and build the new app.
2. Test and sign the exact app on the workstation. The tool checks the
   image type, embedded public key and version and refuses to overwrite an
   existing output file.

```sh
python3 test/ota_test.py
pio run -e cores3 -j 4
key="$HOME/.config/familiar/cores3-signing.pem"
python3 tools/ota.py sign "$key" .pio/build/cores3/firmware.bin release.ota
sha256sum release.ota
```

3. Copy the signed package privately to a temporary file in the server's
   release directory. Verify the checksum and atomically rename it to
   `cores3.ota`. Switchyard template revision 5 already selects
   `/opt/familiar/cores3.ota`. For a native service set `--cores3-ota PATH`
   or `FAMILIAR_CORES3_OTA` to the file path. For containers, mount the
   directory read-only so a replacement becomes visible. No restart is
   needed to replace a package.
4. Run **Updates → Check → Install** on the board. After reboot, verify
   the installed version. USB diagnostics also report the active `slot`
   and `pending=0` after successful startup.

### What gets verified

The service exposes two authenticated GET routes over the existing HTTPS
connection. The device checks a 128-byte header from `/v1/firmware/cores3`.
It verifies an ECDSA P-256 signature over the board and format identifier,
version, length and SHA-256 digest. It offers only newer versions. Install
fetches `/v1/firmware/cores3/image` into the existing 2 MiB audio buffer.
A changed file or interrupted download fails verification before flashing.

The 16 MiB build has two 6.25 MiB slots. The updater writes to the inactive
slot and selects it only after ESP-IDF validates the image. The new app
defers Arduino's early acceptance until the first frame, touch, display
dimensions, credentials and local allocations pass startup checks. A failed
check or reset before acceptance triggers [ESP-IDF rollback](https://docs.espressif.com/projects/esp-idf/en/v4.4.7/esp32s3/api-reference/system/ota.html#app-rollback).
A 30-second timer requests a reset if setup stalls. Wi-Fi availability is
independent of this check. Keep USB recovery available. These application
checks do not enable hardware secure boot or flash encryption.
