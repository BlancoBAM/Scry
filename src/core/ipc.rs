use super::config::{AppConfig, PersistenceMode, SessionKind};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Running,
    Exited,
    Stopped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub name: String,
    pub kind: SessionKind,
    pub command: String,
    pub status: SessionStatus,
    pub persistence: PersistenceMode,
    pub read_only_default: bool,
    pub client_count: usize,
    pub created_at: String,
    pub last_activity: String,
    pub observer_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DaemonRequest {
    Ping,
    Status,
    ListSessions,
    CreateSession {
        name: String,
        kind: SessionKind,
        custom_command: String,
        persistence: PersistenceMode,
        read_only_default: bool,
    },
    StopSession {
        name: String,
    },
    RestartSession {
        name: String,
    },
    DeleteSession {
        name: String,
    },
    ReloadConfig,
    GenerateObserverToken {
        name: String,
    },
    RevokeObserverToken {
        name: String,
    },
    RevokeAllAccess,
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum DaemonResponse {
    Pong {
        version: String,
        port: u16,
        https_active: bool,
        session_count: usize,
    },
    Sessions {
        sessions: Vec<SessionSummary>,
    },
    ObserverToken {
        name: String,
        token: String,
    },
    Ok {
        message: String,
    },
    Error {
        message: String,
    },
}

pub fn runtime_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("scry");
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".local/share/scry/run")
}

pub fn socket_path() -> PathBuf {
    runtime_dir().join("daemon.sock")
}

pub struct DaemonClient;

impl DaemonClient {
    pub fn is_alive() -> bool {
        matches!(Self::send(&DaemonRequest::Ping), Ok(DaemonResponse::Pong { .. }))
    }

    pub fn send(req: &DaemonRequest) -> Result<DaemonResponse, String> {
        let sock = socket_path();
        let mut stream = UnixStream::connect(&sock)
            .map_err(|e| format!("Daemon not reachable ({}): {}", sock.display(), e))?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

        let mut payload =
            serde_json::to_string(req).map_err(|e| format!("Serialize error: {}", e))?;
        payload.push('\n');
        stream
            .write_all(payload.as_bytes())
            .map_err(|e| format!("Write error: {}", e))?;
        stream.flush().map_err(|e| format!("Flush error: {}", e))?;

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|e| format!("Read error: {}", e))?;
        serde_json::from_str::<DaemonResponse>(line.trim())
            .map_err(|e| format!("Invalid daemon response: {}", e))
    }

    pub fn list_sessions() -> Vec<SessionSummary> {
        match Self::send(&DaemonRequest::ListSessions) {
            Ok(DaemonResponse::Sessions { sessions }) => sessions,
            _ => Vec::new(),
        }
    }

    pub fn ensure_config_reloaded(_cfg: &AppConfig) {
        let _ = Self::send(&DaemonRequest::ReloadConfig);
    }
}
