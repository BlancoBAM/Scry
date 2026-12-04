use std::fs;
use std::path::PathBuf;
use std::process::Command;

pub struct SystemdManager;

impl SystemdManager {
    pub const SERVICE_NAME: &'static str = "scry.service";
    pub const LEGACY_SERVICE_NAME: &'static str = "lilith-web-terminal.service";

    pub fn service_file_path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        PathBuf::from(home).join(format!(".config/systemd/user/{}", Self::SERVICE_NAME))
    }

    pub fn legacy_service_file_path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        PathBuf::from(home).join(format!(".config/systemd/user/{}", Self::LEGACY_SERVICE_NAME))
    }

    /// Resolve the executable path for `scry daemon`.
    pub fn scry_executable() -> PathBuf {
        if let Ok(exe) = std::env::current_exe() {
            if exe.exists() {
                return exe;
            }
        }
        PathBuf::from("/usr/local/bin/scry")
    }

    pub fn write_service_unit() -> Result<(), String> {
        let path = Self::service_file_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create systemd user dir: {}", e))?;
        }

        // Clean up legacy unit file if it existed
        let old_path = Self::legacy_service_file_path();
        if old_path.exists() {
            let _ = Command::new("systemctl")
                .args(["--user", "stop", Self::LEGACY_SERVICE_NAME])
                .output();
            let _ = Command::new("systemctl")
                .args(["--user", "disable", Self::LEGACY_SERVICE_NAME])
                .output();
            let _ = fs::remove_file(old_path);
        }

        let exe = Self::scry_executable();
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());

        // Safe, shell-free ExecStart invoking `scry daemon` directly.
        let unit_content = format!(
            r#"[Unit]
Description=Scry Web Terminal Daemon
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
Environment="PATH={home}/.cargo/bin:{home}/.local/bin:/usr/local/bin:/usr/bin:/bin"
ExecStart={exe} daemon
Restart=on-failure
RestartSec=3
KillMode=mixed
TimeoutStopSec=10

[Install]
WantedBy=default.target
"#,
            home = home,
            exe = exe.display()
        );

        fs::write(&path, unit_content)
            .map_err(|e| format!("Failed to write systemd unit: {}", e))?;

        let out = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .output()
            .map_err(|e| format!("Failed to run systemctl daemon-reload: {}", e))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(())
    }

    pub fn start() -> Result<(), String> {
        let out = Command::new("systemctl")
            .args(["--user", "start", Self::SERVICE_NAME])
            .output()
            .map_err(|e| format!("Failed to start service: {}", e))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(())
    }

    pub fn stop() -> Result<(), String> {
        let _ = Command::new("systemctl")
            .args(["--user", "stop", Self::LEGACY_SERVICE_NAME])
            .output();
        let out = Command::new("systemctl")
            .args(["--user", "stop", Self::SERVICE_NAME])
            .output()
            .map_err(|e| format!("Failed to stop service: {}", e))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if !err.contains("not loaded") {
                return Err(err);
            }
        }
        Ok(())
    }

    pub fn restart() -> Result<(), String> {
        let out = Command::new("systemctl")
            .args(["--user", "restart", Self::SERVICE_NAME])
            .output()
            .map_err(|e| format!("Failed to restart service: {}", e))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(())
    }

    pub fn enable() -> Result<(), String> {
        let out = Command::new("systemctl")
            .args(["--user", "enable", Self::SERVICE_NAME])
            .output()
            .map_err(|e| format!("Failed to enable service: {}", e))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(())
    }

    pub fn disable() -> Result<(), String> {
        let _ = Command::new("systemctl")
            .args(["--user", "disable", Self::SERVICE_NAME])
            .output();
        let _ = Command::new("systemctl")
            .args(["--user", "disable", Self::LEGACY_SERVICE_NAME])
            .output();
        Ok(())
    }

    pub fn is_active() -> bool {
        if let Ok(output) = Command::new("systemctl")
            .args(["--user", "is-active", Self::SERVICE_NAME])
            .output()
        {
            if String::from_utf8_lossy(&output.stdout).trim() == "active" {
                return true;
            }
        }
        false
    }

    pub fn ensure_linger() -> Result<(), String> {
        let user = std::env::var("USER").unwrap_or_default();
        if user.is_empty() {
            return Ok(());
        }
        let out = Command::new("loginctl")
            .args(["enable-linger", &user])
            .output()
            .map_err(|e| format!("Failed to enable linger: {}", e))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(())
    }

    pub fn remove_service_unit() -> Result<(), String> {
        let _ = Self::stop();
        let _ = Self::disable();
        let path = Self::service_file_path();
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        let leg = Self::legacy_service_file_path();
        if leg.exists() {
            let _ = fs::remove_file(leg);
        }
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .output();
        Ok(())
    }
}
