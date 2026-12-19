#!/bin/bash
# Use a disposable x86-64 bookworm build directory outside the repository.
set -euo pipefail
umask 077
src=$(dirname "$(realpath "$0")")
mode=${1:-cpu}
[[ "$mode" == cpu || "$mode" == vulkan ]] || exit 2
mkdir bundle
mkdir bundle/{listen,piper,lib}
fetch() {
    if [[ ! -f "$1" ]]; then
        curl -fLsS --retry 2 --output "$1" "$2"
    fi
    printf '%s  %s\n' "$3" "$1" | sha256sum --check -
}
release=https://github.com/k2-fsa/sherpa-onnx/releases/download
zip=sherpa-onnx-streaming-zipformer-en-2023-06-26
voice=vits-piper-en_US-lessac-medium
fetch lib.tar.bz2 "$release/v1.13.8/sherpa-onnx-v1.13.8-linux-x64-shared-lib.tar.bz2" \
    3892d184be41027e18165e67f549cd4e4cdd8dcd73ac5579e97afd55e14e30b6
fetch c-api.h https://raw.githubusercontent.com/k2-fsa/sherpa-onnx/v1.13.8/sherpa-onnx/c-api/c-api.h \
    2a1b95084be8fd1deb3228fcad2fd3f7f0258b64582f7402281ec174c7b7f4ce
fetch "$zip.tar.bz2" "$release/asr-models/$zip.tar.bz2" \
    639e25b578e9e997131402199419c13a941f8e4e198e2da1ce57dbf5cf401282
fetch "$voice.tar.bz2" "$release/tts-models/$voice.tar.bz2" \
    9e3febfacf0abf4270172d2958bcec246032b7e88efc2720840cc80c93de334e
tar xf lib.tar.bz2 --strip-components=1
tar xf "$zip.tar.bz2"
tar xf "$voice.tar.bz2"
cp lib/{libonnxruntime,libsherpa-onnx-c-api}.so bundle/lib/
cp -L /usr/lib/x86_64-linux-gnu/libstdc++.so.6 bundle/lib/
cp "$voice"/{MODEL_CARD,en_US-lessac-medium.onnx,tokens.txt} bundle/piper/
cp -R "$voice/espeak-ng-data" bundle/piper/
# Each voice ships with its own phonemes, eSpeak data and model card.
add_voice() {
    local archive="vits-piper-$1-medium" dest="bundle/piper_$2"
    fetch "$archive.tar.bz2" "$release/tts-models/$archive.tar.bz2" "$3"
    tar xf "$archive.tar.bz2"
    mkdir "$dest"
    cp "$archive/$1-medium.onnx" "$dest/voice.onnx"
    cp -R "$archive"/{MODEL_CARD,tokens.txt,espeak-ng-data} "$dest/"
}
add_voice en_GB-alba alba fcd45962906933eec4431d3688f7d74aaac8713c87c6717f91fd3b23463aa1a1
add_voice en_US-ryan ryan c546af78b6395b4e7c4ce1ed899438b64426a362f5d4ec5fecd090ded9ad7505
add_voice en_GB-alan alan a48d4017da0f77668b27bed63fe6e04dd64c6397e1fadad4f460efb0ef7c9012
add_voice en_US-joe joe 261b903a1fb2ce621e2b5b14233cd41223c3b9f9590f896c11daee4df22d9bd3
cp "$zip/tokens.txt" bundle/listen/
for model in encoder decoder joiner; do
    cp "$zip/$model"-*.int8.onnx "bundle/listen/$model.onnx"
done
cc -std=c11 -Wall -Wextra -Werror -O2 -I. "$src/helper.c" -Lbundle/lib \
    -lsherpa-onnx-c-api -Wl,-rpath,'$ORIGIN/lib' -o bundle/helper
if [[ "$mode" == vulkan ]]; then
    fetch src.tgz https://codeload.github.com/ggml-org/whisper.cpp/tar.gz/refs/tags/v1.9.6 \
        7ab15dc88022d2425ad94dcffd8abbf1b6d7018089b4e48d6b40780738e0b445
    fetch vkh.tgz https://codeload.github.com/KhronosGroup/Vulkan-Headers/tar.gz/refs/tags/v1.4.321 \
        7c1874f9186d9e7d5245e279cdccaa77a66ed8f52871b428630aeb771dc7623c
    fetch ggml-small.en-q8_0.bin https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small.en-q8_0.bin \
        67a179f608ea6114bd3fdb9060e762b588a3fb3bd00c4387971be4d177958067
    mkdir whisper headers
    tar xf src.tgz -C whisper --strip-components=1
    tar xf vkh.tgz -C headers --strip-components=1
    export CPLUS_INCLUDE_PATH="$PWD/headers/include"
    cmake -S whisper -B whisper/build -DGGML_VULKAN=ON -DGGML_NATIVE=OFF \
        -DGGML_AVX512=OFF -DGGML_AVX512_VBMI=OFF -DGGML_AVX512_VNNI=OFF \
        -DBUILD_SHARED_LIBS=OFF -DCMAKE_BUILD_TYPE=Release \
        -DWHISPER_BUILD_TESTS=OFF -DWHISPER_BUILD_SERVER=OFF
    cmake --build whisper/build --target whisper-cli -j4
    bash "$src/build-worker.sh" whisper bundle/gpu
    # Preserve the model slot used by existing Vulkan workers.
    cp ggml-small.en-q8_0.bin bundle/gpu/distil.bin
fi
