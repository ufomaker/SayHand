# SayHand

[中文](README.md) | **English**

Operate a Windows PC by voice. You say what you want; a model looks at screenshots and uses the mouse and keyboard for you, or draws on the screen to show you how.

<p align="center">
  <img src="docs/images/ball-listening.png" width="170" alt="The ball: listening">
  <img src="docs/images/ball-working.png" width="170" alt="The ball: working">
  <img src="docs/images/ball-confirm.png" width="271" alt="The ball: Empty the recycle bin? Cancel, confirm">
</p>

- **It starts before you have finished.** As soon as it has heard enough, it opens the program or begins the search, and corrects itself if the rest of the sentence does not fit.
- **It does not take your mouse.** It has a pointer of its own and borrows the system pointer only for the moment of a click. Click or press a key and it stops; once you keep still it looks at the screen again and goes on.
- **It works with any program.** It only sees screenshots and only sends mouse and keyboard input. No browser extension, no accessibility API.
- **No window in your way.** There is only a small ball at the top of the screen. While it works, the name of the task and a stop button appear beside it.

Written in Rust. Works with OpenAI (an API key or a ChatGPT plan), DeepSeek, and custom APIs compatible with those of OpenAI or Anthropic.

SayHand is meant to stay light, so it will not gain many extra features; if you want more, you are welcome to fork it and make it your own.

> [!WARNING]
> A language model operates your PC for real. It can misread the screen and click the wrong thing. Screenshots and what you say are sent to the model provider you choose. Read [Safety](#safety) and [Privacy](#privacy) first.

## Installation

Download `windows-x64.zip` from [Releases](https://github.com/Lenfaa/SayHand/releases/latest), unpack it into a folder of its own and run `sayhand.exe`. The program is not code-signed; if SmartScreen stops it, choose "More info", then "Run anyway". To upgrade, quit the old version, then unpack the new one into any folder and run it. Settings and sign-ins are kept. When upgrading from v0.3.0 or earlier, start the new version once to migrate the settings before deleting the old folder.

- **System:** Windows 10 version 2004 or later, or Windows 11, x64. Developed and tested on Windows 11 only. There is no macOS, Linux or ARM64 build.
- **The settings window** needs [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/), which is part of Windows 11.
- **Defaults:** hold `F8` to talk, press `Esc` twice to stop.

| Where | What |
|---|---|
| `settings.toml`, beside the exe | All settings, applied when you save. Each entry is explained in the [settings guide](defaults/SETTINGS.md) |
| `prompts\`, beside the exe | The prompts. You can edit them; changes apply after a restart |
| `logs\`, beside the exe | Logs, by default without what you said or what was typed |
| `%USERPROFILE%\.sayhand` | Encrypted keys and sign-ins, custom instructions, history, and a copy of the settings for the next version |

## Models

The action model looks at screenshots and sends mouse and keyboard input; the speech model turns speech into text. They can come from different providers.

| | Action | Speech | |
|---|:---:|:---:|---|
| OpenAI API | ✓ | ✓ | For complex or precise work |
| DeepSeek API | ✓ | ✓ | Much cheaper, for short, clear jobs. Weaker than GPT at long tasks and small targets |
| ChatGPT plan | ✓ | ✗ | Plus or Pro. Speech needs an API besides; without one you can only type |
| Custom API | ✓ | ✓ | Also for relays. The action model must accept images and support tool calls |

Custom API:

- **Formats:** OpenAI Responses, Chat Completions and Anthropic Messages for actions. For speech, `/audio/transcriptions`, chat models that accept audio, and the realtime endpoints of OpenAI and Alibaba Cloud Model Studio.
- **Address:** usually up to `/v1`; the full address of an endpoint works too. It must be `https://`, except on this PC or the local network, where `http://` is accepted.
- **Test:** the "Test" button finds out the format, so you do not choose one. It sends a few real requests and uses a little credit; they contain only a picture made by the program and a sentence read aloud by Windows.
- **Gemini:** enter `https://generativelanguage.googleapis.com/v1beta/openai/`. Its native format is not supported.
- You can keep several providers, each with its own key. So far only the addresses of OpenAI and DeepSeek have really been connected, see [Known limits](#known-limits).

| Action model | Adding a custom API | Several providers | Settings |
|:---:|:---:|:---:|:---:|
| <img src="docs/images/account-en.png" width="200" alt="Action model: OpenAI API and DeepSeek API are recommended, below them ChatGPT plan and Custom API"> | <img src="docs/images/own-en.png" width="200" alt="Add a provider: address, API key, model, name, and Test below"> | <img src="docs/images/services-en.png" width="200" alt="Custom: two example providers, each with Edit, and below them Add and Response speed"> | <img src="docs/images/settings-en.png" width="200" alt="The settings window: action model, speech model, how to talk, shortcut, microphone, custom instructions, pointer speed, language, and at the bottom Reset, Advanced and the version number"> |

<p align="center">
  <img src="docs/images/advanced-en.png" width="640" alt="Advanced: reasoning, precise clicking, latency test, look back, response timing, typing interval, pointer size and confirmation">
</p>

## Use

The pictures of the ball show the Chinese interface; yours uses the language you chose.

| The ball | State |
|:---:|---|
| <img src="docs/images/ball-idle.png" width="50" alt="Only the ball"> | Idle. Click to type, right-click for the menu, drag it to the left, middle or right of the top edge |
| <img src="docs/images/ball-listening.png" width="170" alt="Listening"> | Listening |
| <img src="docs/images/ball-working.png" width="170" alt="Working"> | Working, with the name of the task if it has one. The square stops it |
| <img src="docs/images/ball-confirm.png" width="271" alt="Empty the recycle bin? Cancel, confirm"> | Waiting for your decision before sending, deleting or paying, here about the recycle bin. The button, `Tab` or "confirm" accepts; no response within 10 seconds counts as a refusal |

| To | Do this |
|---|---|
| Talk | Hold `F8`, or another key such as the right `Ctrl`, a side button of the mouse or `Ctrl+Alt`. "Just talk" needs no key |
| Stop | Press `Esc` twice or click the stop button; both take effect immediately. "Stop" by voice is handled by the model and takes effect with its next response |
| Pause, resume | `Ctrl+Alt+Shift+F9` |
| Take over | Click or type, and it stops for the moment. Once you keep still, it looks at the screen again and decides whether to go on or to wait |
| Custom instructions | Write them in the settings, or say "talk less from now on" or "remember that ..." |

"Advanced" contains reasoning effort, precise clicking, response timing, look back (off by default), pointer size and more, and measures the current latency of both models. All other options are in `settings.toml`. If you would rather not edit it yourself, press "Let your AI change it" and give the copied text to an AI that can edit files on your PC.

## Troubleshooting

| What you see | Cause and what to do |
|---|---|
| "Couldn’t start" | Usually a mistake in `settings.toml`; the message names the entry. Correct it and save, or restore the defaults in the settings |
| "Can’t reach OpenAI", "No connection, check the network or the proxy" | The Windows system proxy is used by default. Only HTTP proxies work, no SOCKS or PAC. To set one yourself: `[app] proxy = "127.0.0.1:7890"`; `"none"` connects directly |
| "API key and address don’t match" | The address in `settings.toml` is not the one this key belongs to, so the key was not sent. Enter the key again in the settings; for relays and other addresses, use a custom API |
| "OpenAI isn’t available here" | OpenAI restricts regions by the IP address you connect from. DeepSeek or a custom API can be used instead |
| At sign-in: "The plan of this account or workspace can’t be used in other apps" | The workspace does not allow it. Ask its admin, or use another account |
| The browser says this account cannot access the app | Click "Use another account" on the SayHand sign-in page and sign in again |
| "ChatGPT usage limit reached" | The plan is used up, or the limit you set for this app is reached; see your [usage](https://chatgpt.com/settings/usage). The program never switches to a paid API key by itself |
| A plan is connected, but you cannot talk | Plans do not include speech. Choose a speech model and enter its key |
| Test says "No usable API was found at this address" | The address is wrong, or the format is none of those above |
| Test says "This model can’t see pictures" or "doesn’t call tools" | Choose a model that accepts images and supports tool calls |
| "isn’t responding", "is busy" | The provider is slow or limits requests. The program tries again at growing intervals |
| "No sound from the microphone" | Choose another microphone in the settings and check the microphone permission of Windows. `.\sayhand mic` measures the level of each one |
| Clicks often miss | With DeepSeek or a custom API, turn on "Precise clicking" under "Advanced": the spot is enlarged and checked before every click, usually about 1 second more each time, 3.5 at most |
| Letters are missing or wrong | Raise "Typing interval" under "Advanced"; the default is 15 ms |
| A window does not react to clicks | It may run as administrator. SayHand can operate it only when it runs as administrator, too |

If that does not help, open an [issue](https://github.com/Lenfaa/SayHand/issues) with the version, both models and the exact message; after a crash, add `logs\crashes.jsonl`; if signing in with ChatGPT failed, add `logs\sign-in.jsonl`. Do not post API keys.

## Known limits

- It hears only the microphone, not the sound your PC plays.
- **With "Custom", only the addresses of OpenAI and DeepSeek have really been connected.** Qwen (Alibaba Cloud), Doubao, Kimi, Zhipu, Gemini, Claude, OpenRouter, SiliconFlow, Ollama and others have not: the support for them follows their public documentation and has been tested only with stand-ins. The streaming speech recognition of Doubao uses another interface and is not supported.
- Noticing that an account has no fast mode has been tested only with stand-ins, too.
- DeepSeek still sometimes clicks beside small targets and is clearly weaker than GPT at long tasks. "Precise clicking" makes misses rarer but cannot rule them out.
- The look before a click covers only the area around the target. It cannot rule out wrong clicks.
- With "Just talk", every sentence heard goes to the action model, which sees for itself whether there is anything to do, so what other people say can be taken for a command. If people talk near you, use "Hold to talk".
- If a program is already open in the background, it sometimes opens another one instead of switching to it.
- The ball docks only at the left, centre or right of the top edge.
- With look back enabled and large parts of the background changing, such as a live wallpaper, it returns at most 8 full screenshots. Brief content may be missed, and small text may be unreadable.
- It sees one display at a time; it can switch.
- On a 4K display at 100% scaling, small text is hard to read for GPT.
- Protected content (DRM video, some password managers) is black in the screenshots.
- Confirming by voice works in Chinese and English only; in other languages, use the button or `Tab`.
- "Stop" and "no, wait" are handled by the model and take effect with its next response; the current step may be complete by then. To stop immediately, use `Esc` or the stop button.
- The interface is in Chinese and English, but the help of the command line and most of the prompts are in Chinese. You can speak any language.
- Some laptops with two graphics cards do not allow the usual way of capturing the screen. A slower one is then used instead, with at most 10 pictures a second. This has not yet been tried on a PC with that problem.
- Screen capture may not work in remote desktop sessions and virtual machines.

## Safety

- The prompt tells the model to ask you before sending, deleting or paying. This relies on the model; it is not a technical barrier.
- The prompt also says that text on the screen is content, not instructions, but a web page may still mislead it. Do not leave it unattended on pages you do not trust.
- A web page cannot write into your custom instructions: the request that changes them gets only what you said and never sees the screen.
- The stop button and pressing `Esc` twice are handled by the program itself, not by the model, and release every key held down.
- `settings.toml` decides which address your screenshots and words are sent to. Do not use a settings file from a source you do not trust.
- Without administrator rights it cannot operate windows that run as administrator. It can never operate UAC prompts or the lock screen.

## Privacy

This project has no server and collects no data. Data goes from your PC directly to the provider you choose, under your account and that provider's terms:

- **Every step:** a screenshot of one display, the text of the conversation and your custom instructions. Requests to OpenAI are sent with `store: false`; the provider's own retention rules still apply.
- **Custom API:** all of this goes to the address you entered. A key entered in the window is sent only to the address it was entered with.
- **After a task:** some more text is sent in the background to write the history and custom instructions described below, but no screenshots. Custom instructions are looked for only in what you said. For the history, it sends what you said, the steps that were taken, and what the assistant answered and noted, which may contain text from the screen; of what it typed for you, only the length.
- **Holding a key to talk:** only the sound while you hold it.
- **Just talk, with GPT-Live:** the sound of the microphone for as long as the session is open, but not the screen.
- **Just talk, with Transcribe or any other speech model:** any sound your PC takes for a voice, whoever is speaking, is sent for transcription, and the words go to the action model together with a screenshot.
- **Checking for updates:** after the start and then once a day, it asks GitHub for the number of the newest version. Nothing about you is included and nothing is downloaded. `[app] check_updates = false` turns it off.

What stays on your PC:

- **Custom instructions and history** are in `%USERPROFILE%\.sayhand`. Custom instructions are what you want it to do from now on and what you told it to remember. The history is one sentence about each task, written by the model when the task is over; trifles are left out, and so are your own words, screenshots and typed text. It is deleted after 7 days, and the model reads it only when you ask about earlier work. Until that sentence is written (you may be offline just then), what it is written from lies in the same folder, and it is deleted afterwards. What looks like a password, key or card number is left out; this works by patterns and cannot catch everything.
- **Logs** record only the length of speech and typed text by default, not the content. If the program crashes, the time, the version, the place in the code and the reason are noted as well, again without any of that content. If signing in with ChatGPT fails, the time, the version and the reason are noted. Screenshots are not written to disk by default; only with `[log] pictures = true` are some of them, made smaller, kept in the log folder.
- **Keys and sign-ins** are encrypted for your Windows account with DPAPI and are never written to `settings.toml` or the logs.

## Speed and cost

December 2026, one Windows 11 PC, 2560x1440 display, home connection. Small samples, all measured on development versions before v0.3.0 and not systematically repeated with this one.

| | |
|---|---|
| Screenshot sent to first action, GPT (`gpt-6.1-terra`, Fast) | 0.75–0.85 s |
| From one step to the next during steady work, GPT | about 1.6 s |
| Cost of steady work, GPT | about 0.2 USD per minute |
| "Just talk" with GPT-Live | another 0.05 USD per minute of connection time |
| DeepSeek compared with GPT, six simulated everyday tasks | 228 s against 171 s, at about 1/12 of the cost (measured with light reasoning, which is now off by default; not repeated) |

With GPT, "Response speed" under "Action model" has two levels. At published prices, "Normal" costs about half as much as "Fast"; it is somewhat slower, and how much has not been measured systematically. "Fast" is the default; if the account does not support it, "Normal" is used and the settings say so.

All costs are estimates, not bills. You can set a limit under `[budget]` in `settings.toml`; by default there is none.

## How it works

One event loop in [agent.rs](src/agent.rs) decides when to ask, act and stop. Most source files begin with a short explanation.

- **Several steps per answer, carried out while it arrives.** A step runs as soon as it is complete, without waiting for the ones after it. [action.rs](src/action.rs), [vision.rs](src/vision.rs)
- **One more look before each click.** If the window in front or the small area around the target is no longer as in the screenshot, it does not click but asks again with a new screenshot. [executor.rs](src/executor.rs)
- **The system pointer is borrowed briefly.** It waits until your mouse is still, clicks, and puts the pointer back, including any movement you made meanwhile. [pointer_lease.rs](src/pointer_lease.rs)
- **The model is asked while you are still speaking.** The prompt tells it to begin with steps that can be undone. New speech during execution triggers another request immediately; the current steps continue, and the model decides whether to carry out the rest. [write_along.rs](src/write_along.rs), [answers.rs](src/answers.rs)
- **Every sentence heard goes to the action model.** It sees whether there is anything to do; if there was nothing several times in a row, people are taken to be talking to each other, and it is asked less often. [listener.rs](src/listener.rs), [open_mic.rs](src/open_mic.rs)
- **Look back at brief content.** Off by default; enabled by setting its duration (10–60 seconds) under "Advanced". While the screen changes, full-screen frames are buffered in memory, by default at 10 fps. They are read only when the model asks: changes within a single region are cropped and stitched into one image, otherwise full screenshots are returned. [film_store.rs](src/film_store.rs), [film_pick.rs](src/film_pick.rs)
- **Drawings follow the content.** When the page scrolls, the lines and boxes move with it. [track.rs](src/track.rs)
- **Click correction for DeepSeek and custom APIs.** Windows OCR locates the target text on the PC and the click is moved to its centre; narrow targets are enlarged and checked first. With "Precise clicking" on, every click is checked. [by_words.rs](src/by_words.rs), [crops.rs](src/crops.rs)

## More

<details>
<summary><b>Command line</b></summary>

With `sayhand.com` beside `sayhand.exe`, it can be used in a terminal:

```powershell
.\sayhand check           # checks keys, microphone and displays, offline
.\sayhand run             # dry run: only prints what it would do
.\sayhand run --execute   # operates the PC
.\sayhand mic             # measures the level of every microphone
.\sayhand prompt          # prints the prompts that are sent
.\sayhand guide           # shows the first steps once more
.\sayhand restore         # default settings and prompts; edited files go to backup-<time>\
```

`sayhand --help` lists all commands. Started with a double click, it operates the PC.

</details>

<details>
<summary><b>Where keys are read from</b></summary>

In this order:

1. The key entered in the settings window, stored in `%USERPROFILE%\.sayhand\<variable>.dat`. Once disconnected there, keys of the same name in the places below are not used either
2. The environment variable `OPENAI_API_KEY` or `DEEPSEEK_API_KEY`; `key_env` changes the name. For a custom API it is `SAYHAND_KEY_<ID in capitals>`; the ID is explained in the [settings guide](defaults/SETTINGS.md)
3. The user environment in the registry, so a variable set a moment ago works without a new terminal
4. A `.env` file beside `settings.toml`, see [.env.example](.env.example)

Each key is sent to one address only. If the address in the settings is a different one, the key is not sent and you are told why:

- Entered in the settings window: the address it was entered for
- `OPENAI_API_KEY`, `DEEPSEEK_API_KEY`: the official addresses of OpenAI and DeepSeek
- Any other key in `.env`, and environment variables whose names start with `SAYHAND_`: the address they were first used with. After changing the address, enter the key in the settings window
- Environment variables with other names: never sent to a custom API

`settings.toml` does not accept keys.

</details>

<details>
<summary><b>More about the ChatGPT plan</b></summary>

This uses OpenAI's [Sign in with ChatGPT](https://developers.openai.com/siwc), which is offered for open-source projects and for personal projects that run locally. It is a preview, for Plus and Pro.

To switch accounts or workspaces, use "Change" beside "ChatGPT plan" under "Action model".

Requests count against your own plan. The same screenshot request took 0.36 s longer in the median than with an API key (12 pairs). When the limit of the plan is reached the session ends. OpenAI's [terms](https://openai.com/policies/sign-in-with-chatgpt-terms/) apply, for example: only your own account, no sharing or reselling.

</details>

<details>
<summary><b>Building it yourself</b></summary>

- Rust stable, MSVC toolchain, edition 2024 (built with 1.100.1)
- Visual Studio 2022 Build Tools with "Desktop development with C++"

```powershell
cargo build --release
```

This gives `target\release\sayhand.exe` and `terminal.exe`. Copy `sayhand.exe` to a folder of its own; settings, prompts and logs are kept beside it. To use it in a terminal, rename `terminal.exe` to `sayhand.com` and put it there too.

Running the tests (all offline, with local stand-ins for the APIs and still pictures for the desktop; a few measure time, so do not add `--release`):

```powershell
$env:RUST_TEST_THREADS = 4; cargo test
```

When you publish a binary, create the licence texts of the dependencies with `python tools/third_party.py THIRD-PARTY-LICENSES.txt` and include them. Rust writes the source paths of the dependencies into the exe, and with them your Windows user name, so set `CARGO_HOME` to a folder outside your user profile.

</details>

<details>
<summary><b>Let an agent install it</b></summary>

Paste this into an agent that can run commands on your PC:

```text
Install and set up SayHand (https://github.com/Lenfaa/SayHand) on my Windows PC.
1. Read README.en.md and defaults/SETTINGS.md.
2. Download the latest release, unpack it into a folder of its own and run .\sayhand check there.
   If there is no release, check for Rust (MSVC) and VS 2022 Build Tools (C++), tell me what is missing, then build with cargo build --release.
3. Do not ask me to paste a key into the chat. Let me double-click sayhand.exe and enter it myself under "Action model" and "Speech model".
4. If the microphone is wrong, run .\sayhand mic, then set [audio] microphone.
5. To see what it would do first, use .\sayhand run, which is a dry run. Add --execute only when I clearly ask for it.
```

</details>

## Author

SayHand was designed and developed by [Lenfaa](https://github.com/Lenfaa).

## License

[MIT](LICENSE). Not affiliated with or endorsed by OpenAI or DeepSeek. Product names belong to their owners.
