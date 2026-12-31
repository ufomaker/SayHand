# SayHand Task State

- **Status**: `v1.0.40 (vc47)` built & committed locally on `android-port` (fixes 3 real-device bugs caught from `SayHand-logs-20261231-190830` + video). No `git push` yet.
- **Latest Android APK**: `dist/SayHand-1.0.40-android-arm64-release.apk` (25M, SHA-256 `7629cec9c78d3ab83f8b5030d0c5cf056839551506c934ce19d4d9ab5880dcc7`).
- **Root Causes Fixed in v1.0.40**:
  1. **P0 (`src/input.rs`)**: `real_foreground()` returned `0` on Android while `AndroidInput::foreground()` returned package hash -> **15/15 steps** failed with `过期 / 前台窗口已切换`. Added `#[cfg(target_os = "android")]` returning `crate::android::input::foreground_id()`, and `real_untouched()` returning `Duration::MAX`.
  2. **P0 (`AndroidSpeechEngine.kt`)**: `stopPtt()` called `stopListening()` with 0ms tail and 550ms timeout -> HyperOS dropped hold-to-talk utterances. Added `PTT_TAIL_GRACE_MS=280`, `PTT_PRE_READY_TAIL_MS=450`, `pendingStopAfterReady`, and `PTT_FINAL_WAIT_MS=2200`.
  3. **P1 (`AppLauncher.kt` + `AndroidSpeechEngine.kt` + `MainActivity.kt`)**: Wired 0-LLM local fast path `tryHandleLocalFastCommand` for `"返回桌面"` / pure `"打开XXX"` / pure browser search across both voice and manual text input.
- **Pending User Decision**:
  - Send `v1.0.40` via Muse?
  - Push `origin/android-port`?
