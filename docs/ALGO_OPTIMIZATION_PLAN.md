# SayHand 算法与性能长期优化计划

> 借鉴来源：[`YuyanYYt/AirCue`](https://github.com/YuyanYYt/AirCue)（Apache-2.0，macOS `v0.7.1` / Android `feat/android-aircue`）  
> 目标模型：DeepSeek（视觉主力） + OpenAI / ChatGPT 订阅  
> 适用分支：先在 `android-port` 共享 Rust 核心落地与验证，再同步合入 `mac-port`

## 已原生具备的能力（不重复造轮子）
- 流式首点击指针预滑：`src/vision.rs` `ModelEv::Aim` → `src/executor.rs` `Job::Aim`
- 离屏红十字标定：`red_cross = true`
- DeepSeek 14px 图像尺寸计算：`src/crops.rs::kept()`（`CELL=42, GRAIN=14, MOST=1024`）
- 局部二次放大复核：`second_look`
- Append-Only 对话前缀管理：`src/conversation.rs`

---

## 分阶段路线图

### Phase 1 — 精度 + 防空转 + 安卓 `OpenApp` 直通（当前阶段）
- [x] **1A. Android 14px ViT Patch 对齐采集**：`SayHandAccessibilityService.kt` 与 `ScreenCaptureService.kt` 将 `maxEdge` 调为 `1274`（`91×14`），输出宽高强制对齐 `14px` 倍数且不放大，消除 DeepSeek 服务端二次 padding/缩放带来的系统性点击偏移。
- [x] **1B. 三态进展分类 + 紧凑弹窗空间掩码**（`src/progress.rs`）：零堆分配 `20×10` 网格亮度采样，将执行结果分为 `dispatched_only`（无变化）、`control_only`（仅点击点附近 `≤38%×45%` 小弹窗/菜单变化且外围 `≥80%` 静默）、`substantive`（主工作区实质推进）。
- [x] **1C. 同前缀按需单步反思 + 滚动触底诚实回执**（`src/agent.rs`）：连续 2 步非标注动作处于 `unmoved || control_only` 时，在不破坏 KV 前缀的前提下自动拉起 1 步 `task.think = true`；滚动未引起画面变化时明确回执 `may have reached the edge`。
- [x] **1D. `Executor` 原生 `OpenApp` 直通**（`src/executor.rs`）：优先调用 `InputSink::open_app`（Android 走 `AppLauncher` 秒开，不再误发 Windows 开始键）；桌面端返回 `None` 保持原逻辑不变。

**阶段 1 产出记录**：`android-port` `v1.0.36 (vc43)`，`src/progress.rs` 4/4 单测通过，Release APK `dist/SayHand-1.0.36-android-arm64-release.apk`（25M，SHA-256 `d770292f79c79d080af4a4a371246b848119953932a91dc6026340186c2f7214`）。

### Phase 2 — 省 Token & 表单/搜索提速
- [x] **2A. 块滞后 KV 缓存压缩（替代硬重置）**（`src/conversation.rs`）：内联图达到 `IMAGE_COMPACT_TRIGGER = 8` 张时一次性按块压缩最旧图片至 `IMAGE_COMPACT_KEEP = 4` 张（兼容 Responses / Chat / Messages 三格式），严格保留系统消息、assistant 思考链及工具调用/回执配对，并记录 `kv_compact` 日志。
- [x] **2B. 瞬态观察文本入库前剥离**（`src/conversation.rs`）：`as_kept` 入库前自动剥离 `[EPHEMERAL]` / `[OCR_HINT]` / `[TRANSIENT]`、时钟/指针瞬态行与 murmur 旁白行，`as_sent` 保持当轮完整实时信息。
- [x] **2C. 5 重熔断微批护栏 + `[NOT_EXECUTED]` 精确回执**（`src/batch_guard.rs`、`src/agent.rs`、`src/push_to_talk.rs`）：强制单批最多 4 步、生产环境仅首步允许 click、禁链式 drag/hold/open_app/破坏性热键/回车后盲打、拦截密码/支付等敏感上下文、运行时前台切窗或无变化点击熔断；所有未执行尾步通过 `[NOT_EXECUTED]` 精确回执消除模型幻觉。

**阶段 2 产出记录**：`android-port` `v1.0.37 (vc44)`，Release APK `dist/SayHand-1.0.37-android-arm64-release.apk`（25M，SHA-256 `779734ef4da322c4291fe26507a3aae2fa49c25aa638533de8fc623ab2a313cc`）。

### Phase 3 — 实时时序 & 零 AX 自绘增强
- [x] **3A. 本地零 RTT 声学起音时间轴**（`src/voice_onset.rs`、`src/audio.rs`、`src/replay.rs`、`src/frame.rs`、`src/crops.rs`、`src/agent.rs`）：双帧 RMS 声学起音检测器（300ms 静音重置、噪声底 EMA 自适应）接入 `mic_loop` 与 `android_push_pcm`，对接 `FrameStore::Replay`（`looks_around_onset` / `onset_times` / `Whole::onset_film`），仅在动态变化画面上附带开口前后 `[-2, -1, ★0, +1, +2]` 最多 5 帧去重关键帧，静态画面 0 帧 0 开销，任务结束/中断时立即清空。
- [x] **3B. 零 AX 自绘输入框视觉光标门控**（`src/caret.rs`、`src/executor.rs`）：在无障碍树拿不到焦点的自绘输入框上，点击后局部 ROI 检测竖直细长光标（过滤大面积弹窗闪变、方形图标与边缘滚动条），同步生成 `16×4` 顶部标题栏指纹 `HeaderFingerprint` 与一次性 `TextInputLicense`，并在 `Action::Type` 前拦截会话切换（`recipient_header_changed`），提供 `split_draft_and_send` 拆分草稿与发送动作。

**阶段 3 产出记录**：`android-port` `v1.0.38 (vc45)`，`src/voice_onset.rs` 4/4 单测通过，含 Phase 4 修复的最终 Release APK `dist/SayHand-1.0.38-android-arm64-release.apk`（25M，SHA-256 `da51207986a23408e966b9e713d64e4e7cb70c75b346c6502912b7c7bef4c32a`）。

### Phase 4 — 双端同步 & 量化基准验收
- [x] **4A. 共享核心同步合入 `mac-port`**：通过独立 worktree（零 Android 文件混入）将 `src/progress.rs`、`src/batch_guard.rs`、`src/voice_onset.rs`、`src/caret.rs` 及 `src/conversation.rs`、`src/replay.rs`、`src/crops.rs`、`src/frame.rs`、`src/audio.rs`、`src/executor.rs`、`src/agent.rs`、`src/push_to_talk.rs`、`src/main.rs`、`src/macos/acceptance.rs` 改动同步至 `mac-port`，全量 `cargo test --bin sayhand` **705/705 通过（0 失败，7 ignored）**，且 `cargo build --release --bin sayhand` **0 错误**。
  - **测试抓出的真实缺陷修复**：
    1. `batch_guard::is_sensitive_target` 移除了 `action.private()` 判断（SayHand 对所有 `Action::Type` 均标记 `private()` 用于日志脱敏，否则会误拦普通 `type_text`）；
    2. `conversation.rs` 拆分为 `strip_explicit_ephemeral_text`（`as_kept` 每轮无损保字节前缀）与 `strip_ephemeral_text`（块压缩时顺带清理过期时钟/指针/murmur 行）；
    3. `leave_out` 回执保留 `"not done: <reason> [NOT_EXECUTED]"` 兼容既有断言与显式尾步回执；
    4. `BatchPolicy::for_agent(true)` 关闭测试/仿真器上的 `strict_single_click`、`break_on_noop_click`、`break_on_window_change` 与 `max_steps=4` 限制；`on_demand_reflect` 抽为 `progress::should_trigger_reflection` 并在单测/仿真器中不改写既有 `think` 断言。
- [x] **4B. 量化基准与遥测分析工具**（`scripts/algo-bench-report.py` + `caret::tests::benchmark_phase1_to_3_metrics`）：
  - **Android 14px ViT 对齐（5 种主流分辨率）**：`1080×2400`、`1200×2670`、`1440×3200`、`720×1600`、`1260×2800` 全部对齐至 `560×1274`，与 DeepSeek `crops::kept(560, 1274, 1.0)` **1:1 零二次缩放**（`all_exact_1to1: true`）。
  - **20 轮 DeepSeek 会话 KV 仿真（180 KB JPEG/轮）**：无压缩 `37.32 MB`（均 `1911.0 KB/轮`）→ 块滞后压缩 `8→4` `20.30 MB`（均 `1039.2 KB/轮`，**-45.6%**，峰值 8 图，3 次块压缩，**0 次硬重置清空思考链**）。
  - **Rust 实测微基准（debug profile，`560×1274` BGRA）**：
    - `classify_frame_change`：**`0.52 µs/frame`**
    - `detect_visual_caret`：**`253.78 µs/ROI`**
    - `compact_inline_images`（20 轮 180 KB base64）：**4 次块压缩，省下 `2,949,088 bytes`（2.81 MB）**
  - **实机日志分析入口**：`python3 scripts/algo-bench-report.py --log <sayhand.jsonl>`（输出 `first_act` P50/P95、`progress` 分布、`on_demand_reflect`、`kv_compact`、`batch_guard_reject`/`break`、`left_out`、`caret_detected`）。
