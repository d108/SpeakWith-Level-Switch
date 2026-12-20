# SpeakWith Level Trigger

Start and stop SpeakWith dictation by speaking — nothing to click.

This is a small standalone app that listens to your microphone and watches how loud it
is. When it hears you, it tells SpeakWith to start dictating. When you have been quiet
for a couple of seconds, it tells SpeakWith to stop and release the microphone.

It is designed for a wireless microphone such as the **Rode Wireless PRO**: switch the
transmitter on and start talking, and dictation begins; switch it off, and dictation
ends.

Whether it stops during your pauses or only when you switch the transmitter off depends
on the threshold you choose — see [Choosing a threshold](#choosing-a-threshold).

It talks to SpeakWith the same way any shortcut or script would — through SpeakWith's
own automation commands. It does not change anything inside the app, and it never
touches your recordings or your documents.

**It does not take window focus.** Starting and stopping dictation leaves whatever you
are working in frontmost, so the trigger firing every few minutes does not pull you out
of what you are typing into. (If you used a build from before 2026-12-09, focus flipped
to the terminal and then to SpeakWith on every trigger — that is fixed; see
[How it reaches SpeakWith](#how-it-reaches-speakwith).)

---

## Quickest start

There are **two** versions of this tool and one menu to pick from. Run this from this
folder:

```sh
make
```

| choice | which tool | what it is |
|---|---|---|
| `1` | the **GUI** in [`../level_trigger_gui`](../level_trigger_gui/README.md) | a window: device picker, a meter per channel, a timecode flag, the threshold marked with your own measured floor and speech level |
| `2` | the **CLI** here | one meter line per measurement in your terminal; the proven reference |
| `3` | — | list your input devices |
| `4` | — | test both |

Neither replaces the other. The GUI is easier to set a threshold with because it shows
you where your voice actually sits; the CLI is the one that has been running longest.

The menu also tells you whether SpeakWith's own hands-free **Level Mode** is switched
on, because that parks the microphone in standby where a start command is ignored — the
single most common reason this tool appears to do nothing.

`make help` lists every target (`make run`, `make devices`, `make gui-open`, `make
test`). The same entries are in the repo's big build chooser under **Level trigger**
(`make mac-build-chooser`), and as `make -C macos level-trigger-*`.

---

## What you need

- A Mac running **macOS 13 (Ventura) or later**
- **SpeakWith** installed
- A microphone. Any input works, but a wireless transmitter you can switch on and off
  makes the trigger feel the most natural.
- **Xcode or the Xcode Command Line Tools**, to build the app once (see below)

---

## Build it

From the top of the SpeakWith project folder, run:

```sh
swift build -c release --package-path macos/audio_level_monitor_v2
```

That produces the app at:

```
macos/audio_level_monitor_v2/.build/release/speakwith-level-trigger
```

The examples below write `speakwith-level-trigger` for short. Either run it by its full
path, or copy it somewhere on your `PATH`:

```sh
mkdir -p ~/.local/bin
cp macos/audio_level_monitor_v2/.build/release/speakwith-level-trigger ~/.local/bin/
export PATH="$HOME/.local/bin:$PATH"   # add this line to ~/.zshrc to make it stick
```

---

## First run

### 1. Check that your microphone is seen

```sh
speakwith-level-trigger --list-devices
```

You will get something like this:

```
Recording devices:
  * Wireless PRO RX                    2 channel(s)
    MacBook Pro Microphone             1 channel(s)
    Yamaha AG06MK2                     2 channel(s)

A '*' marks what --device "Wireless PRO RX" would pick.
```

The `*` shows which device the app will listen to. If your microphone has a different
name, note it down — you will pass it with `--device` in the next step.

### 1a. If your receiver sends timecode, check the channels

Some receivers, the Rode Wireless PRO among them, can send **timecode** alongside your
voice — on its own channel. Timecode is a continuous, very loud signal, so if the app
listened to that channel it would think you were talking forever and dictation would
never stop.

The app listens to **channel 0 only** by default, which is the voice channel on a Rode
receiver. Every channel is still shown in the meter, with a `*` beside the ones being
used, so you can see at a glance what each one carries:

```
14:37:55  *ch0  -75.4   ch1   -1.2  | peak  -75.0 dBFS  ██
```

Here channel 0 is the voice (quiet, around −75) and channel 1 is the timecode (pinned
near −1 and never moving). If yours is the other way round, or your transmitter is on
the second channel, pass the one you want:

```sh
speakwith-level-trigger --channels 1
```

A channel that sits at a loud, unchanging level while nobody is speaking is timecode.
Leave it out.

### 2. Allow microphone access

The first time you run the app for real, macOS asks for permission to use the
microphone. The request is made on behalf of **the app you launched it from** — usually
Terminal or iTerm — so that is the name you will see in the dialog. Say yes.

If you miss the dialog, or you said no by accident, you can set it later in
**System Settings → Privacy & Security → Microphone**, and switch on the app you launch
it from.

This permission is separate from SpeakWith's own microphone permission. Granting one
does not grant the other.

### 3. Start it

Open SpeakWith, then run:

```sh
speakwith-level-trigger --target download
```

`--target` tells it which copy of SpeakWith to drive. Pick the one that matches yours:

| Your SpeakWith                   | Use                     |
| -------------------------------- | ----------------------- |
| Bought and downloaded            | `--target download`     |
| Free trial                       | `--target trial`        |
| Mac App Store                    | `--target app-store`    |
| `SpeakWith Dev.app`              | `--target dev`          |
| A signed direct build            | `--target developer-id` |
| Built from Xcode (SpeakWith-DEBUG) | `--target debug`      |

When it starts, it tells you exactly which app it will talk to:

```
[14:37:43] Commands go to: /Applications/SpeakWith Dev/SpeakWith Dev.app · speakwith://
```

**If that line names the wrong app, point it at the right one by path:**

```sh
speakwith-level-trigger --app "/Applications/SpeakWith Dev/SpeakWith Dev.app"
```

`--app` always wins, and the URL scheme is read from the app itself, so it cannot go
astray. This matters when two copies are installed that report the same identifier to
macOS — picking by name alone is then a coin toss, and `--app` settles it. If you use
the tool often, make a shell alias:

```sh
alias swlevel='speakwith-level-trigger --app "/Applications/SpeakWith Dev/SpeakWith Dev.app"'
```

You will see a level reading several times a second, and a message whenever dictation is
started or stopped:

```
[09:14:02] Target: SpeakWith (bought and downloaded)
[09:14:02] Commands go to: /Applications/SpeakWith.app · speakwith://
[09:14:02] Threshold -60.0 dBFS · start after 0.00s of sound · stop after 2.00s of quiet
[09:14:02] Listening to 'Wireless PRO RX' · 2 channel(s), triggering on channel 0. Press Control-C to quit.
09:14:03  *ch0  -76.8   ch1   -1.2  | peak  -74.9 dBFS  ██
09:14:09  *ch0  -34.2   ch1   -1.2  | peak  -21.7 dBFS  ██████████████████████
[09:14:09] Sound (-21.7 dBFS) — starting dictation
[09:14:21] Quiet for 2.0s — stopping dictation
```

Press **Control-C** to quit. Quitting never changes what SpeakWith is doing — if a
dictation is in progress, it stays in progress.

---

## Choosing a threshold

The threshold is the level at which the app decides you are speaking, measured in dBFS
(a scale where 0 is the loudest the microphone can record, and more negative is
quieter). The default is **−60**.

Check the channels first. A threshold is meaningless if a timecode channel is being
measured, because that channel never drops — see
[If your receiver sends timecode](#1a-if-your-receiver-sends-timecode-check-the-channels).

**First, find your own numbers.** Watch the meter in three situations, with `--dry-run`
so nothing is started or stopped while you tune:

```sh
speakwith-level-trigger --target download --dry-run
```

1. **Transmitter off.** If the readings say `silent (no signal at all)`, your receiver
   sends literal silence when the transmitter is off, and any threshold will work for
   on/off switching.
2. **Transmitter on, but you are not speaking.** This is your quiet-room level. It
   depends on your room and your gain, so it is worth measuring rather than assuming.
3. **Speaking normally.** Usually −40 or louder.

**Then choose the behaviour you want:**

- **Stop during pauses in your speech** — set the threshold *between* your quiet-room
  reading (2) and your speaking level (3). For example, if the room reads −70 and you
  speak at −35, the default −60 already does this. A pause longer than `--silence-hold`
  then ends the dictation.
- **Start and stop with the transmitter switch only** — set the threshold *below* your
  quiet-room reading (2), so the level never falls under it while the transmitter is on:

  ```sh
  speakwith-level-trigger --threshold -75
  ```

  Dictation then runs from the moment you switch on until you switch off, pauses
  included.

If dictation never stops, your threshold is below your quiet-room level. Either raise it,
or treat it as the transmitter switch above — both are reasonable, as long as it is the
one you meant.

---

## Timing

Two settings control how eager the trigger is. In the GUI they are the rows
**Start dictating … s after you start speaking** and **Stop dictating … s after you stop
speaking**; on the command line:

- **`--sound-hold`** (default `0` seconds) — start dictating this many seconds after you
  start speaking. `0` starts the moment you speak. Raise it to a few tenths of a second
  if a door closing or a keyboard clack is setting it off.
- **`--silence-hold`** (default `2` seconds) — stop dictating this many seconds after you
  stop speaking. Raise it if normal pauses in your speech are cutting you off; lower it
  if you want it to let go sooner.

Each one restarts if the level crosses back: a word inside your quiet time cancels the
pending stop, and a dip below the threshold restarts the start timer.

```sh
speakwith-level-trigger --target download --sound-hold 0.3 --silence-hold 4
```

`--silence-hold` only bites when the threshold sits above your quiet-room level. If you
set it below that, as in the transmitter-switch option above, dictation ends when you
switch the transmitter off instead.

---

## All the options

| Option                   | What it does                                                        | Default            |
| ------------------------ | ------------------------------------------------------------------- | ------------------ |
| `-d`, `--device <name>`  | Microphone to listen to. Part of the name is enough.                | `Wireless PRO RX`  |
| `-c`, `--channels <list>`| Channels to listen to, from 0, comma separated. Keeps timecode out. | `0`                |
| `-t`, `--threshold <dB>` | Level at or above which you count as speaking, in dBFS.             | `-60`              |
| `--sound-hold <sec>`     | Seconds of sound before dictation starts.                           | `0`                |
| `--silence-hold <sec>`   | Seconds of quiet before dictation stops.                            | `2`                |
| `-i`, `--interval <ms>`  | How often the level is measured and printed.                        | `100`              |
| `--target <build>`       | Which SpeakWith to drive: `dev`, `download`, `trial`, `app-store`, `developer-id` or `debug`. | `dev` |
| `--app <path>`           | Send commands to exactly this app. Overrides `--target`.            | —                  |
| `--dry-run`              | Watch and print only; never start or stop SpeakWith.                | off                |
| `-q`, `--quiet`          | Hide the level readings; show only start and stop messages.         | off                |
| `-l`, `--list-devices`   | List recording devices and exit.                                    | —                  |
| `-h`, `--help`           | Show the built-in help.                                             | —                  |

---

## Troubleshooting

**“No recording device matches …”**
Run `--list-devices` and pass the name you see with `--device`, in quotes if it contains
spaces. The app also keeps waiting while the device is missing, so you can plug your
receiver in after starting it and it will pick it up.

**The meter sits at −120 and says “silent (no signal at all)”.**
No audio at all is reaching the app. Check that the transmitter is switched on and
paired, that the receiver is connected, and that you chose the right device.

**The meter never moves and macOS never asked for the microphone.**
Microphone permission was not granted. Open **System Settings → Privacy & Security →
Microphone** and switch on the app you launch this from (Terminal, iTerm, and so on),
then start it again.

**Dictation starts immediately and never stops.**
Almost always a timecode channel being measured. Look at the meter: a channel pinned at
a loud, unchanging level while nobody speaks is timecode, and it holds the level above
any threshold forever. Pass `--channels` with only your voice channel. Failing that,
your threshold is below your quiet-room level — see
[Choosing a threshold](#choosing-a-threshold).

**Dictation starts the first time and then stops responding.**
Switch off SpeakWith's own **Level Mode** (Settings → Audio Input). When that is on, the
recorder parks itself after quiet and ignores a start command until it is powered off
again, so the two level triggers work against each other. This tool replaces it.

**Dictation stops in the middle of a sentence.**
Raise `--silence-hold` (for example `--silence-hold 4`), or lower the threshold a little
so your softer words still count.

**Nothing happens when the level crosses, or the wrong app opens.**
Read the `Commands go to:` line it prints at startup. If that is not the app you meant,
pass `--app` with the path to the right one. A command sent to a build you do not have
goes nowhere, and two installed copies can report the same identifier to macOS, in which
case only `--app` is reliable. `--dry-run` prints the command and its destination without
sending anything.

**It does not react to my transmitter at all, but the meter is moving.**
The transmitter is probably on the channel you are not measuring. Pass
`--channels 1` (or `--channels 0,1` to watch both while you work out which is which).

---

## Good to know

- The microphone stays open for the whole time the app is running, including while
  SpeakWith is recording. That is deliberate: the meter keeps working so you can see
  what the trigger is reacting to.
- Only the channels marked `*` in the meter decide anything. The others are printed for
  information, so you can tell voice from timecode at a glance.
- The start and stop commands are safe to repeat. If SpeakWith is already dictating, a
  second start command does nothing.
- If your receiver is unplugged, or another app reconfigures the audio system, the app
  rebuilds its connection and carries on. It will not stop a dictation that is under way
  just because the audio hiccuped.
- Quitting the app leaves SpeakWith exactly as it is.

## How it reaches SpeakWith

It hands SpeakWith a URL — `speakwith://live-dictation/start` to begin and
`speakwith://live-dictation/power-off` to stop and release the microphone. Those are
SpeakWith's own automation commands, the same ones a shortcut or an AppleScript would
use.

Two details that are easy to get wrong, and that this tool gets right:

**It addresses SpeakWith by its file path, not by its identifier.** Several installed
builds can report the same bundle identifier — on this Mac the development build and
the plain download both do — so asking macOS to open a URL "in SpeakWith" is a coin
toss between them, and the losing case is silent: the command lands in an app you are
not looking at. The URL scheme is read out of the chosen app's own `Info.plist` too,
because the DEBUG build registers `speakwith-debug` rather than `speakwith`.

**It does not take focus.** The obvious implementation is `/usr/bin/open -g`, where
`-g` means "do not bring the application to the foreground". For URL delivery that flag
turns out to be advisory: until 2026-12-09 this tool used it, and window focus flipped
to the terminal and then to SpeakWith on every single trigger — several times a minute,
over whatever you were actually typing into. It now calls `NSWorkspace` directly with
`activates = false`, which is the documented way to say the same thing and is honoured.
That also removes the `open` subprocess, which was a second app-launching process being
started ten times a second's worth of triggers.
