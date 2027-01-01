# SayHand `mac-v0.4.0` 升级进度

- **分支**: `mac-v0.4.0`（基于 `upstream/main` @ `58f6a0d`）
- **已完成阶段**:
  - **Stage 1（完成）**: v0.4.0 macOS 移植编译通过（`cargo check --bin sayhand` 0 error），核心平台层（`displays`, `start_menu`, `input`, `input_hook`, `console_input`, `trouble`, `keys`, `audio`, `executor`, `overlay`, `ball`, `app`, `main`, `config`, `prompts`, `log`, `ledger`, `carry`, `hearing`, `consent`, `agent`, `key`, `macos/type_box`, `macos/tray`, `macos/settings_window` + 双窗口 `Which::Advanced`, `macos/annotate_window`, `macos/m3_accept`, `macos/acceptance`）全部适配完成。
  - **单元测试**: 756/757 全量通过 + 2 项定点修复（`a_question_brings_only_what_is_new`, `snow_on_the_wallpaper_is_ignored_but_a_window_is_not`）2/2 通过，`carry::up_to_0_3_0...` 单跑 1/1 通过。
  - **Apple Vision OCR 实测发现**: `src/macos/bridge.m` 已编译 `sh_vision_ocr_bgra`，但在本机 macOS 26.5 / Apple M5 上实测 `VNRecognizeTextRequest` 首次耗时 4.3s~18s，二次调用触发 `CRImageReaderError.e5rtError 13`（即便显式指定 GPU/CPU ComputeDevice）。因此 `src/reader.rs` 中默认关闭（通过 `SAYHAND_MACOS_VISION_OCR=1` 可显式启用），避免卡顿 `by_words::PATIENCE`（250ms）。
- **下一步待办**:
  - **Stage 2**: macOS 原生提示词（`cmd` 快捷键、优先 `open_app`、克制连击批处理）+ `/Applications` 应用列表注入 + 核对 `right_click`/`open_app`。
  - **Stage 3**: Token / 费用 / 订阅用量统计面板（`ledger::summarize_usage`, `quota::Snapshot.usage`, `settings_window.rs`, `assets/settings.html` 的 `DeepSeek 余额` 行 + `用量与费用` 入口 + `usage` 子页 + `ball.rs` 紧凑额度显示）。
  - **Stage 4**: 全量 `cargo test --bin sayhand`、删除 `TASK_STATE.md`、合并回 `mac-port` 并推送到 `origin`（严禁推送 `upstream`）、`WeChatMoments Local` 签名打包安装至 `/Applications/SayHand.app` 并启动验证 `"version":"0.4.0"`。
