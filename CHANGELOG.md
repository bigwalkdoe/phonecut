# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.0] - 2026-12-19

### Added

- `mobile_stay_awake` MCP tool and `phonecut app stay-awake on|off` (also in
  the interactive shell) to keep the Android screen awake while powered.
  Unsupported on iOS simulators.

### Fixed

- Android UI-tree dumps now run `uiautomator dump` through `adb exec-out`
  instead of `adb shell`. Through `shell` the device has no tty, so the XML
  written to `/dev/tty` was silently lost and `phonecut tree` failed with
  `no <node> found in uiautomator dump`. See `docs/android-ui-dump.md`.
- Device resolution now rejects Android devices that adb lists but cannot
  drive (`unauthorized`, `offline`) with a hint to enable USB debugging and
  accept the RSA prompt, instead of failing later inside adb.
- `phonecut logs` now reads the logcat priority from its field in standard
  `threadtime` lines instead of the first character of the line, which made
  every real log line rank 0 and filtered all output away.

## [0.3.0]

- Previous released version.
