# build-workshop

This crate is `cargo workshop`, the one build path for Workshop. It builds Workshop for development, and it builds the platform bundle that each Runvil Suite installer is made from. The installers and updates are managed in [cppalliance/runvil](https://github.com/cppalliance/runvil), which holds the installer definitions, the install tests, and the release workflow.

## Modes

- `cargo workshop [--release] [--target <triple>]` builds Workshop with Cargo.
- `cargo workshop bundle [--target <triple>]` builds one platform's release bundle and prints the bundle's directory.

`cargo workshop --help` prints the full usage.

## Statically linked Plugins

Workshop links the five first-party Plugins from [cppalliance/runvil-core](https://github.com/cppalliance/runvil-core) statically into the binary (pinned by commit in the root `Cargo.toml`):

- The std Plugin holds the file tools.
- The bashkit Plugin holds the virtual bash shell.
- The terminal Plugin holds the sandboxed native terminal.
- The web Plugin holds the web fetch and search tools.
- The mcp Plugin connects to configured MCP servers.

Check the loaded Plugins with `target/debug/rv-workshop --plugins`.

## Building a bundle

Every platform needs Node 22 and the UI install (`npm ci --prefix ui`), which provides `esbuild` for the UI build and (on macOS and Linux) the pinned Tauri CLI:

```text
npm ci --prefix ui
```

The bundle lands in `target/<triple>/release/bundle/<windows|macos|appimage>/`. The build clears that directory first, so it holds one build's files, and prints it last as `bundle: <path>`:

- Windows, `bundle/windows/`: plain release binary `rv-workshop.exe` built directly with `cargo build --locked --release -p workshop --target <triple>`.
- macOS, `bundle/macos/`: `Runvil Workshop.app` built via the Tauri CLI (`--bundles app`).
- Linux, `bundle/appimage/`: `Runvil Workshop` AppImage built via the Tauri CLI (`--bundles appimage`), beside its `.AppDir` tree.

Linux also needs Tauri's build packages, the GStreamer plugins the AppImage bundles, and `patchelf`. On Ubuntu:

```text
gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-pulseaudio
gstreamer1.0-alsa patchelf
libwebkit2gtk-4.1-dev libssl-dev librsvg2-dev xdg-utils
```

Where FUSE is unavailable, such as in a container, set `APPIMAGE_EXTRACT_AND_RUN=1` so Tauri's AppImage tools run without it.
