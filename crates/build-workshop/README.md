# build-workshop

This crate is `cargo workshop`, the one build path for Workshop. It builds Workshop for development, and it builds the Tauri bundle that each platform's installer is made from. The installers are built from that bundle in [cppalliance/runvil](https://github.com/cppalliance/runvil), which holds the Qt IFW definition, the install tests, and the release workflow.

## Modes

- `cargo workshop [--release] [--target <triple>]` builds Workshop with Cargo.
- `cargo workshop bundle [--target <triple>] [--sign]` builds one platform's bundle in release with the Tauri CLI and prints the bundle's directory.

`cargo workshop --help` prints the full usage.

## Statically linked Plugins

Workshop links the five first-party Plugins from [cppalliance/runvil-core](https://github.com/cppalliance/runvil-core) statically into the binary (pinned by commit in the root `Cargo.toml`):

- The std Plugin holds the file tools.
- The bashkit Plugin holds the virtual bash shell.
- The terminal Plugin holds the sandboxed native terminal.
- The web Plugin holds the web fetch and search tools.
- The mcp Plugin connects to configured MCP servers.

Check the loaded Plugins with `target/debug/runvil-workshop --plugins`.

## Building a bundle

Every platform needs Node 22 and the UI install, which brings the pinned Tauri CLI:

```text
npm ci --prefix crates/workshop
```

The bundle lands in Tauri's bundle directory for the platform, `target/<triple>/release/bundle/<nsis|macos|appimage>/`. The build clears that directory first, so it holds one build's files, and prints it last as `bundle: <path>`:

- Windows, `bundle/nsis/`: Tauri builds `Runvil_<version>_x64-setup.exe` from `crates/workshop/desktop/installer.nsi`. The setup is Workshop's updater file, so `--sign` adds only its `.sig`.
- macOS, `bundle/macos/`: `Runvil.app`. `--sign` adds the updater file `Runvil.app.tar.gz` and `Runvil.app.tar.gz.sig`.
- Linux, `bundle/appimage/`: `Runvil_<version>_<amd64|aarch64>.AppImage`, beside `Runvil.AppDir`, the tree Tauri built it from. The AppImage is Workshop's updater file, so `--sign` adds only its `.sig`.

Linux also needs Tauri's build packages, the GStreamer plugins the AppImage bundles, and `patchelf`. On Ubuntu:

```text
gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-pulseaudio
gstreamer1.0-alsa patchelf
libwebkit2gtk-4.1-dev libssl-dev librsvg2-dev xdg-utils
```

Where FUSE is unavailable, such as in a container, set `APPIMAGE_EXTRACT_AND_RUN=1` so Tauri's AppImage tools run without it.

### Signing

Without `--sign`, the build applies `crates/workshop/desktop/tauri.unsigned.conf.json` and makes no updater files. With it, `tauri build` signs Workshop's updater files with the minisign key in `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. For a local try, make a throwaway key:

```text
node crates/workshop/node_modules/@tauri-apps/cli/tauri.js signer generate --ci -w <dir>/run.key
```

Installed copies trust only the release key, so files signed with any other key never install as an update.
