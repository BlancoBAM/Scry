use super::config::{AccessScope, AppConfig, AuthMode, PersistenceMode, SecurityMode};
use super::ipc::{DaemonClient, DaemonRequest};
use super::network::NetworkManager;
use super::security::{generate_secure_password, generate_secure_pin, CredentialsStore};
use super::systemd::SystemdManager;
use super::tailscale::TailscaleManager;
use super::tls::TlsManager;
use std::process::{Child, Command};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

static EPHEMERAL_DAEMON: Mutex<Option<Child>> = Mutex::new(None);

pub struct StartResult {
    pub success: bool,
    pub generated_secret: Option<String>,
    pub message: String,
}

pub struct SessionManager;

impl SessionManager {
    pub fn start_sharing<F>(
        config: &AppConfig,
        secret_input: &str,
        mut on_progress: F,
    ) -> StartResult
    where
        F: FnMut(f64, String),
    {
        let mut cfg = config.clone();
        cfg.enforce_invariants();

        on_progress(0.15, "[1/5] Validating configuration and security...".to_string());

        // 1. Authentication setup (Argon2id)
        let mut creds = CredentialsStore::load();
        let mut generated_secret = None;

        if cfg.auth_mode != AuthMode::None {
            let trimmed = secret_input.trim();
            if !trimmed.is_empty() {
                if let Err(e) = creds.set_password(trimmed) {
                    return StartResult {
                        success: false,
                        generated_secret: None,
                        message: format!("Failed to save credentials: {}", e),
                    };
                }
            } else if !creds.has_password() {
                let auto = match cfg.auth_mode {
                    AuthMode::Pin => generate_secure_pin(6),
                    _ => generate_secure_password(12),
                };
                if let Err(e) = creds.set_password(&auto) {
                    return StartResult {
                        success: false,
                        generated_secret: None,
                        message: format!("Failed to save generated credentials: {}", e),
                    };
                }
                generated_secret = Some(auto);
            }
        }

        // 2. TLS certificate setup if needed
        on_progress(0.30, "[2/5] Configuring transport security...".to_string());
        match cfg.security_mode {
            SecurityMode::ExistingCert => {
                if let Err(e) =
                    TlsManager::validate_custom_cert(&cfg.custom_cert_path, &cfg.custom_key_path)
                {
                    return StartResult {
                        success: false,
                        generated_secret,
                        message: e,
                    };
                }
            }
            SecurityMode::LocalHttps => {
                let mdns = NetworkManager::get_mdns_hostname();
                let lan_ip = NetworkManager::get_lan_ip();
                let custom = if cfg.custom_hostname.trim().is_empty() {
                    None
                } else {
                    Some(cfg.custom_hostname.as_str())
                };
                if let Err(e) =
                    TlsManager::ensure_local_certificate(&mdns, lan_ip.as_deref(), custom)
                {
                    return StartResult {
                        success: false,
                        generated_secret,
                        message: e,
                    };
                }
            }
            SecurityMode::Automatic => {}
        }

        if let Err(e) = cfg.save() {
            return StartResult {
                success: false,
                generated_secret,
                message: format!("Failed to save configuration: {}", e),
            };
        }

        // 3. Start background daemon (systemd user service for persistent, or child process for GUI-bound)
        on_progress(0.50, "[3/5] Starting Scry terminal daemon...".to_string());
        let use_systemd = matches!(
            cfg.persistence_mode,
            PersistenceMode::Manual | PersistenceMode::UntilTerminalCloses
        );

        if use_systemd {
            Self::stop_ephemeral_daemon();
            if let Err(e) = SystemdManager::write_service_unit() {
                return StartResult {
                    success: false,
                    generated_secret,
                    message: format!("Systemd setup failed: {}", e),
                };
            }
            // Restart so any port/bind/TLS changes take effect cleanly
            let start_res = if SystemdManager::is_active() {
                SystemdManager::restart()
            } else {
                SystemdManager::start()
            };
            if let Err(e) = start_res {
                return StartResult {
                    success: false,
                    generated_secret,
                    message: format!("Failed to start service: {}", e),
                };
            }
            if cfg.auto_start_on_boot {
                let _ = SystemdManager::enable();
                let _ = SystemdManager::ensure_linger();
            } else {
                let _ = SystemdManager::disable();
            }
        } else {
            let _ = SystemdManager::stop();
            if let Err(e) = Self::start_ephemeral_daemon() {
                return StartResult {
                    success: false,
                    generated_secret,
                    message: e,
                };
            }
        }

        // 4. Wait for daemon IPC socket
        on_progress(0.70, "[4/5] Waiting for terminal engine...".to_string());
        let mut daemon_ready = false;
        for _ in 0..25 {
            if DaemonClient::is_alive() {
                daemon_ready = true;
                break;
            }
            thread::sleep(Duration::from_millis(150));
        }
        if !daemon_ready {
            return StartResult {
                success: false,
                generated_secret,
                message: "Terminal daemon did not respond in time.".to_string(),
            };
        }

        // Ensure default session exists
        let _ = DaemonClient::send(&DaemonRequest::CreateSession {
            name: cfg.session_name.clone(),
            kind: cfg.session_kind,
            custom_command: cfg.custom_command.clone(),
            persistence: cfg.persistence_mode,
            read_only_default: cfg.read_only_default,
        });

        // 5. Configure Tailscale Funnel if Internet access selected
        on_progress(0.88, "[5/5] Configuring network access...".to_string());
        if cfg.access_scope == AccessScope::Internet {
            let ts = TailscaleManager::get_info(cfg.port);
            if !ts.is_installed || !ts.is_logged_in {
                return StartResult {
                    success: false,
                    generated_secret,
                    message: "Tailscale must be installed and logged in for internet access."
                        .to_string(),
                };
            }
            if let Err(e) = TailscaleManager::set_funnel(true, cfg.port) {
                return StartResult {
                    success: false,
                    generated_secret,
                    message: format!("Failed to enable Tailscale Funnel: {}", e),
                };
            }
        } else {
            // Ensure funnel is off when not in Internet mode
            let ts = TailscaleManager::get_info(cfg.port);
            if ts.funnel_active {
                let _ = TailscaleManager::set_funnel(false, cfg.port);
            }
        }

        on_progress(1.0, "Terminal sharing is active!".to_string());
        StartResult {
            success: true,
            generated_secret,
            message: "Terminal sharing is active and ready.".to_string(),
        }
    }

    pub fn stop_sharing(config: &AppConfig) {
        if config.access_scope == AccessScope::Internet || TailscaleManager::is_funnel_active(config.port) {
            let _ = TailscaleManager::set_funnel(false, config.port);
        }
        let _ = DaemonClient::send(&DaemonRequest::Shutdown);
        let _ = SystemdManager::stop();
        Self::stop_ephemeral_daemon();
    }

    pub fn is_sharing_active() -> bool {
        DaemonClient::is_alive() || SystemdManager::is_active()
    }

    pub fn cleanup_on_gui_exit(persistence: PersistenceMode) {
        if matches!(
            persistence,
            PersistenceMode::UntilGuiCloses | PersistenceMode::Temporary
        ) {
            let _ = DaemonClient::send(&DaemonRequest::Shutdown);
            Self::stop_ephemeral_daemon();
        }
    }

    fn start_ephemeral_daemon() -> Result<(), String> {
        Self::stop_ephemeral_daemon();
        let exe = SystemdManager::scry_executable();
        let child = Command::new(exe)
            .arg("daemon")
            .spawn()
            .map_err(|e| format!("Failed to launch background daemon: {}", e))?;
        *EPHEMERAL_DAEMON.lock().unwrap() = Some(child);
        Ok(())
    }

    fn stop_ephemeral_daemon() {
        if let Some(mut child) = EPHEMERAL_DAEMON.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
