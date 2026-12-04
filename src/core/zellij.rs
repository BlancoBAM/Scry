use super::network::NetworkManager;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZellijSessionEntry {
    pub name: String,
    pub is_exited: bool,
    pub details: String,
}

/// Optional Zellij workspace helper using only official Zellij CLI commands.
/// Never accesses Zellij's internal SQLite database.
pub struct ZellijManager;

impl ZellijManager {
    pub fn is_available() -> bool {
        NetworkManager::find_zellij().is_some()
    }

    pub fn list_all_sessions() -> Vec<ZellijSessionEntry> {
        let Some(zellij) = NetworkManager::find_zellij() else {
            return Vec::new();
        };
        let mut list = Vec::new();
        if let Ok(output) = Command::new(zellij)
            .args(["list-sessions", "--no-formatting"])
            .output()
        {
            let stdout = String::from_utf8_lossy(&output.stdout);
            for line in stdout.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let is_exited = trimmed.contains("EXITED");
                let name = trimmed.split_whitespace().next().unwrap_or("").to_string();
                if !name.is_empty() {
                    list.push(ZellijSessionEntry {
                        name,
                        is_exited,
                        details: trimmed.to_string(),
                    });
                }
            }
        }
        list
    }

    pub fn delete_session(name: &str) -> Result<(), std::io::Error> {
        let Some(zellij) = NetworkManager::find_zellij() else {
            return Ok(());
        };
        let _ = Command::new(zellij).args(["delete-session", name]).output()?;
        Ok(())
    }
}
