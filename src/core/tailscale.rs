use serde::Deserialize;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct TailscaleInfo {
    pub is_installed: bool,
    pub is_logged_in: bool,
    pub fqdn: Option<String>,
    pub funnel_active: bool,
}

#[derive(Deserialize)]
struct TailscaleStatusJson {
    #[serde(rename = "Self")]
    self_node: Option<TailscaleSelfNode>,
    #[serde(rename = "BackendState")]
    backend_state: Option<String>,
}

#[derive(Deserialize)]
struct TailscaleSelfNode {
    #[serde(rename = "DNSName")]
    dns_name: Option<String>,
}

pub struct TailscaleManager;

impl TailscaleManager {
    pub fn tailscale_binary() -> PathBuf {
        if PathBuf::from("/usr/bin/tailscale").exists() {
            return PathBuf::from("/usr/bin/tailscale");
        }
        PathBuf::from("tailscale")
    }

    pub fn is_installed() -> bool {
        PathBuf::from("/usr/bin/tailscale").exists()
            || Command::new("which")
                .arg("tailscale")
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
    }

    pub fn get_info(port: u16) -> TailscaleInfo {
        if !Self::is_installed() {
            return TailscaleInfo::default();
        }

        let tailscale = Self::tailscale_binary();
        let mut info = TailscaleInfo {
            is_installed: true,
            is_logged_in: false,
            fqdn: None,
            funnel_active: false,
        };

        if let Ok(output) = Command::new(&tailscale)
            .args(["status", "--json"])
            .output()
        {
            if output.status.success() {
                if let Ok(json) = serde_json::from_slice::<TailscaleStatusJson>(&output.stdout) {
                    if json.backend_state.as_deref() == Some("Running") {
                        info.is_logged_in = true;
                        if let Some(self_node) = json.self_node {
                            if let Some(mut dns) = self_node.dns_name {
                                if dns.ends_with('.') {
                                    dns.pop();
                                }
                                if !dns.is_empty() {
                                    info.fqdn = Some(dns);
                                }
                            }
                        }
                    }
                }
            }
        }

        if info.is_logged_in {
            info.funnel_active = Self::is_funnel_active(port);
        }
        info
    }

    pub fn is_funnel_active(port: u16) -> bool {
        let tailscale = Self::tailscale_binary();
        if let Ok(output) = Command::new(tailscale).args(["funnel", "status"]).output() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let port_str = port.to_string();
            return stdout.contains("Funnel on") && stdout.contains(&port_str);
        }
        false
    }

    pub fn set_funnel(enable: bool, port: u16) -> Result<(), String> {
        let tailscale = Self::tailscale_binary();
        let output = if enable {
            Command::new(&tailscale)
                .args(["funnel", "--bg", &port.to_string()])
                .output()
                .map_err(|e| format!("Failed to execute tailscale: {}", e))?
        } else {
            Command::new(&tailscale)
                .args(["funnel", "--https=443", "off"])
                .output()
                .map_err(|e| format!("Failed to execute tailscale: {}", e))?
        };

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(if stderr.is_empty() {
                format!("Tailscale funnel exited with status {}", output.status)
            } else {
                stderr
            });
        }
        Ok(())
    }

    pub fn launch_login_in_browser() -> Result<(), String> {
        let tailscale = Self::tailscale_binary();
        let user = std::env::var("USER").unwrap_or_else(|_| "root".to_string());
        // Prefer pkexec for graphical privilege elevation; fall back to direct tailscale up if operator already set
        if Command::new("which")
            .arg("pkexec")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            Command::new("pkexec")
                .arg(&tailscale)
                .args(["up", &format!("--operator={}", user)])
                .spawn()
                .map_err(|e| format!("Failed to launch pkexec tailscale up: {}", e))?;
        } else {
            Command::new(&tailscale)
                .arg("up")
                .spawn()
                .map_err(|e| format!("Failed to launch tailscale up: {}", e))?;
        }
        Ok(())
    }
}
