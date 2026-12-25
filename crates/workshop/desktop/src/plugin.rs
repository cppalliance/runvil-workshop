//! Library Plugins ship with Workshop. The updater replaces the whole
//! macOS bundle or Linux AppImage, so both keep their Plugins inside.
//! Windows installations and development builds keep them beside the executable.

use std::env;
use std::path::{Path, PathBuf};

const PLUGIN_DIR_NAME: &str = "plugins";
const MACOS_PLUGIN_PARENT: &str = "Resources";
const APPIMAGE_PLUGIN_PARENT: &str = "usr/lib/runvil";

/// Names the installation's Plugin directory even if it has not been created.
pub(crate) fn installed_plugin_dir(exe: &Path) -> Option<PathBuf> {
    plugin_dir(
        env::consts::OS,
        exe,
        env::var_os("APPIMAGE").as_deref().map(Path::new),
        env::var_os("APPDIR").as_deref().map(Path::new),
    )
}

fn plugin_dir(
    os: &str,
    exe: &Path,
    appimage: Option<&Path>,
    appdir: Option<&Path>,
) -> Option<PathBuf> {
    let beside = exe.parent()?;
    let inside = match os {
        "macos" => bundle_contents(exe).map(|contents| contents.join(MACOS_PLUGIN_PARENT)),
        // The executable runs from usr/bin inside the mount.
        "linux" if running_appimage(exe, appimage, appdir) => beside
            .parent()
            .and_then(Path::parent)
            .map(|mount| mount.join(APPIMAGE_PLUGIN_PARENT)),
        _ => None,
    };
    Some(inside.as_deref().unwrap_or(beside).join(PLUGIN_DIR_NAME))
}

/// Recognize `<name>.app/Contents/MacOS/<exe>` even after a bundle rename.
fn bundle_contents(exe: &Path) -> Option<&Path> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundled = macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && contents.parent()?.extension()? == "app";
    bundled.then_some(contents)
}

/// A launcher may pass on its own AppImage environment. Only trust an
/// absolute mount containing this executable. The runtime may leave
/// symlinks in APPDIR while `current_exe` resolves them.
fn running_appimage(exe: &Path, appimage: Option<&Path>, appdir: Option<&Path>) -> bool {
    let (Some(image), Some(dir)) = (appimage, appdir) else {
        return false;
    };
    image.is_absolute()
        && dir.is_absolute()
        && (exe.starts_with(dir)
            || dir
                .canonicalize()
                .is_ok_and(|resolved| exe.starts_with(resolved)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORKSHOP_BUNDLE_NAME: &str = "Runvil.app";

    #[test]
    fn loose_builds_load_plugins_beside_the_executable() {
        for os in ["windows", "linux", "macos"] {
            assert_eq!(
                plugin_dir(os, Path::new("install/runvil-workshop"), None, None),
                Some(PathBuf::from("install/plugins")),
                "{os}"
            );
        }
        assert_eq!(installed_plugin_dir(Path::new("")), None);
    }

    #[test]
    fn only_macos_uses_the_bundles_resources() {
        let bundle = Path::new("Applications").join(WORKSHOP_BUNDLE_NAME);
        let exe = bundle.join("Contents/MacOS/runvil-workshop");
        assert_eq!(
            plugin_dir("macos", &exe, None, None),
            Some(bundle.join("Contents/Resources/plugins"))
        );
        assert_eq!(
            plugin_dir("windows", &exe, None, None),
            Some(bundle.join("Contents/MacOS/plugins"))
        );
        for path in [
            "Applications/Runvil.app/Contents/MacOS",
            "Applications/Runvil/Contents/MacOS/runvil-workshop",
            "Applications/Runvil.app/Contents/Resources/runvil-workshop",
            "Applications/Runvil.app/Other/MacOS/runvil-workshop",
        ] {
            assert_eq!(bundle_contents(Path::new(path)), None, "{path}");
        }
    }

    #[test]
    fn only_linux_uses_the_running_appimages_plugins() {
        let root = tempfile::tempdir().expect("temporary installation");
        let mount = root.path().join(".mount_RunvilXYZ");
        let image = root.path().join("Runvil.AppImage");
        let exe = mount.join("usr/bin/runvil-workshop");
        let installed = Some(mount.join("usr/lib/runvil/plugins"));
        let beside = Some(mount.join("usr/bin/plugins"));
        for os in ["windows", "macos"] {
            assert_eq!(plugin_dir(os, &exe, Some(&image), Some(&mount)), beside);
        }
        assert_eq!(
            plugin_dir("linux", &exe, Some(&image), Some(&mount)),
            installed
        );
        for (image, dir) in [
            (Some(image.as_path()), None),
            (None, Some(mount.as_path())),
            (Some(Path::new("Runvil.AppImage")), Some(mount.as_path())),
            (Some(image.as_path()), Some(Path::new(".mount_RunvilXYZ"))),
            (
                Some(image.as_path()),
                Some(root.path().join(".mount_Runvil").as_path()),
            ),
            (
                Some(image.as_path()),
                Some(root.path().join(".mount_Other").as_path()),
            ),
        ] {
            assert_eq!(
                plugin_dir("linux", &exe, image, dir),
                beside,
                "{image:?} {dir:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn appdir_may_reach_the_running_mount_through_a_symlink() {
        let root = tempfile::tempdir().expect("temporary installation");
        let mount = root.path().canonicalize().expect("resolve the mount");
        let link = root.path().join("mount-link");
        std::os::unix::fs::symlink(&mount, &link).expect("link to the mount");
        let exe = mount.join("usr/bin/runvil-workshop");
        let image = root.path().join("Runvil.AppImage");
        assert_eq!(
            plugin_dir("linux", &exe, Some(&image), Some(&link)),
            Some(mount.join("usr/lib/runvil/plugins"))
        );
    }
}
