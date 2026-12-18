# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `mobile_stay_awake` MCP tool and `phonecut app stay-awake on|off` (also in
  the interactive shell) to keep the Android screen awake while powered.
  Unsupported on iOS simulators.

### Fixed

- Android UI-tree dumps now run `uiautomator dump` through `adb exec-out`
  instead of `adb shell`. Through `shell` the device has no tty, so the XML
  written to `/dev/tty` was silently lost and `phonecut tree` failed with
  `no <node> found in uiautomator dump`. See `docs/android-ui-dump.md`.

## [0.3.0]

- Current released version.
