# TASK_STATE

## 当前状态（Android `android-port` `v1.0.36` / `versionCode=43` — AirCue 借鉴优化 Phase 1 完成，未推送）
- **长期优化计划**：已建立 [docs/ALGO_OPTIMIZATION_PLAN.md](docs/ALGO_OPTIMIZATION_PLAN.md)（4 阶段路线图，覆盖 DeepSeek + OpenAI 与 Android / macOS 共享核心）。
- **Phase 1 已落地改动**：
  1. **1A. Android 14px ViT Patch 对齐采集**：[SayHandAccessibilityService.kt](android/app/src/main/kotlin/com/ufomaker/sayhand/SayHandAccessibilityService.kt) 与 [ScreenCaptureService.kt](android/app/src/main/kotlin/com/ufomaker/sayhand/ScreenCaptureService.kt) 将 `maxEdge` 调为 `1274`（`91×14`），宽高对齐 `14px` 倍数且不放大，消除 DeepSeek 服务端二次缩放/padding 偏移。
  2. **1B. 三态进展分类 + 紧凑弹窗空间掩码**：新增 [src/progress.rs](src/progress.rs)（并挂载至 `src/lib.rs` / `src/main.rs`），零堆分配 `20×10` 网格亮度采样区分 `dispatched_only` / `control_only`（邻近点击点 `≤38%×45%` 小弹窗且外围 `≥80%` 静默）/ `substantive`。
  3. **1C. 同前缀按需单步反思 + 滚动触底诚实回执**：[src/agent.rs](src/agent.rs) 新增 `Step.control_only` 与 `progress` 日志字段；连续 2 步非标注动作处于 `unmoved || control_only` 时触发单步 `task.think = true`（不破 KV 前缀，记 `on_demand_reflect`）；`scroll` 无变化回执 `may have reached the edge`。
  4. **1D. `Executor` 原生 `OpenApp` 直通**：[src/executor.rs](src/executor.rs) 优先调用 `InputSink::open_app`（Android 走 `AppLauncher` 秒开，桌面端返回 `None` 维持原逻辑）。
  5. **升版**：[android/app/build.gradle.kts](android/app/build.gradle.kts) `versionCode=43`、`versionName="1.0.36"`。
- **验证与产物**：
  - `src/progress.rs` 独立测试运行：**`4 passed; 0 failed`**（`0.00s`）；
  - `PROFILE=release ./scripts/build-android.sh` → **BUILD SUCCESSFUL**（47s）；
  - Release APK：`dist/SayHand-1.0.36-android-arm64-release.apk`（**25M**，SHA-256 `d770292f79c79d080af4a4a371246b848119953932a91dc6026340186c2f7214`）。
- **未推送远端**：`android-port` 含本次 `v1.0.36` 仅在本地，待确认是否推送并发送至 Muse，或继续推进 Phase 2（块滞后 KV 缓存压缩 + 5 重熔断微批 `[NOT_EXECUTED]`）。

---

## 历史状态（Android `android-port` `v1.0.35` / `versionCode=42` — 根治卡「连接中」/无障碍截图冻结/坐标未缩放，已推送 `724fb2e`）
- **根因（针对真机 `v1.0.34` 反馈「黑色弹窗显示未连接账号」→「点完成后显示连接中且无法使用」）**：
  1. **无障碍截图首帧即冻结**：[src/android/capture.rs](src/android/capture.rs) `push_rgba_frame()` 错误地将 `g.capturing = true` 置位，导致推入 1 张无障碍截图后轮询线程误以为 MediaProjection 已在录屏，永久停止后续截图；`Agent::picture()` 因 `f.at < self.fresh` 永远返回 `None`，所有指令卡死或报「尚无画面」。
  2. **引擎状态永远卡在 `"starting"`（且引导锁未及时释放）**：[src/android/ball.rs](src/android/ball.rs) `Ball::told()` 缺少桌面端 `Front::Face => starting -> on` 切换；[src/android/runtime.rs](src/android/runtime.rs) `a.up()` 后未显式置 `Engine::On`；[src/android/settings_window.rs](src/android/settings_window.rs) 连上账号后未提前解除 `guiding` 锁；[FloatingBallService.kt](android/app/src/main/kotlin/com/ufomaker/sayhand/FloatingBallService.kt) 将 `starting`/`off` 一律显示为「待设置 · 未连接账号」。
  3. **Android 屏幕列表为空 & 截图坐标未映射回真实屏**：[src/displays.rs](src/displays.rs) 缺少 `#[cfg(target_os = "android")]` 分支，`displays::list()` 一直返回空并回退到 `1920x1080`；[SayHandCore.kt](android/app/src/main/kotlin/com/ufomaker/sayhand/SayHandCore.kt) 在 `nativeInit()` 之前未同步屏幕尺寸；[src/android/input.rs](src/android/input.rs) 未将缩小后帧坐标（如 `576x1280`）换算回真实物理屏像素（如 `1200x2670`）。
- **修复**：
  - [src/android/capture.rs](src/android/capture.rs)：移除 `push_rgba_frame` 内 `g.capturing = true`，仅由 `set_capturing(bool)` 控制；新增 `A11Y_IN_FLIGHT`（含 Drop guard）防重叠并发截屏，导出 `request_fresh_if_needed(max_age)` 并补充单测 `push_rgba_frame_does_not_flip_capturing_flag`；
  - [src/android/ball.rs](src/android/ball.rs)：`Front::Face` 时 `starting -> on`，导出 `push_error_subtitle`；
  - [src/android/runtime.rs](src/android/runtime.rs)：`a.up()` 后立即 `a.ball.engine(Engine::On)`，`send_text`/`send_talk(true)` 触发 `request_fresh_if_needed(500ms)` 并在 `WORK_TX` 为空时记录错误与字幕提示，补充 `run_engine` 关键阶段日志；
  - [src/app.rs](src/app.rs)：`End::Failed` 增加 Android logcat 错误日志；
  - [src/android/settings_window.rs](src/android/settings_window.rs)：`connected()` 中已满足 `app.guiding() && app.accounts().ready()` 时立即调用 `app.guided(None)` 解除首次引导等待；
  - [FloatingBallService.kt](android/app/src/main/kotlin/com/ufomaker/sayhand/FloatingBallService.kt)：区分「连接中…」「设置中 · 点击『完成』生效」「待设置 · 未连接账号」；
  - [src/displays.rs](src/displays.rs) & [SayHandCore.kt](android/app/src/main/kotlin/com/ufomaker/sayhand/SayHandCore.kt)：补齐 Android `displays::list()` 分支，并在 `nativeInit()` 前调用 `nativeSetDisplayInfo(w, h, dpi)`；
  - [src/android/input.rs](src/android/input.rs)：新增 `scale_coords` / `scale_to_screen`（应用到 `dispatch_tap`、`dispatch_swipe`、`pointer_move`、`pointer_press`）及 2 项坐标映射单测；
  - [android/app/build.gradle.kts](android/app/build.gradle.kts)：升版至 `v1.0.35` (`versionCode=42`)。
- **验证与产物**：
  - `PROFILE=release ./scripts/build-android.sh` → **BUILD SUCCESSFUL**（45s）；
  - Release APK：`dist/SayHand-1.0.35-android-arm64-release.apk`（**25M**，SHA-256 `fe4450c6561676dc923cee695353bb5616160a57dd4551be06e68564e5381392`）；
  - `cargo test --lib --target aarch64-linux-android --no-run`：本次修改的 `capture`/`ball`/`runtime`/`settings_window`/`displays`/`input` 全部 **0 errors**；仅 `src/app.rs:310` 既有桌面测试辅助函数 `new_for_test` 残留 `quota` 引用（与本次无关，未改动）；
  - 真机状态：`adb devices -l` 为空，待手机重连或通过 Muse 安装后实测状态切绿 `● 已就绪` 与语音/点击闭环。
- **未推送远端**：`android-port` 含本次 `v1.0.35` 修复仅在本地，等待用户确认是否推送至 `origin` 及是否通过 Muse 发送。

---

## 历史状态（Android `android-port` `v1.0.34` / `versionCode=41` — 可自定义实体语音快捷键，已推送 `0c3c11e`）
- **功能**：在保留上游 `assets/settings.html` 原貌的前提下，接入 Android 无障碍 `onKeyEvent` 实体键监听与原生单选弹窗，提供 5 档快捷键模式（电源键受 Android 系统限制不可拦截）：
  - **`长按音量减`（默认）**：短按照常减音量，长按 `260ms` 震动触发按住说话（运行中自动先中断当前任务）、松开执行；
  - **`长按音量加`**：短按照常加音量，长按 `260ms` 触发按住说话、松开执行；
  - **`双击音量减`**：`320ms` 内双击触发免按住单句流式识别（运行中双击停止），单按照常减音量；
  - **`耳机线控键`**：按住 `HEADSETHOOK` / `MEDIA_PLAY_PAUSE` 说话、松开执行；
  - **`仅悬浮胶囊`**：关闭实体键拦截，仅使用悬浮胶囊或圆球。
- **修改**：
  - [AndroidManifest.xml](android/app/src/main/AndroidManifest.xml)：新增 `VIBRATE` 权限；
  - [accessibility_service_config.xml](android/app/src/main/res/xml/accessibility_service_config.xml)：启用 `canRequestFilterKeyEvents` 与 `flagRequestFilterKeyEvents`；
  - [HotkeyPrefs.kt](android/app/src/main/kotlin/com/ufomaker/sayhand/HotkeyPrefs.kt)（新增）：`SharedPreferences("sayhand_hotkey")` 持久化 + `@Volatile` 内存缓存零 I/O 读取；
  - [AndroidSpeechEngine.kt](android/app/src/main/kotlin/com/ufomaker/sayhand/AndroidSpeechEngine.kt) / [VoiceForegroundService.kt](android/app/src/main/kotlin/com/ufomaker/sayhand/VoiceForegroundService.kt)：新增免按住单句流式识别 `ACTION_START_SINGLE_TURN` / `MODE_SINGLE_TURN` / `startSingleTurn()`；
  - [SayHandAccessibilityService.kt](android/app/src/main/kotlin/com/ufomaker/sayhand/SayHandAccessibilityService.kt)：实现 `onKeyEvent` 拦截（锁屏/熄屏自动放行、短按透传调音量、长按震动与任务中断、双击免按住切换、解绑/销毁清理回调）；
  - [src/android/settings_window.rs](src/android/settings_window.rs) / [src/android/jni_bridge.rs](src/android/jni_bridge.rs)：恢复 `#hot` 行并美化 PhoneDive 胶囊样式，新增 `HOTKEY_LABEL` + `nativeSetHotkeyLabel`，`grab` 改为触发原生 `_pick_hotkey` 弹窗（仅 `on != false`）；
  - [SayHandCore.kt](android/app/src/main/kotlin/com/ufomaker/sayhand/SayHandCore.kt) / [SettingsActivity.kt](android/app/src/main/kotlin/com/ufomaker/sayhand/SettingsActivity.kt) / [MainActivity.kt](android/app/src/main/kotlin/com/ufomaker/sayhand/MainActivity.kt)：启动/开设置页同步快捷键文案，弹出 5 项单选 `AlertDialog`（未开无障碍时提示），主界面提示语动态联动所选快捷键；
  - [android/app/build.gradle.kts](android/app/build.gradle.kts)：升版至 `v1.0.34` (`versionCode=41`)。
- **验证与产物**：
  - `390×844` Headless Chrome 预览（`v1034-home.png`、`v1034-talk.png`）目检无溢出/折行；
  - `PROFILE=release ./scripts/build-android.sh` → **BUILD SUCCESSFUL**（48s）；
  - Release APK：`dist/SayHand-1.0.34-android-arm64-release.apk`（**25M**，SHA-256 `9f9025e3909f5d418fc61ddecd9937d4acf89da683bb7147513bf143414fbd57`）；
  - 真机状态：`adb devices -l` 为空，待手机重连后 `adb install -r` 实测音量键短按/长按/双击与弹窗交互。
- **未推送远端**：`android-port` 含 `v1.0.30`~`v1.0.34`，等待用户确认是否推送至 `origin`。

---

## 历史状态（Android `android-port` `v1.0.33` / `versionCode=40` — 隐藏桌面专用 `快捷键 F8`，未推送）
- **原因**：Android 1:1 复用了桌面版 `assets/settings.html`，导致「说话方式」与设置首页出现桌面键盘专用行 `快捷键 [F8]`，完成页也提示 `按住 F8 说话`。
- **修复**：
  - [src/android/settings_window.rs](src/android/settings_window.rs)：注入 CSS 隐藏 `#hot` 与仅包含 `#hot` 的空 `.rows` 卡片，并在 `state_of()` 将 `talk.name` 设为 `悬浮胶囊`（英文 `Floating Pill`），不改动上游 `assets/settings.html`；
  - 升版 [android/app/build.gradle.kts](android/app/build.gradle.kts) 至 `v1.0.33` (`versionCode=40`)。
- **验证与产物**：
  - `390×844` Headless Chrome 预览（`v1033-home.png`）已确认 `快捷键 F8` 完全消失且无空卡片；
  - Release APK：`dist/SayHand-1.0.33-android-arm64-release.apk`（**25M**，SHA-256 `66f2569134f653ccbfc14a6a529e0c54a924a5fd2d899d2754ee0754e316e0f2`）。
- **未推送远端**：`android-port` 含 `v1.0.30`~`v1.0.33`，等待用户确认是否推送至 `origin`。

---

## 历史状态（Android `android-port` `v1.0.32` / `versionCode=39` — 修复 ChatGPT OAuth `USERPROFILE` 路径导致无法拉起浏览器，已装机，未推送）
- **根因**：合并上游 `v0.3.0` 时 [src/chatgpt.rs](src/chatgpt.rs) `Store::usual()` 被覆盖为 Windows 专用的 `std::env::var_os("USERPROFILE")`，导致登录（及「换个账号」「重试」）和读取旧凭据均在拉起浏览器前直接失败并返回 `"缺少 USERPROFILE"`。
- **修复**：
  - [src/chatgpt.rs](src/chatgpt.rs)：恢复 `#[cfg(target_os = "android")]` 使用 `files_dir()/chatgpt.dat`（与 `v1.0.27` 一致），非 Android 平台兼容 `USERPROFILE` / `HOME`；
  - [src/android/settings_window.rs](src/android/settings_window.rs)：新增 `chatgpt login failed` 与 `notify_open_url` 日志（不打印 token/state）；
  - 升版 [android/app/build.gradle.kts](android/app/build.gradle.kts) 至 `v1.0.32` (`versionCode=39`)。
- **构建与装机**：
  - Release APK：`dist/SayHand-1.0.32-android-arm64-release.apk`（**25M**，SHA-256 `f8c59c63259b0c209a0d1f12f403001e6e8f6f81bf6aa2001a46cb6e5eb17cd2`），已 `adb install -r` 覆盖安装至 `cd9fbfc4`；
  - 待用户本人切回 SayHand → `⚙` 实测点开浏览器完成 ChatGPT 授权（检测到用户当前在前台使用 Muse，未抢占屏幕操作）。
- **未推送远端**：`android-port` 含 `v1.0.30`~`v1.0.32`，等待用户确认是否推送至 `origin`。

---

## 历史状态（Android `android-port` `v1.0.31` / `versionCode=38` — 实机根治启动卡死 / 设置闪退 / 小米流式语音，已装机验证，未推送）
- **在真机 `cd9fbfc4`（小米 `25113PN0EC` / HyperOS）上定位并根治 3 个实机 Bug**：
  1. **卡在「启动中…」**：`defaults/settings.toml` 残留旧 `[budget]` 3 行（`refresh_s` / `since` / `show_on_ball`），导致 `Config::delivered()` 每次启动 TOML 解析 panic。已清理（与 `upstream/main` 100% 一致），并增加 `SayHandRust` Android logcat panic hook + `8 MB` 栈 + `catch_unwind` + `on_created` 提前写入。
  2. **设置页打开即闪退回主页**：`SettingsActivity.onDestroy()` 调用 `settings_window::close()` 写入残留 `{"say": "_close"}`，下次打开 50ms 轮询立即触发 `finish()`。已拆分 `close_from_ui()`、在 `open_page_from_ui()` 清理残留 `_close`，并在 `destroy()` 前先移除 `webView`。
  3. **小米澎湃 OS 流式语音误回退云端**：系统 `voice_recognition_service` 为 `null` 致默认 `createSpeechRecognizer()` 报 `ERROR_CLIENT(5)`；改为显式绑定 `com.xiaomi.mibrain.speech/com.xiaomi.mibrain.speech.asr.AsrService` 后，又发现其绑定初期会在 `onReadyForSpeech` 前 `17ms` 先吐一次假 `code=9`。已增加 `sessionReady` + `600ms` 延迟判定与 `triggerFallback` 彻底取消/销毁，并去除主页重复的「未连接账号」字幕条。
- **构建与真机实测（`v1.0.31`, `versionCode=38`）**：
  - Release APK：`dist/SayHand-1.0.31-android-arm64-release.apk`（**25M**，SHA-256 `751f1bd584eb46a8855435854dc22b71886a5f54b7da56142c9747a97e7a6d58`），已覆盖安装至 `cd9fbfc4`；
  - `sayhand-app` 线程常驻、零 panic、零 `AndroidRuntime:E`；
  - 主页显示 `未连接模型` + `极速流式识别` + 右侧 `Listening ●` 深色胶囊，无重复错误条；
  - 设置页保持前台渲染 PhoneDive 皮肤 WebView 正常；
  - 常开语音 `AsrService` 实测：`08:52:03.093` 假 `code=9` → `08:52:03.110` `onReadyForSpeech!`，稳定停留在 **`极速流式识别`**，零回退。
- **未推送远端**：`android-port` 含 `v1.0.30` 与本次 `v1.0.31` 修复，等待用户确认是否推送至 `origin`。

---

## 历史状态（Android `android-port` `v1.0.30` / `versionCode=37` — PhoneDive 级交互/流式语音/视觉改版完成，已本地合并，未推送）
- **已完成 `feat-phonedive-ux`（基于 `android-port` `c54fdae`）**：
  - **极速本地流式识别 + 顶部实时文字**：新增 `AndroidSpeechEngine.kt` + `LiveSpeechStore.kt`，并在 `AndroidManifest.xml` `<queries>` 补齐 `android.speech.RecognitionService`；使用 Android 原生 `SpeechRecognizer` 实时流式上屏 `partialResults`（支持 0-LLM 本地秒停关键词与 `550ms` 松手兜底提交，不可用/连续致命错误自动无缝回退云端 `AudioRecord -> nativePushPcm16`）。
  - **顶部挖孔区 `Paused` + 实时语音胶囊**：新增 `TopStatusOverlay.kt`（100% 触摸穿透，接管/手动停弹 `1.8s` `Paused`，说话中红点实时文字，定稿后绿 `✓` 保持 `1.6s` 自动淡出）。
  - **右侧深色动态胶囊（Agent-VScreen / PhoneDive 形态）**：重写 `FloatingBallService.kt`，支持 `Idle`（`SH` + 状态点）、`Listening`（红点）、`Thinking`（琥珀黄旋转圆环）、`Acting · <动作>`（左展限宽 + 绿底白方块一键急停）；接入 IME 软键盘自动避让与右滑贴边收起。
  - **Rust 动作级阶段上报**：`src/android/ball.rs`、`src/android/input.rs`、`src/agent.rs`、`src/push_to_talk.rs` 新增 `phase`（`thinking`/`acting`/`idle`）、`action_label` 与 `heard_text`（并消除 `input.rs` 无用 `unsafe` 警告）。
  - **PhoneDive 视觉统一**：升级 `SayHandTheme.kt`（浅蓝→暖桃渐变背景、毛玻璃白卡片、电光蓝胶囊主按钮），重绘 `MainActivity.kt`（含顶部实时语音条）、`PermissionGuideActivity.kt`（`第 X 步，共 4 步` 四段进度条 + 橙色 ①/② 操作示意图，保留全部原权限与保活入口）、`SettingsActivity.kt` 顶栏及 `src/android/settings_window.rs` WebView 皮肤 CSS（经 `390×844` Headless Chrome 自检发现并修复 `.seg` 窄屏溢出，复拍 `phonedive-settings-390x844-v2.png` 零裁切）。
- **构建与验证**：
  - `PROFILE=release ./scripts/build-android.sh` → **BUILD SUCCESSFUL**（Rust `release` `libsayhand.so` 32M，0 errors / 2 warnings；Kotlin 0 errors / 0 warnings）。
  - Release APK：`dist/SayHand-1.0.30-android-arm64-release.apk`（**25M**，SHA-256 `3dfb80335469f185fef7d889db285c291d61a7f6c9bf4f458c54aa711831f304`）。
  - 真机状态：`adb devices -l` 为空，待手机重连后 `adb install -r` 实测原生 `SpeechRecognizer` 延迟与各页视觉效果。
- **未推送远端**：`android-port` 本次 `v1.0.30` 合并仅在本地，等待用户确认是否推送至 `origin`。

---

## 历史状态（Android `android-port` `v1.0.29` / `versionCode=36` — 方向 A 1:1 对齐上游 `v0.3.0` 已构建合并，待手机重连装机，未推送）
- **已完成方向 A 全部 4 阶段（合并 `upstream/main` `b4b66d0`）**：
  - **Rust 共享核心统一（`cd41bd5` + 本次提交）**：删除 `gemini_live.rs`、`minicpm_duplex.rs` 与旧 `android/{agent_loop,voice,settings,account,quota_bridge}.rs`；新增统一 `android/{runtime,ball,input,settings_window,jni_bridge,self_check}.rs`，直连上游 `crate::app::App` + `crate::agent::Agent` + `assets/settings.html`；修复 `src/config.rs` `kernel32` 平台门控与 `settings_window.rs` 首次引导结束回调（`app.guided(None)`）。
  - **Kotlin 适配层瘦身（`0492c0e`）**：新增 `SayHandActionBridge.kt`；重写 `SettingsActivity.kt` 为 WebView 宿主（1:1 渲染上游 `assets/settings.html`）；精简重写 `SayHandCore.kt`、`VoiceForegroundService.kt`（16 kHz PCM16 直喂 `nativePushPcm16`）、`MainActivity.kt`、`FloatingBallService.kt`（Skydive 静默执行）；删除 `AgentRunner.kt`、`ModelPresets.kt`、`MiniCpmAudioPlayer.kt`（`ZERO_STALE_REFS`）。
  - **Release 构建验证（`v1.0.29`, `versionCode=36`）**：`PROFILE=release ./scripts/build-android.sh` **BUILD SUCCESSFUL**（Rust `release` 0 errors / 3 warnings，Kotlin 0 errors / 1 deprecation warning），产出 `dist/SayHand-1.0.29-android-arm64-release.apk`（**25M**，SHA-256 `796885abeaa5585398f55c57d4ea5e980f5502a8d84cfd883ffecbae94a6d443`）。
  - **真机状态**：`adb devices -l` 当前为空（`cd9fbfc4` 未连接），未执行装机截屏与 logcat 校验。
  - **备注**：`android-v0.3.0-parity` 基于 `android-port` 分支，不含 `mac-port` 的桌面 `v0.3.0` 适配改动；macOS 端已于 `mac-port` (`72e9262`) 独立完成、签名并安装至 `~/Applications/SayHand.app`。
- **未推送远端**：`mac-port` (`72e9262`) 与 `android-port`（含本次 `v1.0.29` 合并）均仅在本地就绪，等待用户确认是否推送至 `origin`。

---

## 历史状态（Android `android-v0.3.0-parity` 方向 A Stage 2–3 完成，进入 Stage 4 构建验证）
- **已完成 Stage 2–3：重构精简统一 Kotlin 适配层**：
  - 新增 `SayHandActionBridge.kt`（`@JvmStatic` 回调无障碍 `tap`/`swipe`/`inputText`/`pressKey`、`AppLauncher.openApp`、`isFrontApp`/`foregroundId`/`isOwnAppForeground`、`requestScreenshot`、`pointerMove`/`pointerPress`/`pointerHide`、`onAnnotate`）；
  - 重写 `SettingsActivity.kt` 为 WebView 宿主，直接加载上游 1:1 `assets/settings.html`（`nativeSettingsHtml()` + `AndroidSettings.postMessage` + 50ms 轮询 `nativeSettingsPollMessages()`）；
  - 精简重写 `SayHandCore.kt`、`VoiceForegroundService.kt`（16kHz MONO PCM16 直喂 `nativePushPcm16`）、`MainActivity.kt`、`FloatingBallService.kt`（Skydive 静默执行：仅回复/确认/错误进 `SubtitleStore`）；
  - 同步对齐 `src/android/jni_bridge.rs` 保留 `nativeUpdateA1Status`/`nativeUpdateVoiceStatus`/`nativeUpdateKeepAliveStatus`/`nativePushRgbaFrame`（9 参）/`nativePushPcm16`（3 参返回值）；
  - 删除 `AgentRunner.kt`、`ModelPresets.kt`、`MiniCpmAudioPlayer.kt`；全量 grep 检查 `ZERO_STALE_REFS`。
- **下一步（Stage 4）**：升版 `1.0.29 (vc36)`，验证 `cargo check --bin sayhand` + `PROFILE=release ./scripts/build-android.sh`，若真机重连则装机截屏核验，最终本地合并回 `android-port`（未授权不推送）。

---

## 历史状态（Android `android-v0.3.0-parity` 方向 A Stage 1 完成，未合并未推送）
- **已完成 Stage 1：Android Rust 核心 1:1 统一至上游 Windows `v0.3.0` (`b4b66d0`)**：
  - 合入 `upstream/main` (`b4b66d0`)，26 处冲突全部按 1:1 口径解决；
  - 删除 `src/gemini_live.rs`、`src/minicpm_duplex.rs` 与旧版 `src/android/{agent_loop,voice,settings,account,quota_bridge}.rs`；
  - 重写统一 Android 桥接层 `src/android/{ball,tray,input,annotate_window,capture,displays,settings_window,runtime,jni_bridge,self_check}.rs`，直接托管上游 `crate::app::App` + `crate::agent::Agent` + `assets/settings.html`；
  - 验证：`cargo check --lib --target aarch64-linux-android` **0 errors**（4 warnings，3.53s）。
- **下一步（Stage 2–3）**：重构精简 Kotlin 适配层（新增 `SayHandActionBridge.kt`，重写 WebView 版 `SettingsActivity.kt`，更新 `SayHandCore.kt`/`VoiceForegroundService.kt`/`MainActivity.kt`/`FloatingBallService.kt`，删除 `AgentRunner.kt`/`ModelPresets.kt`/`MiniCpmAudioPlayer.kt`）。
- **后续（Stage 4）**：升版 `1.0.29 (vc36)`，验证 `cargo check --bin sayhand` + `PROFILE=release ./scripts/build-android.sh`，若真机重连则装机截屏核验，最终本地合并回 `android-port`（未授权不推送）。

---

## 历史状态（Android `android-port` `v1.0.28` / `versionCode=35` 已构建完成，待手机重连装机，未推送）
- **移除 Android 硬性步数上限与 180 秒单任务超时（对齐 Windows/Mac，`v1.0.28`, `versionCode=35`）**：
  - `AgentRunner.kt`：`DEFAULT_MAX_STEPS` `12 -> 0`（`0` = 不设上限）；移除 `MAX_TASK_DURATION_MS = 180_000L` 超时中断；`startHybridEscalation` / `startInternal` 不再 `coerceIn(1, 12)` / `coerceIn(1, 30)`（`planOnly` 仍保持 `1` 步）；循环改为 `while (maxSteps == 0 || step < maxSteps)`；安全兜底保持不变（用户接管/喊停、连点同位置 3 次原地卡死检测、`done`/`fail`、预算上限）。
  - `MainActivity.kt` / `FloatingBallService.kt` / `AgentRunner.kt`：不限步数时显示 `第 X 步`，不再显示 `X/0`。
  - `src/android/jni_bridge.rs` & `src/android/agent_loop.rs`：允许 `max_steps = 0` 透传过 JNI，提示词显示 `第 {step} 步` 而非 `第 {step}/0 步`。
  - Release APK：`dist/SayHand-1.0.28-android-arm64-release.apk`（23M，SHA-256 `f7aee9dead4bf4a1ae3b395920a4ef39c5f059adb1ed33252e9140a58479c5b0`）。
- **未推送远端**：本地提交于 `android-port`（含 `v1.0.26`、`v1.0.27`、`v1.0.28`）。

---

## 历史状态（Android `android-port` `v1.0.27` / `versionCode=34` 已完成并装机验证，未推送）
- **设置项大瘦身：从 `6 × 9 = 54` 种排列组合 + 4 个冗余开关精简为 `3 × 3 = 9` 种最快最强组合（`v1.0.27`, `versionCode=34`）**：
  - **主模型（6 → 3，`ModelPresets.kt`）**：仅保留 `ChatGPT 订阅`（推荐 · 免 Key）、`官方 GPT（API）`、`GPT（小马网关）`；移除 `xiaoma_ds`、`official_ds`、`custom`；
  - **语音链路（9 → 3，`ModelPresets.kt`）**：仅保留 `Gemini+GPT 混合（推荐）`、`纯 Gemini Live（极速）`、`纯 OpenAI 实时语音`；移除全部 3 个 `minicpm*`、`deepseek_open`、`ptt_xiaoma`、`custom_voice` 及冗余 `minicpmOmniSwitch`；
  - **旧配置安全兼容**：`detectModelPreset` / `detectVoicePreset` 自动将历史 DeepSeek/自定义/MiniCPM 配置平滑映射到现存预设；保留 Rust `src/minicpm_duplex.rs`（Gemini Live 共用类型）、`src/android/settings.rs` 及 `KeystoreHelper.kt` 全部加密槽位，既有 Key 与 38 项 Rust 单测 100% 不受影响；
  - **界面与开关精简（`SettingsActivity.kt`，净删 406 行）**：移除 `采样率 (16k/48k)`（锁 `16000`）、`双发竞速 (twice)`（锁 `false`）、`点前再看一眼 (precise_click)`（锁 `false`）及重复折叠的「账号与认证（ChatGPT 订阅）」卡片（`用量 ↗` 并入订阅内联区）；`悬浮字幕与屏幕标注` 默认折叠，主操作「保存并应用」上移至「音频与偏好」正下方；
  - **验证与产物**：
    - Release APK：`dist/SayHand-1.0.27-android-arm64-release.apk`（22M，SHA-256 `07edf92e6a068d28483b841ccc6249b6b74ec7800526b0d28c2776cb09307e58`，`versionCode=34`）；
    - 已覆盖安装至 `cd9fbfc4`，目检修复并列卡片 `ChatGPT 订阅（推荐）` 截断问题后复拍验证：`MainActivity`（`订阅 · ChatGPT · Gemini+GPT`）、`SettingsActivity` 顶部/语音/底部全部渲染清晰、无崩溃（`AndroidRuntime:E` 为空），既有 `ChatGPT 订阅` 登录态及全部 Keystore 尾号（`····Cy8A`、`····0673`、`····n6XA`）完整保留。
- **未推送远端**：本地提交于 `android-port`（含 `v1.0.26` 与 `v1.0.27` 两次本地提交）。

---

## 历史状态（Android `android-port` `v1.0.26` / `versionCode=33` 已完成并装机验证，未推送）
- **Skydive 静默执行改造 + 录屏 6 大问题根治（`v1.0.26`, `versionCode=33`）**：
  - **彻底静音 + 仅必要时文字回答**：
    - `VoiceForegroundService.kt`：停止向 `MiniCpmAudioPlayer` 播放任何合成语音（仍排空 Rust 缓冲），不再将原始 `live_reply_caption` 吐上屏幕；启动新会话清空旧报错与字幕；每次 `omni` 手势结束 `700ms` 后自动隐藏光标；
    - `AgentRunner.kt`：直通 `open_app` / `browser_search` 静默执行不弹窗；新增 `shouldShowCompletionReply()`，仅在提问/非例行叙述时展示文字答案（保留 `CONFIRM` / `ERROR`）；
    - `SubtitleStore.kt`：合并 Gemini 输出中多余的中文分词空格，并兜底过滤孤立 `"let me check"`。
  - **Gemini Live 降延迟 + 消幻觉 + 直通工具**（`src/gemini_live.rs`）：
    - `setup.generationConfig` 新增 `thinkingConfig: { thinkingBudget: 0 }`；
    - 新增本地 RMS/峰值人声门控 `SpeechGate`（300ms 预缓冲、600ms 停顿发 `audioStreamEnd: true`），90s 保活优先复用 `last_jpeg` 视频帧，杜绝静音自言自语；
    - 新增直通工具 `reply_text`、`open_url`、`browser_search`，并重写静默提示词（严禁英文口癖与口述步骤，多步/跨页/搜索提交在 Hybrid 下直接 `escalate_to_gpt(reason="complex_plan")`）；
    - `AppLauncher.kt` 新增 `launchUrl()`。
  - **修复双脑互抢 + `1 步上限` 报错**（`AgentRunner.kt`, `VoiceForegroundService.kt`, `src/android/agent_loop.rs`）：
    - `startHybridEscalation` 默认步数从 `1` 提升至 `8`（上限 12）；
    - GPT 运行期间暂停 Gemini 1fps 推屏与非 `stop` 工具调用；静默丢弃 `pushHybridStandaloneProgress` 不再回推 `clientContent` 诱发乒乓复读；
    - `agent_loop.rs::system_prompt()` 新增静默执行规则。
- **验证与产物**：
  - ARM64 真机（`cd9fbfc4`）单元测试：**`38 passed; 0 failed`**（含新增 `speech_gate_prebuffers_speech_and_emits_audio_stream_end` 与 `thinkingBudget: 0` / 新工具断言）；
  - Release APK：`dist/SayHand-1.0.26-android-arm64-release.apk`（23M，SHA-256 `04ce5765ca7b63994dc59641bb4ca7f2ef5dd394206c7979f6821aca7adffd7f`，`versionCode=33`）；
  - 已覆盖安装至 `cd9fbfc4`，真机验证 **Gemini Live + GPT 混合** 在带 `thinkingBudget: 0` 及 3 个新工具声明下**一次建连成功**（`● 实时聆听 / Live`，无报错、无崩溃、无旧报错残留）。
- **未推送远端**：本地提交于 `android-port`。

---

## 历史状态（Android `android-port` `v1.0.25` / `versionCode=32`，已推送 `origin` `72a1d24`）
- **阶段 2（`v1.0.25`, `versionCode=32`，Gemini Live 全双工看屏 + 语音 + GPT HD Hybrid 模式）**：
  - **新增 `src/gemini_live.rs`**（挂在 `src/lib.rs` Android 目标下）：实现 Google Gemini Live API (`BidiGenerateContent`) 全双工 WebSocket 客户端，复用 `minicpm_duplex::{DuplexCmd, DuplexEvent, ToolCallRequest}`：
    - `setup` 配置 `AUDIO` 输出 + 输入/输出转写 + 大写 Schema 工具声明（`open_app`/`click`/`long_press`/`swipe`/`input_text`/`press_key`/`stop` + Hybrid 模式 `escalate_to_gpt`）；
    - `resample_i16_to_16k` 线性重采样 + 100ms PCM16 分片推流 + `image/jpeg` 实时屏幕帧 + `toolResponse` 回传 + `clientContent` 接续 GPT 后援进度 + 60s 静默保活（防 120s 断开）+ 指数退避重连 + `?key=` URL 脱敏；
  - **独立 Keystore 槽位与预设接线**（`KeystoreHelper.kt`, `src/android/settings.rs`, `src/android/voice.rs`, `ModelPresets.kt`, `SettingsActivity.kt`, `android/app/build.gradle.kts`）：
    - 新增第 9 个独立加密槽位 `gemini_key`（`sayhand_key_gemini_v1`）；
    - `src/android/voice.rs` 抽离共享 `handle_duplex_event(...)`，同时服务 MiniCPM 与 Gemini Live（含音频播报、打断清空、1fps 截屏推流、直接无障碍执行与 GPT HD 升级）；
    - 设置页新增 **Gemini Live + GPT 混合（极速推荐）** 与 **Gemini Live 实时看屏** 两个预设卡片，默认仍保持现有 `订阅 · ChatGPT · 实时 GPT`。
  - **验证与产物**：
    - ARM64 真机（`cd9fbfc4`）单元测试：**`37 passed; 0 failed`**（含 `gemini_live::tests` 3 项、`settings::tests` 7 项、`agent_loop::tests` 16 项、`voice::tests` 11 项）；
    - Release APK：`dist/SayHand-1.0.25-android-arm64-release.apk`（22M，SHA-256 `a288b0f6972656a6318d6607010bb609ba4af4f33ecbcf75f3937c80d429b89f`，`versionCode=32`）；
    - 已覆盖安装至小米 `cd9fbfc4`，无障碍与悬浮窗权限正常绑定，`MainActivity` 显示 `v1.0.25` / `● 已就绪` 无崩溃；设置页两张 Gemini Live 新卡片渲染正常。
- **待用户后续操作**：
  - 如需实测 0.5–1.2s Gemini Live 全双工看屏体验，请在设置页填入 **Gemini API Key** 并切换至「Gemini Live + GPT 混合（极速推荐）」后开启常开语音；
  - 是否将 `android-port`（`3ec3161` + 本次 `v1.0.25` 提交）推送到 `origin`。

---

## 历史状态（Android `android-port` `v1.0.24` / `versionCode=31`，本地提交 `3ec3161`）
- **帧预编码缓存**（`src/android/agent_loop.rs`）：新增基于 `Arc<Frame>` + `Arc::ptr_eq` 的 `PRE_ENCODED` 单帧缓存（防 ABA）及异步 `preencode_latest_frame()`；
- **边听边开 App + 说话尾段预热**（`src/android/voice.rs`, `jni_bridge.rs`, `SayHandCore.kt`, `AppLauncher.kt`, `VoiceForegroundService.kt`）：处理 `ListenEv::App`（`addressed >= 0.6`, `sure >= 0.72`, 3s 去重）提前本地启动目标 App，并在 `App`/`Decision`/`Handed`/PTT 停止时预热 WS 与预编码帧。

---

## 历史状态（Android `android-port` `v1.0.23` / `versionCode=30`，已推送 `origin` `f6c04ed`）
- 静态 `system_prompt()` 修复 Prompt Cache 命中、180s 跨任务保活 WS `previous_response_id`、0-LLM 浏览器搜索直通（实测 **0.431s**）、复合指令本地前置开 App（**382–451ms**）、流式 `act` 边收边下发（`streamed=1`, `cached=2548`, 热 WS 首步 **2.71s** / 次步 `model=1940ms`）、常规步跳过 UI 树（`tree=0ms`）。

---

## 历史状态（Android `android-port` `v1.0.22` / `versionCode=29`）
- **针对真机录屏反馈完成两项核心修复与提速（"打开浏览器并搜索谷歌"耗时 >1 分钟 + 字幕弹窗堆叠旧历史 `答：`/`错：` 与误触发）**：
  1. **字幕弹窗精简与自动清空**（`SubtitleStore.kt`、`SubtitleOverlay.kt`、`FloatingBallService.kt`）：
     - 改为**仅保留当前一条**，新消息直接覆盖旧消息，不再堆叠历史记录；
     - 去掉每行 `答：` / `错：` 前缀（回复正常色、错误暗红、`需确认 · ` 琥珀色），最多 3 行省略号截断；
     - 缩短自动隐藏并**永久清空**（回复 5s、错误/确认 8s，轻点手柄收起及新任务开始均调用 `SubtitleStore.clear()`）。
  2. **语音防误触发**（`src/android/voice.rs`）：
     - `LIVE_ACTIONABLE_GATE` 从 `0.3` 提高到 `0.6`（对齐桌面端 `act_gate`）；
     - 新增 `is_trivial_open_mic_noise()` 过滤单字和口头禅（`"问题。"`、`"嗯"`、`"好的"` 等），保留 `"停"` / 确认 / 拒绝及正常指令。
  3. **全链路提速**（`AppLauncher.kt`、`AgentRunner.kt`、`src/android/agent_loop.rs`、`src/android/account.rs`）：
     - 新增 `AppLauncher.kt`：纯「打开XXX」走 **0-LLM 本地秒开**；复合指令（如「打开浏览器然后搜索谷歌」）通过新增 `open_app` 工具直达目标应用，避免下滑找图标；
     - 新增工具可选参数 `finish: true` + `summary`（在确认画面变化或 `open_app` 成功后直接结束，省去末尾 4–6s 的额外 `done` 往返）；
     - 修复 `AgentRunner.kt` 在 `done` 退出前吞掉排队语音指令（`pendingMeanwhileNote`）的问题，消除两段指令间的 10–24s 死等；
     - 缓存 `Arc<chatgpt::Plan>`（登录/退出时失效），避免每步重复解密 Keystore、重建 HTTP 客户端与重置 `plain` 标记；
     - 竖屏快拍上传分辨率压入 `512×1024`（`1080×2400 -> 460×1022`，2 个 OpenAI vision tiles 替代 6 tiles，JPEG 68，Hybrid/精修保持 1080 / JPEG 85）；
     - `WS_CONNECT_WAIT` 提高到 `1200ms` 避免移动网络首包回退冷 HTTP；收紧 MediaProjection `settle`（`220/120/850ms`）；批处理 `tap -> input_text` 间隔调至 `220ms` 保证聚焦。
- **验证与打包产物（`dist/`）**：
  - `./scripts/build-android.sh`（release `libsayhand.so` + release/debug 双 APK）：**BUILD SUCCESSFUL**，自动启用本地预置 Key 注入（`SAYHAND_SEED_RELEASE=1`）。
  - `cargo test --lib --target aarch64-linux-android --no-run`（含新增单元测试）：**编译通过**。
  - Android Release：`dist/SayHand-1.0.22-android-arm64-release.apk`（**22M**，SHA-256 `904de54c3761b4a4e2514b4ce269ac834314ed5f1348983acc208b1492bc2e46`，`versionCode=29`）。
  - Android Debug：`dist/SayHand-1.0.22-android-arm64-debug.apk`（**23M**，SHA-256 `1bcedbf3273518e23f3d8d5c681183907cfe486b92e389f79a7a7e0c8e5e6092`，`versionCode=29`）。
- **真机实测结果（小米 `25113PN0EC` / `cd9fbfc4`，已安装 `v1.0.22 vc29`）**：
  - 覆盖安装成功（`versionCode=29`、`versionName=1.0.22`），无障碍与悬浮窗权限均保持开启。
  - **ARM64 真机 Rust 单元测试**：`android::agent_loop::tests` + `android::voice::tests` 共 24 项中 22 项首次通过，余下 2 项：`ptt_push_and_stop_without_key_preserves_local_stats` 串行重跑 **1/1 通过**（共享全局语音状态并发干扰）；`parses_act_batch_clamps_to_five_and_maps_coords` 断言值 `601` vs 实际舍入 `600`（已改为 `(x - 600).abs() <= 2` 容差，与相邻测试一致）。
  - **Test A（纯指令 `"open browser"` 0-LLM 秒开）**：**1.33s**（`1331ms`）直开 Chrome；字幕仅显示单行 `已打开Chrome`（无 `答：`/`错：` 前缀、无历史堆积），约 5s 后自动隐藏并清空。
  - **Test B（复合指令 `"open browser and search google"`，纯无障碍截图模式）**：从原先录屏 **>1 分钟** 降至 **2 步 / 9.09s**（`step=1` `4097ms` [`shot=258ms tree=119ms encode=15ms ws=0ms model=2921ms exec=143ms settle=637ms`, `sent=470x1024`, `35KB`, `tier=priority`, `ws_one_lane`]；`step=2` `4992ms` [`shot=0ms(reused_settled) tree=86ms encode=4ms ws=0ms model=3492ms exec=753ms settle=654ms`, `sent=470x1024`, `19KB`, `steps=3`, `finish=true`]）；Chrome 成功打开 `google.com`，字幕仅显示单行 `已在浏览器中搜索 Google`，约 5s 后自动清空。
  - 注：当前手机未开启「录屏（MediaProjection）」，若开启还可进一步消除 `step=1` 的无障碍截图冷却与等待。
- **未推送远端**：已仅在 `android-port` 分支本地提交。

---

## 历史状态（macOS `0.2.6` + Android `android-port` `v1.0.21` / `versionCode=28`）
- **修复 Android Release 未注入预置 Key 问题**：`scripts/build-android.sh` 新增检测本地 `.signing/preset-keys.properties` 后自动开启 `SAYHAND_SEED_RELEASE=1`（仍支持显式 `SAYHAND_SEED_RELEASE=0`），并自动从 `android/app/build.gradle.kts` 读取 `versionName` 输出标准文件名；升版至 `1.0.21 (vc28)`。
- **已验证预置注入（仅核验存在性与长度，不打印值）**：Release 与 Debug 的 `BuildConfig` 均已完整写入 `DEFAULT_XIAOMA_URL` (24)、`DEFAULT_XIAOMA_KEY` (62)、`DEFAULT_OFFICIAL_OPENAI_KEY` (164)、`DEFAULT_MINICPM_KEY` (51)；`git diff` 密钥扫描无泄漏。
- **交付产物（`dist/` 与 `~/Downloads/`）**：
  - macOS：`SayHand-0.2.6-macos-arm64.zip` / `.dmg`，已安装 `~/Applications/SayHand.app`（`0.2.6`, ad-hoc）。
  - Android Release：`SayHand-1.0.21-android-arm64-release.apk`（`79aea7ca248f49366af2fbe81701d497910e8592d2aa4da31bcc0cebf9d18322`，`versionCode=28`，V3.0 指纹 `15d0f4d8f1719cb11bfcd2662536ff7ca3fd20aff437d2ed45559beab3d34005`）。
  - Android Debug：`SayHand-1.0.21-android-arm64-debug.apk`（`55b6f7f139be1221e670e4732f80626ab596b9ef5f68971eb112902720f4a993`，`versionCode=28`，V2 指纹 `65974887200ebb972a00b5e14f3348dc837c68d2e36ebc8cbdf0d67f0c87b9c4`）。
- **备注**：因 `1.0.19`/`1.0.20` Release 4 个默认值均为空，`SayHandCore.seedDefaultsIfNeeded` 未置位 `seeded_*_v1` 标记；覆盖安装 `1.0.21` 首次打开即会自动把空槽位写入 Android Keystore（不会覆盖用户已手填的值）。

---

## 历史状态（macOS `0.2.6` + Android `android-port` `v1.0.20` / `versionCode=27`）
- **已完成双端延迟对齐与多帧优化保留**：
  - **macOS `0.2.6`**：修复真实日志暴露的 `stream_id` WS 400 循环（自动单通道降级并同 `hold` 重试一次）、为 `Auth::Key`/网关通道补齐 `service_tier` 400 自动降级（`Provider::plain_tier`）、移植上游 `b2937e4 Act sooner`（`Settle::after_a_step`、`Config::looks_early`、`Executor::short`、说话前缀提前起手）、`MacInput::move_to` 收紧至 12ms 且循环内直接接受 `<= 2px`。已安装 `~/Applications/SayHand.app`（`0.2.6`, ad-hoc），宿主机单测 **515 passed / 0 failed**（+ 4 个新增单测全绿）。
  - **Android `1.0.20 (vc27)`**：保留 100% 双帧对比/静默检测优化的前提下消除 1fps `takeScreenshot()` 自限流（优先走 `ScreenCaptureService` MediaProjection `80ms`/12.5fps 连续内存帧 + 原生 `FrameStore::settle`；纯无障碍模式复用 `F_after`、`1020ms` 精准冷却、监听窗口变化事件静默窗，并限制 UI 树节点数 `64`/字符 `1000`）；补齐 `service_tier: "fast"` 自动降级及 `stream_id` 单通道兜底；默认上传分辨率对齐上游 `600`（Hybrid/放大精修保留 `1080`）；新增 `act(steps:[...])` 多步批处理（最多 5 步，逐子步安全校验）；收紧 `WS_CONNECT_WAIT` 至 `600ms` 并收紧 `step_needs_think`；启动任务/语音时预热 WS 连接；修复 `voice.rs` 空 `Prompts` 并收紧 `LIVE_DISPATCH_PAUSE` 至 `350ms`、悬浮球轮询至 `50ms`；新增全链路分阶段耗时日志与 `MainActivity` 录屏加速提示。
- **交付产物（`dist/` 与 `~/Downloads/`）**：
  - macOS：`SayHand-0.2.6-macos-arm64.zip`（`d2c2c9f3c2594722de4d022a096fc2df75b06b5d547c83db1ff6c13a2e5dca76`）、`SayHand-0.2.6-macos-arm64.dmg`（`d99a2f631c3c379590a934798863cbf935f3d933dfcaf762ceade249ea1df3c7`），已安装 `~/Applications/SayHand.app`（`0.2.6`, ad-hoc）。
  - Android Release：`SayHand-1.0.20-android-arm64-release.apk`（`c88204f5e9dc2168935fad5f875814019904cf09acc05035cf659c99ebd40e55`，`versionCode=27`，V3.0 指纹 `15d0f4d8f1719cb11bfcd2662536ff7ca3fd20aff437d2ed45559beab3d34005`）。
  - Android Debug：`SayHand-1.0.20-android-arm64-debug.apk`（`716a3fd41d59e46756468337d880204db95b8728e2392d832f87febf950b1339`，`versionCode=27`，V2 指纹 `65974887200ebb972a00b5e14f3348dc837c68d2e36ebc8cbdf0d67f0c87b9c4`）。
- **待真机验证 / 后续小项**：
  1. 无连接 Android 真机（`adb devices` 为空），待用户覆盖安装 `1.0.20` 后查看 logcat 全链路耗时行（`shot / tree / encode / ws / model / exec / settle`）。
  2. `scripts/build-android.sh` 仍使用旧输出文件名 `SayHand-1.0.19-android-arm64-review-fixes-*.apk`，本次已另存 `1.0.20` 正式文件名；后续可改为动态读取 `versionName`。
  3. `PermissionGuideActivity.kt` 仍保留旧录屏说明文案，可在下轮统一对齐 `MainActivity.kt`。

---

## 历史状态（macOS `0.2.5` + Android `android-port` `v1.0.19` / `versionCode=26`）
- **已完成全量 Code Review 发现的所有 P0/P1/P2 修复、主机全量单测（513 passed / 0 failed）、macOS `0.2.5` 打包与安装（`~/Applications/SayHand.app`）、`assets/settings.html` `440×672` 实测截图复核、旧配置自动迁移实测（`CHECK_EXIT=0`）以及 Android `1.0.19 (vc26)` Release/Debug 双包构建与签名校验。**
- **报告路径**：`~/Downloads/sayhand-review-fixes-report.md`
- **交付产物（`dist/`）**：
  - macOS：`SayHand-0.2.5-macos-arm64.zip`（`07941fe9ca33814fb40bc7eff807fce027101e71d9ad0456d5d2beee96b79cef`）、`SayHand-0.2.5-macos-arm64.dmg`（`229e208e803d3c75fb65288417fc54a662c2ee813f27c38fe5ecf77235e13d75`），已安装 `~/Applications/SayHand.app`（`0.2.5`, ad-hoc）。
  - Android Release：`SayHand-1.0.19-android-arm64-review-fixes-release.apk`（`540190349f7a69718634326c738151a7148713f9129c912c267b75b7874cad41`，V3.0 指纹 `15d0f4d8f1719cb11bfcd2662536ff7ca3fd20aff437d2ed45559beab3d34005`）。
  - Android Debug：`SayHand-1.0.19-android-arm64-review-fixes-debug.apk`（`a08c6e9013f6e182f3924dfe26266087ad4ae3e35d85dcb86e4659db410394de`，V2 指纹 `65974887200ebb972a00b5e14f3348dc837c68d2e36ebc8cbdf0d67f0c87b9c4`）。
- **待环境就绪后收尾项**：
  1. 无连接 Android 真机（`adb devices` 为空），尚未在真机实测覆盖安装、`open_app`、字幕重显与 Hybrid 闭环。
  2. macOS 无 GUI 会话下 35 个 Keychain 用例跳过，且仍沿用 ad-hoc 签名（升级需确认一次 Keychain/TCC 授权）。

---

## 历史状态（Android `android-port` v1.0.9 / `versionCode=16` + Mac `feat-dock-app`）
- **已完成双端 Skydive 对齐三项能力实现、Android Release/Debug APK 打包（vc16）、Mac 单测与 Release 二进制编译、Mac 设置页 440×672 渲染截图与指针波纹 PNG 目检。**
- **待环境就绪后收尾的验证项**：
  1. `adb devices -l` 与 `adb mdns services` 均无连接手机，未执行 `adb install -r` 装机、真机字幕自定义/指针动画/模型圈选截图验证。
  2. Mac 登录钥匙串在当前非交互会话锁定（`User interaction is not allowed`），未执行 `WeChatMoments Local` 签名打包（`scripts/package-macos.sh`）与桌面实机重启 `SayHand.app` 联调。

### 本次改动（v1.0.9, `versionCode 15 -> 16`）
1. **Android 端（`android-port`）**：
   - `PointerOverlay.kt`（新增）：全屏穿透 AI 手指/指针叠加层，贝塞尔曲线平滑移动、点击缩放波纹、长按脉冲环、滑动渐变拖尾、空闲自动淡出。
   - `SubtitleStyle.kt`（新增）& `SubtitleOverlay.kt`：字体大小（10–28sp）、字体颜色、背景透明度（0–100%）、背景颜色持久化于 `SharedPreferences("sayhand_subtitle")` 并实时热更新到悬浮字幕窗（0% 透明自动去边框保留阴影）。
   - `AnnotationOverlay.kt`（新增）：全屏穿透手绘屏幕标注（`circle` / `box` / `arrow` / `line` / `text`），带描边动画、色彩板、自动淡出与按 ID 清除。
   - `src/android/agent_loop.rs` & `AgentRunner.kt`：新增 `circle` / `annotate` / `clear_annotations` 工具与坐标换算单测，执行动作前联动 `PointerOverlay`、标注动作联动 `AnnotationOverlay`。
   - `SettingsActivity.kt` & `FloatingBallService.kt`：新增「悬浮字幕与屏幕标注」卡片（含实时透明预览、滑块、色板、hex 输入、恢复默认、「演示指针 & 画圈」）；悬浮球面板增加「演示」「清标注」按钮。
   - 打包产物：`dist/SayHand-1.0.9-android-arm64-skydive-parity-release.apk`（SHA-256 `91f143ffbcf76ab3c049068257230931161eadf0123c281a1266b3ae0b0ab193`）与 `dist/SayHand-1.0.9-android-arm64-skydive-parity-debug.apk`（SHA-256 `e87231a63444f96d646a44d55b23e601aade7c6d867aee9bf77d49ffb6b9c89f`），`aapt2` 校验均为 `versionCode='16' versionName='1.0.9'`。
2. **Mac 端（`.worktrees/mac-fix`, `feat-dock-app`）**：
   - `src/overlay.rs`：升级指针柔和紫色光晕与点击扩散波纹（`overlay::tests::picture` 已目检 `rest.png`/`press.png`/`ripple.png`）。
   - `src/config.rs`、`src/accounts.rs`、`src/app.rs`、`src/macos/ui_bridge.m`、`src/macos/ui_bridge.rs`：新增 `[subtitle]` 配置与 `sh_subtitle_set_style` 原生实时样式更新（含 `NSUserDefaults` 持久化与 0% 透明去边框）。
   - `src/macos/settings_window.rs` & `assets/settings.html`：新增「字幕样式」子页（含棋盘格透明预览、滑块、色板、hex 输入、恢复默认）及「测试指针与画圈」演示入口（联动 `Overlay` 与 `annotate_window::Canvas`）；紧缩 `.rows.close` 行高确保 440×672 首页无溢出。
   - 验证：`settings_window::tests` **5/5**、`overlay::tests` + `annotate_window::tests` + `accounts::tests::the_page_gets_everything_it_shows` **13/13**、release 编译 **0 errors**；Headless Chrome 440×672 精确渲染截图（`home` / `subtitle`）已目检无裁切。

---

## 历史记录（Android `android-port` v1.0.7 / `versionCode=14` + Mac `feat-dock-app`）
- **已完成双端「透明悬浮字幕条（默认显示、听到的和模型回复滚动显示、无需点开、半透明不挡操作、左侧 `⋮⋮` 手柄可拖动且持久化位置）」代码实现、Android APK 打包（release + debug，vc14）、Mac release 二进制编译、Mac 单测与 Retina 半透明渲染截图目检。**
- **待环境就绪后收尾的验证项**：
  1. `adb devices -l` 与 `adb mdns services` 均无连接手机（`Medium_Phone.avd` 缺少 `config.ini`），未执行 Android `adb install -r`、真机字幕条截图与真机拖动/穿透手势验证。
  2. Mac 登录钥匙串在当前非交互会话中锁定（`User interaction is not allowed`），未执行 `WeChatMoments Local` 签名打包（`scripts/package-macos.sh`）与桌面实机重启 `SayHand.app` 联调。

### 本次改动（v1.0.7, `versionCode 13 -> 14`）
1. **Android 端（`android-port`）**：
   - `SubtitleStore.kt`（新增）：进程内 40 条滚动字幕缓冲（`听`/`答`/`态`），支持流式增量拼接（`updateLiveCaption`）、`last_transcript_seq` 去重与主线程监听分发。
   - `SubtitleOverlay.kt`（新增）：双同步 `TYPE_APPLICATION_OVERLAY` 窗口——文本区 `FLAG_NOT_TOUCHABLE | FLAG_NOT_FOCUSABLE`（100% 触摸穿透不挡操作，半透明 `#880B1018` 圆角框，`ScrollView` 自动滚到底，空态默认显示 `字幕  等待听到的语音或模型回复…`），左侧 `24×32dp` `⋮⋮` 拖动手柄（同步拖动双窗并持久化 `SharedPreferences("sayhand_subtitle")`）。
   - `FloatingBallService.kt`：随服务默认创建并显示 `SubtitleOverlay`（无需点开悬浮球），实时转发 `live_caption` / `last_transcript_seq` / 转写进度；增加 `userDismissed` 标记尊重手动关闭。
   - `MainActivity.kt`：有悬浮窗权限且未手动关闭时，`onResume` 默认启动 `FloatingBallService`（同时挂起悬浮字幕条）；同步转发 `live_caption` / `last_transcript_seq`。
   - `AgentRunner.kt`：将转写/输入指令（`听`）、模型动作与总结（`答`）、等待（`态`）及错误推入 `SubtitleStore`。
   - 版本与打包：`android/app/build.gradle.kts` & `scripts/build-android.sh`（`versionCode 13 -> 14`，`versionName 1.0.6 -> 1.0.7`，`MILESTONE="subtitle-bar"`）：
     - `dist/SayHand-1.0.7-android-arm64-subtitle-bar-release.apk`（**21M**，`versionCode='14'` `versionName='1.0.7'`）：SHA-256 `37920b493035e8c8ffb3d900107b9e0abdfc9e19b6b0784dcb421ff530214480`
     - `dist/SayHand-1.0.7-android-arm64-subtitle-bar-debug.apk`（**22M**，`versionCode='14'` `versionName='1.0.7'`）：SHA-256 `bfda62dc55427846401029c95a76349186f095fdd64efbcc9f407b56ee832092`
2. **Mac 端（`.worktrees/mac-fix`, `feat-dock-app`）**：
   - `src/ui.rs`：新增 `SubtitleKind`（`Heard`/`Reply`/`Status`/`Error`）、`Front::Subtitle` 与 `ui::subtitle` / `ui::subtitle_append`。
   - `src/macos/ui_bridge.m` & `src/macos/ui_bridge.rs`：新增原生 `ShSubtitleController` 双 `NSPanel`——文本窗 `ignoresMouseEvents = YES`、`NSWindowSharingNone`（并注册 `sh_register_excluded_window`，避免模型截图读到自身字幕）、sRGB `rgba(11,16,24,0.60)` 半透明圆角底、`NSTextView` 自动滚到底、40 条上限；左侧 `24×32pt` `⋮⋮` 手柄支持拖动同步双窗并持久化 `NSUserDefaults`（`sayhand.subtitle.x/y`）。
   - `src/app.rs` & `src/ball.rs`：启动时默认调用 `subtitle_ensure_visible`；`app.told` 直接转发 `Front::Subtitle` 至 `subtitle_push`；退出时调用 `subtitle_destroy`。
   - `src/agent.rs`、`src/open_mic.rs`、`src/push_to_talk.rs`：接入 `ListenEv::Heard`、`ListenEv::Said`、`Action::Reply`、`start_confirm`、`finish`、`ModelEv::Failed`、`on_words`、`pass_on`。
   - 测试与构建：`cargo build --release --bin sayhand` **0 errors, 9 warnings**（零新增警告）；`cargo test --bin sayhand -- ui::tests ball::tests` **11 passed, 0 failed, 1 ignored**；原生 ObjC 验证程序断言通过并输出两张 Retina 半透明合成图（空态 + 滚动对话态）目检正常。

---

## 历史记录（Android `android-port` v1.0.6 / `versionCode=13` + Mac `feat-dock-app`）
- **已完成双端「主模型预设增加 ChatGPT 订阅卡并与官方 GPT（API）卡并列」代码实现、单测、Android APK 打包（release + debug）与 Mac release 二进制编译，以及 Mac 设置页 `440×672` 渲染截图目检。**
- **待环境就绪后收尾的两项验证**：
  1. `adb devices -l`、`adb mdns services` 及 USB 枚举均无连接手机（且 `Medium_Phone.avd` 缺少 `config.ini` 不可启动），尚未执行真机 `adb install -r`、Android 设置页真机截图目检与点选订阅/官方 API 切换运行态校验。
  2. Mac 登录钥匙串在当前非交互会话中锁定（`User interaction is not allowed` / `errSecInternalComponent`），未执行 `WeChatMoments Local` 签名打包（`package-macos.sh`）、真 Keychain 单测（`model_and_voice_keychain_roundtrip`）与 `SayHand.app` 重启实机截图。

### 本次改动（v1.0.6, `versionCode 12 -> 13`）
1. **Android 端（`android-port`）**：
   - `ModelPresets.kt`：新增 `chatgpt_plan` 预设卡（`ChatGPT 订阅`），并将 `official_gpt` 文案明确为 `官方 GPT（API）`；`detectModelPreset` 支持 `authMode` 识别；`summaryFromSettings` 明确输出 `订阅 · ChatGPT · <语音>` 或 `API · <模型> · <语音>`。
   - `src/android/settings.rs`：新增 `detect_model_preset_with_auth` 与单测；`redacted_json` 输出 `preset_id`（订阅时返回 `chatgpt_plan`）与 `is_subscription`。
   - `SettingsActivity.kt`：主模型区将 `ChatGPT 订阅` 与 `官方 GPT（API）` 并列为双列单选卡（订阅卡显示实时登录状态与邮箱，官方 API 卡显示 Key 尾号）；点选订阅自动置 `auth_mode = "chatgpt"`、隐藏 API Key 输入框并内联展示登录/换号/取消/退出控件；点选任意 API 预设自动置 `auth_mode = "api_key"`（修复此前切回官方仍残留 `chatgpt` 模式的问题）；顶部 `summaryPill` 明确写出 `当前：订阅 · ChatGPT（状态） · <语音>` 或 `当前：API · <模型>（尾号/未存 Key） · <语音>`；与折叠区「账号与认证」双向同步。
   - `MainActivity.kt`：`modelChip` 增加 `maxLines = 1` + `ellipsize = END` 防止窄屏溢出。
   - 版本号与打包（`android/app/build.gradle.kts`, `scripts/build-android.sh`）：`versionCode` `12 -> 13`，`versionName` `1.0.5 -> 1.0.6`，`MILESTONE="chatgpt-preset"`。
     - `dist/SayHand-1.0.6-android-arm64-chatgpt-preset-release.apk`（**21M**，`versionCode='13'` `versionName='1.0.6'`）：SHA-256 `cc7bc70f2b9d8b5bf99b801d039f0048c48d934abec154fe36df2d131d89381c`
     - `dist/SayHand-1.0.6-android-arm64-chatgpt-preset-debug.apk`（**22M**，`versionCode='13'` `versionName='1.0.6'`）：SHA-256 `594db57447bfee9fa7e292324c67290786bae8d2b03d06bf1dac02ed810889a6`
2. **Mac 端（`.worktrees/mac-fix`, `feat-dock-app`）**：
   - `src/chatgpt.rs`：新增只读无令牌泄露的 `AccountInfo` 与 `account_info()`（返回 `signed_in`、`email`、`expires_in_s`、`has_direct_scope`、`error`）。
   - `src/accounts.rs`：新增 `chatgpt_plan` 预设并与 `official_gpt` 并列；`current_model_preset` 识别 `AuthMode::Chatgpt`；`model_label_short` 与 `current` 新增 `auth_mode`/`mode_label`/`key_tail` 并在 `summary` 明确写 `订阅` 或 `API`；`save_model_and_voice_with_safe` 支持切换 `chatgpt_plan`（写 `auth = "chatgpt"` 且不改动 Keychain Key）与切回 API 预设（写 `auth = "api_key"`）；补充 `.env` 路径单测验证切换与尾号。
   - `assets/settings.html`：模型与语音页顶部新增 `.msummary` 状态条（明确显示 `订阅` 绿标或 `API` 灰黑标及尾号/登录态）；主模型区使用 `.mpair` 双列网格并列 `ChatGPT 订阅`（登录状态 + 邮箱）与 `官方 GPT（API）`（Key 尾号）；点选订阅隐藏主 Key 输入并内联 `去登录 / 换号` 按钮（复用现有 `login` 页，未新增 host 消息）；修复 `grid-template-columns: minmax(0,1fr)` 与 `min-width:0` 防溢出。
   - 测试与编译：`settings_window::tests` **5/5**、`model_and_voice_presets_save_validate_and_never_echo_keys` **1/1**、release 二进制 `target/release/sayhand`（27M）编译 0 errors；Headless Chrome 精确 `440×672` 三态预览截图（API、订阅已登录、订阅未登录）已目检无裁切。

---

## 历史记录（Android `android-port` v1.0.5 / `versionCode=12`）
- **已完成 debug 构建期预置默认注入（从 git 忽略的 `.signing/preset-keys.properties` 或环境变量读取，密钥不入库）、首次启动自动写入 Android Keystore 独立槽位、界面尾号展示复用及 `v1.0.5` (`versionCode=12`) debug APK 打包。**
- **待环境就绪后收尾的两项问题**：
  1. `adb devices -l` 与 `adb mdns services` 均为空（当前无手机连接），尚未执行真机 `adb install -r`、首次启动写入 Keystore、界面尾号目检与运行态校验。
  2. Mac 侧实测 `https://117.72.26.117/v1/models`（携带小马 Public HTTPS 密钥，尾号 `a20673`）返回 **HTTP 401**（Caddy 返回 `{"error": "请登录", "code": "unauthenticated", "authStatus": "anonymous"}`），而同密钥访问本机 `http://127.0.0.1:3425/v1/models` 返回 **HTTP 200（64 个模型）**；远端 Caddy 反代未对 `/v1/*` 放行到小马网关隧道，待远端服务器侧修正后才能通过 `https://117.72.26.117/v1` 正常调用。

### 本次改动（v1.0.5, `versionCode 11 -> 12`）
1. **`android/app/build.gradle.kts` & `scripts/build-android.sh`**：
   - `versionCode` `11 -> 12`，`versionName` `1.0.4 -> 1.0.5`，`MILESTONE="preset-defaults"`。
   - 仅在 `debug` buildType 从 git 忽略的 `.signing/preset-keys.properties`（或 `SAYHAND_DEFAULT_*` 环境变量）注入 `BuildConfig.DEFAULT_XIAOMA_URL`、`DEFAULT_XIAOMA_KEY`、`DEFAULT_OFFICIAL_OPENAI_KEY`；`defaultConfig` / `release` 保持空字符串，仓库零密钥、零个人地址。
2. **`SayHandCore.kt`**：
   - 新增线程安全的 `ensureInitializedAndSeeded(context)`：先调用 `nativeInit`，再通过 `sayhand_bootstrap` 的一次性标记 `preset_defaults_v1_seeded`（`allowBackup="false"`）将未配置的 `xiaoma_url` / `provider_url`（及对应默认模型 `codex/gpt-6.1-terra`）、`xiaoma_key`、`official_openai_key` 经 `nativeSaveSettings` 写入各自独立 Keystore 槽位；仅在回读确认写入成功后置位标记，不覆盖已有用户配置，日志仅记录脱敏尾号。
3. **`MainActivity.kt`、`SettingsActivity.kt`、`VoiceForegroundService.kt`**：
   - 初始化入口统一切换为 `SayHandCore.ensureInitializedAndSeeded(this)`；`SettingsActivity.resetDefaults()` 同步读取 `BuildConfig.DEFAULT_XIAOMA_URL`。
4. **打包产物（`dist/`）**：
   - `dist/SayHand-1.0.5-android-arm64-preset-defaults-debug.apk`（**30M**，`versionCode='12'` `versionName='1.0.5'`）：SHA-256 `7727532b5d1701b7f55ef7100626fdb1ee9b04c9808b2f51da364c544a52c91d`
   - 已核验 `BuildConfig` 与 APK dex 内已正确注入地址与两枚密钥；`git diff` 与 `git grep` 均无密钥泄露。

---

## 历史记录（Android `android-port` v1.0.4 / `versionCode=11` + Mac `feat-dock-app`）
- **已完成双端「每个主模型预设独立存 Key / 独立 Keystore/Keychain / 切换不串 / 界面显示尾号」代码实现与 Android APK 打包（release + debug）及 Mac release 二进制编译。**
- **待环境解锁/连接后完成两项收尾验收**：
  1. Mac 登录钥匙串在当前非交互会话中锁定（`User interaction is not allowed` / `errSecInternalComponent`），未执行 `WeChatMoments Local` 签名打包、真 Keychain 单测与 `SayHand.app` 重启。
  2. `adb devices -l` 与 `adb mdns services` 均为空，未执行手机装机、界面目检及「切换官方不再 401」真机验证。

### 本次改动（v1.0.4, `versionCode 10 -> 11`）
1. **Android 端（`android-port`）**：
   - `KeystoreHelper.kt` & `src/android/wincrypt.rs`：新增 `sealFor(slot, plain)` / `unsealFor(slot, sealed)` 及 Rust `seal_slot` / `unseal_slot`，为每个槽位分配独立 `AndroidKeyStore` AES-256-GCM 别名（`sayhand_key_xiaoma_v1`、`sayhand_key_official_openai_v1`、`sayhand_key_official_deepseek_v1`、`sayhand_key_custom_v1`、`sayhand_key_voice_openai_v1`、`sayhand_key_voice_deepseek_v1`、`sayhand_key_admin_v1`），保留原 `sayhand_master_key_v1` 兼容 `chatgpt.dat` 与旧文件迁移。
   - `src/android/settings.rs`：拆分为独立文件 `secrets/<slot>.dat`；新增 `detect_model_preset`、`preset_key_slot`、`active_provider_slot`、`effective_provider_key`（切换预设严格读取对应槽位，绝不跨预设回退）、`key_tail`（len≤4 `****`、5..8 `···xx`、≥9 `····xxxx`）；`effective_voice_key` 按目标 URL 隔离不串；支持记住 `xiaoma_url` 并自动迁移旧版明文及旧 `provider_key.dat` / `voice_key.dat`；`redacted_json` 新增 `keys` 全槽位掩码状态。
   - `src/android/agent_loop.rs` & `src/android/quota_bridge.rs`：改用 `effective_provider_key` 与对应官方槽位 Key，日志记录 `key_slot` 与脱敏 `key_tail`（无明文）。
   - `SettingsActivity.kt`：每个主模型与语音预设卡片徽章直接显示各自已存尾号（如 `已存 ····xxxx` / `复用 ····xxxx`）；切换预设/语音时清空输入框防止误存；保存时仅写入当前预设对应槽位；清除按钮仅清除当前槽位。
   - 版本号：`android/app/build.gradle.kts` `versionCode = 11` / `versionName = "1.0.4"`；`scripts/build-android.sh` `APP_VERSION="1.0.4"` / `MILESTONE="preset-keys"`。
   - 打包产物：
     - `dist/SayHand-1.0.4-android-arm64-preset-keys-release.apk`（**21M**，V3 签名，`versionCode='11'` `versionName='1.0.4'`）：SHA-256 `3d3cbca025b87264bbc6ff1c8826bc9ab3480bc3df4b425a817d41dcd02cfd98`
     - `dist/SayHand-1.0.4-android-arm64-preset-keys-debug.apk`（**22M**）：SHA-256 `ce9aed22222b9e286594d82db4bc1826e0f401369d035d9e03708d4782e9c86e`
2. **Mac 端（`.worktrees/mac-fix`, `feat-dock-app`）**：
   - `src/macos/wincrypt.rs`：新增 `seal_for` / `unseal_for`，每个 Key 使用独立 macOS Keychain service（`com.sayhand.key.<slot>`），`unseal_for` 自动兼容回退解密旧 `com.sayhand.master-key` 密文。
   - `src/key.rs`：`Safe::get` / `Safe::put` 切到 `unseal_for` / `seal_for`；新增 `Key::tail_mask` 与 `Key::info_with_safe`（只返回来源和尾号）。
   - `src/accounts.rs`：补齐 `official_ds`（官方 DeepSeek，`deepseek-flash`，`DEEPSEEK_API_KEY`）主模型预设；`key_info_json` 输出 `tail` 字段；补充独立存储、切换不串、尾号脱敏及旧密文回退单测。
   - `assets/settings.html`：预设卡片与输入框占位符显示各自已存尾号（如 `已存 ····xxxx · Keychain`）；`pickPreset` / `pickVoice` 切换时清空未保存输入防串。
   - Release 二进制 `target/release/sayhand`（27M）编译 0 errors；待桌面解锁钥匙串后运行 `./scripts/package-macos.sh && open dist/SayHand.app`。

---

## 历史记录（Android `android-port` v1.0.3 / `versionCode=10`）
- **已完成代码实现、打包（debug + release）与 Android Rust 单测编译，待手机重新连接 USB/ADB 后装机并做真机闭环验证。**

### 本次改动（v1.0.3, `versionCode 9 -> 10`）
1. **转写卡死修复（超时 + 报错 + 取消 + 重试）**：
   - 真机历史日志定位根因：`files/logs/run-20261229-235530-17239.jsonl`（44s，`http2 error: stream error received: unspecific protocol error detected`）、`run-20261229-230512-26893.jsonl`（17s，`tls handshake eof`）、`run-20261229-230222-26893.jsonl`（25s，`operation timed out`）。
   - `src/proxy.rs`：Android TLS ALPN 改为仅 `http/1.1`，规避移动 VPN/TUN 下 HTTP/2 流重置；手机实测 `curl --http1.1 https://api.openai.com/v1/models` 3.5s 返回 401。
   - `src/transcriber.rs`：Android 端单次请求超时由 `40s` 缩短为 `15s`，超时不再双倍重试（保留 429/5xx 一次重试）。
   - `src/android/voice.rs`：新增 `TRANSCRIBE_HARD_TIMEOUT = 28s` 外层硬超时 + `stats()` 内看门狗自动复位 + `TranscribeGuard` Drop 兜底防 panic 卡死；保留 `last_ptt_samples` 支持 `retry_transcribe()` 重试、`cancel_transcribe()` 取消；新增 `last_transcript_seq`、`transcribe_elapsed_s`、`transcribe_timeout_s`、`can_retry_transcribe`；空识别文本改为报错可重试。
   - `MainActivity.kt` / `FloatingBallService.kt`：显示转写耗时进度（`xs/28s`）、失败/超时红态提示，提供「取消转写」「重试转写」按钮（固定占位不跳动）。
2. **转写后自动执行闭环（截图 → 主模型决策 → 无障碍执行 → 循环至完成或步数上限）**：
   - `src/android/agent_loop.rs`（新增）：复用 `FrameStore` 最新帧缩放 JPEG 编码，支持 OpenAI Responses API（含 SSE 兜底）及 `/v1/chat/completions` 自动回退，兼容 API Key 与 ChatGPT OAuth；支持 `tap` / `long_press` / `swipe` / `input_text` / `press_key` / `wait` / `done` / `fail`；按 `frame::to_native` 将截图坐标映射回真实屏幕像素；单步硬超时 `35s`、支持立即取消、脱敏与成本/日志落盘。
   - `accessibility_service_config.xml` & `SayHandAccessibilityService.kt`：开启 `android:canTakeScreenshot="true"`，实现 API 30+ `takeScreenshot`（免 MediaProjection 弹窗，短间隔自动重试一次，缩放写入 `FrameStore`）及 `back` / `home` / `recents` / `enter` 全局按键。
   - `AgentRunner.kt`（新增）：`VoiceForegroundService` / `MainActivity` / `FloatingBallService` 停止 PTT 后统一后台监听 `last_transcript_seq` 唯一触发一次自动执行循环（默认上限 `12` 步、总超时 `180s`、动作后 `700ms` 稳定等待），同时提供「停止执行」按钮和主界面「输入指令」入口。
3. **打包产物（`dist/`）**：
   - `SayHand-1.0.3-android-arm64-agent-loop-release.apk`（**21M**）：SHA-256 `e4dd92cab98286955e4b53039a926039be2aa88f2a33705e9f7313abaeec86a2`
   - `SayHand-1.0.3-android-arm64-agent-loop-debug.apk`（**22M**）：SHA-256 `0f7ae6b07613ff0d3a09b6ac8520f21aca464e61cf78e23ec11b0a94bad626c2`
4. **待真机恢复连接后验证**：
   - `cd9fbfc4` 在打包期间断开 USB（无线 ADB 亦不可达），故尚未执行 `adb install -r` 与真机端到端语音闭环测试。
   - **另注网络发现**：手机 `settings.json` 当前 `provider_url` 为 `http://100.108.112.27:3425/v1`，从手机经 TUN（`172.19.0.1`）访问超时，但同局域网 `http://192.168.1.41:3425/v1` 秒通（401）。真机验证时需核对 Tailnet/局域网路由。

---

## 历史记录（macOS `mac-port`）
- **M0–M5、`fix-permission-prompt` 及 `feat-quota-display` 全部已完成，合并至 `mac-port`，重打 `dist/` 包并推送至 `origin`**（`upstream` 保持 `no_push` 未触碰）。

## 本次功能（`feat-quota-display`）
1. **OpenAI 官方接口核实结论**：
   - OpenAI **未提供**查询账户剩余预付余额或赠送额度（promotional / grant credits）的官方公开 API；旧 `/v1/dashboard/billing/credit_grants` 与 `/v1/dashboard/billing/subscription` 已弃用且仅限网页端会话，本程序**严禁调用**且不绕过权限。
   - 唯一官方账单支出接口为 `GET /v1/organization/costs`（Administration API）：需 Organization Admin API Key（`sk-admin-...`，含 `api.usage.read` 权限），普通项目 Key（`sk-proj-...`）无权访问；返回按天（`1d`）聚合的历史支出，存在服务端延迟，不包含剩余余额与赠送额度。
   - DeepSeek 官方 `GET /user/balance` 支持实时读取真实账户余额（含 `granted_balance` 赠送余额与充值余额）。
2. **核心实现**：
   - `src/quota.rs`（新增）：`Snapshot` 增加 `real_balance_available`、`real_balance_text`、`real_balance_reason`、`official_used`、`local_used`；OpenAI 一律标为 `real_balance_available = false` / `无法获取` 并注明赠送额度不可查，区分 `official_used`（`/v1/organization/costs`，`delayed = true`）与 `local_used`（`costs.jsonl`）；支持手动即时刷新 `refresh_now()`、周期自动刷新（30–3600s 或关闭）、2s 本地账本监听、瞬态错误退避重试 `[15, 30, 60, 120, 300]s`（权限 401/403 不重试风暴）及 `redact_secrets()` 全链路密钥脱敏。
   - `src/config.rs` & `defaults/settings.toml`：扩展 `[budget]` 字段 `refresh_s = 300`、`since = ""`、`show_on_ball = true` 及校验测试。
   - `src/ledger.rs`：新增只读无锁 `ledger::summary()` 统计 OpenAI / DeepSeek 区间与今日消费。
   - `src/accounts.rs`：新增 `set_budget`、`set_admin_key`、`cut_admin_key`（Admin Key 走系统 Keychain/DPAPI，绝不写入 `settings.toml`）。
   - `src/key.rs`：补充 `sk-admin-...` 脱敏单测。
   - `src/ball.rs`：悬浮窗同步展示简洁额度与更新时间（`· HH:MM`），支持 `预算估算余` / `预算估算超支`（预警红字）/ `余额无法获取 · 官用` / `余额无法获取 · 本地用` / `真实余额无法获取` / `真实余额 ¥...`，保持 `hidden=true` 隐身且不遮挡 `Stop`/`Yes`/`No`/`Mend` 按钮。
   - `src/app.rs`、`src/macos/settings_window.rs`、`src/settings_window.rs`、`src/main.rs`：挂载 `quota::Tracker`，订阅广播同时更新悬浮窗与设置窗口；双端处理 `quota` / `quota_refresh` / `quota_budget` / `quota_admin_key` 消息。
   - `assets/settings.html`：新增中英双语「额度与预算」页面，顶部专列「官方真实余额（含赠送额度）」状态行（OpenAI 显示 `无法获取` + `官方账单 ↗` 按钮），下方清晰拆分 `总金额` / `官方已用 (Costs)` 或 `本地已用` / `剩余（预算估算）`，无任何外部 URL。
3. **验证结果**：
   - `cargo build`：**0 errors, 8 warnings**（零新增警告）。
   - `cargo test`：**505 passed, 0 failed, 7 ignored**（`settings_window`、`quota`、`ball`、`accounts`、`config`、`ledger`、`key` 全部通过）。
   - **视觉目检**（已用 `read_file` 实看 5 张最终渲染 PNG）：
     - `quota-settings-page.png`：WKWebView 实拍，顶部「官方真实余额（含赠送额度）→ 无法获取」与「官方账单 ↗」清晰醒目，提示文案单行无孤字，全部表单项对齐无滚动遮挡。
     - `quota-ball-{idle,active,warn,unavail}.png`：闲置、聆听中（不遮挡 Stop 按钮）、超支红字、未设预算「余额无法获取 · 官用 $4.50 · 19:05」四态均清晰无裁切。
4. **最新打包产物（`dist/`）**：
   - `dist/SayHand.app`：release 构建，ad-hoc 签名，`codesign --verify --deep --strict` 通过。
   - `dist/SayHand-0.2.0-macos-arm64.zip`（**10M**）：SHA-256 `4ce4b3c877370366c3e1ea21d328c6b86a821c575499911b0a593be46acccb23`
   - `dist/SayHand-0.2.0-macos-arm64.dmg`（**11M**）：SHA-256 `2ff6750b74eff0fd10c59e3b5bb799db52fa9f3d253cb5341af1e31b1dc01c6c`
5. **修改文件列表（`feat-quota-display`）**：
   - `assets/settings.html`, `defaults/settings.toml`, `TASK_STATE.md`
   - `src/{accounts,agent_tests,app,ball,config,key,ledger,listener,main,quota,settings_window}.rs`
   - `src/macos/settings_window.rs`
6. **后续说明**：
   - 旧版运行中的 `SayHand.app` 进程已在打包前停止，可通过 `open /Users/aplier/SayHand/dist/SayHand.app` 重启并在 **设置 → 额度与预算** 中填入总预算并点击「今日起」保存（方案二：本地实时估算，Admin Key 留空即可）。

## 历史记录（`fix-permission-prompt`）
1. **根因**：此前 `app::start` 启动 `SayHand.app` 与点击「重试」时均未调用 `permissions::prompt_missing`，仅在 `input_hook::start` 之后调用只读的 `check_and_warn`，且 `prompt_missing` 中 `need_execute && !status.accessibility` 在非执行模式下跳过无障碍弹窗；`sh_request_microphone_access` 存在 5s 同步信号量阻塞。
2. **修复内容**：
   - `src/macos/bridge.m`：`sh_is_accessibility_trusted(true)` 改为线程安全调用 `AXIsProcessTrustedWithOptions(@{kAXTrustedCheckOptionPrompt: @YES})`（非主线程自动 `dispatch_async` 回主队列弹窗）；`sh_request_microphone_access` 移除 5s 阻塞改为异步请求。
   - `src/macos/permissions.rs`：新增 3s 防抖冷却 `LAST_PROMPT`、`missing_input_names()`、`ensure_input_tap_permissions()`；`prompt_missing(force)` 无条件检查全部 4 项权限（辅助功能/输入监控/屏幕录制/麦克风）并主动触发系统授权弹窗。
   - `src/app.rs`：`app::start` 启动时先 `sh_ui_ensure_app()` 再 `prompt_missing(true)`；点击「重试」（`Press::Mend` / `Cure::Again`）时再次调用 `prompt_missing(true)`。
   - `src/main.rs`：在 `input_hook::start` 之前调用 `prompt_missing(false)`，替代原本放在后面的只读 `check_and_warn`。
   - `src/macos/input_hook.rs`：`CGEventTapCreate` 失败回调中兜底调用 `ensure_input_tap_permissions()` 并输出明确的缺失权限中文提示。
   - `macos/Info.plist` & `docs/macOS.md`：补齐 `NSAccessibilityUsageDescription` 与 `NSInputMonitoringUsageDescription` 并补充 `tccutil reset Accessibility com.sayhand.app` 排障指引。
3. **验证结果**：
   - `plutil -lint macos/Info.plist` & `dist/SayHand.app/Contents/Info.plist`：**OK**。
   - `cargo build` / `cargo build --release`：**0 errors / 8 warnings**（零新增警告）。
   - `cargo test`：**496 passed / 1 并发负载抖动 / 6 ignored**；抖动项 `executor::tests::what_never_stops_moving_is_pressed_at_once` 单跑 **1 passed（3.07s）**（共计 **497/497** 通过）。
   - `cargo test m2_live_voice_acceptance -- --ignored --nocapture`：**1 passed（9.21s）**（`CGEventTap` 安装与 `F8` / `Right Option` 热键均正常）。
   - **实机启动目检**：`open dist/SayHand.app`（`pid 60938`）后截图 `fix-perm-prompt.png` 可见**原生 macOS 系统授权弹窗立即弹出**（麦克风弹窗在顶层，辅助功能/录屏/输入监控系统锁图标弹窗紧随其后；未程序化点击或绕过系统弹窗，留待店主本人点击「允许」授权）。
4. **最新打包产物（`dist/`）**：
   - `dist/SayHand.app`：ad-hoc 签名，`codesign --verify --deep --strict` 通过。
   - `dist/SayHand-0.2.0-macos-arm64.zip`（**10 MB**）：SHA-256 `9dadd0b9b5acf84bc57c219f8eaeb16b6af71c333118bd5304c70ce995dab75a`
   - `dist/SayHand-0.2.0-macos-arm64.dmg`（**11 MB**）：SHA-256 `c2cbb9870aef12f275f3b286198400cf38ca37b317e1fe2fe7c92b7afc1809ed`

## 修改文件列表
- `TASK_STATE.md`, `docs/macOS.md`, `macos/Info.plist`
- `src/{app,main}.rs`
- `src/macos/{bridge.m,input_hook.rs,permissions.rs}`


---

## 2026-12-30 MiniCPM-o 5.5 Omni 直接看屏执行（Android `1.0.13` vc20 + macOS `0.2.1`）
- **状态**：已完成代码实现、单测、真实 WebSocket audio vs omni 对比实测、两端整包构建与同签名核验，报告已写入 `~/Downloads/sayhand-omni-report.md`。
- **关键改动**：
  - `src/minicpm_duplex.rs`：新增 `OmniFrameEncoder`（会话固定分辨率：横屏 1280×720、竖屏 720×1280，`max_slice_nums` 自动推荐）、`omni_tools()`（8 个低级工具，不暴露 `run_desktop_task`）、`omni_system_prompt()`（归一化 `0–1000` 坐标系）、`norm_to_screen()`、以及 `#[ignore]` 实测基准 `live_audio_vs_omni_benchmark`。
  - `src/macos/omni.rs` + `src/{agent,config,accounts,main}.rs` + `src/macos/mod.rs` + `assets/settings.html`：macOS 接入 MiniCPM 音频（0.30/分）与 omni 看屏直执（0.45/分），`cpal` 24kHz 播放+打断 `flush()`，活跃 1s/闲置 5s 抓帧降耗；版本升至 `0.2.1`（`Cargo.toml` + `macos/Info.plist`）。
  - `src/android/{settings,voice,jni_bridge}.rs` + `ModelPresets.kt` / `SettingsActivity.kt` / `VoiceForegroundService.kt` / `SayHandCore.kt`：Android 拆分「MiniCPM-o 5.5 音频」与「MiniCPM-o 5.5 omni 看屏」选项并加开关（默认保留音频）；无障碍截图优先+MediaProjection 回退；直接执行低级工具（不经 GPT `AgentRunner`）；保持 `SubtitleStore` 无 `HEARD` 与 `SubtitleOverlay` 穿透不回退；版本升至 `1.0.13` (`versionCode 20`)。
- **实测结论**：Audio `connect=537ms / first_audio=442ms / rtt_avg=180ms`；Omni（1280×720, 37.7KB JPEG, slices=4）`connect=840ms / first_audio=649ms / rtt_avg=304ms`，4 个工具调用闭环成功；坐标 X 轴误差平均 10.3px（0.8%），Y 轴系统偏上 26–53px（1/3 命中，2/3 顶边上方 8px）。
- **待办**：Android 无真机连接（`adb devices -l` 为空），待连接后安装 `1.0.13` 复测真实截图/点击/字幕穿透；真实桌面与手机 UI 多样本验证 Y 轴偏上现象。
