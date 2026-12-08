#!/bin/bash
# 1 つのモードを計測つきで起動し、N 秒後に終了する（動作確認用）。使い方: scripts/try_mode.sh <mode> [秒]
set -uo pipefail
cd "$(dirname "$0")/.."
MODE=$1; SECS=${2:-8}
mkdir -p build/logs
TERAVIEWER_MEASURE=$(python3 -c 'import time;print(time.time())') TV_FLIP_AFTER=${TV_FLIP_AFTER:-2} TV_FLIPS=${TV_FLIPS:-10} \
  build/S0SwiftUI.app/Contents/MacOS/S0SwiftUI --mode "$MODE" 2> "build/logs/try_$MODE.log" &
PID=$!
sleep "$SECS"
kill "$PID" 2>/dev/null; sleep 0.5; kill -9 "$PID" 2>/dev/null
grep -E "TVM|error|Error" "build/logs/try_$MODE.log" | head -60
