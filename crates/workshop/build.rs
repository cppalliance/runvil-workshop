//! Expose the desktop commands to Tauri's generated app manifest.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "desktop_update_supported",
            "desktop_relaunch",
            "quit",
        ]),
    ))?;
    Ok(())
}
