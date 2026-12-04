use super::config::{AccessScope, AppConfig, SecurityMode};
use super::tailscale::TailscaleInfo;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct DependencyStatus {
    pub zellij_installed: bool,
    pub tailscale_installed: bool,
    pub systemd_user_available: bool,
    pub avahi_running: bool,
}

pub struct NetworkManager;

impl NetworkManager {
    pub fn get_mdns_hostname() -> String {
        if let Ok(output) = Command::new("hostname").output() {
            let host = String::from_utf8_lossy(&output.stdout).trim().to_lowercase();
            if !host.is_empty() {
                let short = host.split('.').next().unwrap_or(&host);
                return format!("{}.local", short);
            }
        }
        "localhost".to_string()
    }

    pub fn get_lan_ip() -> Option<String> {
        if let Ok(output) = Command::new("ip").args(["route", "get", "1.1.1.1"]).output() {
            let text = String::from_utf8_lossy(&output.stdout);
            let words: Vec<&str> = text.split_whitespace().collect();
            if let Some(src_idx) = words.iter().position(|&w| w == "src") {
                if let Some(ip) = words.get(src_idx + 1) {
                    return Some(ip.to_string());
                }
            }
        }
        None
    }

    pub fn compute_sharing_url(config: &AppConfig, tailscale: &TailscaleInfo) -> String {
        let custom = config.custom_hostname.trim();
        match config.access_scope {
            AccessScope::Localhost => {
                let scheme = match config.security_mode {
                    SecurityMode::LocalHttps | SecurityMode::ExistingCert => "https",
                    SecurityMode::Automatic => "http",
                };
                format!("{}://127.0.0.1:{}/", scheme, config.port)
            }
            AccessScope::LocalNetwork => {
                let scheme = match config.security_mode {
                    SecurityMode::LocalHttps | SecurityMode::ExistingCert => "https",
                    SecurityMode::Automatic => "http",
                };
                let host = if !custom.is_empty() {
                    custom.to_string()
                } else {
                    Self::get_mdns_hostname()
                };
                format!("{}://{}:{}/", scheme, host, config.port)
            }
            AccessScope::Internet => {
                if let Some(ref fqdn) = tailscale.fqdn {
                    format!("https://{}/", fqdn)
                } else if !custom.is_empty() {
                    format!("https://{}/", custom)
                } else {
                    format!("http://127.0.0.1:{}/", config.port)
                }
            }
        }
    }

    pub fn get_local_browser_url(config: &AppConfig) -> String {
        let scheme = match config.security_mode {
            SecurityMode::LocalHttps | SecurityMode::ExistingCert => "https",
            SecurityMode::Automatic => "http",
        };
        format!("{}://127.0.0.1:{}/", scheme, config.port)
    }

    pub fn check_dependencies() -> DependencyStatus {
        let zellij_installed = Self::find_zellij().is_some();
        let tailscale_installed = super::tailscale::TailscaleManager::is_installed();
        let systemd_user_available = Command::new("systemctl")
            .args(["--user", "is-system-running"])
            .output()
            .map(|o| {
                let s = String::from_utf8_lossy(&o.stdout);
                s.contains("running") || s.contains("degraded")
            })
            .unwrap_or(false);
        let avahi_running = Command::new("systemctl")
            .args(["is-active", "avahi-daemon"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "active")
            .unwrap_or(false);

        DependencyStatus {
            zellij_installed,
            tailscale_installed,
            systemd_user_available,
            avahi_running,
        }
    }

    pub fn find_zellij() -> Option<PathBuf> {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        let candidates = [
            PathBuf::from(home).join(".cargo/bin/zellij"),
            PathBuf::from("/usr/local/bin/zellij"),
            PathBuf::from("/usr/bin/zellij"),
        ];
        candidates.into_iter().find(|p| p.exists())
    }
}
