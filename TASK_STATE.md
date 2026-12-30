# TASK_STATE

## 当前状态（macOS `mac-port` `v0.3.0` 与原版 Windows `upstream/main` `b4b66d0` 1:1 对齐完成，已签名装机，未推送）
- **合并上游 `upstream/main`（`b4b66d0`，含 v0.3.0 全部 32 个提交）**：
  - `assets/settings.html`、`defaults/SETTINGS.md`、`defaults/设置说明.md`、`src/accounts.rs`、`src/settings_window.rs` **1:1 采用原版 Windows**（多服务 `services.rs`、独立操作/听写模型、模型探测 `probe`/`offers`、精确点击 `precise_click`、长自定义指令、ChatGPT 换号与错误提示、任务完成后按 `rest_s` 收回指针、`Qwen Token Plan` 听写）；
  - 保留 macOS 原生平台桥接（`src/macos/*`），并补齐全部 v0.3.0 新接口：`capture::News` + `capture.news()`、`displays::Front`（含 `ours` 检测）/ `taskbar` / `window_closed`、`input::real_buttons_held`、`type_box::focus`、`input_hook` 新 `GuardEv::Takeover` 签名，以及 `src/macos/settings_window.rs` 全量 1:1 对齐（`refresh`、`drawn`、`cancel`、`test`、`models`、`use`、`pick`、`rename`、`drop`、`privacy`、`services`、`more`、`offered`、`called_anew`、`tried`、`why_not`）；
  - 清理旧 `feat-live-split` 残留（`Provider.live_url` / `live_key_env`）与遗留测试；`src/quota.rs` 暂留兼容编译但不在原版 `assets/settings.html` 暴露，保持 1:1 原版界面。
- **验证与打包**：
  - 宿主机全量单测：**`680 passed; 0 failed; 7 ignored`**（首轮并行 677 过 3 败；`both_halves_go_along_if_wanted` 单独复跑 2.83s 通过；修复 `config.rs` 与 `macos/settings_window.rs` 2 处测试断言后 2/2 通过）；
  - `macos/Info.plist` 升至 **`0.3.0`**，使用 **`WeChatMoments Local`**（`21AB8D740F1D17617EBE616A4D95EFAF720B09B1`）固定证书签名打包（不再掉 TCC 权限）；
  - 已安装至 `~/Applications/SayHand.app`（`CFBundleShortVersionString = 0.3.0`，`codesign --verify --deep --strict` 通过）；
  - 产物：
    - `dist/SayHand-0.3.0-macos-arm64.zip`（11M，SHA-256 `386c76f5e83f8eff0aafda88b904e0bd5ec3efbe30a97fe74b9a47d069e1188b`）
    - `dist/SayHand-0.3.0-macos-arm64.dmg`（12M，SHA-256 `2e71d62f1d0c8e12421c249b0c0cc318f1cac51f3a7a64ce174ad3679afd66c6`，`hdiutil verify` VALID）
  - `440×672` 精确渲染视觉核验：首页与原版 Windows v0.3.0 1:1 一致，无空白/裁切/溢出。
- **安全清理**：已从合并提交中剔除误暂存的 `.signing/`、`android/` 与 `.DS_Store` 并补充 `.gitignore`，树校验零敏感文件。
- **未推送远端**：`mac-port` 与 `android-port` 均为本地提交，等待用户确认后再推 `origin`。

---

## 历史状态（`mac-port` `v0.2.0`）

## 当前状态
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
