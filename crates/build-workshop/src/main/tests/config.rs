//! Unit tests for the per-platform Tauri configs.

use serde_json::Value;

use super::*;
use crate::bundle::Platform;

fn tauri_config(name: &str) -> Value {
    let path = repository_root()
        .join("crates")
        .join("workshop")
        .join("desktop")
        .join(name);
    let text = std::fs::read_to_string(&path).expect("Tauri config");
    serde_json::from_str(&text).expect("Tauri config JSON")
}

#[test]
fn each_platform_selects_its_installer_format_without_external_binaries() {
    let base = tauri_config("tauri.conf.json");
    assert_eq!(base["bundle"].get("targets"), None);
    assert_eq!(base["bundle"].get("externalBin"), None);
    for (file, target) in [
        ("tauri.windows.conf.json", "x86_64-pc-windows-msvc"),
        ("tauri.macos.conf.json", "aarch64-apple-darwin"),
        ("tauri.linux.conf.json", "x86_64-unknown-linux-gnu"),
    ] {
        let config = tauri_config(file);
        let platform = Platform::from_triple(target).expect("platform");
        assert_eq!(
            config["bundle"]["targets"],
            serde_json::json!([platform.bundle()]),
            "{file}"
        );
        assert_eq!(config["bundle"].get("externalBin"), None, "{file}");
    }
}

#[test]
fn windows_installs_and_removes_exactly_the_shipped_libraries() {
    let template = tauri_config("tauri.conf.json")["bundle"]["windows"]["nsis"]["template"]
        .as_str()
        .expect("NSIS template")
        .to_owned();
    let installer = std::fs::read_to_string(
        repository_root()
            .join("crates/workshop/desktop")
            .join(template),
    )
    .expect("NSIS installer");
    let libraries = plugin::library_names("x86_64-pc-windows-msvc");
    for prefix in [r#"File "/oname=plugins\"#, r#"Delete "$INSTDIR\plugins\"#] {
        let files: Vec<_> = installer
            .lines()
            .filter_map(|line| line.trim().strip_prefix(prefix))
            .map(|file| file.split_once('"').expect("quoted library path").0)
            .collect();
        assert_eq!(files, libraries, "{prefix}");
    }
}

#[test]
fn the_appimage_bundles_the_gstreamer_plugins_beside_the_core_webkit_brings() {
    let linux = tauri_config("tauri.linux.conf.json");
    assert_eq!(
        linux["bundle"]["linux"]["appimage"]["bundleMediaFramework"],
        Value::Bool(true)
    );
}
