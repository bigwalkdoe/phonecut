#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SDK="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-$HOME/.local/android-sdk}}"
BT="$SDK/build-tools/35.0.0"
PLATFORM="$SDK/platforms/android-35/android.jar"
JDK="${JAVA_HOME:-$HOME/.local/jdk}"
OUT="${OUT:-/tmp/phonecut-apk-build}"
KEYSTORE="${PHONECUT_KEYSTORE:-$HOME/.local/phonecut-release.keystore}"
KS_PASS="${PHONECUT_KEYSTORE_PASS:-}"
KEY_PASS="${PHONECUT_KEY_PASS:-$KS_PASS}"
KEY_ALIAS="${PHONECUT_KEY_ALIAS:-phonecut}"
MODE="${1:-debug}" # debug|release

rm -rf "$OUT"
mkdir -p "$OUT/classes" "$OUT/apk" "$OUT/gen"

"$BT/aapt2" compile --dir "$ROOT/android-daemon/res" -o "$OUT/res.zip"
"$BT/aapt2" link -I "$PLATFORM" \
  --manifest "$ROOT/android-daemon/AndroidManifest.xml" \
  --java "$OUT/gen" \
  -o "$OUT/base.apk" \
  "$OUT/res.zip"

"$JDK/bin/javac" -classpath "$PLATFORM" -source 8 -target 8 \
  -d "$OUT/classes" \
  "$OUT/gen/com/phonecut/agent/R.java" \
  "$ROOT/android-daemon/src/com/phonecut/agent/AgentInstrumentation.java" \
  "$ROOT/android-daemon/src/com/phonecut/agent/StatusActivity.java"

"$BT/d8" --output "$OUT/apk" "$OUT"/classes/com/phonecut/agent/*.class

cp "$OUT/base.apk" "$OUT/unaligned.apk"
(cd "$OUT/apk" && zip -q "$OUT/unaligned.apk" classes.dex)

"$BT/zipalign" -f 4 "$OUT/unaligned.apk" "$OUT/aligned.apk"

if [ "$MODE" = "release" ]; then
  if [ -z "$KS_PASS" ]; then
    echo "Set PHONECUT_KEYSTORE_PASS (and optionally PHONECUT_KEYSTORE, PHONECUT_KEY_ALIAS, PHONECUT_KEY_PASS)" >&2
    exit 1
  fi
  APK_OUT="$ROOT/android-daemon/phonecut-agent-release.apk"
else
  KEYSTORE="$HOME/.local/phonecut-debug.keystore"
  KS_PASS="android"
  KEY_PASS="android"
  KEY_ALIAS="androiddebugkey"
  mkdir -p "$(dirname "$KEYSTORE")"
  if [ ! -f "$KEYSTORE" ]; then
    "$JDK/bin/keytool" -genkeypair -keystore "$KEYSTORE" -storepass android -keypass android \
      -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=phonecut" >/dev/null 2>&1
  fi
  APK_OUT="$ROOT/android-daemon/phonecut-agent.apk"
fi

"$BT/apksigner" sign --ks "$KEYSTORE" --ks-pass "pass:$KS_PASS" --key-pass "pass:$KEY_PASS" --ks-key-alias "$KEY_ALIAS" \
  --out "$APK_OUT" "$OUT/aligned.apk"

echo "Built $APK_OUT"
ls -lh "$APK_OUT"
