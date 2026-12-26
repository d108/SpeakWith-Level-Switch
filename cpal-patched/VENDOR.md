# Why this directory is here

This is a vendored copy of [cpal](https://github.com/RustAudio/cpal) 0.17.3, the Rust audio I/O library, with one change. It is not part of the product's own source. If you are reading SpeakWith Level Switch to understand it, start at [../ARCHITECTURE.md](../ARCHITECTURE.md) and open `../src-tauri/src`.

## The change

`src/host/coreaudio/macos/mod.rs`, in `DisconnectManager::new`: the two threads it spawns each call `pthread_set_qos_class_self_np` to run at `QOS_CLASS_USER_INTERACTIVE`. One thread owns the device-is-alive property listener; the other handles the disconnect events it reports.

The app needs this when a radio receiver sleeps or is unplugged. The cpal published on crates.io does not carry the fix, which is why the app depends on this copy by path (`cpal = { path = "../cpal-patched" }` in `src-tauri/Cargo.toml`) and not on the registry version.

Everything else is upstream 0.17.3. `README.md` in this directory is upstream's own text.

## License

Apache-2.0, as upstream. The full text is in [LICENSE](LICENSE). The app itself is MIT; see [../NOTICE](../NOTICE).

## Keeping it

- Do not reformat or edit files under `src/`. A diff against upstream 0.17.3 should show the QoS change and nothing else.
- To move to a newer cpal, replace this directory with the new upstream release and reapply the change, or drop the directory if upstream has taken the fix.
