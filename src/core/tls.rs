use rcgen::generate_simple_self_signed;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub struct TlsManager;

impl TlsManager {
    pub fn certs_dir() -> PathBuf {
        super::config::AppConfig::config_dir().join("certs")
    }

    pub fn local_cert_path() -> PathBuf {
        Self::certs_dir().join("scry-local.crt")
    }

    pub fn local_key_path() -> PathBuf {
        Self::certs_dir().join("scry-local.key")
    }

    /// Ensure a locally-generated self-signed certificate exists with SANs for
    /// localhost, 127.0.0.1, mDNS hostname, and optional LAN IP / custom hostname.
    pub fn ensure_local_certificate(
        mdns_hostname: &str,
        lan_ip: Option<&str>,
        custom_hostname: Option<&str>,
    ) -> Result<(PathBuf, PathBuf), String> {
        let cert_path = Self::local_cert_path();
        let key_path = Self::local_key_path();

        let dir = Self::certs_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("Failed to create cert dir: {}", e))?;

        // Always regenerate if missing (or we could check mtime; regenerating is fast & ensures fresh SANs)
        if cert_path.exists() && key_path.exists() {
            // If both exist and are non-empty, reuse unless SANs need refresh.
            // Checking file age: if older than 300 days, rotate.
            if let Ok(meta) = fs::metadata(&cert_path) {
                if let Ok(modified) = meta.modified() {
                    if let Ok(age) = modified.elapsed() {
                        if age.as_secs() < 300 * 86400 {
                            return Ok((cert_path, key_path));
                        }
                    }
                }
            }
        }

        let mut sans = vec![
            "localhost".to_string(),
            "127.0.0.1".to_string(),
            mdns_hostname.to_string(),
        ];
        if let Some(ip) = lan_ip {
            if !ip.is_empty() && !sans.contains(&ip.to_string()) {
                sans.push(ip.to_string());
            }
        }
        if let Some(custom) = custom_hostname {
            let c = custom.trim();
            if !c.is_empty() && !sans.contains(&c.to_string()) {
                sans.push(c.to_string());
            }
        }

        let cert = generate_simple_self_signed(sans)
            .map_err(|e| format!("Certificate generation failed: {}", e))?;

        let cert_pem = cert.cert.pem();
        let key_pem = cert.signing_key.serialize_pem();

        fs::write(&cert_path, cert_pem).map_err(|e| format!("Failed to write cert: {}", e))?;
        fs::write(&key_path, key_pem).map_err(|e| format!("Failed to write key: {}", e))?;
        let _ = fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600));

        Ok((cert_path, key_path))
    }

    pub fn validate_custom_cert(cert_path: &str, key_path: &str) -> Result<(), String> {
        let cp = Path::new(cert_path.trim());
        let kp = Path::new(key_path.trim());
        if !cp.exists() || !cp.is_file() {
            return Err(format!("Certificate file not found: {}", cp.display()));
        }
        if !kp.exists() || !kp.is_file() {
            return Err(format!("Private key file not found: {}", kp.display()));
        }
        let cert_content =
            fs::read_to_string(cp).map_err(|e| format!("Cannot read certificate: {}", e))?;
        let key_content =
            fs::read_to_string(kp).map_err(|e| format!("Cannot read private key: {}", e))?;
        if !cert_content.contains("BEGIN CERTIFICATE") {
            return Err("Certificate file does not appear to be PEM-encoded.".to_string());
        }
        if !key_content.contains("PRIVATE KEY") {
            return Err("Key file does not appear to be a PEM-encoded private key.".to_string());
        }
        Ok(())
    }
}
