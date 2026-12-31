# SayHand Task State

- **Status**: `v1.0.41 (vc48)` built & committed locally on `android-port` (fixes Windows-prompt mismatch, invisible `reply`, and adds `android-logcat.txt` to log export). No `git push` yet.
- **Latest Android APK**: `dist/SayHand-1.0.41-android-arm64-release.apk` (25M, SHA-256 `acee655dae878cac8df6d697d1b089503b871671f07a2d98596bcf49d534b8c0`).
- **Fixed in v1.0.41**:
  1. `src/prompts.rs`: Android-only prompt override + `open_app` tool override instructing the model it is controlling an Android phone, must proactively call `open_app` (e.g. 高德地图/百度地图/美团/浏览器/备忘录) even from SayHand's own UI, and appends the real installed app list. Desktop output untouched.
  2. `SayHandCore.kt` + `src/android/jni_bridge.rs` + `src/android/input.rs`: sync top 32 installed launchable apps to Rust.
  3. `src/android/annotate_window.rs` + `src/android/ball.rs`: fixed `onAnnotate` JSON schema mismatch (`clear`/`shape`/`label`/`line`/`box`/`circle`) and wired `ball::set_reply_text` so model `reply` text displays on Android.
  4. `LogExporter.kt`: appended scrubbed current-PID `android-logcat.txt` (last 400 lines) inside exported zip.
- **Pending User Decision**:
  - Send `v1.0.41` via Muse?
  - Push `origin/android-port`?
