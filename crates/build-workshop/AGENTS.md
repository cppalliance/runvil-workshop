# build-workshop

- The build mode builds Workshop with Cargo. The `bundle` mode builds one platform's Tauri bundle and prints `target/<triple>/release/bundle/<nsis|macos|appimage>`. The release workflow and install tests live in `cppalliance/runvil`.
- The server dependencies build the std, bashkit, and web Plugins as dynamic libraries. `src/main/plugin.rs` places them beside Workshop in development and checks the macOS and Linux bundle trees. The Windows installer takes them directly from `deps`.
- Keep the locations in `src/main/plugin.rs` in sync with Workshop's runtime lookup and the Windows template. `src/main/tests/config.rs` checks the Windows payload, and CI runs `runvil-workshop --plugins` on the development build.
