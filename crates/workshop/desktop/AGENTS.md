# workshop

- Unsafe is confined to the Windows bridge (`src/bridge.rs`): dense working COM with documented failure modes and the crate's only unsafe code; its module-level `#[expect(unsafe_code)]` is deliberate. No other module contains unsafe code.
- The server handles direct inference with the credentials configured by `runvil login`. Keep the shared Runvil state directory intact when uninstalling Workshop. The Windows option to delete app data covers the Tauri directories for this bundle.
- `tauri.unsigned.conf.json` is for local builds without `--sign` only; every CI build signs.
- Workshop statically links all five first-party Plugins (bashkit, mcp, std, terminal, and web) and loads them for every chat. `runvil-workshop --plugins` reports all loaded Plugins and their versions.
