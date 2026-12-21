# Packaging / distribution (agent APK)

## Decision: GitHub Release assets (current)
- Primary distribution: GitHub release assets (`phonecut-agent-release.apk`, debug APK, `SHA256SUMS`).
- Why: simple, signed APK verification, no store review, fits current bootstrap/install flow.
- F-Droid/internal track: optional later; not currently used.

## Signing/versioning constraints
- minSdk 24, targetSdk 34, `android:allowBackup="false"`.
- Package identity: `com.phonecut.agent` (versionCode/versionName in manifest; embedded APK versionCode checked by phonecut bootstrap).
- Signing: release keystore (private, outside repo); debug builds use a local debug keystore. Signature changes require uninstall/reinstall or a new package identity.

## Internet permission
- Required for the on-device TCP daemon (`127.0.0.1:9008`) and `am instrument` startup.

## Privacy/data handling
- The agent runs a local loopback server and is started by `am instrument`/phonecut; it does not define an internet-reachable public endpoint.
- It is designed to read the active UI hierarchy and inject input for phonecut.
- Data handling: no upload of UI content; local-only. If you deploy on shared devices, treat the agent app as sensitive (it enables UI automation).

## Internal track (if adopted)
- Update mechanism: versionCode-based bootstrap via phonecut; publish new release APKs with increasing versionCode.
- Privacy/data notes: document that the agent enables UI automation and is local-only; restrict installation to trusted devices.

## Release strategy
- Tag push (`v*`): builds all binaries + Android agent APKs, verifies APKs with `apksigner verify --print-certs`, prints SHA256 checksums, and publishes/updates the GitHub Release.
- Manual `workflow_dispatch` on `main`: builds and verifies artifacts (debug APK, and release APK when keystore secrets are configured) as workflow artifacts only; it does not publish a release or require a tag.
- The repository currently has `PHONECUT_ANDROID_KEYSTORE_BASE64`, `PHONECUT_ANDROID_KEYSTORE_PASS`, `PHONECUT_ANDROID_KEY_ALIAS`, and `PHONECUT_ANDROID_KEY_PASS` configured, so tag/manual runs build the release-signed APK and verify it with `apksigner verify --print-certs` plus SHA256. Verified on run `50788436195` (release APK `b0903b06060d863cc48d26cceb8801dd75eef21315d77959acbe3b7452d38d90`, cert SHA-256 `5187eaa94bfbeaed31ddda66b37de9bf8bb24fd76656490b4a3df023a6480261`).
