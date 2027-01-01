# SayHand `mac-v0.4.0` 升级进度

- **分支**: `mac-v0.4.0`（基于 `upstream/main` @ `58f6a0d`）
- **已完成阶段**:
  - **Stage 1（完成）**: v0.4.0 macOS 移植编译通过，核心平台层全部适配完成；`src/macos/bridge.m` 已编译 `sh_vision_ocr_bgra`（macOS 26.5 / M5 实测首次耗时 4.3–18s 且二次调用触发 `e5rtError 13`，`src/reader.rs` 中默认关闭、通过 `SAYHAND_MACOS_VISION_OCR=1` 可显式启用）。
  - **Stage 2（完成）**: `src/macos/start_menu.rs` 新增 `installed_apps_summary(limit)`（中文显示名优先，异名附英文）；`src/prompts.rs` 新增运行时 macOS 原生提示词（`cmd` 快捷键、优先 `open_app`、克制连击批处理、注入本机已装应用）；核对 `src/macos/input.rs` 与 `bridge.m` 中 `right_click`（`kCGEventRightMouseDown/Up` + `kCGMouseButtonRight`）与 `open_app`（`open -a` + `sh_is_app_frontmost` 等待）。**全量 `cargo test --bin sayhand --quiet`：758 passed, 0 failed, 9 ignored。**
- **下一步待办**:
  - **Stage 3**: Token / 费用 / 订阅用量统计面板（`ledger::summarize_usage`, `quota::Snapshot.usage`, `settings_window.rs`, `assets/settings.html` 的 `DeepSeek 余额` 行 + `用量与费用` 入口 + `usage` 子页 + `ball.rs` 紧凑额度显示）。
  - **Stage 4**: 全量 `cargo test --bin sayhand`、删除 `TASK_STATE.md`、合并回 `mac-port` 并推送到 `origin`（严禁推送 `upstream`）、`WeChatMoments Local` 签名打包安装至 `/Applications/SayHand.app` 并启动验证 `"version":"0.4.0"`。
