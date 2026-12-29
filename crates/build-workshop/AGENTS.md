# build-workshop

- The build mode builds Workshop with Cargo. The `bundle` mode builds one platform's Tauri bundle and prints `target/<triple>/release/bundle/<nsis|macos|appimage>`. The release workflow and install tests live in `cppalliance/runvil`.
- All five first-party Plugins link statically into Workshop, so neither build mode copies or bundles separate dynamic libraries. `src/main/tests/config.rs` checks the Windows template, and CI runs `runvil-workshop --plugins` on the development build.
