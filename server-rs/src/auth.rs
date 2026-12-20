//! Session signing (HMAC-SHA256), Google OAuth 2.0 + PKCE S256, and strict RBAC helpers.

use axum::http::{header, HeaderMap, StatusCode};
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::AppConfig;
use crate::crypto;
use crate::db;

pub const SESSION_COOKIE: &str = "framehub_session";
pub const OAUTH_COOKIE: &str = "framehub_oauth";
pub const INVITE_COOKIE: &str = "framehub_invite";
pub const SESSION_TTL_SECS: i64 = 30 * 24 * 3600;
pub const OAUTH_TTL_SECS: i64 = 600;
pub const INVITE_TTL_SECS: i64 = 900;

const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_USERINFO_URL: &str = "https://openidconnect.googleapis.com/v1/userinfo";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionUser {
    pub id: String,
    pub email: String,
    pub name: String,
    pub avatar_url: String,
    pub role: String,
    pub is_active: bool,
    pub social_enabled: bool,
    pub tour_completed: bool,
    /// Opted out of the circle directory.
    pub circle_hidden: bool,
    pub sensitive_label: String,
}

impl SessionUser {
    pub fn local_admin() -> Self {
        Self {
            id: "local-admin".to_string(),
            email: "admin@local".to_string(),
            name: "Admin".to_string(),
            avatar_url: String::new(),
            role: "admin".to_string(),
            is_active: true,
            social_enabled: true,
            tour_completed: false,
            circle_hidden: false,
            sensitive_label: "Sensitive / NSFW".to_string(),
        }
    }

    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn sign_payload(cfg: &AppConfig, data: &Value) -> String {
    let raw = serde_json::to_vec(data).unwrap_or_default();
    let payload = URL_SAFE.encode(raw);
    let sig = crypto::hmac_sha256_hex(&cfg.auth_secret(), payload.as_bytes());
    format!("{payload}.{sig}")
}

pub fn verify_payload(cfg: &AppConfig, token: &str) -> Option<Value> {
    let (payload, sig) = token.rsplit_once('.')?;
    let expected = crypto::hmac_sha256_hex(&cfg.auth_secret(), payload.as_bytes());
    if !crypto::constant_time_eq(sig.as_bytes(), expected.as_bytes()) {
        return None;
    }
    let decoded = URL_SAFE
        .decode(payload)
        .or_else(|_| URL_SAFE_NO_PAD.decode(payload))
        .ok()?;
    let val: Value = serde_json::from_slice(&decoded).ok()?;
    let exp = val.get("exp").and_then(|v| v.as_i64()).unwrap_or(0);
    if exp <= now_unix() {
        return None;
    }
    Some(val)
}

pub fn create_session_cookie(cfg: &AppConfig, uid: &str) -> String {
    let mut claims = json!({
        "uid": uid,
        "exp": now_unix() + SESSION_TTL_SECS
    });
    if uid == "local-admin" {
        claims["pwv"] = json!(admin_password_tag(cfg));
    }
    sign_payload(cfg, &claims)
}

/// Fingerprint of the current admin password. Password sessions carry it, so changing
/// ADMIN_PASSWORD signs out every existing password session.
fn admin_password_tag(cfg: &AppConfig) -> String {
    let full = crypto::hmac_sha256_hex(&cfg.auth_secret(), format!("admin-password:{}", cfg.admin_password()).as_bytes());
    full[..16].to_string()
}

pub fn format_cookie(name: &str, value: &str, max_age: i64, secure: bool) -> String {
    let mut s = format!("{name}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax");
    if secure {
        s.push_str("; Secure");
    }
    s
}

pub fn clear_cookie(name: &str, secure: bool) -> String {
    format_cookie(name, "", 0, secure)
}

pub fn get_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for val in headers.get_all(header::COOKIE) {
        if let Ok(s) = val.to_str() {
            for part in s.split(';') {
                let p = part.trim();
                if let Some((k, v)) = p.split_once('=') {
                    if k.trim() == name {
                        return Some(v.trim().to_string());
                    }
                }
            }
        }
    }
    None
}

pub fn request_base_url(headers: &HeaderMap, cfg: &AppConfig) -> String {
    let configured = cfg.public_base_url();
    if !configured.is_empty() {
        return configured;
    }
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .filter(|v| *v == "https" || *v == "http")
        .unwrap_or("http");
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost:8088");
    format!("{proto}://{host}")
}

pub fn build_google_authorize_request(
    headers: &HeaderMap,
    cfg: &AppConfig,
    invite_token: Option<&str>,
) -> (String, String) {
    let state = crypto::random_token_urlsafe(24);
    let verifier = crypto::random_token_urlsafe(48);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let redirect_uri = format!("{}/api/auth/google/callback", request_base_url(headers, cfg));

    let url = format!(
        "{GOOGLE_AUTH_URL}?client_id={}&redirect_uri={}&response_type=code&scope={}&state={}&code_challenge={}&code_challenge_method=S256&prompt=select_account",
        urlencoding::encode(&cfg.google_client_id()),
        urlencoding::encode(&redirect_uri),
        urlencoding::encode("openid email profile"),
        urlencoding::encode(&state),
        urlencoding::encode(&challenge),
    );
    let oauth_cookie = sign_payload(
        cfg,
        &json!({
            "state": state,
            "verifier": verifier,
            "redirect_uri": redirect_uri,
            "invite": invite_token.unwrap_or(""),
            "exp": now_unix() + OAUTH_TTL_SECS
        }),
    );
    (url, oauth_cookie)
}

#[derive(Deserialize)]
pub struct GoogleProfile {
    pub email: Option<String>,
    pub email_verified: Option<bool>,
    pub name: Option<String>,
    pub picture: Option<String>,
    pub sub: Option<String>,
}

pub async fn exchange_google_code(
    cfg: &AppConfig,
    code: &str,
    verifier: &str,
    redirect_uri: &str,
) -> Result<GoogleProfile, (StatusCode, String)> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "HTTP client init failed".to_string()))?;

    let tok_resp = client
        .post(GOOGLE_TOKEN_URL)
        .form(&[
            ("code", code),
            ("client_id", &cfg.google_client_id()),
            ("client_secret", &cfg.google_client_secret()),
            ("redirect_uri", redirect_uri),
            ("grant_type", "authorization_code"),
            ("code_verifier", verifier),
        ])
        .send()
        .await
        .map_err(|_| (StatusCode::UNAUTHORIZED, "Google token exchange failed".to_string()))?;

    if !tok_resp.status().is_success() {
        return Err((StatusCode::UNAUTHORIZED, "Google token exchange failed".to_string()));
    }
    let tok_json: Value = tok_resp
        .json()
        .await
        .map_err(|_| (StatusCode::UNAUTHORIZED, "Invalid Google token JSON".to_string()))?;
    let access_token = tok_json
        .get("access_token")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if access_token.is_empty() {
        return Err((StatusCode::UNAUTHORIZED, "Google access token missing".to_string()));
    }

    let info_resp = client
        .get(GOOGLE_USERINFO_URL)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|_| (StatusCode::UNAUTHORIZED, "Failed to fetch Google profile".to_string()))?;
    if !info_resp.status().is_success() {
        return Err((StatusCode::UNAUTHORIZED, "Failed to fetch Google profile".to_string()));
    }
    let profile: GoogleProfile = info_resp
        .json()
        .await
        .map_err(|_| (StatusCode::UNAUTHORIZED, "Invalid Google profile JSON".to_string()))?;
    if profile.email.as_deref().unwrap_or("").is_empty() || !profile.email_verified.unwrap_or(false)
    {
        return Err((StatusCode::FORBIDDEN, "Verified Google email required".to_string()));
    }
    Ok(profile)
}

pub fn resolve_user(
    headers: &HeaderMap,
    cfg: &AppConfig,
    database: &db::Database,
) -> Option<SessionUser> {
    if !cfg.auth_required() {
        return Some(SessionUser::local_admin());
    }
    let cookie = get_cookie(headers, SESSION_COOKIE)?;
    let data = verify_payload(cfg, &cookie)?;
    let uid = data.get("uid").and_then(|v| v.as_str()).unwrap_or("");

    if uid.is_empty() || uid == "local-admin" {
        let pwv = data.get("pwv").and_then(|v| v.as_str()).unwrap_or("");
        let current = admin_password_tag(cfg);
        return if !cfg.admin_password().is_empty() && crypto::constant_time_eq(pwv.as_bytes(), current.as_bytes()) {
            Some(SessionUser::local_admin())
        } else {
            None
        };
    }

    let mut user = database.get_user(uid).ok()??;
    if !user.is_active {
        return None;
    }

    if cfg.admin_emails().contains(&user.email.to_lowercase()) && user.role != "admin" {
        if let Ok(Some(updated)) = database.update_user(&user.id, Some("admin"), None, None, None) {
            user = updated;
        }
    }

    let sensitive_label = database.user_sensitive_label(&user.id);
    Some(SessionUser {
        id: user.id,
        email: user.email,
        name: user.name,
        avatar_url: user.avatar_url,
        role: user.role,
        is_active: user.is_active,
        social_enabled: user.social_enabled,
        tour_completed: user.tour_completed,
        circle_hidden: user.circle_hidden,
        sensitive_label,
    })
}

pub fn require_user(
    headers: &HeaderMap,
    cfg: &AppConfig,
    database: &db::Database,
) -> Result<SessionUser, (StatusCode, String)> {
    resolve_user(headers, cfg, database)
        .ok_or_else(|| (StatusCode::UNAUTHORIZED, "Authentication required".to_string()))
}

pub fn require_admin(
    headers: &HeaderMap,
    cfg: &AppConfig,
    database: &db::Database,
) -> Result<SessionUser, (StatusCode, String)> {
    let user = require_user(headers, cfg, database)?;
    if !user.is_admin() {
        return Err((StatusCode::FORBIDDEN, "Admin privileges required".to_string()));
    }
    Ok(user)
}

fn role_rank(role: &str) -> u8 {
    match role {
        "owner" => 3,
        "editor" => 2,
        "viewer" => 1,
        _ => 0,
    }
}

/// Strictly verify frame photo/settings membership (`owner` > `editor` > `viewer`).
/// Real Admin users do NOT bypass frame privacy for frames they aren't explicit members of;
/// only unauthenticated single-user local mode (`local-admin`) acts as local owner.
pub fn require_frame_access(
    user: &SessionUser,
    frame_id: &str,
    min_role: &str,
    database: &db::Database,
) -> Result<String, (StatusCode, String)> {
    if user.id == "local-admin" {
        return Ok("owner".to_string());
    }
    let role = database
        .get_membership_role(frame_id, &user.id)
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Database error".to_string()))?
        .ok_or_else(|| (StatusCode::FORBIDDEN, "Access denied for this frame".to_string()))?;
    if role_rank(&role) < role_rank(min_role) {
        return Err((
            StatusCode::FORBIDDEN,
            format!("{min_role} permission required for this frame"),
        ));
    }
    Ok(role)
}

pub fn require_social_or_frame_access(
    user: &SessionUser,
    frame_id: &str,
    database: &db::Database,
) -> Result<String, (StatusCode, String)> {
    if user.id == "local-admin" {
        return Ok("owner".to_string());
    }
    if let Ok(Some(role)) = database.get_membership_role(frame_id, &user.id) {
        return Ok(role);
    }
    if user.social_enabled
        && database
            .is_friend_of_frame_editor(frame_id, &user.id)
            .unwrap_or(false)
    {
        return Ok("friend".to_string());
    }
    Err((StatusCode::FORBIDDEN, "Access denied for this frame".to_string()))
}

#[cfg(test)]
mod admin_session_tests {
    use super::*;

    #[test]
    fn changing_the_admin_password_signs_out_password_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = AppConfig::for_test(tmp.path().to_path_buf(), tmp.path().into(), tmp.path().into());
        cfg.admin_password_override = Some("first-password-123".into());
        let database = db::Database::open(&cfg).unwrap();
        let cookie = |c: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::COOKIE, format!("{SESSION_COOKIE}={c}").parse().unwrap());
            h
        };
        let tok = create_session_cookie(&cfg, "local-admin");
        assert!(resolve_user(&cookie(&tok), &cfg, &database).is_some_and(|u| u.is_admin()));

        // An old-style token without the password fingerprint no longer works.
        let legacy = sign_payload(&cfg, &json!({ "uid": "local-admin", "exp": now_unix() + 60 }));
        assert!(resolve_user(&cookie(&legacy), &cfg, &database).is_none());

        cfg.admin_password_override = Some("second-password-456".into());
        assert!(resolve_user(&cookie(&tok), &cfg, &database).is_none(), "old password's session is dead");
        let fresh = create_session_cookie(&cfg, "local-admin");
        assert!(resolve_user(&cookie(&fresh), &cfg, &database).is_some());
    }
}
