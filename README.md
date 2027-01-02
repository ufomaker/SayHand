# SayHand

**中文** | [English](README.en.md)

用语音操作 Windows 电脑。你说要做什么，模型看屏幕截图，替你操作鼠标和键盘，或者在屏幕上画出来教你做。

<p align="center">
  <img src="docs/images/ball-listening.png" width="170" alt="小球：聆听中">
  <img src="docs/images/ball-working.png" width="170" alt="小球：执行中">
  <img src="docs/images/ball-confirm.png" width="271" alt="小球：清空回收站，取消，确认">
</p>

- **话没说完就动手。** 听到够用的部分，就先打开程序、先开始搜索，后面的话对不上再改。
- **不抢鼠标。** 它有自己的指针，只在点击的一瞬间借用系统指针，用完归位。你一点鼠标、一按键它就停，你停手后它看一眼新画面再接着做。
- **不挑软件。** 只看截图、只发键鼠操作，不装浏览器插件，也不读取控件信息。
- **平时没有窗口。** 只有屏幕顶部一个小球，做事时旁边显示任务名称和停止按钮。

用 Rust 编写。支持 OpenAI（API Key 或 ChatGPT 订阅）、DeepSeek，以及兼容 OpenAI 或 Anthropic 接口的自定义 API。

SayHand 想一直保持轻量，不会加很多额外的功能；想要更多，欢迎 fork 一份，改成自己的。

> [!WARNING]
> 语言模型会实际操作你的电脑，可能看错、点错。屏幕截图和你说的话会发给你选择的模型服务商。请先阅读[安全](#安全)和[隐私](#隐私)。

## 安装

从 [Releases](https://github.com/Lenfaa/SayHand/releases/latest) 下载 `windows-x64.zip`，解压到单独的文件夹，运行 `sayhand.exe`。程序没有代码签名，被 SmartScreen 拦下时选“更多信息”“仍要运行”。升级时先退出旧版，再解压新版并运行，放在哪个文件夹都可以，设置和登录会保留。从 v0.3.0 及更早版本升级时，先启动一次新版完成迁移，再删除旧文件夹。

- **系统：** Windows 10 2004 或更高版本、Windows 11，x64。只在 Windows 11 上开发和测试过。没有 macOS、Linux 和 ARM64 版本。
- **设置窗口**需要 [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/)，Windows 11 自带。
- **默认操作：** 按住 `F8` 说话，连按两次 `Esc` 停止。

| 位置 | 内容 |
|---|---|
| `settings.toml`，在 exe 旁边 | 全部设置，保存后自动生效，逐项解释见[设置说明](defaults/设置说明.md) |
| `prompts\`，在 exe 旁边 | 提示词，可以改，重启后生效 |
| `logs\`，在 exe 旁边 | 日志，默认不含你说的话和输入的文字 |
| `%USERPROFILE%\.sayhand` | 加密保存的 Key 和登录凭据、自定义指令、使用记录，以及留给下一个版本的一份设置 |

## 模型

操作模型看截图、发键鼠操作，听写模型把语音转成文字，可以来自不同的服务商。

| | 操作 | 听写 | |
|---|:---:|:---:|---|
| OpenAI API | ✓ | ✓ | 复杂或精细的工作用它 |
| DeepSeek API | ✓ | ✓ | 便宜得多，适合短而明确的事。长任务和点小目标不如 GPT |
| ChatGPT 订阅 | ✓ | ✗ | Plus 或 Pro。听写要另配一个 API，否则只能打字 |
| 自定义 API | ✓ | ✓ | 中转站也填在这里。操作模型必须能看图，并支持工具调用 |

自定义 API：

- **接口：** 操作支持 OpenAI Responses、Chat Completions 和 Anthropic Messages。听写支持 `/audio/transcriptions`、能听声音的对话模型，以及 OpenAI 和阿里云百炼的实时接口。
- **地址：** 一般填到 `/v1`，填完整的接口地址也可以。必须是 `https://`，本机和局域网地址可以用 `http://`。
- **测试：** 点“测试”会自动识别接口格式，不用自己选。它会发几次真实请求，用掉一点额度，内容只有程序自带的图和 Windows 朗读的一句话。
- **Gemini：** 填 `https://generativelanguage.googleapis.com/v1beta/openai/`，不支持它的原生格式。
- 可以存多个服务商，每个用自己的 Key。目前只真正连过 OpenAI 和 DeepSeek 的地址，见[已知限制](#已知限制)。

| 操作模型 | 添加自定义 API | 多个服务商 | 设置 |
|:---:|:---:|:---:|:---:|
| <img src="docs/images/account-zh.png" width="200" alt="操作模型：推荐 OpenAI API 和 DeepSeek API，下面是 ChatGPT 订阅和自定义 API"> | <img src="docs/images/own-zh.png" width="200" alt="添加服务商：地址、API Key、模型名、名称，下面是测试"> | <img src="docs/images/services-zh.png" width="200" alt="自定义：两个示例服务，每个旁边有编辑，下面是添加和响应速度"> | <img src="docs/images/settings-zh.png" width="200" alt="设置窗口：操作模型、听写模型、说话方式、快捷键、麦克风、自定义指令、鼠标移动速度、语言，底部是恢复默认、进阶设置、版本号"> |

<p align="center">
  <img src="docs/images/advanced-zh.png" width="640" alt="进阶设置：推理强度、精确点击、延迟测试、回看，以及响应时机、打字间隔、指针大小和确认">
</p>

## 使用

| 小球 | 状态 |
|:---:|---|
| <img src="docs/images/ball-idle.png" width="50" alt="只有小球"> | 空闲。左键打字，右键打开菜单，可拖动到屏幕顶部左、中、右 |
| <img src="docs/images/ball-listening.png" width="170" alt="聆听中"> | 正在听 |
| <img src="docs/images/ball-working.png" width="170" alt="执行中"> | 正在操作，任务有名称时显示名称。点方块停止 |
| <img src="docs/images/ball-confirm.png" width="271" alt="清空回收站，取消，确认"> | 发送、删除、付款前等待确认。点按钮、按 `Tab` 或说“确认”为同意，10 秒未响应视为拒绝 |

| 操作 | 方法 |
|---|---|
| 说话 | 按住 `F8`，可以换成右 `Ctrl`、鼠标侧键、`Ctrl+Alt` 等；也可以改成“持续聆听”，不用按键 |
| 停止 | 连按两次 `Esc` 或点停止按钮，立即生效。语音“停”由模型处理，在下一次响应时生效 |
| 暂停、继续 | `Ctrl+Alt+Shift+F9` |
| 自己接手 | 直接点鼠标或按键，它会先停下。你停手后，它看一眼新画面，再决定接着做还是等着 |
| 自定义指令 | 在设置里写，或直接说“以后少说话”“记住……” |

“进阶设置”包含推理强度、精确点击、响应时机、回看（默认关闭）、指针大小等，并可测量两个模型的当前延迟。其余选项在 `settings.toml` 里。不想自己改，就点“让 AI 帮你改”，把复制的内容发给能读写本机文件的 AI。

## 常见问题

| 现象或提示 | 原因和处理 |
|---|---|
| “未能启动” | 多半是 `settings.toml` 写错了，提示里有是哪一项。改对并保存就会恢复，或在设置里“恢复默认” |
| “无法连接 OpenAI”“连不上登录服务” | 默认跟随 Windows 系统代理，只支持 HTTP 代理，不支持 SOCKS 和 PAC。也可以自己指定：`[app] proxy = "127.0.0.1:7890"`，`"none"` 为直连 |
| “API Key 与服务地址不匹配” | `settings.toml` 里的服务地址不是这个 Key 所属的地址，Key 没有发送。在设置里重新填写 Key；中转站等其他地址请用自定义 API |
| “OpenAI 在当前地区不可用” | OpenAI 按出口 IP 限制地区，可以改用 DeepSeek 或自定义 API |
| 登录时提示“这个账号或工作区不能在其他程序里使用订阅” | 工作区没有开通，要由管理员开通，或者换个账号 |
| 浏览器提示“此账户无法访问此应用” | 在 SayHand 的登录页点“换个账号”，重新登录 |
| “ChatGPT 额度已用完” | 订阅额度用完，或达到你给这个程序设的上限，可查看[用量](https://chatgpt.com/settings/usage)。不会自动改用付费的 API Key |
| 有订阅却不能说话 | 订阅不含听写，在“听写模型”里另选一个并填 Key |
| 测试提示“这个地址上没有找到能用的接口” | 地址不对，或接口不是上面支持的几种 |
| 测试提示“这个模型看不了图”“没有按要求调用工具” | 换一个支持图片和工具调用的模型 |
| “没有回应”“繁忙” | 服务商那边慢或限流。程序会隔越来越长的时间重试 |
| “麦克风没有声音” | 在设置里换一个麦克风，并检查 Windows 的麦克风权限。`.\sayhand mic` 可以测每个麦克风的音量 |
| 经常点不准 | 用 DeepSeek 或自定义 API 时，打开“进阶设置”里的“精确点击”：每次点击前放大确认位置，通常慢约 1 秒，最多 3.5 秒 |
| 打字漏字、错字 | 把“进阶设置”里的“打字间隔”调大，默认 15 毫秒 |
| 某个窗口点了没反应 | 那个窗口可能以管理员身份运行，SayHand 也要以管理员身份运行才能操作它 |

没有解决就开 [Issue](https://github.com/Lenfaa/SayHand/issues)，写明版本、两个模型用的是什么、提示的原话，闪退时附上 `logs\crashes.jsonl`，登录 ChatGPT 失败时附上 `logs\sign-in.jsonl`。不要贴 API Key。

## 已知限制

- 听不到电脑里播放的声音，只接收麦克风。
- **自定义 API 只真正连过 OpenAI 和 DeepSeek 的地址。** 千问（阿里云百炼）、豆包、Kimi、智谱、Gemini、Claude、OpenRouter、硅基流动、Ollama 等都没有实际连过，只按公开文档编写，用模拟的服务测试过。豆包的流式语音识别用另一种接口，不支持。
- “账户不支持快速”也只用模拟的服务测试过。
- DeepSeek 点小目标时仍会点到旁边，长任务明显不如 GPT。“精确点击”能减少点偏，但不能保证每次都准。
- 点击前的核对只看目标附近，不能保证不误点。
- 用“持续聆听”时，听到的每句话都交给操作模型，由它看有没有事要做，所以旁人的话也可能被当成命令。旁边有人说话时，建议用“按住说话”。
- 程序已经在后台开着时，它有时仍会再打开一个，而不是切过去。
- 小球只能停靠在屏幕顶部的左、中、右三处。
- 开启回看后，背景大面积持续变化时（例如动态壁纸）最多返回 8 张全屏截图，可能遗漏瞬时内容，小字可能无法辨认。
- 同一时间只看一块显示器，可以切换。
- 4K 显示器使用 100% 缩放时，GPT 较难看清小字。
- 受保护的内容（DRM 视频、部分密码管理器）在截图中是黑的。
- 语音确认仅支持中文和英文，其他语言请用按钮或 `Tab`。
- “停”“不对”“算了”由模型处理，在下一次响应时生效，当前步骤可能已经完成。立即停止请用 `Esc` 或停止按钮。
- 界面有中文和英文，命令行的帮助和大部分提示词只有中文。说话可以用任何语言。
- 部分双显卡笔记本用不了平时的截屏方式，会自动换成较慢的一种，每秒最多 10 张。还没有在有这个问题的电脑上试过。
- 远程桌面和虚拟机里可能无法截屏。

## 安全

- 发送、删除、付款之前，提示词要求模型先问你。这靠模型遵守，不是技术上的强制限制。
- 提示词说明了屏幕上的文字是内容而不是指令，但仍可能被网页里的文字误导。不要让它在不可信的页面上无人看管地运行。
- 网页上的文字写不进你的自定义指令：负责修改它的请求只收到你说的话，看不到屏幕。
- 停止按钮和连按两次 `Esc` 由程序直接处理，不经过模型，并松开所有按住的键。
- `settings.toml` 决定截图和你说的话发到哪个地址。不要使用来源不明的设置文件。
- 普通权限下，它无法操作以管理员身份运行的窗口。UAC 和锁屏界面始终无法操作。

<a name="privacy"></a>

## 隐私

[Read this section in English](README.en.md#privacy)

本项目没有服务器，也不收集数据。数据从你的电脑直接发给你选择的服务商，适用你的账号和该服务商的条款：

- **每一步：** 一块显示器的截图、对话文字，以及你的自定义指令。发给 OpenAI 的请求带 `store: false`，服务商自己的数据保留规则仍然适用。
- **自定义 API：** 上面这些发到你填的地址。在窗口里填的 Key 只发给填写时的那个地址。
- **一件事做完后：** 后台再发一些文字，用来写下面说的使用记录和自定义指令，没有截图。自定义指令只从你说的话里找。写使用记录时，发出你说的话、它做过的步骤，还有助手的回答和记下的内容，里面可能有屏幕上的文字；它替你打的字只写字数。
- **按住按键说话：** 只发送按住期间的声音。
- **持续聆听，用 GPT-Live：** 会话期间持续发送麦克风的声音，不发送屏幕画面。
- **持续聆听，用 Transcribe 或其他听写模型：** 本机认为是人声的声音，不论谁说的，都会发去转写，写出来的字连同截图发给操作模型。
- **检查更新：** 打开后和之后每天一次，向 GitHub 查询最新的版本号，不附带你的信息，也不下载。设置 `[app] check_updates = false` 可以关闭。

留在本机的：

- **自定义指令和使用记录**在 `%USERPROFILE%\.sayhand`。自定义指令是你希望它一直照做的事，和你叫它记住的事。使用记录是每件事做完后由模型写的一句话，小事不记，也不留你的原话、截图和输入的文字，7 天后删除；你问起以前的事时，模型才会读取。写这句话要用的文字在写好之前放在同一个文件夹里（例如正好断网），写好就删。像密码、key、卡号的内容不写入，靠格式识别，不能保证全部认出。
- **日志**默认只记录语音和输入文字的长度，不记录内容。程序崩溃时，还会记下时间、版本号、出错的代码位置和原因，同样不含这些内容。登录 ChatGPT 失败时，会记下时间、版本号和原因。截图默认不写入磁盘，设置 `[log] pictures = true` 后才会把一部分缩小的截图存到日志文件夹。
- **key 和登录凭据**用 Windows 的 DPAPI 按当前账号加密，不写入 `settings.toml` 和日志。

## 速度和费用

2026 年 12 月，一台 Windows 11 电脑，2560x1440 显示器，家用网络。样本较小，数据来自 v0.3.0 之前的开发版本，这一版没有系统重测。

| | |
|---|---|
| 从发出截图到第一个动作，GPT（`gpt-6.1-terra`，快速） | 0.75–0.85 秒 |
| 连续做事时，相邻两步的间隔，GPT | 约 1.6 秒 |
| 连续做事时的费用，GPT | 约每分钟 0.2 美元 |
| 持续聆听（GPT-Live） | 另加每分钟 0.05 美元，按连接时间计费 |
| DeepSeek 对比 GPT，六道模拟的日常任务 | 用时 228 秒对 171 秒，费用约 1/12（测量时 DeepSeek 开着轻度推理，现在默认关闭，没有重测） |

用 GPT 时，“操作模型”里的“响应速度”有两档。按公开价格，“普通”约为“快速”的一半，会慢一些，没有系统测过慢多少。默认“快速”，账户不支持时自动改用“普通”，并在那里写明。

费用都是估算，不是账单。可以在 `settings.toml` 的 `[budget]` 里设上限，默认不设。

## 实现

什么时候询问、执行和停止，都由 [agent.rs](src/agent.rs) 里的一个事件循环决定。源文件开头大多有一段说明。

- **一次回答写多步，边收边执行。** 一步收完整就执行，不等后面的步骤写完。[action.rs](src/action.rs)、[vision.rs](src/vision.rs)
- **点击前再核对一次画面。** 前台窗口或目标周围一小块和截图时不同，就不点，带着新截图重新问。[executor.rs](src/executor.rs)
- **短暂借用系统指针。** 等你的鼠标停下才点击，点完移回原处，你在这期间的移动会补上。[pointer_lease.rs](src/pointer_lease.rs)
- **话没说完就问模型。** 提示词要求它先做能撤回的步骤。执行期间收到新的话会立即再次请求，当前步骤不中断，由模型决定是否继续剩余步骤。[write_along.rs](src/write_along.rs)、[answers.rs](src/answers.rs)
- **听到的每句话都交给操作模型。** 由它看有没有事要做；连着几次都没有，就当作旁人在聊天，少问几次。[listener.rs](src/listener.rs)、[open_mic.rs](src/open_mic.rs)
- **可回看瞬时内容。** 默认关闭，在“进阶设置”中设置回看时长（10–60 秒）后启用。画面变化时在内存中缓存整屏帧，默认 10 fps。模型需要时才读取：变化集中在单一区域时裁剪并拼接为一张图，否则返回全屏截图。[film_store.rs](src/film_store.rs)、[film_pick.rs](src/film_pick.rs)
- **标注跟着内容移动。** 页面滚动时，画的线和框一起走。[track.rs](src/track.rs)
- **DeepSeek 与自定义 API 的落点校准。** 用 Windows OCR 在本地定位目标文字，将点击坐标修正到文字中心；目标较窄时先放大该区域复查。启用“精确点击”后，每次点击前都复查。[by_words.rs](src/by_words.rs)、[crops.rs](src/crops.rs)

## 更多

<details>
<summary><b>命令行</b></summary>

`sayhand.com` 和 `sayhand.exe` 放在一起时，可以在终端里使用：

```powershell
.\sayhand check           # 检查 key、麦克风、显示器，不联网
.\sayhand run             # 演练，只输出将要执行的动作，不操作电脑
.\sayhand run --execute   # 实际操作
.\sayhand mic             # 测量每个麦克风的音量
.\sayhand prompt          # 输出实际发送的提示词
.\sayhand guide           # 再看一遍第一次使用时的引导
.\sayhand restore         # 恢复默认的设置和提示词，改过的文件移到 backup-<时间>\
```

`sayhand --help` 列出全部命令。双击打开时会实际操作电脑。

</details>

<details>
<summary><b>key 从哪里读取</b></summary>

按以下顺序查找：

1. 设置窗口里填的 key，保存在 `%USERPROFILE%\.sayhand\<变量名>.dat`。在那里断开后，下面几处的同名 key 也不再使用
2. 环境变量 `OPENAI_API_KEY` 或 `DEEPSEEK_API_KEY`，名称可用 `key_env` 修改。自定义 API 是 `SAYHAND_KEY_<编号大写>`，编号见[设置说明](defaults/设置说明.md)
3. 注册表中的用户环境变量，刚设置的变量不用重开终端
4. `settings.toml` 旁边的 `.env` 文件，格式见 [.env.example](.env.example)

每个 key 只发给一个地址，与设置中的服务地址不符时不发送，并提示原因：

- 在设置窗口里填的：填写时的地址
- `OPENAI_API_KEY`、`DEEPSEEK_API_KEY`：OpenAI、DeepSeek 的官方地址
- `.env` 里的其他 key，以及名称以 `SAYHAND_` 开头的环境变量：第一次使用时的地址。更换地址后，在设置窗口重新填写
- 其他名称的环境变量：不发给自定义 API

`settings.toml` 不接受 key。

</details>

<details>
<summary><b>ChatGPT 订阅的细节</b></summary>

使用 OpenAI 的 [Sign in with ChatGPT](https://developers.openai.com/siwc)，官方允许开源项目和在本机运行的个人项目使用。该功能是预览版，支持 Plus 和 Pro。

换账号或工作区，用“操作模型”里“ChatGPT 订阅”右边的“更换”。

请求计入你自己的订阅。同样的截图请求，中位数比 API Key 慢 0.36 秒（12 对）。额度用完时会话结束。须遵守 OpenAI 的[条款](https://openai.com/policies/sign-in-with-chatgpt-terms/)，例如只能用自己的账号，不能共用或转售。

</details>

<details>
<summary><b>自己编译</b></summary>

- Rust stable，MSVC 工具链，edition 2024（使用 1.100.1 编译）
- Visual Studio 2022 生成工具，勾选“使用 C++ 的桌面开发”

```powershell
cargo build --release
```

产物是 `target\release\sayhand.exe` 和 `terminal.exe`。把 `sayhand.exe` 复制到单独的文件夹，设置、提示词和日志都放在它旁边。要在终端里使用，把 `terminal.exe` 改名为 `sayhand.com` 放在一起。

运行测试（全部离线，用本地程序模拟 API、用静态图片模拟桌面；少数会计时，不要加 `--release`）：

```powershell
$env:RUST_TEST_THREADS = 4; cargo test
```

发布二进制文件时，用 `python tools/third_party.py THIRD-PARTY-LICENSES.txt` 生成依赖的许可证文本并一并附上。Rust 会把依赖的源码路径写进 exe，其中包含 Windows 用户名，请把 `CARGO_HOME` 设到用户目录之外。

</details>

<details>
<summary><b>交给 agent 安装</b></summary>

把下面这段粘贴给能在本机执行命令的 agent：

```text
在我的 Windows 电脑上安装并配置 SayHand（https://github.com/Lenfaa/SayHand）。
1. 阅读 README.md 和 defaults/设置说明.md。
2. 下载最新的 release，解压到单独的文件夹，在那里运行 .\sayhand check。
   没有 release 就检查 Rust（MSVC）、VS 2022 生成工具（C++），告诉我缺什么，再用 cargo build --release 编译。
3. 不要让我把 key 发到对话里。让我双击 sayhand.exe，在“操作模型”和“听写模型”里自己填。
4. 麦克风不对时，运行 .\sayhand mic，然后设置 [audio] microphone。
5. 要先看看它会怎么做，用 .\sayhand run 演练。只有我明确要求时才加 --execute。
```

</details>

## 作者

SayHand 由 [Lenfaa（冷饭）](https://github.com/Lenfaa) 设计和开发。

## 许可证

[MIT](LICENSE)。本项目与 OpenAI、DeepSeek 无关联，也未获其认可。产品名称归各自所有者。
