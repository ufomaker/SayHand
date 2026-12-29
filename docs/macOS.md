# SayHand macOS 使用与发布说明

SayHand macOS 版为 **Apple Silicon (`arm64`) / macOS 14.0+** 原生移植版本，集成 ScreenCaptureKit 截图、CoreGraphics/CoreText 屏幕标注、AppKit 悬浮小球与状态胶囊、`NSStatusItem` 菜单栏图标、`WKWebView` 设置窗口、macOS Keychain 静态加密、POSIX `flock` 文件锁、`SCDynamicStoreCopyProxies` 系统代理读取、`NWPathMonitor` 网络连通性检测与 `NSLocale` 系统语言识别。

---

## 1. 运行环境

- **系统要求**：macOS 14.0 (Sonoma) 或更高版本（已在 macOS 27.3.1 / Apple Silicon `arm64` 实测通过）。
- **硬件架构**：Apple Silicon (`arm64`)。
- **权限要求（首次启动或点击「重试」时会自动弹出系统授权窗）**：
  1. **辅助功能（无障碍）**（Accessibility）：`AXIsProcessTrustedWithOptions(prompt: true)` 主动触发系统弹窗并写入列表；供 `CGEventTap` 监听全局热键及 `CGEvent` 执行点击、输入、快捷键与窗口切换。
  2. **输入监控**（Input Monitoring）：`CGRequestListenEventAccess()` 主动请求；供全局按键说话热键与用户动键鼠即时接管中断。
  3. **屏幕录制**（Screen Recording）：`CGRequestScreenCaptureAccess()` 主动请求；供 ScreenCaptureKit 采集当前屏幕供模型理解。
  4. **麦克风**（Microphone）：`AVCaptureDevice requestAccessForMediaType:` 异步请求（不阻塞界面）；供 `cpal` CoreAudio 采集语音指令。
- **若升级旧版 ad-hoc 包后系统未重新弹窗或开关失效**：
  ```bash
  tccutil reset Accessibility com.sayhand.app
  ```
  然后重新启动 `SayHand.app` 即可再次触发系统授权窗。

---

## 2. 安装与首次启动（DMG / ZIP）

测试包默认使用 **ad-hoc 签名**（未经过 Apple 公证 Notarization）：

- **DMG 安装**：打开 `SayHand-0.2.0-macos-arm64.dmg`，将 `SayHand.app` 拖入 `Applications`。
- **ZIP 安装**：解压 `SayHand-0.2.0-macos-arm64.zip`，将 `SayHand.app` 移至 `/Applications`。
- **解除隔离属性**（若 macOS 提示“无法打开 / 已损坏”）：
  ```bash
  xattr -cr /Applications/SayHand.app
  ```
- **启动**：双击 `/Applications/SayHand.app`。应用为菜单栏驻留应用（`LSUIElement = true`），无 Dock 图标，启动后常驻右上角菜单栏与屏幕顶部悬浮小球。

---

## 3. 配置与凭据目录

| 运行方式 | 配置文件 / 提示词 / 日志目录 | 加密凭据目录 |
| :--- | :--- | :--- |
| **`.app` 应用包** | `~/Library/Application Support/SayHand/` | `~/.sayhand/`（主密钥存于登录钥匙串 `com.sayhand.master-key`） |
| **命令行 CLI** | 可执行文件所在目录（可用 `--config <路径>` 覆盖） | `~/.sayhand/`（主密钥存于登录钥匙串 `com.sayhand.master-key`） |

> 安全说明：API Key 与 ChatGPT OAuth 凭据均通过登录钥匙串 256-bit 主密钥 + AES-256-CBC/HMAC-SHA256（Encrypt-then-MAC）加密落盘，不会写入 `settings.toml` 或日志。

---

## 4. 账号配置（DeepSeek API / ChatGPT 订阅）

1. **DeepSeek API**：打开菜单栏 →「设置」，粘贴 DeepSeek API Key 即可验证并加密保存（也可通过环境变量 `DEEPSEEK_API_KEY` 或配置目录 `.env` 提供）。
2. **ChatGPT 订阅（OAuth + PKCE）**：在设置窗口点击登录，或在终端运行：
   ```bash
   /Applications/SayHand.app/Contents/MacOS/sayhand login
   ```
   按浏览器提示完成授权后自动回调本机回环地址，退出登录可运行 `sayhand logout`。
3. **系统代理**：默认跟随 macOS 系统设置（`SCDynamicStoreCopyProxies`）中的 HTTP/HTTPS 代理与例外列表（`127.0.0.1` / `localhost` / `*.local` / `<local>` 自动直连）；如需覆盖，可在 `settings.toml` 的 `[app]` 中设置 `proxy = "http://127.0.0.1:7890"` 或 `proxy = "none"`。

---

## 5. 从源码构建与打包

### 依赖
- Rust stable toolchain（edition 2024）
- Xcode Command Line Tools（`clang` / `codesign` / `iconutil` / `sips` / `hdiutil`）
- Homebrew `cmake`（供 `opusic-sys` 编译）

### 常用命令
```bash
# 构建与单元测试
cargo build
cargo test

# 检查权限、麦克风、显示器与配置
./target/debug/sayhand check

# 测麦
./target/debug/sayhand mic

# 打包发布 SayHand.app + ZIP + DMG（位于 dist/）
./scripts/package-macos.sh
# 使用指定开发者证书签名：
SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" ./scripts/package-macos.sh
```

---

## 6. 已知限制与说明

- 未公证的 ad-hoc 包首次跨设备分发需执行 `xattr -cr /Applications/SayHand.app`。
- `.app` 首次启动或更新后若重新构建，macOS TCC 可能需要重新勾选对应权限。
- 物理外接多屏热插拔跟随建议在日常双屏环境继续观察。
- 实机开发测试期间仅使用本地 Mock 验收 DeepSeek / ChatGPT OAuth 协议链路；真实账号联网调用需使用者本人完成登录或填入 Key。
