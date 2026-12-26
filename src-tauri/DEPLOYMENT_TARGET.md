# The `can't find crate for <proc-macro>` build failure

If `cargo tauri build` fails with a page of these:

```
error[E0463]: can't find crate for `phf_macros`
error[E0463]: can't find crate for `time_macros`
error[E0463]: can't find crate for `derive_more_impl`
error: cannot determine resolution for the import     (x10)
```

**the `E0463`s are a red herring** — those crates compiled successfully a few lines earlier in
the same log. Scroll up for the one line that matters, which appears once, above a dozen
others:

```
error: …/libserde_derive-….dylib: dlopen(…, 0x0005):
       (mis-aligned LINKEDIT string pool, fileOffset=0x002DAD7C)
```

Proc-macro crates are **host** artifacts: `.dylib`s that `rustc` must `dlopen` on this machine
*during* compilation. An old `MACOSX_DEPLOYMENT_TARGET` makes the linker emit ones dyld then
refuses as malformed.

## The cause

Tauri exports `bundle.macOS.minimumSystemVersion` as `MACOSX_DEPLOYMENT_TARGET` for the whole
cargo build, and cargo passes it to every crate — proc macros included. Measured on host
macOS 27.2 (Darwin 27.2.0), rustc 1.91.0, tauri 2.12.5, 2026-12-09, in a **fresh target dir
each time**:

| `MACOSX_DEPLOYMENT_TARGET` | result |
|---|---|
| `13.0` (what `minimumSystemVersion: "13.0"` set) | fails |
| `15.0` | fails |
| `26.0` | builds |
| unset (Tauri's own default) | builds |

That is why `tauri.conf.json` carries **no** `minimumSystemVersion` and the bundle's floor is
declared as `LSMinimumSystemVersion` in `Info.plist` instead: that key is Launch Services
metadata and never reaches the compiler. Do not reintroduce `minimumSystemVersion` expecting it
to be equivalent.

## Why it survives a rebuild — and the trap that makes it look like a second cause

**`MACOSX_DEPLOYMENT_TARGET` is not part of cargo's fingerprint.** Changing it invalidates
nothing, so once a bad dylib is in the target dir every later build silently reuses it and
fails identically no matter what you set — or unset. Recovery needs a `cargo clean` or a fresh
target dir, not merely a changed config.

This is one cause with a sticky cache, and it is easy to mis-read as two. The sequence that
misled this session, recorded so nobody re-derives it:

- A failure *after* `cargo clean --release` looked like proof that a release-only clean is too
  weak. It was not: that build still had `minimumSystemVersion: 13.0` in the config, so it is
  the same cause recurring in a cleaned directory.
- A plain `cargo build --release` that failed in `target/` looked like proof the Tauri env was
  irrelevant. It was not: the directory was already poisoned.
- **The useful rule: any experiment here must use a fresh target dir, or it measures the cache
  instead of the change.** Whether `cargo clean --release` alone suffices was never tested with
  the key removed, so this file does not claim either way.

## What was ruled out

- **Not the external volume.** A build in a fresh target dir on an external volume succeeds.
- **Not disk space** (1.0 TiB free), and **not a Homebrew linker on `PATH`** — the fresh-dir
  failures at 13.0 and 15.0 happened with only `~/.cargo/bin` prepended.
