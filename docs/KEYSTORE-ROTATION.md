# Agent APK keystore rotation

The agent APK is signed with a release keystore that must be kept private (never commit it; `.gitignore` already ignores `*.idsig` and keystore files).

## When to rotate
- Suspected key compromise or best practice on a fixed schedule.
- You need to change signing identity or preserve auditability.

## Procedure
1. Generate a new keystore (outside repo):
   ```sh
   keytool -genkeypair -keystore ~/.local/phonecut-release.keystore \
     -storepass <STRONG_PASS> -keypass <STRONG_PASS> \
     -alias phonecut-release -keyalg RSA -keysize 2048 -validity 10000 \
     -dname "CN=phonecut,O=phonecut"
   ```
2. Update CI secrets for the release workflow:
   - `PHONECUT_ANDROID_KEYSTORE_BASE64` (base64 of the keystore)
   - `PHONECUT_ANDROID_KEYSTORE_PASS`
   - `PHONECUT_ANDROID_KEY_ALIAS`
   - `PHONECUT_ANDROID_KEY_PASS`
3. Rebuild/release with the new keystore:
   ```sh
   PHONECUT_KEYSTORE=~/.local/phonecut-release.keystore \
   PHONECUT_KEYSTORE_PASS=<STRONG_PASS> \
   PHONECUT_KEY_ALIAS=phonecut-release \
   PHONECUT_KEY_PASS=<STRONG_PASS> \
   ./android-daemon/build.sh release
   ```
4. Publish a new release (e.g. v1.1.3) with new APKs + SHA256SUMS. Verify:
   ```sh
   apksigner verify --print-certs <release.apk>
   sha256sum <release.apk>
   ```
5. Install on device:
   ```sh
   adb install -r -t <release.apk>
   ```
   If the platform rejects the update due to a signature mismatch, uninstall the old package first (data loss) or use a new package name/agent identity.

## Important
- App signing identity cannot be changed in-place for a given package name; Android will reject updates from a different signer. Plan for uninstall/reinstall or package versioning.
- Never commit the keystore or private passwords. Rotate/revoke credentials if they were exposed.
