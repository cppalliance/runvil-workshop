# Workshop desktop app

This crate is the Workshop desktop app, `runvil-workshop`: a Tauri window around Workshop's server and page. The built-in Rust `chat` agent uses direct inference. Configure your provider with `runvil login`, refresh the model list in Workshop, then select a chat model.

## How it ships

`cargo workshop bundle` builds the platform bundle for the release workflow in [cppalliance/runvil](https://github.com/cppalliance/runvil).

- Windows: the NSIS setup, built from `installer.nsi`, installs Workshop and its Plugins into `%LOCALAPPDATA%\Runvil` by default. The uninstall option to delete app data clears Workshop's Tauri directories and preserves the shared Runvil CLI state.
- macOS: the bundle is `Runvil.app`.
- Linux: the bundle is a Runvil AppImage.

## Plugins

Each new chat loads the library Plugins in the configured directory. The directory is named `plugins` and ships with Workshop itself, so whatever replaces Workshop replaces its Plugins too:

- Windows: beside `runvil-workshop.exe`.
- macOS: inside the bundle, at `Runvil.app/Contents/Resources/plugins`.
- Linux: inside the AppImage, at `usr/lib/runvil/plugins`.

`[agents] plugins` in `workshop.toml` names another directory instead.

Each installer puts three libraries there, each from a repository of its own, pinned by commit in the root `Cargo.toml`:

- The std Plugin, which holds the file tools: `plugin_std.dll`, `libplugin_std.dylib`, or `libplugin_std.so`, from [cppalliance/runvil-plugin-std](https://github.com/cppalliance/runvil-plugin-std).
- The bashkit Plugin, which holds the shell: `plugin_bashkit.dll`, `libplugin_bashkit.dylib`, or `libplugin_bashkit.so`, from [cppalliance/runvil-plugin-bashkit](https://github.com/cppalliance/runvil-plugin-bashkit).
- The web Plugin, which holds the web tools: `plugin_web.dll`, `libplugin_web.dylib`, or `libplugin_web.so`, from [cppalliance/runvil-plugin-web](https://github.com/cppalliance/runvil-plugin-web).

If a library fails to load, Workshop reports the failure when preparing chat tools.

`runvil-workshop --plugins` prints each loaded library Plugin's name and version and exits. It reports library load failures on stderr. The mcp Plugin is compiled into Workshop, so the list covers only the three dynamic libraries in a standard install.

## Updates

Workshop checks for an update a few seconds after it starts and from Help, About, through the Tauri updater and the `latest.json` on the `workshop-latest` release, whose files are signed. On macOS and Linux it replaces its own `.app` or AppImage. On Windows it runs the new setup.

An update replaces the Plugin directory with Workshop on every platform, because the directory sits inside what the updater replaces: the `.app`, the AppImage, or the files the Windows setup installs. A Plugin loads only in a Workshop that speaks its exact contract version, so the two must change together.

## Building

`cargo workshop` builds this app for development, and `cargo workshop bundle` builds one platform's Tauri bundle. [The build guide](../../build-workshop/README.md) covers both.
