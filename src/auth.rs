use anyhow::Result;
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::http::HeaderMap;
use rand::Rng;

pub fn hash_password(password: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("Gagal hash password: {e}"))?
        .to_string();
    Ok(hash)
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub fn generate_token() -> String {
    let mut rng = rand::thread_rng();
    let bytes: [u8; 24] = rng.gen();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Mengekstrak token Jellyfin dari query `?api_key=`, header `X-Emby-Token`,
/// `Authorization: MediaBrowser ..., Token="..."`, atau `X-Emby-Authorization`.
pub fn extract_token(headers: &HeaderMap, api_key_query: Option<&str>) -> Option<String> {
    if let Some(k) = api_key_query {
        let trimmed = k.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }

    if let Some(val) = headers.get("x-emby-token").and_then(|v| v.to_str().ok()) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }

    for header_name in ["authorization", "x-emby-authorization"] {
        if let Some(raw) = headers.get(header_name).and_then(|v| v.to_str().ok()) {
            if let Some(tok) = parse_mediabrowser_field(raw, "Token") {
                return Some(tok);
            }
            if let Some(rest) = raw.strip_prefix("Bearer ").or_else(|| raw.strip_prefix("bearer ")) {
                let t = rest.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }

    None
}

pub fn extract_client_meta(headers: &HeaderMap) -> (String, String) {
    for header_name in ["authorization", "x-emby-authorization"] {
        if let Some(raw) = headers.get(header_name).and_then(|v| v.to_str().ok()) {
            let device_id = parse_mediabrowser_field(raw, "DeviceId")
                .unwrap_or_else(|| "unknown-device".to_string());
            let client = parse_mediabrowser_field(raw, "Client")
                .unwrap_or_else(|| "PX-Player".to_string());
            return (device_id, client);
        }
    }
    ("unknown-device".to_string(), "PX-Player".to_string())
}

fn parse_mediabrowser_field(header: &str, key: &str) -> Option<String> {
    let lower = header.to_ascii_lowercase();
    let needle = format!("{}=", key.to_ascii_lowercase());
    let idx = lower.find(&needle)?;
    let after = &header[idx + needle.len()..];
    let value = if let Some(quoted) = after.strip_prefix('"') {
        quoted.split('"').next().unwrap_or("")
    } else {
        after.split(',').next().unwrap_or("")
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}
