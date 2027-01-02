# SayHand settings

For the user's own AI or agent: read this first, then edit `settings.toml` in the same folder. Every update writes this file anew, so do not edit it.

## How to change something

1. Ask the user what they want to achieve. Do not change many things at once.
2. Change only the line in question and keep all others, with their comments. If a setting is not in the file, add it under its `[...]` section.
3. A setting that starts with `# ` is not in use. It counts once the `# ` is gone.
4. SayHand reads the file again by itself once it is saved; if it is working, it finishes first.
5. Tell the user which line you changed, and what it was before.

After a mistake SayHand stops, and the top of the screen says "Couldn’t start", which setting it is and what can be written there. That goes for misspelled names, missing quotes and numbers out of range. Correct it and save, and it goes on by itself; nothing else is harmed. Where a range is given below, anything else is a mistake. For numbers without one, write 0 or a larger whole number.

What not to do:

- Never write an API key into `settings.toml`, and do not ask the user to send you one. They enter it themselves in the settings window under Action model and Speech model.
- Do not edit the files in `defaults\`. They only serve to compare with what the user has changed.
- `ask_first` and `[budget]` are about safety and cost. Change them only when the user clearly asks for it.

If something is broken: "Reset" in the settings window. The files as they were go to `backup-<time>\`; the connected accounts and the chosen model stay.

## What to change for what

| Wanted | Change |
|---|---|
| Start earlier | lower `[live] respond_ms` and `ask_every_ms` |
| Wait until I have finished | `[live] ask_every_ms = 0`, `respond_ms = 1200` |
| Cheaper (GPT) | `[provider.openai] tier = "default"`, which is "Normal" in the settings window: half the price per token, may be slower |
| More careful, even if slower | `effort` of the model in use to `low` or higher, which is "Reasoning" under Advanced |
| A limit per day | `[budget] daily_usd` |
| Certain names are misheard | put them into `[transcribe.openai] keywords` |
| Do not go on by itself after I touched the mouse | `[session] go_on_s = 0` |
| Do not record what I did with it | `[memory] keep_days = 0` |
| Lines are broken when it draws | raise `[mouse] stroke_ms` |
| The pointer should move a little faster or slower | `[mouse] fast_ms` or `slow_ms` |
| Letters are lost or mixed up when it types | raise `[keyboard] letter_ms` |
| It often clicks beside things | Turn on "Precise clicking" under Advanced; each click takes about 1 s longer |
| It only misses small icons | `[provider.deepseek] second_look_times = 3`, which costs a little more |
| Stay ready longer after a task with "Just talk" on | raise `[session] stand_by_s` |
| It cannot connect without a proxy | `[app] proxy` |

What is changed most often is also under Advanced, at the bottom of the settings window; it is the same file. Wishes such as "talk less", "ask me more often" or which browser to use do not belong here. They go under Custom instructions in the settings window, or the user simply tells SayHand.

## All settings

Defaults are in brackets.

### [app]

- `language` (`"auto"`): the language of the interface and of what it writes to the user. `auto` follows Windows, `zh`, `en`.
- `proxy` (`""`): proxy setting. Empty follows the Windows system proxy; `"none"` connects directly; an HTTP proxy address (e.g. `127.0.0.1:7890` or `http://127.0.0.1:7890`) overrides the system proxy. Host and port only, no credentials or path, and no SOCKS addresses. A wrong port is accepted, but then nothing connects. Addresses on this PC and the external browser do not use it.
- `check_updates` (`true`): after the start and then once a day, ask GitHub for the number of the newest version. Nothing about the user is sent and the new version is not downloaded. `false` turns it off.

### [memory]

Custom instructions and history are kept on this PC only, in `%USERPROFILE%\.sayhand`.

Custom instructions are in `preferences.txt`, which can be changed with any text editor: one on each line; if one has several paragraphs, its further lines begin with two spaces. All of them together may have 2000 characters, and what is beyond that is not used.

- `keep_days` (7): how many days the history is kept. 0 records nothing. Custom instructions are not affected and never expire.

### [model]

- `provider` (`"openai"`): which model works. `openai`, `deepseek`, or the name of a custom `[provider.<name>]`.
- `session` (true): keep one conversation going. false: every request explains everything anew, slower and more expensive.
- `look_back_s` (0): how many seconds back the model can see what was on the screen, 10 to 60. Kept in memory only. 0 keeps nothing, and the model does not know of it. Also under "Advanced" in the settings window.
- `look_back_per_s` (10): how many pictures of the whole screen are kept each second while something on it changes. Each takes about 0.2 to 0.8 MB at 2560x1440, all of them never more than 512 MB.
- `look_back_screens` (8): what changed in one place is shown on one sheet. If things have changed in many places, the model gets whole screens instead, this many at most. More show more and cost more.
- `stay_large` (2): once the model has asked for a screenshot in full size, this many of the next ones are sent in full size as well. 0: only the one.
- `max_parallel` (1): how many requests may run at once while the user is speaking.
- `hedge_ms` (2500): when a request shows no activity for so many milliseconds, send another one and take the quicker answer. If that one stays silent as well, the next ones come later and later, until you say something new.

### [provider.openai] and [provider.deepseek]

- `auth` (`"api_key"`): GPT only. `chatgpt` uses a ChatGPT plan; the user signs in in the settings window first.
- `model` (`"gpt-6.1-terra"`, `"deepseek-flash"`): the model. It must be able to see images.
- `effort` (`"none"`): how long it thinks before each step. GPT: `none`, `low`, `medium`, `high`. DeepSeek: `none`, `low`, `high`, `max`. Higher is slower.
- `tier` (`"fast"`): GPT only. `fast` is "Fast" in the settings window and `default` is "Normal". The only difference is whether requests ask for the fast mode. If OpenAI refuses it for this account or project, the work goes on without it.
- `small_height` (600, 0 for DeepSeek and your own API): size of the screenshots, as the height of a 16:9 picture. 0: the largest size the model takes; otherwise 300 to 1080. Smaller is cheaper, and small print is misread more often.
- `keep_tokens` (20000 for GPT, 48000 for DeepSeek, 24000 for your own API): drop old screenshots when the conversation gets longer than this. DeepSeek and your own API are sent the whole conversation every time, so more makes every step slower, and less makes it forget what it has read.
- `url`, `key_env`: the address of the service, and the name of the key. `key_env` is a name, not the key itself. `OPENAI_API_KEY` and `DEEPSEEK_API_KEY` are only sent to the official addresses; for any other address, add a custom API in the settings window.

DeepSeek and your own services:

- `speed` (`"fast"` for DeepSeek, `"normal"` for your own services): "Response speed" in the settings window. `fast`: when a new picture comes up while the model is still thinking, it is asked about as well, the older question stays, and whichever acts first counts. `normal`: one question for every step, and a reply that is only words is not checked with another screenshot. It costs less, and some steps are a little slower. If `[model] afresh` is written down, that counts.
- `by_words` (true): when it clicks something that has words on it, the model also writes these words down, the program looks for them near the place it named, and the click goes to the middle of them. Only the screenshot is read, on this PC, with the text reader that is part of Windows: no request, about 10 ms, and nothing is asked of windows or controls. If the words are not found, if they stand there several times, or if a digit or a Latin letter differs, the click goes where the model said. Icons without words are not affected. Without effect if Windows has no text reader for Chinese or your language.
- `second_look` (true): look at an enlarged picture before clicking something narrow, such as an icon; about 1 s more.
- `second_look_times` (1): ask that question so many times at once, 1 to 5. With more than one, the first answer counts that agrees with the first look or with another one, so one that is off does no harm; this look costs that many times as much. Without effect if `second_look = false`.
- `precise` (false): "Precise clicking" under Advanced. With true, the spot is checked on an enlarged picture of the screen as it is at that moment, before every press of a mouse button: click, double click, right click and the start of a drag. If it is a little off, the pointer moves there first; if the thing is not there, nothing is pressed and the model looks again. Each press usually takes about 1 s longer and costs a little more. If the request fails, gives no clear answer or takes longer than 3.5 s, the original spot is pressed. While it is on, `second_look` has no effect; `second_look_times` still counts. Turn it on if clicks often miss.
- `red_cross` (true): when a click changed nothing, or aimed at something small, the next screenshot for the model has a small red cross where the click went, so that it can correct itself. Only that picture has it; nothing is drawn on the screen, and it costs nothing. false: no cross, and it is harder for the model to know how far off it was.

DeepSeek only:

- `show_press` (true): after a click that changed nothing, attach an enlarged picture of that spot.

### [hear]

Who writes down what the user says. It has nothing to do with who does the work: a ChatGPT plan can work while DeepSeek listens.

- `by`: `"openai"`, `"deepseek"`, `"custom"`, or `"none"` for typing only. Each needs a key; a ChatGPT plan does not include speech. Without this line it is the maker of the model, or whoever there is a key for.
- `always` (false): false: the microphone is open only while a key is held. true: just talk.

### Your own services

The settings window writes them, one section `[service.<id>]` each, as many as you like. The id consists of letters, digits and `_` and stays the same when you rename the service.

- `name`: what the settings window shows.
- `url`: the address of the service. It begins with `https://` or `http://` and usually ends with `/v1`; SayHand adds the rest. With a wrong one you will be told that it cannot connect or that nothing is there.
- `key_env`: the name of its key, `SAYHAND_KEY_<ID>` if nothing is written. The key itself is not in this file: enter it in the settings window, or set an environment variable or a line in `.env` of this name; the name of an environment variable has to start with `SAYHAND_`. A key goes to one address only: the one it was entered for in the window, otherwise the one it was first used with. If you change the address here, enter the key again in the settings window.
- `model`: its model that does the work, which must be able to see images. `speech_model`: its model that writes down speech. Write the names exactly as the service does, or it will refuse them. In the settings window you can choose them from a list and test them.

Which one is used: `service = "<id>"` in `[provider.custom]` with `[model] provider = "custom"` for the work, and in `[transcribe.custom]` with `[hear] by = "custom"` for speech. It can be the same one or two different ones. If there is no service with that id, the message names those there are.

### More models

Choose any name and write `[provider.<name>]` with `api = "openai"` or `"deepseek"` for the protocol. What you leave out is taken from that protocol's defaults. `price = { input = , cached = , written = , output = }` is in USD per million tokens and only serves to estimate the cost. Then set `[model] provider` to that name. Its prompts are in `prompts\<name>\`.

### [live]

When it starts to act. "Just talk" means: only with `[hear] always = true`.

- `model` (`"gpt-live-1.2"`): what writes down your words with "Just talk" and GPT, the choice between GPT-Live and Transcribe on the speech model page of the settings window. Both only write down what they hear; everything after that is the same. GPT-Live gets all of the sound, also while nobody speaks, and is charged by the time it is connected, USD 0.05 per minute. `""` is Transcribe, see `[transcribe.openai]`: sound is sent and charged only while somebody speaks, and the words are there sooner.
- `respond_ms` (300): so long after the user has stopped speaking, it asks the model what to do, 200 to 10000. The words have to be there by then: that takes about 0.3 s with Transcribe, 1 s with GPT-Live, and 1 s with services that only write at the pauses.
- `ask_every_ms` (2000): while the user is speaking, check at least this often whether something can be done. 0: not by the clock; otherwise 500 to 60000.
- `pause_ms` (700): check once more after so long without a new word, 200 to 10000. While a key is held and OpenAI writes down the words, this is the first check.
- `open_task` (true): while a task is going on, whatever is said counts as part of it. false: every sentence counts by itself.
- `task_talk_s` (120): that ends after so many seconds of talk that has nothing to do with the task. 0: never.
- `task_quiet_s` (600): after so many seconds of silence a task with a name is over. 0: never.

### [transcribe.openai], [transcribe.deepseek] and [transcribe.custom]

- `streaming_model` (`"gpt-live-transcribe"`): writes while the user speaks. `""`: write at every pause instead.
- `streaming_delay` (`"low"`): `minimal`, `low`, `medium`, `high`, `xhigh`. Less is quicker and mishears more.
- `model` (`"gpt-transcribe"`): writes down a whole recording when the other one fails.
- `languages` (`["zh", "en"]`): the languages that are spoken. `[]`: detect.
- `keywords` (`[]`): names to spell correctly, such as `["DaVinci Resolve"]`.
- `usd_per_hour`: only to estimate the cost.

### [mouse]

- `speed` (`"fast"`): how fast the pointer moves, `fast` or `slow`.
- `fast_ms` (`[55, 75, 140]`): how long the pointer takes on its way with `fast`. Three numbers in milliseconds: for any way, more for each 1000 pixels, and at most; each 0 to 5000, and the third not below the first. Higher is slower; very low looks like a jump that the eye cannot follow. It never clicks before it is there, so this does not change how exact it is.
- `in_a_row_ms` (`[40, 60, 110]`): the same, from the second step of an answer on.
- `slow_ms` (`[380, 800, 1300]`): the same with `slow`.
- `size` (18): height of the pointer in pixels at 100% display scaling, 12 to 64.
- `rest_s` (0.5): the pointer stays where it is during a task. It returns to the ball this many seconds after the task ends, 0 to 3600.
- `still_ms` (50): the user's mouse has to be still for so long before it is borrowed.
- `patience_ms` (2000): give up on a click if the mouse is not free for so long.
- `stroke_ms` (60): the least time for each short piece of a line when it draws, 20 to 120.

### [keyboard]

- `letter_ms` (15): time between two typed letters in ms, 1 to 200. Long texts are no exception, so 1000 letters take about 15 seconds. If it is too low, some programs lose letters or mix them up, such as the new Notepad; if it is high, typing is just slow.

### [screen]

- `stop_button` (true): show the task and a stop button at the top of the screen. SayHand always shows them when it was opened with a double-click.
- `jpeg_quality` (85): quality of the screenshots, 1 to 100.
- `fps` (30): how often the screen is captured on this PC, 1 to 60 times a second.
- `quiet_ms` (100), `first_change_ms` (350), `max_settle_ms` (1500): waiting for the screen after a step: how long it has to be still, how long to wait for the first change, and at most, all in ms. Too low: it looks before anything is there. Too high: every step is slow. With DeepSeek and your own API and `speed = "normal"` it waits at least 800 for the first change.

### [session]

- `ask_first` (true): ask the user before sending, deleting or paying.
- `go_on_s` (2): after the user clicked, scrolled or typed, look again once they have been still for so many seconds; the model decides whether it goes on or waits. Moving the mouse does not count. Longer each time it happens. 0: wait for their words. At most 3600.
- `stand_by_s` (60): with "Just talk" on, stay ready for so many seconds after a task is done, 0 to 3600. What is said then is taken as going on with that task. If it is long, talk that was not meant for it is taken for that more easily. 0: over at once.
- `task_clear_s` (45): a task without a name is over after so many idle seconds.
- `wait_screen_s` (600): while waiting for the screen to change, look again after so many seconds at the latest.
- `away_s` (1800): disconnect after so many seconds without speech or input. 0: never.

### [hotkeys]

- `talk` (`"f8"`): the key to hold while talking. One key: `f1` to `f24`, `insert`, `home`, `end`, `pageup`, `pagedown`, `pause`, `scrolllock`, `printscreen`, `menu`, `right_ctrl`, `right_alt`, `mouse4`, `mouse5` (the side buttons). Or modifiers together: `ctrl+alt`, `ctrl+win`, `alt+shift` and so on.
- `toggle` (`"ctrl+alt+shift+f9"`): start or pause.
- `confirm` (`"ctrl+alt+shift+enter"`): confirm a step that cannot be undone.

Pressing Esc twice always stops it. That cannot be changed.

### [audio]

- `microphone` (`""`): part of the name of the microphone. Empty: the default one of Windows.

### [budget]

These go by the estimated cost, not by the bill.

- `daily_usd` (0.0), `total_usd` (0.0): stop at so many USD per day, and in all. 0: no limit.

### [log]

- `dir` (`"logs"`): where the logs are, relative to `settings.toml`. If the program crashes, the place in the code and the version are written into `crashes.jsonl` there, without anything you said or what was on the screen. If signing in with ChatGPT fails, the reason is written into `sign-in.jsonl`.
- `text` (false): write what was said and typed into the log.
- `thoughts` (false): write what DeepSeek thinks into the log. That includes what is on the screen.
- `keep_days` (14): how many days logs are kept. 0: for ever.
- `max_total_mb` (200): delete the oldest logs beyond so many MB. 0: no limit.
- `pictures` (false): when an answer was given up, a click was held back or it looked too early, keep reduced screenshots in `pictures` in the log folder, to find out why later. They stay on this PC.
- `pictures_mb` (200): delete the oldest of these beyond so many MB. 0: no limit.

## Prompts

`prompts\openai\` and `prompts\deepseek\` hold everything the models are told. They can be edited; that takes effect after "Quit" on the tray icon and a new start. An update never overwrites a file that was edited; the new one is in `defaults\prompts\`. For personal wishes the custom instructions are enough, so there is rarely a reason to edit the prompts.
