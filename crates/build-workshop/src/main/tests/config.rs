//! Unit tests for the per-platform Tauri configs.

use serde_json::Value;

use super::*;
use crate::bundle::Platform;

fn tauri_config(name: &str) -> Value {
    let path = repository_root().join("crates").join("workshop").join(name);
    let text = std::fs::read_to_string(&path).expect("Tauri config");
    serde_json::from_str(&text).expect("Tauri config JSON")
}

#[test]
fn base_config_sets_product_name_without_updater_or_nsis() {
    let base = tauri_config("tauri.conf.json");
    assert_eq!(
        base["productName"],
        Value::String("Runvil Workshop".to_owned())
    );
    assert_eq!(
        base["mainBinaryName"],
        Value::String("rv-workshop".to_owned())
    );
    assert_eq!(base["bundle"].get("targets"), None);
    assert_eq!(base["bundle"].get("externalBin"), None);
    assert_eq!(base["bundle"].get("createUpdaterArtifacts"), None);
    assert_eq!(base["bundle"].get("windows"), None);
    assert_eq!(base.get("plugins"), None);

    let workshop = repository_root().join("crates").join("workshop");
    for retired in [
        "tauri.unsigned.conf.json",
        "tauri.windows.conf.json",
        "installer.nsi",
    ] {
        assert!(
            !workshop.join(retired).exists(),
            "{retired} should be retired"
        );
    }
}

#[test]
fn unix_platforms_select_their_tauri_bundle_formats_without_external_binaries() {
    for (file, target) in [
        ("tauri.macos.conf.json", "aarch64-apple-darwin"),
        ("tauri.linux.conf.json", "x86_64-unknown-linux-gnu"),
    ] {
        let config = tauri_config(file);
        let platform = Platform::from_triple(target).expect("platform");
        assert_eq!(
            config["bundle"]["targets"],
            serde_json::json!([platform.tauri_bundle().expect("Tauri bundle format")]),
            "{file}"
        );
        assert_eq!(config["bundle"].get("externalBin"), None, "{file}");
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
