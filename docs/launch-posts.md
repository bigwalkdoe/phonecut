# Launch posts (v1.1.0 Android fast path)

Real hardware benchmarks (CPH2591 / OPPO, Android 15, X timeline, on-device `phonecut-agent` instrumentation daemon, `has_ui_automation:true`):

- Direct daemon `dump`: **80.8 ms** (warm in-memory UiAutomation XML, ~47KB)
- Direct daemon `wait_idle`: **7.8 ms** (event-driven quiet window)
- Direct daemon `ping`: **22.4 ms**
- Warm standalone CLI `phonecut tree --json` (socket-first, no forward/pm-path): **~0.294–0.539 s** end-to-end (vs ~6 s legacy `uiautomator dump` fallback path)

## Short post (X / LinkedIn)

phonecut v1.1.0 Android fast path is live.

Instead of spawning `adb` per command and waiting on `uiautomator dump`, phonecut now talks ADB smart-socket directly and uses an on-device instrumentation daemon (UiAutomation) for in-memory UI dumps.

Real Android 15 hardware (CPH2591, X timeline):
• dump: 80.8 ms
• wait_idle: 7.8 ms
• ping: 22.4 ms
• warm standalone `tree --json` (socket-first): ~0.294–0.539s end-to-end (was ~6s on fallback)

Still falls back safely to legacy adb/uiautomator when UiAutomation isn’t available.

## Hacker News / technical

Shipped a socket-first Android fast path for phonecut (Rust MCP/CLI for agentic mobile control). Standalone CLI calls now connect directly to a warm on-device daemon over a stable forwarded TCP port (skipping `pm path` / forward checks on warm path). The daemon uses Android UiAutomation for in-memory hierarchy dumps (no `/sdcard` file I/O, no `waitForIdle()`).

Measured on real Android 15 hardware (CPH2591, X timeline): 80.8 ms dump, 7.8 ms wait_idle, 22.4 ms ping; warm standalone `phonecut tree --json` (socket-first) ~0.294–0.539s end-to-end vs ~6s legacy fallback.
