# SayHand Android 移植计划

目标：安卓版 SayHand，核心 Rust 代码与上游一致，平台层隔离 src/android/。
分支：main=上游镜像只拉不改；mac-port=Mac移植；android-port=安卓移植（基于mac-port，含额度显示等自有功能，macos代码cfg隔离）。
同步：scripts/sync-upstream.sh 每周合并上游到两个移植分支，冲突人工解决后跑测试打包。

里程碑：
- [x] A0 骨架：安卓工程（Kotlin壳+Rust核心JNI交叉编译arm64），能装能开，显示版本号和核心自检结果。
- [x] A1 手脚：无障碍服务点击/滑动/输入，MediaProjection截图，悬浮小球。
- [x] A2 语音：麦克风采集，前台服务保活，按键/常开两种模式，复用核心live/transcribe。
- [x] A3 设置与账号：设置页，Key安全存储（Android Keystore），代理配置，ChatGPT OAuth 与额度显示。
- [x] A4 打磨打包（已完成代码/图标/保活引导/签名双包构建与静态验收；待真机/模拟器安装复验）：
  - 全流程异常显性化：权限引导、悬浮球、截图、无障碍手势/输入、常开/按住语音、设置、账号、额度全链路增加显性错误提示与返回状态，消除静默失败。
  - 电量与保活：规范化 `ScreenCaptureService`/`VoiceForegroundService` 前台服务通知（单色状态栏图标、`CATEGORY_SERVICE`、`FOREGROUND_SERVICE_IMMEDIATE`、`setOnlyAlertOnce`、独立 PendingIntent 与停止按钮）；新增 `KeepAliveHelper` 及澎湃 OS 自启动/省电策略「无限制」/系统电池优化白名单入口（声明 `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`）。
  - 品牌与版本：`versionCode = 7`、`versionName = "1.0.0"`，重制自适应图标（含 Android 13+ monochrome 单色层）与五档 mipmap PNG 图标及状态栏图标，应用名 `SayHand`。
  - 正式签名与构建：`build.gradle.kts` 支持 `android/keystore.properties` 或 `SAYHAND_KEYSTORE_*` 环境变量（均已 `.gitignore`），本地 `.signing/` 生成 RSA-4096 正式签名证书；`scripts/build-android.sh` 一键输出 release 签名包与 debug 包（`dist/SayHand-1.0.0-android-arm64-a4-{release,debug}.apk`）。
  - 待复验项（未连接真机且本地无可用启动镜像）：小米 17 澎湃 OS 真机安装升级、授权弹窗、无障碍手势与输入实操、录屏首帧、按住/常开语音实录、澎湃 OS 自启动/省电策略直达页跳转、OAuth 登录回调与真实账号额度请求。

验收：每里程碑 cargo test 全绿（无交互 shell 下 macOS Keychain 相关 12 项除外）+ APK 签名/对齐/资源静态验证 + 真机截图证据（未验证项明确标注）。
