# Android UI dumps: why `exec-out` and not `shell`

## Prerequisites

A USB cable alone is not enough. USB debugging must be enabled in the
phone's developer options (and the RSA prompt accepted), otherwise `adb
devices` shows the phone as `unauthorized` or not at all, and every dump
fails before it starts. `phonecut` reports such devices explicitly with a
hint instead of handing their ids to adb.

## Background

`uiautomator dump` writes its XML to the file you pass it. When that file is
`/dev/tty`, the write only reaches adb's stdout if the device side actually has
a tty attached to the adb transport.

## The pitfall

`adb shell uiautomator dump /dev/tty` runs the command inside the device's
shell. With a non-interactive adb client there is no controlling terminal, so
`/dev/tty` is not connected to the adb output pipe. The command exits 0 and
prints only the status line:

```
UI hierchary dumped to: /dev/tty
```

The XML is silently lost. On some devices/setups this looks like it works
because `adb shell` happens to allocate a pty; don't rely on it.

## What works

`adb exec-out` runs the command directly on the device with stdout wired to
the adb transport, and `/dev/tty` resolves to that stream:

```
adb -s <id> exec-out uiautomator dump /dev/tty
```

Alternative that works everywhere, at the cost of one extra round trip and a
temporary file on the device:

```
adb -s <id> shell uiautomator dump /data/local/tmp/window.xml
adb -s <id> exec-out cat /data/local/tmp/window.xml
```

`phonecut` uses the `exec-out` form (`src/driver/android.rs::dump_ui_tree`)
and a regression test pins the invocation so it can't regress back to
`shell`.
