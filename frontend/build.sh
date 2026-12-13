#!/bin/bash
set -e

# Builds the WebAssembly frontend into frontend/dist: the one build of it, which the binary embeds
# (build.sh runs this first) and the frontend's browser tests serve.
# trunk 0.21 refuses to start when NO_COLOR is anything but true or false, and some shells set it to 1.
cd "$(dirname "$0")"
env -u NO_COLOR trunk build --release
