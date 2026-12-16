#!/bin/bash
# Run on a trusted, provisioned x86_64 Linux builder with working Mesa RADV.
# Use a matching loader to isolate these libraries from the server's libc.
set -euo pipefail
cd "$1"
test -x worker
mkdir -p lib
test -z "$(ls -A lib)"
cp -L /lib64/ld-linux-x86-64.so.2 lib/
driver=/usr/lib/libvulkan_radeon.so
cp -L "$driver" lib/
cp /usr/share/vulkan/icd.d/radeon_icd*.json radeon.json
grep -q '"libvulkan_radeon.so"' radeon.json
deps=$(ldd ./worker "$driver")
if grep -q 'not found' <<<"$deps"; then exit 1; fi
while read -r path; do
  cp -L "$path" lib/
done < <(awk '/=> \//{print $3}' <<<"$deps" | sort -u)
