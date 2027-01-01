# Workshop desktop app

This crate is the Workshop desktop app, `rv-workshop`: a Tauri window around Workshop's server and page. The built-in Rust `chat` agent routes model discovery and inference through the shared `runvil serve` daemon. Configure your provider with `runvil login`, refresh the model list in Workshop, then select a chat model.

## How it ships

`cargo workshop bundle` builds the platform bundle for the Runvil Suite release workflow in [cppalliance/runvil](https://github.com/cppalliance/runvil):

- Windows: the plain `rv-workshop.exe` release binary.
- macOS: `Runvil Workshop.app`.
- Linux: the Runvil Workshop AppImage.

Updates are delivered through the Runvil Suite installer and maintenance flow in [cppalliance/runvil](https://github.com/cppalliance/runvil).

## Plugins

Workshop statically links the five first-party Plugins from [cppalliance/runvil-core](https://github.com/cppalliance/runvil-core) (pinned by commit in the root `Cargo.toml`):

- `bashkit`: virtual bash shell (`Shell`).
- `mcp`: configured MCP servers.
- `std`: file tools (`Read`, `ListDir`, `Grep`, `Write`, `StrReplace`, `Delete`).
- `terminal`: sandboxed native terminal (`exec_command`, `write_stdin`).
- `web`: web fetch and search (`web_fetch`, `web_search`).

`[agents] plugins` in `workshop.toml` may optionally name a directory of additional dynamic-library Plugins to load alongside the linked ones.

`rv-workshop --plugins` prints each loaded Plugin's name and version and exits. It reports any optional library load failures on stderr.

## Building

`cargo workshop` builds this app for development, and `cargo workshop bundle` builds one platform's release bundle. [The build guide](../build-workshop/README.md) covers both.
