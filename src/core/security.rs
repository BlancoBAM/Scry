use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

/// Credentials store persisted separately from general preferences with 0600 permissions.
/// Never stores plaintext passwords — only Argon2id hashes and high-entropy random tokens.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CredentialsStore {
    pub password_hash: Option<String>,
    /// Per-session observer (read-only) access tokens
    pub observer_tokens: HashMap<String, String>,
    /// Epoch counter incremented on revocation to invalidate all active web cookies
    pub revocation_epoch: u64,
}

impl CredentialsStore {
    pub fn path() -> PathBuf {
        super::config::AppConfig::config_dir().join("credentials.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        if path.exists() {
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(store) = serde_json::from_str::<CredentialsStore>(&content) {
                    return store;
                }
            }
        }
        Self::default()
    }

    pub fn save(&self) -> Result<(), std::io::Error> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        fs::write(&path, json)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        Ok(())
    }

    pub fn set_password(&mut self, plaintext: &str) -> Result<(), String> {
        let trimmed = plaintext.trim();
        if trimmed.is_empty() {
            return Err("Password or PIN cannot be empty.".to_string());
        }
        let hash = hash_secret(trimmed)?;
        self.password_hash = Some(hash);
        self.revocation_epoch = self.revocation_epoch.saturating_add(1);
        self.save().map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn verify_password(&self, plaintext: &str) -> bool {
        let Some(ref hash_str) = self.password_hash else {
            return false;
        };
        verify_secret(plaintext.trim(), hash_str)
    }

    pub fn has_password(&self) -> bool {
        self.password_hash.is_some()
    }

    pub fn generate_observer_token(&mut self, session_name: &str) -> Result<String, std::io::Error> {
        let token = generate_token(24);
        self.observer_tokens
            .insert(session_name.to_string(), token.clone());
        self.save()?;
        Ok(token)
    }

    pub fn revoke_observer_token(&mut self, session_name: &str) -> Result<(), std::io::Error> {
        self.observer_tokens.remove(session_name);
        self.save()
    }

    pub fn revoke_all_sessions(&mut self) -> Result<(), std::io::Error> {
        self.revocation_epoch = self.revocation_epoch.saturating_add(1);
        self.observer_tokens.clear();
        self.save()
    }

    pub fn reset() -> Result<(), std::io::Error> {
        let path = Self::path();
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

pub fn hash_secret(secret: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    argon2
        .hash_password(secret.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("Password hashing failed: {}", e))
}

pub fn verify_secret(secret: &str, phc_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(phc_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(secret.as_bytes(), &parsed)
        .is_ok()
}

pub fn generate_token(num_bytes: usize) -> String {
    let mut bytes = vec![0u8; num_bytes];
    rand::thread_rng().fill(&mut bytes[..]);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn generate_secure_password(length: usize) -> String {
    const CHARSET: &[u8] = b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789!@#$%";
    let mut rng = rand::thread_rng();
    (0..length)
        .map(|_| {
            let idx = rng.gen_range(0..CHARSET.len());
            CHARSET[idx] as char
        })
        .collect()
}

pub fn generate_secure_pin(digits: usize) -> String {
    let mut rng = rand::thread_rng();
    (0..digits)
        .map(|_| rng.gen_range(0..10).to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_argon2id_hash_and_verify() {
        let hash = hash_secret("correct-horse-battery").expect("hash should succeed");
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_secret("correct-horse-battery", &hash));
        assert!(!verify_secret("wrong-password", &hash));
    }

    #[test]
    fn test_generate_secrets_length_and_entropy() {
        let pw = generate_secure_password(16);
        assert_eq!(pw.len(), 16);
        let pin = generate_secure_pin(6);
        assert_eq!(pin.len(), 6);
        assert!(pin.chars().all(|c| c.is_ascii_digit()));
        let t1 = generate_token(24);
        let t2 = generate_token(24);
        assert_ne!(t1, t2);
    }
}
