# Android device matrix / fallback test

## Goal
Verify phonecut Android fast path and fallback behavior across devices/ROMs, and capture reproducible evidence (doctor JSON + tap/swipe timings).

## Script
`scripts/android-device-matrix.sh <serial>` (uses `target/debug/phonecut` and `android-daemon/phonecut-agent-release.apk` by default):

- installs agent (`adb install -r -t`)
- starts `AgentInstrumentation` on port 9008
- opens `StatusActivity`
- runs `phonecut doctor --json`
- captures `phonecut tree --json`
- measures normal tap/swipe over the daemon
- tests forced shell fallback via `force_shell=true/false`
- prints `mode` (`ui_injection` vs `shell_fallback`) and `duration_ms`

Usage:
```sh
cargo build
APK=$PWD/android-daemon/phonecut-agent-release.apk ./scripts/android-device-matrix.sh 192.168.18.15:38919
```

Per-device capture:
```sh
./scripts/android-device-matrix.sh <serial> 2>&1 | tee "matrix-$(date +%Y%m%d-%H%M%S)-<serial>.log"
```

## Expected / known ROM quirks
- Fast path: `dump` via UiAutomation (`has_ui_automation:true`) -> low latency.
- Tap usually uses `ui_injection`; some ROMs/IMEIs block/assert injection in background instrumentation -> tap/swipe may take `shell_fallback` (notable latency for swipes ~1.5–2s).
- If `doctor` shows `reachable:false` or `has_ui_automation:false`, the daemon/agent is degraded/unavailable; phonecut falls back to legacy `adb`/`uiautomator dump`.
- Status UI should show installed/target versionCode and `Needs update`.
- `force_shell=true` is a deterministic fallback test; reset with `force_shell=false`.

## What to record per device
- Device/model/Android version/ROM build
- `doctor --json` output
- tap/swipe normal + forced timings/mode
- any errors/log tail (`/data/local/tmp/phonecut-agent.log`)

## Coverage status
- Verified on: `192.168.18.15:38919` (OPPO CPH2591, Android 15) — self-targeted instrumentation + UiAutomation fast path, plus forced shell fallback.
- Not yet captured: emulator/Pixel/Samsung. This is a documented coverage limitation; use the script above to capture additional devices and add results here.
- Expected behavior if `doctor` reports `has_ui_automation:false` or `reachable:false`: phonecut falls back to legacy `adb`/`uiautomator dump`; fast-path timings are not applicable.
