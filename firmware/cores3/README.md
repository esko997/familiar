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
   passage of the reply and speaks it. Tap during playback to stop the audio.
3. Hold again to continue the conversation. A short tap wakes the companion
   or makes it wave. The display dims after 30 seconds at rest. You can hold
   to speak directly from the dozing screen.

The board keeps its active conversation ID in RAM. Restart to start a new
thread. Use `familiar list` and `familiar history ID` to see the full exchanges.
The microphone is active only during a physical hold. The camera is unused.
A completed recording is sent as one request. Stopping playback leaves the
saved exchange intact.

## Choose a companion

**Double-tap** while the companion is idle or dozing. Keep both taps brief.
The arrows cycle through the four companions. The speaker buttons change
volume from 0 to 10. At zero the screen still shows the answer.

| Orbit · Heart | Moss · Emma |
| --- | --- |
| ![A little hovering robot against a blue sky](docs/orbit.png) | ![A forest spirit with leafy ears and a flower](docs/moss.png) |
| **Ember · Puck** | **Vesper · Fable** |
| ![A tiny dragon under a sunset](docs/ember.png) | ![A purple owl under a full moon](docs/vesper.png) |

These are screen captures from the CoreS3. **Preview** plays a short
introduction through the speech service. Tap Preview again to stop.
The microphone stays off and previews create no conversation entries.

**Save** remembers the character, voice and volume across restarts.
**Cancel** or a minute of inactivity discards your edits. Changing the
companion keeps the current chat. A fresh install starts with Orbit at
volume 5.

## Install

Update the Familiar server to 0.2.0 or later for voice selection.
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

The following host test covers gestures, settings, button targets and WAV
parsing. It also accepts a path to a 24 kHz, mono, 16-bit Familiar speech WAV.

```sh
c++ -std=c++11 -Wall -Wextra -Werror test/audio_test.cpp -o .venv/audio-test
.venv/audio-test
```

## Implementation limits

The network task processes one turn at a time. It uses the authenticated
`/v1/audio/transcriptions`, `/v1/turns` and `/v1/audio/speech` routes.
Input is mono 16 kHz PCM. Playback accepts mono 16-bit PCM WAV up to
2 MiB. JSON responses are limited to 64 KiB. The device reads up to the
first 450 UTF-8 bytes of a reply and prefers a sentence boundary. The
built-in fonts work best with English text.

## Firmware updates

Version 0.2.0 requires USB for firmware installation. After provisioning,
ordinary conversations and voice previews work over Wi-Fi.

The current 16 MiB build reserves two 6.25 MiB application slots and an OTA
data partition. A future wireless updater could download a signed image over
HTTPS into the inactive slot and test the next boot before accepting it.
The Arduino core in this build accepts pending images early by default.
A future updater should defer acceptance until local startup checks pass and
test [rollback](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-reference/system/ota.html#app-rollback)
on hardware. A temporary Wi-Fi outage should still allow a healthy build to
start.
