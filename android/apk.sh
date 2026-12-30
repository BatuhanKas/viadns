#!/usr/bin/env bash
# Builds an arm64 APK using only the Android SDK, the NDK, and cargo.
# Debug-signed unless KEYSTORE is set; VERSION_NAME and VERSION_CODE override the manifest.
set -euo pipefail
cd "$(dirname "$0")"

SDK="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
NDK="${ANDROID_NDK_HOME:-$(ls -d "$SDK"/ndk/* | sort -V | tail -1)}"
TOOLS="$(ls -d "$SDK"/build-tools/* | sort -V | tail -1)"
PLATFORM="$SDK/platforms/android-35/android.jar"
LLVM="$(ls -d "$NDK"/toolchains/llvm/prebuilt/*)/bin"
MIN_SDK=26
ABI=arm64-v8a
TARGET=aarch64-linux-android
OUT=build

export CC_aarch64_linux_android="$LLVM/$TARGET$MIN_SDK-clang"
export AR_aarch64_linux_android="$LLVM/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
cargo build --release --target "$TARGET" --manifest-path native/Cargo.toml

rm -rf "$OUT"/{apk,classes,gen}
mkdir -p "$OUT/classes" "$OUT/gen" "$OUT/apk/lib/$ABI"
cp "native/target/$TARGET/release/libviadns.so" "$OUT/apk/lib/$ABI/"

"$TOOLS/aapt2" compile --dir app/res -o "$OUT/res.zip"
"$TOOLS/aapt2" link -I "$PLATFORM" --manifest app/AndroidManifest.xml \
  ${VERSION_NAME:+--replace-version --version-name "$VERSION_NAME" --version-code "$VERSION_CODE"} \
  --java "$OUT/gen" -o "$OUT/base.apk" "$OUT/res.zip"
javac -nowarn --release 17 -cp "$PLATFORM" -d "$OUT/classes" \
  $(find app/java "$OUT/gen" -name '*.java')
"$TOOLS/d8" --release --min-api "$MIN_SDK" --lib "$PLATFORM" --output "$OUT/apk" \
  $(find "$OUT/classes" -name '*.class')

(cd "$OUT/apk" && zip -q -9 -r ../base.apk .)
"$TOOLS/zipalign" -f 4 "$OUT/base.apk" "$OUT/aligned.apk"

if [[ -z "${KEYSTORE:-}" ]]; then
  KEYSTORE="$HOME/.android/debug.keystore"
  KEYSTORE_PASS=pass:android
  if [[ ! -f "$KEYSTORE" ]]; then
    keytool -genkeypair -keystore "$KEYSTORE" -storepass android -keypass android \
      -alias androiddebugkey -dname "CN=Android Debug,O=Android,C=US" \
      -keyalg RSA -keysize 2048 -validity 10000
  fi
fi
# Without KEYSTORE_PASS, apksigner asks for the password.
"$TOOLS/apksigner" sign --ks "$KEYSTORE" ${KEYSTORE_PASS:+--ks-pass "$KEYSTORE_PASS"} \
  --out "$OUT/viadns-android-arm64.apk" "$OUT/aligned.apk"
ls -lh "$OUT/viadns-android-arm64.apk"
