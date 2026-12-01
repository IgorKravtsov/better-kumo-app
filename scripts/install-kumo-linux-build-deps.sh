#!/bin/bash
# What building Kumo on Debian or Ubuntu needs beyond Rust (CI, the release and scripts/build-kumo-linux.sh):
#  - clang: webrtc-sys (calls) builds against libwebrtc's own libc++, which GCC miscompiles;
#  - libasound2-dev: alert sounds (rodio → cpal → ALSA).
set -euo pipefail
SUDO=""
[ "$(id -u)" -eq 0 ] || SUDO=sudo
$SUDO apt-get update -qq
DEBIAN_FRONTEND=noninteractive $SUDO apt-get install -y -qq --no-install-recommends clang libasound2-dev pkg-config > /dev/null
