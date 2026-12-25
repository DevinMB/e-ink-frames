//! AES-256-GCM encryption for stored Wi-Fi credentials at rest (100% compatible with FrameHub v1 format)
//! plus constant-time HMAC-SHA256 signing and comparison helpers.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::fs;
use std::path::Path;
use subtle::ConstantTimeEq;

use crate::config::AppConfig;

const PREFIX: &str = "v1:";
const HKDF_SALT: &[u8] = b"framehub-wifi-salt-v1";
const HKDF_INFO: &[u8] = b"framehub-wifi-aes256gcm-v1";

type HmacSha256 = Hmac<Sha256>;

fn derive_key(raw_material: &[u8]) -> [u8; 32] {
    let hk = Hkdf::<Sha256>::new(Some(HKDF_SALT), raw_material);
    let mut okm = [0u8; 32];
    hk.expand(HKDF_INFO, &mut okm)
        .expect("32-byte HKDF-SHA256 output is always valid");
    okm
}

fn get_wifi_key(cfg: &AppConfig) -> Result<[u8; 32], String> {
    let explicit = cfg.wifi_encryption_key();
    if !explicit.is_empty() {
        return Ok(derive_key(explicit.as_bytes()));
    }
    let auth_sec = std::env::var("AUTH_SECRET")
        .unwrap_or_default()
        .trim()
        .to_string();
    if let Some(ref v) = cfg.auth_secret_override {
        if !v.trim().is_empty() {
            return Ok(derive_key(v.trim().as_bytes()));
        }
    } else if !auth_sec.is_empty() {
        return Ok(derive_key(auth_sec.as_bytes()));
    }

    let key_file = cfg.data_dir.join(".wifi_key");
    fs::create_dir_all(&cfg.data_dir).map_err(|e| format!("Failed creating data dir: {e}"))?;
    if key_file.is_file() {
        let raw = fs::read(&key_file).map_err(|e| format!("Failed reading key file: {e}"))?;
        let trimmed = trim_ascii_whitespace(&raw);
        if trimmed.len() >= 32 {
            return Ok(derive_key(trimmed));
        }
        // Older files hold 32 raw random bytes; one that starts or ends with a whitespace
        // byte must be used as-is, not trimmed (and replaced) on every read.
        if raw.len() >= 32 {
            return Ok(derive_key(&raw));
        }
    }

    // New key files are hex text, so trimming can never change them.
    let mut fresh = [0u8; 32];
    fill_random(&mut fresh);
    let hex: String = fresh.iter().map(|b| format!("{b:02x}")).collect();
    write_secret_file(&key_file, hex.as_bytes())?;
    Ok(derive_key(hex.as_bytes()))
}

fn trim_ascii_whitespace(mut slice: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = slice.split_first() {
        if first.is_ascii_whitespace() {
            slice = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = slice.split_last() {
        if last.is_ascii_whitespace() {
            slice = rest;
        } else {
            break;
        }
    }
    slice
}

#[cfg(unix)]
fn write_secret_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("Failed opening key file: {e}"))?;
    f.write_all(bytes)
        .map_err(|e| format!("Failed writing key file: {e}"))
}

#[cfg(not(unix))]
fn write_secret_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(path, bytes).map_err(|e| format!("Failed writing key file: {e}"))
}

pub fn encrypt_secret(plaintext: &str, cfg: &AppConfig) -> Result<String, String> {
    if plaintext.is_empty() {
        return Ok(String::new());
    }
    let key = get_wifi_key(cfg)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| e.to_string())?;
    let mut nonce_bytes = [0u8; 12];
    fill_random(&mut nonce_bytes);
    let nonce = Nonce::from(nonce_bytes);
    let ct = cipher
        .encrypt(&nonce, plaintext.as_bytes())
        .map_err(|_| "Encryption failure".to_string())?;
    let mut combined = Vec::with_capacity(12 + ct.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&ct);
    Ok(format!("{PREFIX}{}", URL_SAFE.encode(combined)))
}

pub fn decrypt_secret(ciphertext: &str, cfg: &AppConfig) -> Result<String, String> {
    if ciphertext.is_empty() {
        return Ok(String::new());
    }
    let b64 = ciphertext
        .strip_prefix(PREFIX)
        .ok_or_else(|| "Unsupported encrypted secret format".to_string())?;
    let raw = URL_SAFE
        .decode(b64)
        .or_else(|_| URL_SAFE_NO_PAD.decode(b64))
        .map_err(|_| "Corrupted base64 secret".to_string())?;
    if raw.len() < 28 {
        return Err("Truncated encrypted secret".to_string());
    }
    let (nonce_bytes, ct) = raw.split_first_chunk::<12>().ok_or("Truncated encrypted secret")?;
    let key = get_wifi_key(cfg)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| e.to_string())?;
    let pt = cipher
        .decrypt(&Nonce::from(*nonce_bytes), ct)
        .map_err(|_| "Decryption failed".to_string())?;
    String::from_utf8(pt).map_err(|_| "Invalid UTF-8 secret".to_string())
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.ct_eq(b).into()
}

pub fn hmac_sha256_hex(secret: &[u8], data: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC key length unrestricted");
    mac.update(data);
    hex::encode(mac.finalize().into_bytes())
}

/// Fills `buf` from the operating system's random source. Every key, token and code in the
/// app comes from here. Without randomness nothing safe can be made, so failing stops the request.
pub fn fill_random(buf: &mut [u8]) {
    getrandom::fill(buf).expect("the operating system's random source is unavailable");
}

pub fn random_token_urlsafe(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    fill_random(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Saved Wi-Fi passwords and the notification key must stay readable after a library
    /// update. The stored value was made by a separate implementation (Python `cryptography`).
    #[test]
    fn stored_secrets_stay_readable() {
        let raw = URL_SAFE
            .decode("AAECAwQFBgcICQoLTeTtVTOWaG6DI-aoRqazZt_wwTXOef9JwELs4j-V2Bzb0sOpNA==")
            .unwrap();
        let key = derive_key(b"example-secret-for-tests");
        let (nonce, ct) = raw.split_first_chunk::<12>().unwrap();
        let pt = Aes256Gcm::new_from_slice(&key).unwrap().decrypt(&Nonce::from(*nonce), ct).unwrap();
        assert_eq!(pt, b"correct horse battery");
    }

    /// Sign-in cookies are checked with this, so a change would sign everyone out. RFC 4231, case 2.
    #[test]
    fn signatures_match_the_standard() {
        assert_eq!(
            hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
