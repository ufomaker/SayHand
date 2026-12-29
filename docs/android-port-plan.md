# SayHand Android 移植计划

目标：安卓版 SayHand，核心 Rust 代码与上游一致，平台层隔离 src/android/。
分支：main=上游镜像只拉不改；mac-port=Mac移植；android-port=安卓移植（基于mac-port，含额度显示等自有功能，macos代码cfg隔离）。
同步：scripts/sync-upstream.sh 每周合并上游到两个移植分支，冲突人工解决后跑测试打包。

里程碑：
- A0 骨架：安卓工程（Kotlin壳+Rust核心JNI交叉编译arm64），能装能开，显示版本号和核心自检结果。
- A1 手脚：无障碍服务点击/滑动/输入，MediaProjection截图，悬浮小球。
- A2 语音：麦克风采集，前台服务保活，按键/常开两种模式，复用核心live/transcribe。
- A3 设置与账号：设置页，Key安全存储（Android Keystore），代理配置。
- A4 打磨打包：权限引导流程，小米17真机验收，APK签名交付。

验收：每里程碑 cargo test 全绿 + 真机截图证据，未验证项明确标注。
