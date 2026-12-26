# Optional local speech

Familiar can keep three English speech workers warm. All run as children
of the server and exchange length-prefixed packets over private pipes.
The bundle lives on the server. No models go on the device.

| Worker | Input | Result |
| --- | --- | --- |
| Sherpa-ONNX Zipformer | Live 16 kHz mono PCM | Provisional captions while the button is held |
| whisper.cpp with Vulkan | A completed CoreS3 recording | Whisper Small English Q8 final transcript |
| Sherpa-ONNX Piper | Text with an installed Fast voice ID | 22,050 Hz mono speech |

Keep the regular transcription and speech URLs configured. The optional
decoder accepts the board's exact PCM WAV layout, including uploads from
older firmware. Other layouts and failed or timed-out decoder calls use the
configured transcription endpoint. Only completed utterances go to the
final decoder. For 60-second input, rebuild the Vulkan worker from 0.19.2
or newer. Older workers reject recordings longer than 15 seconds and trigger
the configured fallback. The model and caption helper can stay the same.
Captions can miss words, including negation. The listening
socket has no access to conversation history or search. See the
[protocol](../docs/API.md#live-listening).

## Fast voices

| Companion | Voice ID |
| --- | --- |
| Orbit | `piper_lessac` |
| Moss | `piper_alba` |
| Ember | `piper_ryan` |
| Vesper | `piper_alan` |
| Pip | `piper_joe` |

Only the current Piper model stays warm. The first request after switching
voices includes model loading. Use the complete bundle for all five voices.
Older bundles with just the original `piper` directory still support Lessac.
Each extra voice needs its own `voice.onnx`, `tokens.txt` and `espeak-ng-data`
under its voice ID plus the updated helper. Keep each model card with its files.

The Vulkan worker loads `gpu/distil.bin` for compatibility with existing
installations. The 0.9.3 build puts full Small English Q8 in that slot.
Keep the previous bundle and its manifest digest for rollback.

## Build

Use a clean directory outside the checkout. The script downloads and
checks pinned inputs or reuses matching files already in that directory.
Use a disposable x86-64 Debian bookworm builder with Bash, coreutils, curl,
CA certificates, tar, bzip2 and build-essential. Set SRC to the absolute path
of this directory. For captions and Fast voice only, run the CPU build.

```sh
bash "$SRC/build.sh" cpu
```

For a full build use a new directory and also install cmake, libvulkan-dev,
glslc and spirv-headers. The example targets x86-64 with AVX2 and AMD RADV.

```sh
bash "$SRC/build.sh" vulkan
```

On a trusted machine with a tested, compatible Mesa stack, run the following
on the resulting bundle. The script targets an Arch-style library layout.
It copies the matched loader, driver and its dependencies for just the
Whisper process. Rebuild this snapshot when updating the driver or runtime.
A successful host test alone does not establish GPU support in a container.

```sh
bash "$SRC/bundle-radv.sh" bundle/gpu
```

The scripts use [Sherpa-ONNX](https://github.com/k2-fsa/sherpa-onnx),
[whisper.cpp](https://github.com/ggml-org/whisper.cpp),
[Whisper Small English Q8](https://huggingface.co/ggerganov/whisper.cpp/blob/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small.en-q8_0.bin)
and [Vulkan-Headers](https://github.com/KhronosGroup/Vulkan-Headers).
Review the respective licenses and each voice model card before use or
redistribution. The Ryan card lists a noncommercial dataset license. Keep downloads and binaries outside version control.

## Install and test

Treat the directory as executable code. Use a private, read-only mount and
an independently trusted digest. Generate the manifest after the final
build step. Use a fresh destination for each release.

```sh
(
  cd bundle
  find . -type f ! -name checksums -print0 | LC_ALL=C sort -z | xargs -0 sha256sum > checksums
  sha256sum --quiet -c checksums
)
SPEECH_SHA=$(sha256sum bundle/checksums | cut -d' ' -f1)
test ! -e "$RELEASE_DIR/speech-$SPEECH_SHA" && cp -a bundle "$RELEASE_DIR/speech-$SPEECH_SHA"
```

For [Switchyard](../deploy/README.md#switchyard), pass the manifest digest
as `speech-sha`. For native use, set `FAMILIAR_SPEECH_DIR` to the full path
or use `--speech-dir`. Omitting that option and variable disables local workers.
The server needs the GPU render node only when using the Vulkan worker.

Run `familiar status` and check `live_captions`, `quick_voice` and
`voice_choices`. These are configuration flags. Test actual captions with
the listening protocol and generate a sample with
`familiar speak 'Testing the fast voice.' --voice piper_lessac -o test.wav`.
To test acceleration in isolation, use a disposable instance with an
unreachable STT endpoint and transcribe a synthetic CoreS3-format WAV.
Verify all 44 header bytes, including sizes and the absence of extra chunks.
A failed GPU startup should still allow the normal STT service to work
once its URL is restored.
