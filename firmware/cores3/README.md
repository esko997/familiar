# Familiar on M5Stack CoreS3

Pick a companion to keep you company through a conversation. Each one
has its own animations, landscape colors and voice. The face and side
meters react to audio levels. The board draws the scene and controls the
microphone and speaker. Familiar handles transcription, conversation history,
model calls and speech.

## Use it

1. Wait for **READY**. Press the companion and start speaking. Keep your
   finger down until you finish, then lift it to ask. Recording stops
   automatically after 60 seconds, even if you keep holding. Pauses are
   fine. The timer includes the opening audio from the initial touch.
   Use server 0.19.2 or later for full-length streaming.
2. Watch the transcript while Familiar thinks. The board shows a short
   passage of the reply and speaks it. **Tap once** when **TAP TO STOP**
   appears to cancel while waiting or interrupt playback. Extra taps within
   450 ms of a stop tap are ignored so they won't open Settings.
3. Hold again to continue the conversation. A short tap wakes the companion
   or makes it wave. Hold to speak directly from a dark screen.

### Review a Switchyard note

With Notes enabled for this device, try “Make a note on Switchyard
capturing my idea for a solar-powered timer” or “Append to the Switchyard
note LILAC saying test boot time on the laptop.”

Wait for **REVIEW** after the spoken preview. At zero volume the screen
opens immediately after the text reply. Check the destination and
transcription. Tap **More** to see subsequent pages. Tap **Confirm** on
the last page to submit once, or **Cancel** on any page to discard.
When **HOLD TO EDIT** appears, hold the preview text until listening
starts. Say the change, release and check the replacement proposal. An
edit never approves the original. The microphone stays off until you
hold. Each new page ignores taps for the first half second and requires
a fresh press and release.

The server expires the request after one minute, including time spent
speaking. The device countdown begins on receipt and can finish slightly
later. Stopping playback, waiting for expiry or rebooting never approves
a request. Approval requires a deliberate touch, and anyone holding the
device can touch **Confirm**. The device shows the result on
screen and never retries a decision automatically. If the result is
uncertain, check Switchyard before submitting again.

The small display uses straight quotes and plain dashes. Characters
outside its Latin font may appear as Unicode values such as `[U+00E9]`.
The display conversion leaves the actual note unchanged.

### Pictures

On a server with [drawings enabled](../../docs/OPERATIONS.md#pictures) for this
device, hold the screen and say “Draw a tiny robot exploring a forest.”
Release, review the subject and confirm. When idle, tap the small landscape below the status
label at the upper left. If it's still drawing, try again in a little
while. Each tap checks the latest request, even after the board restarts.
The picture fills a 240 × 240 square. Tap anywhere to dismiss it or wait
one minute. The full-size PNG is available in the dashboard gallery if
the administrator granted access.

The device downloads only on demand and reuses the idle recording buffer.
USB `info` reports `images=1` when the button is enabled. Use `picture`
to open it and `tap` to close it.

### Silent envelope

With [agent access](../../docs/SIDE2.md#agent-status), the CoreS3 checks for
pending input every 12 seconds while awake and idle. A gold envelope in
the top right replaces MIC OFF when an agent is waiting. It never wakes
the screen or plays a sound by itself. Tap the envelope for a fresh
briefing in the selected voice. Mute gives you captions only. Tap once
to stop playback. The envelope clears when the next check sees no pending
input or the feed expires. Listening and settings remain available elsewhere
on the display. A briefing never answers or dismisses an agent prompt.

### Agent replies

With [reply access](../../docs/SIDE2.md#reading-agent-replies), ask “What
did garden-dev say?” to hear a short summary. Follow up with “Read that
word for word” for the full reply. Tap once to stop. Long readings require
sound on and the live voice connection. Muted captions show a short passage.

### Watch notifications

A mint bell beside the battery means an agent watch has a notification.
Tap it to read the oldest pending notice. The bell uses the same silent
attention check as the gold envelope. Both icons can appear together.
The screen stays asleep until you wake it.

Tap **More** to see additional pages, then **Acknowledge** on the last
page to dismiss just that notification on Familiar. **Close** or waiting
one minute leaves the notice pending. Acknowledging never sends a reply
to the agent. The bell returns on the next check if more notices await.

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
thread. A client with the same identity and history scope can read those exchanges.
A press on the companion starts buffering locally in RAM (**MIC ON LOCAL**).
A release before the 200 ms hold is confirmed discards those samples on the
board. This applies to both taps of a double tap. The microphone stays off
in Settings, during playback and while idle. The camera is unused.

Once the press becomes a hold, the recording includes the opening audio.
With live captions enabled, the board streams it to Familiar over authenticated WSS. The companion nods when new words appear.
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
center to switch to **Fast voice**. Orbit uses Lessac, Moss uses Alba, Ember
uses Ryan, Vesper uses Alan and Pip uses Joe. If a Fast voice is missing,
the board uses Lessac. Tap again to return to the original Character voices.
**Preview** plays a short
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
NVS and may be recovered by someone with physical access. Use a
[device token](../../docs/OPERATIONS.md#device-access) with chat and optional search
and agents scopes. Old credentials may remain recoverable after a token
change. Installing new firmware can leave NVS
intact. Rotate credentials if the device is lost and securely wipe the board
before passing it on. Never commit flash dumps, transcripts or private
screenshots. The firmware build and serial status output contain no credentials.

To replace just the service credential on a configured 0.9 board, wait
for idle and run the command below. This preserves Wi-Fi and TLS settings.
The board reboots. Check for `device=1` and `verified=1` in USB info.
`agents=1` means permission to read status. `envelope=1` means an active
indicator. The USB `briefing` command tests playback even with no envelope.

```sh
python tools/device.py --port "$FAMILIAR_PORT" token --token-file "$HOME/.config/familiar/cores3.token"
```

## USB checks

USB `info` reports `watch=1` when the bell is available. The `watch`
command opens a local **TEST WATCH** sample. After half a second, use
`ack` or `close` to dismiss the sample. Real notices require physical
touch to acknowledge.

The `review` command opens a **TEST REVIEW** sample while idle. Wait
at least half a second, then use `confirm` or `cancel` to close the
sample. This test never writes to Switchyard. The board rejects both
USB decisions during a real review. Keep screen captures private since
they may include the current draft.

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

The 0.8 USB benchmarks use the same synthetic question as `demo`, resampled
to 16 kHz and fed at microphone speed. They also create real, separate
conversations. Run them one at a time while idle with volume above zero.
Use `info` after each reply to read `final_ms` and `first_ms` for the last
successful transcript and playback start. The latter measures simulated
release to queuing the first PCM buffer. It excludes test question synthesis
and the hold. A real hold includes the time to drain the microphone.

```sh
python tools/device.py --port "$FAMILIAR_PORT" legacy-fast
# Wait for the answer to finish before each command.
python tools/device.py --port "$FAMILIAR_PORT" info
python tools/device.py --port "$FAMILIAR_PORT" bench-fast
```

`legacy` uses a listening socket followed by a fresh HTTPS spoken request.
`bench` uses a single voice connection when available. `story` asks for a
three-sentence reply. Each accepts the `-fast` suffix to try Piper without
changing the saved voice. Both paths use the current radio tuning. The
serial log also reports `VOICE_PCM_MS` at the first received audio frame,
`VOICE_DONE_MS` at the end of the stream and `AUDIO_WAIT` when playback
runs out of buffered audio before the network job completes.

The following host test covers idle timing, wake thresholds, battery levels,
gestures, cancellation, settings, speech splitting and WAV parsing.
It also accepts a path to a 22.05 or 24 kHz, mono, 16-bit Familiar speech WAV.

```sh
c++ -std=c++11 -Wall -Wextra -Werror test/audio_test.cpp -o .venv/audio-test
.venv/audio-test
```

## Implementation limits

The network task processes one turn at a time. With a 0.8 server advertising
`voice_dialog` and volume above zero, the CoreS3 opens one authenticated
[voice socket](../../docs/API.md#streaming-voice-turns) during a hold. It
sends mono 16 kHz audio in 160 ms chunks. After release the socket carries
the final transcript, turn command, answer and incremental PCM. The board
queues the first 8192 bytes (or a shorter complete segment) for playback
and coalesces later frames into eight reusable slots within the 2 MiB
PSRAM buffer. It uses the
[M5Unified speaker queue](https://github.com/m5stack/M5Unified/blob/0.2.29/src/utility/Speaker_Class.hpp)
to prepare the next buffer while the current one plays. The board disables
[Wi-Fi modem sleep](https://docs.espressif.com/projects/esp-idf/en/v4.4.8/esp32s3/api-guides/wifi.html)
during voice requests and restores the previous setting on return.
A slow network or speech provider may still leave a pause between segments.

Muted devices and older servers use the [listening socket](../../docs/API.md#live-listening)
when available. If transcription streaming fails, the board uploads its WAV
to `/v1/audio/transcriptions`. The older [spoken turn](../../docs/API.md#spoken-turns)
and JSON paths remain available. No command is retried after a possible save.
The device shows a passage of up to 450 UTF-8 bytes. The built-in fonts work
best with English text.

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

### Talking to a hosted assistant

With dedicated Side2 sessions configured, “Ask Claude, why is the sky blue?”
sends one question. “Talk to Codex” changes the READY label to CODEX.
CLAUDE and AGY identify the other destinations. Follow-ups in this thread
go to that assistant until you say “Back to Familiar”. Other users of
the same assistant share its context. Avoid speaking sensitive information.

For a structured Side2 request, ask “What needs my input?” and say
“Answer option two”. Read the full question and choice on the review
screen. Tap Confirm to send it, or Cancel to discard it. Scheduled morning
briefings appear under the bell silently. Ask to hear one aloud.
