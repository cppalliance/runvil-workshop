# Workshop desktop app

This crate is the Workshop desktop app, `rv-workshop`: a Tauri window around Workshop's server and page. The built-in Rust `chat` agent routes model discovery and inference through the shared `runvil serve` daemon. Configure your provider with `runvil login`, refresh the model list in Workshop, then select a chat model.

## How it ships

`cargo workshop bundle` builds the platform bundle for the release workflow in [cppalliance/runvil](https://github.com/cppalliance/runvil).

- Windows: the NSIS setup, built from `installer.nsi`, installs Workshop and its Plugins into `%LOCALAPPDATA%\Runvil` by default. The uninstall option to delete app data clears Workshop's Tauri directories and preserves the shared Runvil CLI state.
- macOS: the bundle is `Runvil.app`.
- Linux: the bundle is a Runvil AppImage.

## Plugins

Workshop statically links the five first-party Plugins from [cppalliance/runvil-core](https://github.com/cppalliance/runvil-core) (pinned by commit in the root `Cargo.toml`):

- `bashkit`: virtual bash shell (`Shell`).
- `mcp`: configured MCP servers.
- `std`: file tools (`Read`, `ListDir`, `Grep`, `Write`, `StrReplace`, `Delete`).
- `terminal`: sandboxed native terminal (`exec_command`, `write_stdin`).
- `web`: web fetch and search (`web_fetch`, `web_search`).

`[agents] plugins` in `workshop.toml` may optionally name a directory of additional dynamic-library Plugins to load alongside the linked ones.

`rv-workshop --plugins` prints each loaded Plugin's name and version and exits. It reports any optional library load failures on stderr.

## Updates

Workshop checks for an update a few seconds after it starts and from Help, About, through the Tauri updater and the `latest.json` on the `workshop-latest` release, whose files are signed. On macOS and Linux it replaces its own `.app` or AppImage. On Windows it runs the new setup.

## Building

`cargo workshop` builds this app for development, and `cargo workshop bundle` builds one platform's Tauri bundle. [The build guide](../build-workshop/README.md) covers both.
