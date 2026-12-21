# phonecut-agent (Android)

On-device instrumentation daemon used by phonecut for fast UI dumps/actions.

## What it is
- Package: `com.phonecut.agent`
- Components:
  - `AgentInstrumentation` - instrumentation entrypoint (`am instrument`) that starts the NDJSON daemon on `127.0.0.1:9008`
  - `StatusActivity` - launcher/status UI (live daemon health, recent action history, start/diagnostics actions)
- Manifest is self-targeted (`targetPackage=com.phonecut.agent`) so it can run on stock devices without platform signature.

## Build

Prereqs: Android SDK (`build-tools;35.0.0`, `platforms;android-35`), JDK.

```sh
# debug-signed (local debug keystore)
./android-daemon/build.sh debug

# release-signed (keystore outside repo)
PHONECUT_KEYSTORE=~/.local/phonecut-release.keystore \
PHONECUT_KEYSTORE_PASS=*** \
PHONECUT_KEY_ALIAS=phonecut-release \
./android-daemon/build.sh release
```

Outputs:
- `android-daemon/phonecut-agent.apk` (debug)
- `android-daemon/phonecut-agent-release.apk` (release)

## Install / run

```sh
adb install -r -t android-daemon/phonecut-agent-release.apk
adb shell am instrument -w -e port 9008 com.phonecut.agent/.AgentInstrumentation
phonecut doctor
```

phonecut also auto-bootstraps/updates the embedded agent when missing or older (versionCode check). Tap/swipe use hybrid injection with shell fallback; responses include mode (`ui_injection`/`shell_fallback`) and duration. Device-side validation can run tap/swipe and compare success/time against fallback. A tag-triggered CI job (`android-agent` in `.github/workflows/release.yml`) builds the debug APK and, if release keystore secrets are configured (`PHONECUT_ANDROID_KEYSTORE_BASE64`, `PHONECUT_ANDROID_KEYSTORE_PASS`, `PHONECUT_ANDROID_KEY_ALIAS`, `PHONECUT_ANDROID_KEY_PASS`), builds and uploads the release-signed APK as well.

## Distribute
- Share `android-daemon/phonecut-agent-release.apk` (release-signed) + SHA256 checksum.
- Keep the release keystore private; rotate credentials if exposed.

## Hybrid injection & device matrix

Tap/swipe use hybrid injection with shell fallback; responses include `mode` (`ui_injection`/`shell_fallback`) and `duration`.

- Device matrix/repeatable test: `scripts/android-device-matrix.sh`
- Force shell fallback for testing: send `{"cmd":"force_shell","force_shell":true}` (reset with `false`)
- NDJSON `ping` and `stats` include `last_action_mode`, `last_action_duration_ms`, and the last 10 actionable commands (`history`, newest first: `ts`, `method`, `duration_ms`, `ok`). Telemetry commands (`ping`, `status`, `force_shell`) are not added to the history so polling does not crowd out real actions.
