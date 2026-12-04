use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessScope {
    /// Bind 127.0.0.1 only
    Localhost,
    /// Bind 0.0.0.0 for LAN devices (mDNS + LAN IP)
    LocalNetwork,
    /// Bind 127.0.0.1 and expose via Tailscale Funnel (HTTPS)
    Internet,
}

impl Default for AccessScope {
    fn default() -> Self {
        Self::LocalNetwork
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersistenceMode {
    /// Keep running in systemd user service until stopped manually
    Manual,
    /// Stop session when the shell/command exits
    UntilTerminalCloses,
    /// Stop session when the Scry GUI closes
    UntilGuiCloses,
    /// Stop session automatically 30s after all browser clients disconnect
    Temporary,
}

impl Default for PersistenceMode {
    fn default() -> Self {
        Self::Manual
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    Password,
    Pin,
    /// Only allowed when AccessScope == Localhost
    None,
}

impl Default for AuthMode {
    fn default() -> Self {
        Self::Password
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecurityMode {
    /// Automatically choose best TLS (Tailscale HTTPS for Internet, local/HTTP for LAN)
    Automatic,
    /// Force local self-signed HTTPS on LAN
    LocalHttps,
    /// Use user-supplied certificate and key
    ExistingCert,
}

impl Default for SecurityMode {
    fn default() -> Self {
        Self::Automatic
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    /// Regular user shell ($SHELL)
    Shell,
    /// Persistent workspace (uses Zellij if installed, falls back to Shell)
    Workspace,
    /// Custom command (e.g. claude, opencode, codex, htop)
    Command,
}

impl Default for SessionKind {
    fn default() -> Self {
        Self::Shell
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub session_name: String,
    pub session_kind: SessionKind,
    pub custom_command: String,
    pub access_scope: AccessScope,
    pub persistence_mode: PersistenceMode,
    pub auth_mode: AuthMode,
    pub security_mode: SecurityMode,
    pub read_only_default: bool,
    pub port: u16,
    pub custom_hostname: String,
    pub custom_cert_path: String,
    pub custom_key_path: String,
    pub auto_start_on_boot: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            session_name: "lilith-terminal".to_string(),
            session_kind: SessionKind::Shell,
            custom_command: String::new(),
            access_scope: AccessScope::LocalNetwork,
            persistence_mode: PersistenceMode::Manual,
            auth_mode: AuthMode::Password,
            security_mode: SecurityMode::Automatic,
            read_only_default: false,
            port: 8082,
            custom_hostname: String::new(),
            custom_cert_path: String::new(),
            custom_key_path: String::new(),
            auto_start_on_boot: true,
        }
    }
}

/// Legacy v0.1 configuration format for seamless migration
#[derive(Debug, Deserialize)]
struct LegacyAppConfig {
    serve_to_web: bool,
    require_password: bool,
    session_name: String,
    port: u16,
    auto_start_on_boot: bool,
}

impl AppConfig {
    pub fn config_dir() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        PathBuf::from(home).join(".config/scry")
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.json")
    }

    pub fn legacy_lilith_config_path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        PathBuf::from(home).join(".config/lilith/web-terminal.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if path.exists() {
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(mut config) = serde_json::from_str::<AppConfig>(&content) {
                    config.enforce_invariants();
                    return config;
                }
                // Try migrating from v0.1 format
                if let Ok(old) = serde_json::from_str::<LegacyAppConfig>(&content) {
                    let migrated = Self::from_legacy(old);
                    let _ = migrated.save();
                    return migrated;
                }
            }
        }

        let leg = Self::legacy_lilith_config_path();
        if leg.exists() {
            if let Ok(content) = fs::read_to_string(&leg) {
                if let Ok(old) = serde_json::from_str::<LegacyAppConfig>(&content) {
                    let migrated = Self::from_legacy(old);
                    let _ = migrated.save();
                    return migrated;
                }
            }
        }

        Self::default()
    }

    fn from_legacy(old: LegacyAppConfig) -> Self {
        let mut cfg = Self::default();
        cfg.session_name = sanitize_session_name(&old.session_name);
        if cfg.session_name.is_empty() {
            cfg.session_name = "lilith-terminal".to_string();
        }
        cfg.port = if old.port >= 1024 { old.port } else { 8082 };
        cfg.auto_start_on_boot = old.auto_start_on_boot;
        cfg.access_scope = if old.serve_to_web {
            AccessScope::Internet
        } else {
            AccessScope::LocalNetwork
        };
        cfg.auth_mode = if old.require_password || old.serve_to_web {
            AuthMode::Password
        } else {
            // Do not allow unauthenticated LAN/Internet by default on migration
            AuthMode::Password
        };
        cfg.enforce_invariants();
        cfg
    }

    /// Enforce security and consistency invariants:
    /// - Never allow AuthMode::None on LocalNetwork or Internet
    /// - Ensure valid port (>= 1024)
    /// - Ensure valid sanitized session name
    pub fn enforce_invariants(&mut self) {
        if self.access_scope != AccessScope::Localhost && self.auth_mode == AuthMode::None {
            self.auth_mode = AuthMode::Password;
        }
        if self.port < 1024 {
            self.port = 8082;
        }
        let sanitized = sanitize_session_name(&self.session_name);
        self.session_name = if sanitized.is_empty() {
            "lilith-terminal".to_string()
        } else {
            sanitized
        };
    }

    pub fn save(&self) -> Result<(), std::io::Error> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        fs::write(path, json)
    }

    pub fn reset() -> Result<(), std::io::Error> {
        let path = Self::config_path();
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        let leg = Self::legacy_lilith_config_path();
        if leg.exists() {
            let _ = fs::remove_file(leg);
        }
        Ok(())
    }
}

/// Sanitize a session name to `[a-zA-Z0-9_-]{1,48}` to prevent URL, path, or shell injection.
pub fn sanitize_session_name(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else if c.is_whitespace() {
                '-'
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '-' || c == '_');
    trimmed.chars().take(48).collect()
}

pub fn validate_session_name(name: &str) -> Result<String, String> {
    let s = sanitize_session_name(name);
    if s.is_empty() {
        return Err("Session name must contain at least one letter or number.".to_string());
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_session_name_prevents_injection() {
        assert_eq!(sanitize_session_name("my session!@#"), "my-session");
        assert_eq!(sanitize_session_name("../../etc/passwd"), "etc_passwd");
        assert_eq!(sanitize_session_name("  lilith-terminal  "), "lilith-terminal");
        assert_eq!(sanitize_session_name("a; rm -rf /"), "a_-rm--rf");
    }

    #[test]
    fn test_invariants_block_unauthenticated_network() {
        let mut cfg = AppConfig::default();
        cfg.access_scope = AccessScope::LocalNetwork;
        cfg.auth_mode = AuthMode::None;
        cfg.enforce_invariants();
        assert_eq!(cfg.auth_mode, AuthMode::Password);

        cfg.access_scope = AccessScope::Internet;
        cfg.auth_mode = AuthMode::None;
        cfg.enforce_invariants();
        assert_eq!(cfg.auth_mode, AuthMode::Password);

        cfg.access_scope = AccessScope::Localhost;
        cfg.auth_mode = AuthMode::None;
        cfg.enforce_invariants();
        assert_eq!(cfg.auth_mode, AuthMode::None);
    }

    #[test]
    fn test_legacy_migration() {
        let legacy = LegacyAppConfig {
            serve_to_web: true,
            require_password: true,
            session_name: "old_sess".to_string(),
            port: 9090,
            auto_start_on_boot: false,
        };
        let migrated = AppConfig::from_legacy(legacy);
        assert_eq!(migrated.access_scope, AccessScope::Internet);
        assert_eq!(migrated.auth_mode, AuthMode::Password);
        assert_eq!(migrated.session_name, "old_sess");
        assert_eq!(migrated.port, 9090);
        assert!(!migrated.auto_start_on_boot);
    }
}
