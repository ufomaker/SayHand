# 贡献说明 / Contributing

[English](#contributing-in-english)

谢谢你愿意帮忙！动手前先看一下这页，免得白忙。

## 先开 issue，还是直接提 PR

- **修问题：** 直接提 PR。
- **新功能、提速、改变现在的用法：** 先开 issue，等作者回复同意了再写代码。
- **想做某个 issue：** 先看有没有人在做，再在下面留一句“我来做”，免得两个人写同一件事。

## 暂时不收的

- 新的设置页、开关和选项。能自动判断的就自动判断，设置越少越好。
- 给某个服务商单独做一页。兼容的服务用设置里的“自定义”连接。
- 听电脑里播放的声音。
- 分辨是谁在说话，例如声纹识别。
- 绕过屏幕去办事，例如写死几句话或几个软件，或者在后台调用别的 agent。SayHand 要像人一样看屏幕、用鼠标键盘。
- 由程序代替模型判断任务该不该停。
- 只为跑分做的优化。
- 在界面上显示花费，离线时自动切换到备用模型。
- macOS 版和安卓版。想移植的话，欢迎在自己的 fork 里做。

这份名单会变，以作者在 issue 里的回复为准。

## 写代码

- 一个 PR 只做一件事，越小越容易合并。顺手发现的别的问题，另开一个 PR。
- 编译需要的工具见 [README 的“更多”](../README.md#更多)，点开“自己编译”。
- 跑测试（全部离线，不要加 `--release`）：

  ```powershell
  $env:RUST_TEST_THREADS = 4; cargo test
  ```

  有失败的，写明是哪几个，以及不改代码时会不会也失败。
- 修 bug 最好加一个测试：改之前失败，改之后通过。
- 影响实际操作的，在 Windows 上真的用一次，写明用的是哪个模型。
- 说明有中英文两份，要一起改：`README.md` 和 `README.en.md`，`defaults/设置说明.md` 和 `defaults/SETTINGS.md`。
- 提示词在 `defaults/prompts/`，`openai` 和 `deepseek` 各有一份。改了一份，看看另一份要不要改。

## 提交前

- **隐藏邮箱。** 合并以后，提交里的邮箱会一直留在公开记录里，很难去掉。介意的话，先在 GitHub 的 Settings → Emails 打开“Keep my email addresses private”，本地的 `git config user.email` 也换成那一页给你的 noreply 地址。
- 日志和截图里不要有 API key、邮箱或聊天内容。
- 按 PR 模板填写。没测到的照实写。

---

## Contributing in English

Thank you for helping! Please read this page before you start, so that no work is wasted.

### Issue first, or straight to a PR

- **Fixing a problem:** open a PR directly.
- **New features, speed-ups, changes to how things work today:** open an issue first, and write the code after the maintainer has agreed there.
- **Taking an issue:** check that nobody is working on it, then leave a comment saying you will, so that two people do not write the same thing.

### Not accepted for now

- New settings pages, switches and options. What can be worked out automatically should be; the fewer settings, the better.
- A separate page for one provider. Compatible services are connected with "Custom" in the settings.
- Listening to the sound the PC plays.
- Telling apart who is speaking, for example with voiceprints.
- Getting things done without the screen, such as fixed phrases or a fixed list of apps, or calling other agents in the background. SayHand should look at the screen and use the mouse and keyboard, as a person does.
- The program deciding in place of the model whether a task should stop.
- Tuning only for a benchmark.
- Showing the cost in the interface, or switching to a backup model when offline.
- macOS and Android versions. You are welcome to port it in your own fork.

This list can change. What the maintainer says in an issue comes first.

### Writing code

- One thing per PR; small ones are easier to merge. If you notice another problem on the way, open another PR for it.
- For the tools you need, see [More in the README](../README.en.md#more), under "Building it yourself".
- Running the tests (all offline, do not add `--release`):

  ```powershell
  $env:RUST_TEST_THREADS = 4; cargo test
  ```

  If any fail, name them, and say whether they also fail without your change.
- For a bug fix, please add a test if you can: it fails before the change and passes after it.
- If the change affects how SayHand operates the PC, use it once for real on Windows, and say which model you used.
- The documentation is in Chinese and English; change both: `README.md` and `README.en.md`, `defaults/设置说明.md` and `defaults/SETTINGS.md`.
- The prompts are in `defaults/prompts/`, one set for `openai` and one for `deepseek`. If you change one, check whether the other needs it too.

### Before you submit

- **Hide your e-mail address.** After a merge, the address in your commits stays in the public history and is hard to remove. If you mind, turn on "Keep my email addresses private" in GitHub under Settings → Emails, and set `git config user.email` to the noreply address shown on that page.
- No API keys, e-mail addresses or private messages in logs and screenshots.
- Fill in the PR template, and say honestly what you have not tested.
