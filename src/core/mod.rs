#![allow(dead_code)]

pub mod config;
pub mod desktop;
pub mod ipc;
pub mod network;
pub mod qr;
pub mod security;
pub mod session_manager;
pub mod systemd;
pub mod tailscale;
pub mod tls;
pub mod zellij;

pub use config::{
    sanitize_session_name, AccessScope, AppConfig, AuthMode,
    PersistenceMode, SecurityMode, SessionKind,
};
pub use desktop::DesktopIntegration;
pub use ipc::{DaemonClient, DaemonRequest, DaemonResponse, SessionStatus, SessionSummary};
pub use network::{DependencyStatus, NetworkManager};
pub use qr::QrGenerator;
pub use security::{
    generate_secure_password, generate_secure_pin, generate_token, CredentialsStore,
};
pub use session_manager::SessionManager;
pub use systemd::SystemdManager;
pub use tailscale::{TailscaleInfo, TailscaleManager};
pub use tls::TlsManager;
