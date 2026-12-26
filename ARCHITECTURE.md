# Architecture

A map for someone reading the code for the first time. The [README](README.md) says what the app does and how to build it; this file says where each decision lives and in what order to read.

## The shape in one paragraph

One window, one audio thread, one channel between them. The window (React) sends commands and draws frames; it holds no trigger state. The audio thread owns the microphone stream, measures the level ten times a second, asks a pure state machine whether that level means "start" or "stop", and sends SpeakWith a URL when it does.

```
src/App.tsx ── invoke ──▶ lib.rs commands ── mpsc Cmd ──▶ audio::run
                                                              │  every 100 ms
sleep.rs ── EnterQuiet / LeaveQuiet ─────────────────────▶ Session::tick
                                                              │
                                              latch::Latch::tick ──▶ dispatch::send ──▶ speakwith://…
                                                              │
src/App.tsx ◀── "level" event (LevelFrame) ───────────────────┘
```

## Reading order

Open `src-tauri/src`, not `cpal-patched`. The product is about 4,300 lines of Rust, tests included, and 1,400 of TypeScript; `cpal-patched/` is a vendored audio library (see [cpal-patched/VENDOR.md](cpal-patched/VENDOR.md)).

1. **[README.md](README.md)** — what the user sees, and the two URLs that are ever sent.
2. **`src-tauri/src/latch.rs`** — the trigger itself. Pure: a level and a clock in, an optional verb out. No audio, no I/O. If you read one file, read this one.
3. **`src-tauri/src/protocol.rs`** — everything that crosses a boundary: `Cmd` (in), `LevelFrame` and `TriggerState` (out), and the quiet vocabulary. `src/types.ts` is its hand-written TypeScript mirror.
4. **`src-tauri/src/audio.rs`**, starting at `run` — the loop. `Session::tick` is one interval: find the device, drain the meter, tick the latch, build the frame.
5. **`src-tauri/src/dispatch.rs`** — how a verb becomes a `speakwith://` URL delivered to one chosen build of SpeakWith.
6. **`src-tauri/src/sleep.rs`** — why the microphone closes when the Mac sleeps, and why that code cannot live inside `audio`.
7. **`src/App.tsx`** — the window. Renders `LevelFrame`, sends commands, decides nothing.

The supporting modules, when you need them:

| file | what it owns |
|---|---|
| `src-tauri/src/lib.rs` | The Tauri shell: the command handlers and `run`, the composition root that starts the audio thread |
| `src-tauri/src/stream.rs` | The only code that talks to cpal: resolve a device name, build and start the input stream |
| `src-tauri/src/meter.rs` | RMS and peak per channel, the floor/speech percentiles, timecode-channel detection |
| `src-tauri/src/settings.rs` | `~/.config/speakwith/level_trigger.json` |
| `src-tauri/src/slots.rs` | Reading SpeakWith's saved Mic A / Mic B from its defaults domain |
| `src/useAutoSize.ts` | Window height follows content until the user resizes by hand |
| `src/controls/` | The five controls, one file each |

## Two constraints that explain the layout

**`cpal::Stream` is `!Send`.** It must be created and dropped on one thread. So the stream is not Tauri state; it lives on a dedicated thread (`level-trigger-audio`), and everything else talks to that thread through an `mpsc` channel. The `recv_timeout` on that channel is also the 10 Hz tick, so there is no second timer.

**Sleep notifications need a run loop; the audio thread has none.** `sleep.rs` observes them on the main thread and posts `EnterQuiet` / `LeaveQuiet` onto the same channel the window uses. That keeps the stream drop on the thread that owns the stream.

## Switch and trigger

Both words appear, on purpose.

| | name | why |
|---|---|---|
| Product, window title, `.app` | SpeakWith Level **Switch** | What people install: an on/off |
| Mechanism in the code | **trigger**, latch | A rising level starts dictation, a falling level stops it |
| Cargo package and binary | `speakwith-level-trigger-gui` | The Makefile's quit-and-wait loop matches this process name |
| Library crate | `level_trigger_lib` | Imported by `main.rs` and the integration test |
| Bundle identifier | `com.ikisystems.speakwith.leveltrigger` | macOS keys the microphone grant to it; a new id is a new client and a new prompt |
| Settings file | `~/.config/speakwith/level_trigger.json` | Renaming it would drop every user's saved choices |
| Audio thread | `level-trigger-audio` | Shows up in samples and crash logs |
| Notification names | `com.speakwith.LevelTrigger.quiet` / `.resume` | Sleep scripts already post them |

The identifiers in the lower rows are stable interfaces. Renaming them to match the product name would break something a user or a script depends on, so they stay.

## Tests

Decision logic is tested in Rust, next to the code it tests: each module ends with a `#[cfg(test)] mod tests`. The comments in those tests state the failure each one pins.

`src-tauri/tests/tick_loop.rs` is the one integration test. It runs the real `audio::run` loop with no device present and checks that frames keep arriving at the tick rate. It is a separate test binary because it times itself, and the unit tests that enumerate Core Audio devices would starve it.

```sh
make test            # cargo test: unit tests and tick_loop
npx tsc --noEmit     # typecheck the window; make test does not do this
```

There is no JavaScript test runner. The window computes nothing about the trigger, so there is no decision there to test.
