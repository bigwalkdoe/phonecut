# Distribution — phonecut Agent APK

## How to get the agent APK

The phonecut Agent (`com.phonecut.agent`) is distributed as GitHub Release assets:

- `phonecut-agent-release.apk` — release-signed APK (recommended for installs/updates)
- `phonecut-agent.apk` — debug-signed APK (development only)
- `SHA256SUMS` — SHA-256 checksums for both APKs

Latest release: https://github.com/bigwalkdoe/phonecut/releases/latest

## Install / update

```sh
# Install (fresh)
adb install -r -t phonecut-agent-release.apk

# Update over an existing install (same signing certificate required)
adb install -r -t phonecut-agent-release.apk

# Start the daemon
adb shell am instrument -w -e port 9008 com.phonecut.agent/.AgentInstrumentation

# Verify
phonecut doctor
```

## Verifying the download

Always verify the SHA-256 of the APK you download against `SHA256SUMS`:

```sh
sha256sum -c SHA256SUMS
```

You can also verify the release signature with the Android SDK:

```sh
$ANDROID_SDK_ROOT/build-tools/35.0.0/apksigner verify --print-certs phonecut-agent-release.apk
# Expect: Signer #1 certificate DN: CN=phonecut, O=phonecut
```

If the signature does not match `CN=phonecut, O=phonecut`, do not install the APK.

## Versioning & update policy

- The APK's `versionCode` drives phonecut's auto-bootstrap: if the installed agent's `versionCode` is lower than the embedded target, phonecut reinstalls the newer APK on the next run.
- Update by installing the new release APK over the old one with `adb install -r -t`. A signature change (different keystore) requires uninstalling first, since Android refuses to update a package signed by a different certificate.
- The agent is self-targeted (`targetPackage=com.phonecut.agent`) so it runs on stock ROMs without a platform signature.

## Privacy & data handling

- The agent runs a local loopback TCP daemon (`127.0.0.1:9008`) and is started by `am instrument`. It does not expose an internet-reachable endpoint.
- It reads the active UI hierarchy and injects input on behalf of phonecut. No UI content is uploaded; all data stays on-device.
- Because the agent enables UI automation, treat the app as sensitive on shared devices and restrict installation to trusted devices.

## Distribution path decision

GitHub Release assets are the current distribution path. Reasons:

- Simple signed-APK delivery with verifiable checksums.
- No app-store review, compatible with the `adb install -r -t` bootstrap flow.
- CI builds + `apksigner verify --print-certs` + SHA-256 on every tag push (`v*`).

F-Droid / Google Play internal track are not currently used. If adopted later, the update mechanism stays versionCode-based (publish new release APKs with increasing `versionCode`) and the same signing/privacy constraints apply.
