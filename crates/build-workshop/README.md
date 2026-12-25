# build-workshop

This crate is `cargo workshop`, the one build path for Workshop. It builds Workshop for development, and it builds the Tauri bundle that each platform's installer is made from. The installers are built from that bundle in [cppalliance/runvil](https://github.com/cppalliance/runvil), which holds the Qt IFW definition, the install tests, and the release workflow.

## Modes

- `cargo workshop [--release] [--target <triple>]` builds Workshop with Cargo and copies the three library Plugins into `plugins` beside the executable.
- `cargo workshop bundle [--target <triple>] [--sign]` builds one platform's bundle in release with the Tauri CLI and prints the bundle's directory.

`cargo workshop --help` prints the full usage.

## The Plugins Workshop ships

Three library Plugins ship with Workshop, each a dynamic library whose code is in a repository of its own, pinned by commit in the root `Cargo.toml`:

- The std Plugin, from [cppalliance/runvil-plugin-std](https://github.com/cppalliance/runvil-plugin-std), holds the file tools. Its library is `plugin_std.dll`, `libplugin_std.so`, or `libplugin_std.dylib`.
- The bashkit Plugin, from [cppalliance/runvil-plugin-bashkit](https://github.com/cppalliance/runvil-plugin-bashkit), holds the shell. Its library is `plugin_bashkit.dll`, `libplugin_bashkit.so`, or `libplugin_bashkit.dylib`.
- The web Plugin, from [cppalliance/runvil-plugin-web](https://github.com/cppalliance/runvil-plugin-web), holds the web tools. Its library is `plugin_web.dll`, `libplugin_web.so`, or `libplugin_web.dylib`.

The Workshop server depends on `workshop-plugin-std`, `workshop-plugin-bashkit`, and `workshop-plugin-web`, so Cargo writes all three libraries to `deps` in the profile's directory. Both modes take the libraries from there. Plain `cargo run -p workshop` skips the copy step. Run `cargo workshop` before the first launch and after a library or contract change. Check the loaded libraries with `target/debug/runvil-workshop --plugins`.

`LIBRARIES` in `src/main/plugin.rs` names the libraries. The Windows installer and the install tests in `cppalliance/runvil` use the same names. On macOS and Linux the build checks the files Tauri copied into Workshop's bundle, so an incomplete bundle fails the build.

## Building a bundle

Every platform needs Node 22 and the UI install, which brings the pinned Tauri CLI:

```text
npm ci --prefix crates/workshop
```

The bundle lands in Tauri's bundle directory for the platform, `target/<triple>/release/bundle/<nsis|macos|appimage>/`. The build clears that directory first, so it holds one build's files, and prints it last as `bundle: <path>`:

- Windows, `bundle/nsis/`: Tauri builds `Runvil_<version>_x64-setup.exe` from `crates/workshop/desktop/installer.nsi`. The setup installs `plugins\plugin_std.dll`, `plugins\plugin_bashkit.dll`, and `plugins\plugin_web.dll` beside Workshop. The setup is Workshop's updater file, so `--sign` adds only its `.sig`.
- macOS, `bundle/macos/`: `Runvil.app`, with the libraries in `Contents/Resources/plugins`. `--sign` adds the updater file `Runvil.app.tar.gz` and `Runvil.app.tar.gz.sig`.
- Linux, `bundle/appimage/`: `Runvil_<version>_<amd64|aarch64>.AppImage`, with the libraries in `usr/lib/runvil/plugins`, beside `Runvil.AppDir`, the tree Tauri built it from. The AppImage is Workshop's updater file, so `--sign` adds only its `.sig`.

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
