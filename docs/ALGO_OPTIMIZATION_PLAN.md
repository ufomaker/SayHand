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
- [ ] **2A. 块滞后 KV 缓存压缩（替代硬重置）**：攒至 `8` 张内联图时一次性裁至 `4` 张并保留紧凑步骤摘要，避免每步滑窗或 `keep_tokens` 硬重置打穿 DeepSeek / OpenAI 服务端 KV 前缀缓存。
- [ ] **2B. 瞬态观察文本入库前剥离**：写入长期历史前剥离临时 OCR/弹窗提示文本，保持前缀干净稳定。
- [ ] **2C. 5 重熔断微批护栏 + `[NOT_EXECUTED]` 精确回执**：限制安全白名单微批（最多 4 步、仅第 1 步允许 click，禁删/禁密码框），子步熔断后向模型精确回传未执行尾步列表，消除「以为已提交」幻觉。

### Phase 3 — 实时时序 & 零 AX 自绘增强
- [ ] **3A. 本地零 RTT 声学起音时间轴**：对接 `FrameStore::Replay`（`film`），仅在动态变化画面上附带开口前后 `[-2, -1, ★0, +1, +2]` 最多 5 帧去重关键帧，静态画面 0 开销。
- [ ] **3B. 零 AX 自绘输入框视觉光标门控**：针对拿不到无障碍控件的自绘聊天框，局部检测光标出现/闪烁后再放行输入，并严格拆分草稿输入与点击发送。

### Phase 4 — 双端同步 & 量化基准验收
- [ ] **4A. 共享核心同步合入 `mac-port`**：将 `src/progress.rs`、`src/executor.rs`、`src/agent.rs` 及 Phase 2 改动同步回 `mac-port`，跑全量 `cargo test`。
- [ ] **4B. 指标对比验收**：统一对比改前/改后 `首步耗时 / 点击偏移率 / 连续空转步数 / KV 缓存命中率 / 单任务总 Token`。
