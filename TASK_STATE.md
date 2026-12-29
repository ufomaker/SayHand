# TASK_STATE

## 当前状态
- **M0–M5 全部里程碑已完成**；已完成实机修复分支 **`fix-permission-prompt`**（启动/重试主动弹出 macOS 辅助功能及全部 TCC 系统授权弹窗，补齐 `Info.plist` 说明并重打 `dist/` 包），待合并 `mac-port` 并推送 `origin`。

## 本次修复（`fix-permission-prompt`）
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
