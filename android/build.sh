#!/usr/bin/env bash
# Builds the app and opens it in the Android emulator, starting one if none is running.
# Usage: ./build.sh [extra emulator options]   (AVD=<name> picks the virtual device)
set -euo pipefail
cd "$(dirname "$0")"

SDK="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
ADB="$SDK/platform-tools/adb"
EMULATOR="$SDK/emulator/emulator"
APK=build/viadns-android-arm64.apk
BOOT_TIMEOUT_SECS=180

running_emulator() {
  "$ADB" devices | awk '/^emulator-/ && !serial {serial = $1} END {print serial}'
}

is_booted() {
  [[ -n "$1" && "$("$ADB" -s "$1" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == 1 ]]
}

./apk.sh

SERIAL="$(running_emulator)"
if [[ -z "$SERIAL" ]]; then
  AVD="${AVD:-$("$EMULATOR" -list-avds | awk 'NR == 1')}"
  if [[ -z "$AVD" ]]; then
    echo "Error: no virtual device found. Create one in Android Studio's Device Manager." >&2
    exit 1
  fi
  echo "==> Starting emulator $AVD"
  # An inherited proxy would send the emulator's traffic through ViaDNS on this computer.
  env -u HTTPS_PROXY -u HTTP_PROXY -u https_proxy -u http_proxy \
    nohup "$EMULATOR" -avd "$AVD" -no-snapshot-load "$@" >build/emulator.log 2>&1 &
fi

echo "==> Waiting for the emulator"
deadline=$((SECONDS + BOOT_TIMEOUT_SECS))
until is_booted "$SERIAL"; do
  if ((SECONDS >= deadline)); then
    echo "Error: the emulator did not boot in time. See android/build/emulator.log" >&2
    exit 1
  fi
  sleep 1
  SERIAL="$(running_emulator)"
done

echo "==> Installing and opening ViaDNS on $SERIAL"
"$ADB" -s "$SERIAL" install -r "$APK"
"$ADB" -s "$SERIAL" shell am start -n app.viadns/.MainActivity
