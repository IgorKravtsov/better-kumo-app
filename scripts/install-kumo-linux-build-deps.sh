#!/bin/bash
# What building Kumo on Debian or Ubuntu needs beyond Rust (CI, the release and scripts/build-kumo-linux.sh):
#  - clang 21: webrtc-sys (calls) builds against libwebrtc's own libc++, which GCC miscompiles and which needs
#    clang 21+; it comes from LLVM's APT repository (apt.llvm.org), the distributions have older ones;
#  - libasound2-dev: alert sounds (rodio → cpal → ALSA);
#  - libglib2.0-dev: libwebrtc's screen sharing talks to the desktop portal over GDBus.
set -euo pipefail
LLVM=21
SUDO=""
[ "$(id -u)" -eq 0 ] || SUDO=sudo
. /etc/os-release
CODENAME="${VERSION_CODENAME:?no VERSION_CODENAME in /etc/os-release}"
$SUDO apt-get update -qq
DEBIAN_FRONTEND=noninteractive $SUDO apt-get install -y -qq --no-install-recommends ca-certificates curl gpg > /dev/null
curl -fsSL https://apt.llvm.org/llvm-snapshot.gpg.key | gpg --dearmor | $SUDO tee /usr/share/keyrings/llvm.gpg > /dev/null
echo "deb [signed-by=/usr/share/keyrings/llvm.gpg] https://apt.llvm.org/$CODENAME/ llvm-toolchain-$CODENAME-$LLVM main" \
  | $SUDO tee /etc/apt/sources.list.d/llvm.list > /dev/null
$SUDO apt-get update -qq
DEBIAN_FRONTEND=noninteractive $SUDO apt-get install -y -qq --no-install-recommends "clang-$LLVM" libasound2-dev libglib2.0-dev pkg-config > /dev/null
clang++-$LLVM --version | head -1
