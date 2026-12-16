#!/bin/bash
# Build inside a Debian bookworm builder after compiling whisper.cpp statically.
set -euo pipefail
src=$(dirname "$(realpath "$0")")
target=$(realpath -m "$2")
cd "$1"
mkdir -p "$target/lib"
g++ -std=c++17 -Wall -Wextra -Werror -O2 -Iinclude -Iggml/include "$src/worker.cpp" \
  -Wl,--start-group $(find build -name '*.a') -Wl,--end-group \
  -lvulkan -lgomp -lpthread -o "$target/worker"
