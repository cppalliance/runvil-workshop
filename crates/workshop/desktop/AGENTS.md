# workshop

- Unsafe is confined to the Windows bridge (`src/bridge.rs`): dense working COM with documented failure modes and the crate's only unsafe code; its module-level `#[expect(unsafe_code)]` is deliberate. No other module contains unsafe code.
- The server handles direct inference with the credentials configured by `runvil login`. Keep the shared Runvil state directory intact when uninstalling Workshop. The Windows option to delete app data covers the Tauri directories for this bundle.
- `tauri.unsigned.conf.json` is for local builds without `--sign` only; every CI build signs.
- Workshop loads the std, bashkit, and web Plugins as dynamic libraries from `plugins` beside Workshop on Windows and in development, and inside the macOS bundle and AppImage. Keep the runtime lookup, `installer.nsi`, `crates/build-workshop/src/main/plugin.rs`, the server's test fixtures, and the install tests in `cppalliance/runvil` in sync. `runvil-workshop --plugins` reports which libraries loaded.
