# SpeakWith Level Switch

![SpeakWith Level Switch — the window watching Mic A, with the threshold and the start and stop holds](docs/hero.png)

## Freedom to Record Without Being Tied to Your Computer

Recording used to mean sitting at a desk. Every take began with a click or a keystroke and ended with another, so I was tied to my computer.

I built SpeakWith Level Switch to cut that cord. I wear a wireless microphone, and its transmitter is my remote control. When I unmute or turn it on, the level rises, and SpeakWith starts listening. When I press mute, or turn the transmitter off, the level drops and SpeakWith stops listening. The Mac can be in another room.

Now I can walk around while I record, and the remote control goes with me. I start and end each take from wherever I happen to be standing.

## What it does

Watches the level on one microphone and drives [SpeakWith](https://speakwith.ikisystems.com) dictation. SpeakWith is a separate product and must already be installed. This app never records audio. It only sends:

| what happens | what is sent |
|---|---|
| the level rises above the threshold | `speakwith://live-dictation/input-slot?slot=A\|B`, if **SpeakWith mic** is on and that slot is not already active, then `speakwith://live-dictation/start` |
| the level stays below it for the stop hold | `speakwith://live-dictation/power-off` |

The microphone stays open while the window is up, so the meter keeps moving during a take. Every command is safe to repeat — SpeakWith ignores one that asks for what it is already doing. Starting and stopping dictation does not take window focus.

**Trigger** is the mechanism: a rising level starts dictation, a falling level stops it. The product name is **Switch** because that is the on/off people install.

To read the code, start with [ARCHITECTURE.md](ARCHITECTURE.md).

## Requirements

- macOS 13 or later
- SpeakWith, with Mic A / Mic B already chosen in SpeakWith
- Node 22.12+ (nvm is fine), a Rust toolchain, and the Tauri CLI (`cargo install tauri-cli --version 2.12.4` if `cargo tauri` is missing)

`tauri` is pinned at **2.12.5**. Tauri 2.13 needs rustc 1.92. If Cargo resolves 2.13, run `cargo update tauri --precise 2.12.5`. `@tauri-apps/api` must stay on the same major.minor.

## Build and install

From this directory:

```sh
make deps          # npm ci, once
make build         # SpeakWith Level Switch.app under src-tauri/target/release/bundle/macos/
make install       # copy into /Applications (override with INSTALL_DIR=…)
make open          # quit the running copy, install, then open the installed app
make test          # cargo test
make version       # print the version and build number
```

`make open` (same as `make run`) quits first. `open` on an app that is already running activates the existing process, so a rebuild followed by a bare `open` can show the previous binary.

Always launch with `open` on the installed bundle. Running `Contents/MacOS/…` from a shell makes the shell the responsible process, and the microphone prompt then names the terminal.

Sign with a real identity rather than ad-hoc. An ad-hoc signature makes every rebuild a new TCC client, so the microphone prompt returns on every build:

```sh
export APPLE_SIGNING_IDENTITY="Developer ID Application: …"
```

Node under nvm is a shell function. The Makefile prepends a real `node` directory from `~/.nvm/versions/node/v2*/bin`. Override with `NODE_BIN=…` if yours lives elsewhere.

## Versions and releases

The app carries two numbers. `make version` prints both, as `X.Y.Z (N)` — version, then build number.

**The version** (`CFBundleShortVersionString`) lives in one place: `[package] version` in `src-tauri/Cargo.toml`. `tauri.conf.json` has no `version` key, so Tauri reads it from there. `Cargo.lock`, `package.json` and `package-lock.json` repeat it and are kept in step by the release script. Do not edit any of them by hand.

**The build number** (`CFBundleVersion`) is always `1` in the repository. A build system supplies its own counter at build time, and nothing is written back into a tracked file:

```sh
make build                   # X.Y.Z (1)
make build BUILD_NUMBER=42   # X.Y.Z (42)
```

`BUILD_NUMBER` is one to three dot-separated integers, which is what macOS accepts.

**The changelog**, [CHANGELOG.md](CHANGELOG.md), is generated from commit subjects and is never edited by hand. Commits follow [Conventional Commits](https://www.conventionalcommits.org/): `feat` is listed under Added, `fix` under Fixed, `perf` and `refactor` under Changed, `docs` under Documentation. Other types (`chore`, `build`, `ci`, `test`, `style`) are left out.

```sh
make changelog               # regenerate; commits since the last tag go under "Unreleased"
make release VERSION=X.Y.Z   # bump the version, regenerate the changelog, commit, tag vX.Y.Z
```

`make release` needs a clean working tree and refuses a tag that already exists. It commits and tags locally and never pushes. It prints the push command when it finishes.

## The window

The microphone menu is SpeakWith's two saved slots, Mic A and Mic B. A meter pointed at any other input would answer about the wrong device.

**Watching** stays off until a slot is chosen and its device is present. Turn it on to let the level start and stop dictation. Turning it off leaves SpeakWith as it is.

Set **Threshold** in the window, between "your floor" and "you speak" (the 10th and 90th percentile of the last minute on the ticked channels). The slider starts at −100 dBFS. Raise it above the floor mark so a quiet stretch can actually stop dictation.

**Start dictating** and **Stop dictating** are the holds: how long the level must stay above the threshold before `start`, and how long it must stay below before `power-off`.

**SpeakWith mic** is off by default. On, a rising edge also switches SpeakWith to the chosen slot before dictation starts. Stopping does not put the previous slot back.

Tick the channel you speak into. A radio receiver that sends timecode puts a constant loud tone on its own channel; leave that channel unticked.

Settings, including **Open SpeakWith Level Switch when you log in**, live behind the gear. Choices are saved to `~/.config/speakwith/level_trigger.json`.

## Sleep

While the Mac sleeps, the app drops the Core Audio input so the microphone is not held open overnight. A sleep script should close it **before** asking the Mac to sleep:

```sh
# Close it.
osascript -l JavaScript -e 'ObjC.import("Foundation"); \
  $.NSDistributedNotificationCenter.defaultCenter \
    .postNotificationNameObjectUserInfoDeliverImmediately( \
      "com.speakwith.LevelTrigger.quiet", $(), $(), true)'

# Open it again (either wake notification also does this).
osascript -l JavaScript -e 'ObjC.import("Foundation"); \
  $.NSDistributedNotificationCenter.defaultCenter \
    .postNotificationNameObjectUserInfoDeliverImmediately( \
      "com.speakwith.LevelTrigger.resume", $(), $(), true)'
```

The final `true` is `deliverImmediately`. Without it, AppKit can hold the notification until the app is activated, which is too late if the Mac is already asleep.

## Microphone permission

The first launch of the bundled app asks for the microphone. The prompt names SpeakWith Level Switch. Grant it in System Settings → Privacy & Security → Microphone if you dismissed it.

Test the microphone against the installed `.app`, never against `cargo tauri dev`. A dev run is an unbundled binary launched by the terminal, so macOS attributes the grant to the terminal.

## License

SpeakWith Level Switch is MIT. See [LICENSE](LICENSE).

The vendored `cpal-patched` crate is Apache-2.0. See [NOTICE](NOTICE) and [cpal-patched/LICENSE](cpal-patched/LICENSE).
