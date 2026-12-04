use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const ICON_SVG: &[u8] = include_bytes!("../../data/icons/org.lilith.Scry.svg");
pub const ICON_PNG_256: &[u8] = include_bytes!("../../data/icons/org.lilith.Scry-256.png");
pub const DESKTOP_TEMPLATE: &str = include_str!("../../data/org.lilith.Scry.desktop");

pub struct DesktopIntegration;

impl DesktopIntegration {
    /// Ensure that a valid `.desktop` launcher and icon exist in the user's XDG data directory
    /// when running from an AppImage (`$APPIMAGE`) or a standalone binary without a system-wide install.
    pub fn ensure_installed() {
        let Ok(home) = std::env::var("HOME") else {
            return;
        };
        if home.trim().is_empty() {
            return;
        }
        let appimage = std::env::var("APPIMAGE").ok().filter(|s| !s.trim().is_empty());
        let system_desktop_exists = Path::new("/usr/share/applications/org.lilith.Scry.desktop").exists();
        let current_exe = std::env::current_exe().ok();

        let _ = Self::ensure_installed_in(
            Path::new(&home),
            appimage.as_deref(),
            current_exe.as_deref(),
            system_desktop_exists,
        );
    }

    pub fn ensure_installed_in(
        home: &Path,
        appimage_path: Option<&str>,
        current_exe: Option<&Path>,
        system_desktop_exists: bool,
    ) -> Result<bool, std::io::Error> {
        let is_appimage = appimage_path.is_some();
        if !is_appimage && system_desktop_exists {
            return Ok(false);
        }

        let exec_target = if let Some(appimg) = appimage_path {
            appimg.to_string()
        } else if let Some(exe) = current_exe {
            exe.display().to_string()
        } else {
            "scry".to_string()
        };

        let data_home = home.join(".local/share");
        let apps_dir = data_home.join("applications");
        let svg_dir = data_home.join("icons/hicolor/scalable/apps");
        let png_dir = data_home.join("icons/hicolor/256x256/apps");

        fs::create_dir_all(&apps_dir)?;
        fs::create_dir_all(&svg_dir)?;
        fs::create_dir_all(&png_dir)?;

        let svg_path = svg_dir.join("org.lilith.Scry.svg");
        let png_path = png_dir.join("org.lilith.Scry.png");
        let desktop_path = apps_dir.join("org.lilith.Scry.desktop");

        let mut changed = false;
        changed |= write_if_different(&svg_path, ICON_SVG)?;
        changed |= write_if_different(&png_path, ICON_PNG_256)?;

        let desktop_content = build_desktop_entry(&exec_target);
        changed |= write_if_different(&desktop_path, desktop_content.as_bytes())?;

        if changed {
            refresh_desktop_caches(&apps_dir, &data_home.join("icons/hicolor"));
        }

        Ok(changed)
    }
}

pub fn build_desktop_entry(exec_path: &str) -> String {
    let formatted_exec = if exec_path.contains(' ') {
        format!("\"{}\"", exec_path)
    } else {
        exec_path.to_string()
    };

    let mut out = String::new();
    for line in DESKTOP_TEMPLATE.lines() {
        if line.starts_with("Exec=") {
            out.push_str(&format!("Exec={}\n", formatted_exec));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn write_if_different(path: &PathBuf, data: &[u8]) -> Result<bool, std::io::Error> {
    if let Ok(existing) = fs::read(path) {
        if existing == data {
            return Ok(false);
        }
    }
    fs::write(path, data)?;
    Ok(true)
}

fn refresh_desktop_caches(apps_dir: &Path, hicolor_dir: &Path) {
    let _ = Command::new("update-desktop-database")
        .arg("-q")
        .arg(apps_dir)
        .spawn();
    let _ = Command::new("gtk-update-icon-cache")
        .arg("-q")
        .arg(hicolor_dir)
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_desktop_entry_replaces_exec() {
        let entry = build_desktop_entry("/home/user/Applications/Scry.AppImage");
        assert!(entry.contains("Exec=/home/user/Applications/Scry.AppImage\n"));
        assert!(entry.contains("Icon=org.lilith.Scry\n"));

        let quoted = build_desktop_entry("/home/user/My Apps/Scry.AppImage");
        assert!(quoted.contains("Exec=\"/home/user/My Apps/Scry.AppImage\"\n"));
    }

    #[test]
    fn test_ensure_installed_creates_files_for_appimage() {
        let tmp = std::env::temp_dir().join(format!("scry-desktop-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let created = DesktopIntegration::ensure_installed_in(
            &tmp,
            Some("/opt/Scry.AppImage"),
            None,
            true, // Even if system desktop exists, AppImage registers its own launcher
        )
        .unwrap();
        assert!(created);
        assert!(tmp.join(".local/share/applications/org.lilith.Scry.desktop").exists());
        assert!(tmp.join(".local/share/icons/hicolor/scalable/apps/org.lilith.Scry.svg").exists());
        assert!(tmp.join(".local/share/icons/hicolor/256x256/apps/org.lilith.Scry.png").exists());

        // Second call should be a no-op
        let created_again = DesktopIntegration::ensure_installed_in(
            &tmp,
            Some("/opt/Scry.AppImage"),
            None,
            true,
        )
        .unwrap();
        assert!(!created_again);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_ensure_installed_skips_when_system_installed_and_not_appimage() {
        let tmp = std::env::temp_dir().join(format!("scry-desktop-skip-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let created = DesktopIntegration::ensure_installed_in(
            &tmp,
            None,
            Some(Path::new("/usr/bin/scry")),
            true,
        )
        .unwrap();
        assert!(!created);
        assert!(!tmp.join(".local/share/applications/org.lilith.Scry.desktop").exists());

        let _ = fs::remove_dir_all(&tmp);
    }
}
