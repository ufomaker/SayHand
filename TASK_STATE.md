# SayHand `mac-v0.4.0` 升级进度

- **分支**: `mac-v0.4.0`（基于 `upstream/main` @ `58f6a0d`）
- **已完成阶段**:
  - **Stage 1（完成，`a1e2e30`）**: v0.4.0 macOS 移植编译通过，核心平台层适配完成；Apple Vision OCR 保持 opt-in（`SAYHAND_MACOS_VISION_OCR=1`）。
  - **Stage 2（完成，`73ceaeb`）**: macOS 原生提示词、`installed_apps_summary` 应用列表注入、`right_click`/`open_app` 核对完成（758 passed / 0 failed）。
  - **Stage 3（完成）**: Token / 费用 / 订阅用量统计面板（`ledger::summarize_usage`, `quota::Snapshot.usage`, `assets/settings.html` 的 `DeepSeek 余额` 行 + `用量与费用` 入口 + `usage` 子页、`ball.rs` 闲置紧凑额度显示），修复 `executor.rs` 测试竞态 `nap(15)->nap(5)`。
- **下一步待办**:
  - **Stage 4**: 全量 `cargo test --bin sayhand` 确认 0 fail、移除 `TASK_STATE.md`、合并回 `mac-port`、推送 `origin`（严禁 `upstream`）、`WeChatMoments Local` 签名打包并安装启动验证 `"version":"0.4.0"`。
