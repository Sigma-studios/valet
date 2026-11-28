#!/usr/bin/env bash
# The Android app's alarm screen as set in Settings → Alarm screen: the look
# in alarms.json, a background (picture, GIF, video) framed on the preview,
# colours, Snooze's length. Needs Chrome, ffmpeg, and websocket-client.
#
#   e2e/run_alarm_screen.sh <dir>
DIR="$(cd "${1:?usage: $0 <scratch dir>}" && pwd)"
source "$(dirname "$0")/lib.sh"

rm -rf "$DIR/adata" "$DIR/chrome-alarm" "$DIR/chrome-alarm-phone"
start_greenmail
start_valet "$DIR/adata"
"$PYTHON" "$REPO/e2e/alarm_screen_e2e.py" "$DIR"
finish
echo "alarm screen e2e: all good"
