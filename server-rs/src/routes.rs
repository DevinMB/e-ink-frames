//! Axum HTTP handlers for FrameHub (Web UI, Auth/SSO, RBAC, Social Circles, Photos, ESP32 Sync, USB Flasher).

use axum::body::Body;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path as StdPath, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

use crate::auth::{self, SessionUser};
use crate::config::{
    resolve_board_spec, BoardFirmwareSpec, BOARD_ID_709, BOARD_SPECS, FIRMWARE_VERSION, MAX_UPLOAD_BYTES,
};
use crate::crypto;
use crate::db::{FrameRow, PhotoRow};
use crate::displays;
use crate::imaging::{self, ProcessOptions};
use crate::security;
use crate::AppState;

pub type ApiError = (StatusCode, Json<Value>);

fn err(code: StatusCode, msg: impl Into<String>) -> ApiError {
    (code, Json(json!({ "detail": msg.into() })))
}

fn from_auth_err(e: (StatusCode, String)) -> ApiError {
    err(e.0, e.1)
}

fn db_err(_e: String) -> ApiError {
    // Never leak raw SQLite internal details to untrusted clients
    err(StatusCode::INTERNAL_SERVER_ERROR, "Internal storage error")
}

/// Strictly reject any path traversal components (`..`, root `/`, prefixes, backslashes, NULs).
fn safe_join(base: &StdPath, rel: &str) -> Result<PathBuf, ApiError> {
    if rel.is_empty() || rel.contains('\0') || rel.contains('\\') {
        return Err(err(StatusCode::FORBIDDEN, "Invalid path"));
    }
    let rel_path = StdPath::new(rel);
    let mut clean = PathBuf::new();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            _ => return Err(err(StatusCode::FORBIDDEN, "Path traversal blocked")),
        }
    }
    let joined = base.join(&clean);
    let canon_base = base
        .canonicalize()
        .map_err(|_| err(StatusCode::NOT_FOUND, "Resource directory unavailable"))?;
    let canon_target = joined
        .canonicalize()
        .map_err(|_| err(StatusCode::NOT_FOUND, "Not found"))?;
    if !canon_target.starts_with(&canon_base) || !canon_target.is_file() {
        return Err(err(StatusCode::FORBIDDEN, "Forbidden"));
    }
    Ok(canon_target)
}

/// Every segment non-empty and not "." or "..": the one spelling a stored media path has.
fn is_canonical_media_path(rel: &str) -> bool {
    !rel.is_empty() && rel.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn safe_unlink(media_dir: &StdPath, rel: &str) {
    if let Ok(path) = safe_join(media_dir, rel) {
        let _ = fs::remove_file(path);
    }
}

fn purge_expired_and_unlink(state: &AppState, frame_id: &str) {
    if let Ok(expired) = state.db.purge_expired_photos(frame_id) {
        for p in expired {
            if p.approval_status == "pending" {
                state.db.count_today("approval_expired");
            }
            for rel in [&p.original_rel, &p.preview_rel, &p.bin_rel, &p.gz_rel] {
                safe_unlink(&state.cfg.media_dir, rel);
            }
        }
    }
}

fn serialize_frame(
    f: &FrameRow,
    include_admin_secrets: bool,
    include_cover: bool,
    user_role_override: Option<&str>,
) -> Value {
    let prof = displays::get_profile(Some(&f.display_profile));
    let board_spec = resolve_board_spec(f.board_id.as_deref());
    let cover_url = if include_cover {
        f.cover_preview_rel
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| format!("/media/{s}"))
    } else {
        None
    };
    let eff_role = user_role_override
        .or(f.user_role.as_deref())
        .unwrap_or(if include_admin_secrets { "admin" } else { "editor" });

    let mut obj = json!({
        "id": f.id,
        "slug": f.slug,
        "name": f.name,
        "subtitle": f.subtitle,
        "orientation": f.orientation,
        "refresh_hours": f.refresh_hours,
        "checkin_minutes": f.checkin_minutes,
        "plugged_in": frame_plugged_in(f),
        "shuffle": f.shuffle,
        "pinned_photo_id": f.pinned_photo_id,
        "last_seen_at": f.last_seen_at,
        "battery_pct": f.battery_pct,
        "battery_mv": f.battery_mv,
        "rssi": f.rssi,
        "cached_count": f.cached_count,
        "current_photo_id": f.current_photo_id,
        "storage_kind": f.storage_kind,
        "storage_total_kb": f.storage_total_kb,
        "storage_used_kb": f.storage_used_kb,
        "allow_open_wifi": f.allow_open_wifi,
        "wifi_version": f.wifi_version,
        "firmware_channel": f.firmware_channel,
        "firmware_version": f.firmware_version,
        "board_id": f.board_id,
        "board_key": board_spec.key,
        "board_name": board_spec.short_name,
        "adoptable": f.adoptable,
        "display_profile": prof.id,
        "display_name": prof.short_name,
        "display_width": prof.width,
        "display_height": prof.height,
        "allow_friend_notes": f.allow_friend_notes,
        "is_nsfw": f.is_nsfw,
        "guest_mode": f.guest_mode,
        "friend_photo_mode": f.friend_photo_mode,
        "pending_friend_photos": f.pending_friend_photos,
        "latest_firmware_version": FIRMWARE_VERSION,
        "user_role": eff_role,
        "photo_count": f.photo_count,
        "total_gz_bytes": f.total_gz_bytes,
        "cover_preview_url": cover_url,
        "member_count": f.member_count,
        "note_count": f.note_count,
        "latest_note_body": f.latest_note_body,
        "latest_note_author": f.latest_note_author,
        "flash_budget_bytes": board_spec.flash_budget_bytes,
        "created_at": f.created_at,
    });

    // Fleet views (no cover) are for running the frames, not for reading people's notes.
    if !include_cover {
        obj["latest_note_body"] = Value::Null;
        obj["latest_note_author"] = Value::Null;
    }
    if eff_role == "owner" || eff_role == "admin" || include_admin_secrets {
        if let Some(m) = obj.as_object_mut() {
            m.insert("token".to_string(), json!(f.token));
            m.insert("wifi_ssid".to_string(), json!(f.wifi_ssid));
        }
    }
    if include_admin_secrets {
        if let Some(m) = obj.as_object_mut() {
            m.insert("adoption_code".to_string(), json!(f.adoption_code));
        }
    }
    obj
}

fn serialize_photo(p: &PhotoRow) -> Value {
    let ver: String = p.sha256.chars().take(8).collect();
    let prev = if ver.is_empty() {
        format!("/media/{}", p.preview_rel)
    } else {
        format!("/media/{}?v={ver}", p.preview_rel)
    };
    json!({
        "id": p.id,
        "frame_id": p.frame_id,
        "caption": p.caption,
        "sha256": p.sha256,
        "orientation": p.orientation,
        "width": p.width,
        "height": p.height,
        "bytes_raw": p.bytes_raw,
        "bytes_gz": p.bytes_gz,
        "pinned": p.pinned,
        "is_sensitive": p.is_sensitive,
        "approval_status": p.approval_status,
        "sender_user_id": p.sender_user_id,
        "sender_name": p.sender_name,
        "expires_at": p.expires_at,
        "created_at": p.created_at,
        "original_url": format!("/media/{}", p.original_rel),
        "preview_url": prev,
    })
}

fn board_fw_dir(state: &AppState, spec: &BoardFirmwareSpec) -> PathBuf {
    if spec.subdir.is_empty() {
        state.cfg.firmware_dir.clone()
    } else {
        state.cfg.firmware_dir.join(spec.subdir)
    }
}

fn ota_firmware_info(
    state: &AppState,
    channel: &str,
    board_id: Option<&str>,
) -> Option<(PathBuf, String, String, String, usize, String)> {
    let spec = resolve_board_spec(board_id);
    let chan = if channel == "canary" { "canary" } else { "stable" };
    let ota_dir = state.cfg.data_dir.join("ota");
    let staged_bin = ota_dir.join(format!("{}_{chan}.bin", spec.key));
    let staged_meta = ota_dir.join(format!("{}_{chan}.json", spec.key));
    if staged_bin.is_file() && staged_meta.is_file() {
        if let (Ok(meta_txt), Ok(raw)) = (fs::read_to_string(&staged_meta), fs::read(&staged_bin)) {
            if let Ok(meta) = serde_json::from_str::<Value>(&meta_txt) {
                let ver = meta
                    .get("version")
                    .and_then(|v| v.as_str())
                    .unwrap_or(FIRMWARE_VERSION)
                    .to_string();
                let board = meta
                    .get("board")
                    .and_then(|v| v.as_str())
                    .unwrap_or(spec.board_id)
                    .to_string();
                let sha = hex::encode(Sha256::digest(&raw));
                return Some((staged_bin, ver, board, chan.to_string(), raw.len(), sha));
            }
        }
    }
    let fw_path = board_fw_dir(state, spec).join("firmware.bin");
    let raw = fs::read(&fw_path).ok()?;
    let sha = hex::encode(Sha256::digest(&raw));
    Some((
        fw_path,
        FIRMWARE_VERSION.to_string(),
        spec.board_id.to_string(),
        chan.to_string(),
        raw.len(),
        sha,
    ))
}

fn auth_device(
    state: &AppState,
    slug: &str,
    headers: &HeaderMap,
    query_token: Option<&str>,
) -> Result<FrameRow, ApiError> {
    let frame = state
        .db
        .get_frame_by_slug(slug)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;

    let mut presented = String::new();
    if let Some(auth_hdr) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(rest) = auth_hdr.strip_prefix("Bearer ").or_else(|| auth_hdr.strip_prefix("bearer ")) {
            presented = rest.trim().to_string();
        }
    } else if let Some(qt) = query_token {
        presented = qt.trim().to_string();
    }

    if presented.is_empty() || !crypto::constant_time_eq(presented.as_bytes(), frame.token.as_bytes()) {
        return Err(err(StatusCode::UNAUTHORIZED, "Invalid frame token"));
    }
    Ok(frame)
}

/// Persist the edit settings used for a render so it can be reproduced later
/// (board-note placards, pipeline upgrades) without resetting the user's crop.
fn save_render_opts(state: &AppState, photo_id: &str, opts: &ProcessOptions) {
    if let Ok(json) = serde_json::to_string(opts) {
        let _ = state.db.set_photo_render(photo_id, &json, imaging::RENDER_VERSION);
    }
}

/// The edit settings a photo should be re-rendered with: its saved settings, or for
/// photos uploaded before settings were saved, safe defaults. "auto" fit mats a photo
/// whose shape doesn't match the frame instead of cropping heads off.
fn stored_render_opts(state: &AppState, frame: &FrameRow, photo: &PhotoRow) -> ProcessOptions {
    let mut opts = state
        .db
        .get_photo_render_opts(&photo.id)
        .ok()
        .flatten()
        .and_then(|j| serde_json::from_str::<ProcessOptions>(&j).ok())
        .unwrap_or_else(|| ProcessOptions {
            fit_mode: "auto".to_string(),
            ..Default::default()
        });
    // Settings that are exactly the old v2 defaults were never hand-tuned: give them
    // the current defaults instead of freezing the old look.
    if (opts.contrast - imaging::V2_DEFAULT_CONTRAST).abs() < 1e-6
        && (opts.saturation - imaging::V2_DEFAULT_SATURATION).abs() < 1e-6
    {
        opts.contrast = imaging::DEFAULT_CONTRAST;
        opts.saturation = imaging::DEFAULT_SATURATION;
    }
    opts.orientation = photo.orientation.clone();
    opts.display_profile = frame.display_profile.clone();
    opts
}

/// Frames on firmware 2.4.6+ with a 7.3" Spectra 6 panel draw the on-screen note
/// themselves (as an overlay on whatever photo is showing). Older firmware gets the
/// note baked into one photo, as before.
const OVERLAY_MIN_FIRMWARE: (u32, u32, u32) = (2, 4, 6);

fn parse_semver(v: &str) -> Option<(u32, u32, u32)> {
    let mut it = v.trim().trim_start_matches('v').split('.').map(|p| p.parse::<u32>().ok());
    Some((it.next()??, it.next()??, it.next().flatten().unwrap_or(0)))
}

fn frame_draws_note_overlay(frame: &FrameRow) -> bool {
    // The 7.09" board has drawn notes itself since its first release.
    if frame.board_id.as_deref() == Some(BOARD_ID_709) {
        return frame.display_profile == "spectra6_709" && frame.firmware_version.is_some();
    }
    // PhotoPainter boards only: the Feather S2 has no room for an extra screen-sized file.
    let photopainter = frame.board_id.as_deref().map(|b| b.starts_with("waveshare-photopainter")).unwrap_or(true);
    photopainter
        && frame.display_profile == "spectra6_73"
        && frame
            .firmware_version
            .as_deref()
            .and_then(parse_semver)
            .map(|v| v >= OVERLAY_MIN_FIRMWARE)
            .unwrap_or(false)
}

/// The note currently shown on this frame's screen (at most one), as placard text.
fn onscreen_note_text(state: &AppState, frame_id: &str) -> String {
    state
        .db
        .list_frame_notes(frame_id)
        .unwrap_or_default()
        .into_iter()
        .find(|n| n.show_on_screen)
        .map(|n| format!("{} - {}", n.body, n.author_name))
        .unwrap_or_default()
}

fn note_overlay_bytes(state: &AppState, frame: &FrameRow) -> Option<Vec<u8>> {
    if !frame_draws_note_overlay(frame) {
        return None;
    }
    let text = onscreen_note_text(state, &frame.id);
    imaging::render_note_overlay(&text, &frame.display_profile, &frame.orientation)
}

fn active_note_text(state: &AppState, frame_id: &str, photo_id: &str) -> String {
    state
        .db
        .list_frame_notes(frame_id)
        .unwrap_or_default()
        .into_iter()
        .find(|n| n.show_on_screen && n.photo_id.as_deref() == Some(photo_id))
        .map(|n| format!("{} - {}", n.body, n.author_name))
        .unwrap_or_default()
}

/// Re-render a photo from its saved original, keeping its saved crop/rotation/tone.
fn rerender_photo(state: &AppState, frame: &FrameRow, photo: &PhotoRow, note_text: &str) -> Result<(), String> {
    let orig_path = safe_join(&state.cfg.media_dir, &photo.original_rel).map_err(|_| "bad path".to_string())?;
    let raw_orig = fs::read(&orig_path).map_err(|e| format!("original missing: {e}"))?;
    let mut opts = stored_render_opts(state, frame, photo);
    opts.note_text = note_text.to_string();
    let processed = imaging::process_photo_bytes(&raw_orig, &opts)?;
    fs::write(state.cfg.media_dir.join(&photo.preview_rel), &processed.preview_png).map_err(|e| e.to_string())?;
    fs::write(state.cfg.media_dir.join(&photo.bin_rel), &processed.eink_bin).map_err(|e| e.to_string())?;
    fs::write(state.cfg.media_dir.join(&photo.gz_rel), &processed.eink_gz).map_err(|e| e.to_string())?;
    state.db.update_photo_rendered(
        &photo.id,
        (processed.width as i64, processed.height as i64),
        &processed.sha256,
        processed.eink_bin.len() as i64,
        processed.eink_gz.len() as i64,
    )?;
    save_render_opts(state, &photo.id, &opts);
    Ok(())
}

fn rerender_photo_with_note(state: &AppState, frame: &FrameRow, photo: &PhotoRow, note_text: &str) {
    let _ = rerender_photo(state, frame, photo, note_text);
}

/// One-time upgrade: re-render every photo produced by an older pipeline version so
/// existing albums get the current image quality. Frames notice the new SHA-256 and
/// re-download on their next sync. Runs in the background at startup.
/// Also run when a frame's screen type changes, for that frame's photos.
pub fn rerender_stale_photos(state: &AppState) -> (usize, usize) {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _running = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let stale = state.db.photos_needing_render(imaging::RENDER_VERSION).unwrap_or_default();
    let (mut ok, mut failed) = (0usize, 0usize);
    for (photo_id, frame_id) in stale {
        let (Ok(Some(frame)), Ok(Some(photo))) = (state.db.get_frame(&frame_id), state.db.get_photo(&frame_id, &photo_id)) else {
            failed += 1;
            continue;
        };
        let note = active_note_text(state, &frame_id, &photo_id);
        match rerender_photo(state, &frame, &photo, &note) {
            Ok(()) => {
                ok += 1;
                // Screen type changed again while this one was rendering: leave it queued for
                // the run that change started.
                let now = state.db.get_frame(&frame_id).ok().flatten();
                if now.is_some_and(|f| f.display_profile != frame.display_profile) {
                    let _ = state.db.mark_frame_photos_stale(&frame_id);
                }
            }
            Err(e) => {
                failed += 1;
                tracing::warn!("re-render of photo {photo_id} failed: {e}");
            }
        }
    }
    (ok, failed)
}

// ---------- Static, PWA & Health ----------

pub async fn serve_index(State(state): State<Arc<AppState>>) -> Result<Response, ApiError> {
    let path = safe_join(&state.cfg.static_dir, "index.html")?;
    let body = fs::read(&path).map_err(|_| err(StatusCode::NOT_FOUND, "UI missing"))?;
    Ok((
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        body,
    )
        .into_response())
}

pub async fn serve_privacy(State(state): State<Arc<AppState>>) -> Result<Response, ApiError> {
    let path = safe_join(&state.cfg.static_dir, "privacy.html")?;
    let body = fs::read(&path).map_err(|_| err(StatusCode::NOT_FOUND, "Privacy policy missing"))?;
    Ok((
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        body,
    )
        .into_response())
}

pub async fn serve_static(
    State(state): State<Arc<AppState>>,
    Path(rel): Path<String>,
) -> Result<Response, ApiError> {
    let path = safe_join(&state.cfg.static_dir, &rel)?;
    let bytes = fs::read(&path).map_err(|_| err(StatusCode::NOT_FOUND, "Not found"))?;
    let mime = mime_guess::from_path(&path).first_or_octet_stream();
    Ok((
        [
            (header::CONTENT_TYPE, mime.as_ref().to_string()),
            (header::CACHE_CONTROL, "public, max-age=3600".to_string()),
        ],
        bytes,
    )
        .into_response())
}

pub async fn serve_manifest(State(state): State<Arc<AppState>>) -> Result<Response, ApiError> {
    let path = safe_join(&state.cfg.static_dir, "manifest.webmanifest")?;
    let bytes = fs::read(&path).map_err(|_| err(StatusCode::NOT_FOUND, "Manifest missing"))?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/manifest+json"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        bytes,
    )
        .into_response())
}

pub async fn serve_sw(State(state): State<Arc<AppState>>) -> Result<Response, ApiError> {
    let path = safe_join(&state.cfg.static_dir, "sw.js")?;
    let bytes = fs::read(&path).map_err(|_| err(StatusCode::NOT_FOUND, "Service worker missing"))?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        bytes,
    )
        .into_response())
}

pub async fn health(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "status": "ok",
        "service": "framehub",
        "engine": "rust-axum",
        "firmware_version": FIRMWARE_VERSION,
        "commit": state.cfg.app_commit,
    }))
}

pub async fn api_displays() -> Json<Value> {
    let boards: Vec<Value> = crate::config::BOARD_SPECS
        .iter()
        .map(|b| {
            json!({
                "key": b.key,
                "board_id": b.board_id,
                "name": b.name,
                "short_name": b.short_name,
                "chip_family": b.chip_family,
                "flash_budget_bytes": b.flash_budget_bytes,
                "usb_vendor_ids": b.usb_vendor_ids,
                "usb_product_ids": b.usb_product_ids,
            })
        })
        .collect();
    Json(json!({ "displays": displays::list_profiles(), "boards": boards }))
}

// ---------- Auth & Google SSO ----------

/// Optional "Made by" credit on the sign-in page, set per deployment with
/// `CREDIT_NAME` and `CREDIT_URL` (https only). Omitted when either is missing.
pub fn site_credit() -> Value {
    let name: String = std::env::var("CREDIT_NAME")
        .unwrap_or_default()
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect();
    let url = std::env::var("CREDIT_URL").unwrap_or_default().trim().to_string();
    let url_ok = url.starts_with("https://") && url.len() <= 200 && !url.contains(char::is_whitespace);
    if name.is_empty() || !url_ok {
        return Value::Null;
    }
    json!({ "name": name, "url": url })
}

/// Facebook, Messenger, Instagram and similar apps open links in their own browser,
/// where phone notifications and "Add to Home Screen" don't work.
pub fn is_inapp_browser(ua: &str) -> bool {
    ["FBAN/", "FBAV/", "FB_IAB", "Instagram", "musical_ly", "BytedanceWebview", "Snapchat", " Line/"]
        .iter()
        .any(|m| ua.contains(m))
}

#[derive(Deserialize, Default)]
pub struct AuthStatusQuery {
    /// "1" when the page runs as the installed home-screen app.
    pub app: Option<String>,
}

pub async fn auth_status(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    extensions: axum::http::Extensions,
    q: Result<Query<AuthStatusQuery>, axum::extract::rejection::QueryRejection>,
) -> Json<Value> {
    let user = auth::resolve_user(&headers, &state.cfg, &state.db);
    if let Some(u) = user.as_ref().filter(|u| u.id != "local-admin") {
        let ua = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("");
        let homescreen = q.as_ref().ok().and_then(|q| q.app.as_deref()) == Some("1");
        let _ = state.db.note_client_kind(&u.id, is_inapp_browser(ua), homescreen);
    }
    let peer = extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0);
    let home = security::is_home_network(&headers, peer);
    Json(json!({
        "auth_required": state.cfg.auth_required(),
        "google_enabled": state.cfg.google_enabled(),
        // The admin password only works from the home network, so only offer it there.
        "password_enabled": !state.cfg.admin_password().is_empty() && home,
        "authenticated": user.is_some(),
        "user": user,
        "credit": site_credit(),
    }))
}

pub async fn auth_invite_landing(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let valid = state
        .db
        .get_valid_invite_by_token(&token)
        .map_err(db_err)?;
    let Some(inv) = valid else {
        // Someone already signed in (often the person who used this invite) just goes
        // to the app: no scary "expired" error for re-opening an old link.
        if auth::require_user(&headers, &state.cfg, &state.db).is_ok() {
            return Ok(Redirect::temporary("/").into_response());
        }
        return Ok(Redirect::temporary("/?auth_error=invite_invalid").into_response());
    };
    let signed = auth::sign_payload(
        &state.cfg,
        &json!({
            "token": inv.token,
            "label": inv.label,
            "exp": auth::now_unix() + auth::INVITE_TTL_SECS,
        }),
    );
    let secure = security::is_https(&headers, &state.cfg.public_base_url());
    let mut resp = Redirect::temporary("/?invite=1").into_response();
    resp.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_str(&auth::format_cookie(
            auth::INVITE_COOKIE,
            &signed,
            auth::INVITE_TTL_SECS,
            secure,
        ))
        .unwrap(),
    );
    Ok(resp)
}

pub async fn auth_google_start(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if !state.cfg.google_enabled() {
        return Err(err(StatusCode::SERVICE_UNAVAILABLE, "Google SSO is not configured"));
    }
    let invite_token = auth::get_cookie(&headers, auth::INVITE_COOKIE)
        .and_then(|c| auth::verify_payload(&state.cfg, &c))
        .and_then(|v| v.get("token").and_then(|t| t.as_str()).map(|s| s.to_string()));
    let (url, oauth_cookie) =
        auth::build_google_authorize_request(&headers, &state.cfg, invite_token.as_deref());
    let secure = security::is_https(&headers, &state.cfg.public_base_url());
    let mut resp = Redirect::temporary(&url).into_response();
    resp.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_str(&auth::format_cookie(
            auth::OAUTH_COOKIE,
            &oauth_cookie,
            auth::OAUTH_TTL_SECS,
            secure,
        ))
        .unwrap(),
    );
    Ok(resp)
}

#[derive(Deserialize)]
pub struct GoogleCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

pub async fn auth_google_callback(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<GoogleCallbackQuery>,
) -> Result<Response, ApiError> {
    if !state.cfg.google_enabled() {
        return Err(err(StatusCode::SERVICE_UNAVAILABLE, "Google SSO is not configured"));
    }
    if let Some(e) = q.error {
        return Ok(Redirect::temporary(&format!("/?auth_error={}", urlencoding::encode(&e))).into_response());
    }
    let code = q.code.unwrap_or_default();
    let st = q.state.unwrap_or_default();
    if code.is_empty() || st.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Missing OAuth code or state"));
    }
    let cookie_raw = auth::get_cookie(&headers, auth::OAUTH_COOKIE)
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "OAuth session expired — please try signing in again"))?;
    let cookie_data = auth::verify_payload(&state.cfg, &cookie_raw)
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Invalid OAuth state"))?;
    let expected_state = cookie_data.get("state").and_then(|v| v.as_str()).unwrap_or("");
    if !crypto::constant_time_eq(expected_state.as_bytes(), st.as_bytes()) {
        return Err(err(StatusCode::BAD_REQUEST, "OAuth state mismatch"));
    }
    let verifier = cookie_data
        .get("verifier")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let redirect_uri = cookie_data
        .get("redirect_uri")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let profile = auth::exchange_google_code(&state.cfg, &code, verifier, redirect_uri)
        .await
        .map_err(from_auth_err)?;

    let email = profile.email.unwrap_or_default().trim().to_lowercase();
    let is_admin = state.cfg.admin_emails().contains(&email);
    let existing_user = state.db.get_user_by_email(&email).map_err(db_err)?;

    // Check for a valid admin-issued invite token (from OAuth cookie or invite cookie)
    let invite_token = cookie_data
        .get("invite")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| {
            auth::get_cookie(&headers, auth::INVITE_COOKIE)
                .and_then(|c| auth::verify_payload(&state.cfg, &c))
                .and_then(|v| v.get("token").and_then(|t| t.as_str()).map(|s| s.to_string()))
        });

    let valid_invite = match invite_token.as_deref() {
        Some(tok) => state.db.get_valid_invite_by_token(tok).map_err(db_err)?,
        None => None,
    };

    // Closed-door invite-only gate: reject unknown users without an admin invite or pre-invited account
    if !is_admin && existing_user.is_none() && valid_invite.is_none() {
        let secure = security::is_https(&headers, &state.cfg.public_base_url());
        let mut resp = Redirect::temporary("/?auth_error=invite_required").into_response();
        resp.headers_mut().append(
            header::SET_COOKIE,
            HeaderValue::from_str(&auth::clear_cookie(auth::OAUTH_COOKIE, secure)).unwrap(),
        );
        resp.headers_mut().append(
            header::SET_COOKIE,
            HeaderValue::from_str(&auth::clear_cookie(auth::INVITE_COOKIE, secure)).unwrap(),
        );
        return Ok(resp);
    }

    let user = state
        .db
        .upsert_google_user(
            &email,
            profile.name.as_deref().unwrap_or(""),
            profile.picture.as_deref().unwrap_or(""),
            profile.sub.as_deref().unwrap_or(&email),
            is_admin,
        )
        .map_err(db_err)?;

    if !user.is_active {
        return Err(err(StatusCode::FORBIDDEN, "Account has been disabled by an administrator"));
    }

    // Apply Circle, optional Frame, and Social policy from the invite link (and burn 1 use)
    if let Some(inv) = valid_invite {
        let _ = state.db.consume_invite_for_user(&inv.id, &user.id, existing_user.is_none());
    }

    let sess = auth::create_session_cookie(&state.cfg, &user.id);
    let secure = security::is_https(&headers, &state.cfg.public_base_url());
    let mut resp = Redirect::temporary("/").into_response();
    resp.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_str(&auth::clear_cookie(auth::OAUTH_COOKIE, secure)).unwrap(),
    );
    resp.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_str(&auth::clear_cookie(auth::INVITE_COOKIE, secure)).unwrap(),
    );
    resp.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_str(&auth::format_cookie(
            auth::SESSION_COOKIE,
            &sess,
            auth::SESSION_TTL_SECS,
            secure,
        ))
        .unwrap(),
    );
    Ok(resp)
}

#[derive(Deserialize)]
pub struct LoginIn {
    pub password: String,
}

pub async fn auth_login(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    extensions: axum::http::Extensions,
    Json(body): Json<LoginIn>,
) -> Result<Response, ApiError> {
    let expected = state.cfg.admin_password();
    let peer = extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0);
    if !expected.is_empty() && !security::is_home_network(&headers, peer) {
        return Err(err(
            StatusCode::FORBIDDEN,
            "The admin password only works on the home network. Use Continue with Google.",
        ));
    }
    if expected.is_empty() {
        if state.cfg.google_enabled() {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "Password sign-in is disabled; use Google SSO",
            ));
        }
        return Ok(Json(json!({
            "ok": true,
            "auth_required": false,
            "user": SessionUser::local_admin()
        }))
        .into_response());
    }
    if !crypto::constant_time_eq(body.password.as_bytes(), expected.as_bytes()) {
        return Err(err(StatusCode::UNAUTHORIZED, "Incorrect password"));
    }
    let tok = auth::create_session_cookie(&state.cfg, "local-admin");
    let secure = security::is_https(&headers, &state.cfg.public_base_url());
    let mut resp = Json(json!({
        "ok": true,
        "authenticated": true,
        "user": SessionUser::local_admin()
    }))
    .into_response();
    resp.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_str(&auth::format_cookie(
            auth::SESSION_COOKIE,
            &tok,
            auth::SESSION_TTL_SECS,
            secure,
        ))
        .unwrap(),
    );
    Ok(resp)
}

pub async fn auth_logout(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let secure = security::is_https(&headers, &state.cfg.public_base_url());
    let mut resp = Json(json!({ "ok": true })).into_response();
    resp.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_str(&auth::clear_cookie(auth::SESSION_COOKIE, secure)).unwrap(),
    );
    resp.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_str(&auth::clear_cookie(auth::OAUTH_COOKIE, secure)).unwrap(),
    );
    resp
}

#[derive(Deserialize)]
pub struct TourStateIn {
    #[serde(default = "default_true")]
    pub completed: bool,
}

pub async fn api_update_my_tour(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<TourStateIn>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    state
        .db
        .set_user_tour_completed(&user.id, body.completed)
        .map_err(db_err)?;
    Ok(Json(json!({ "tour_completed": body.completed })))
}

// ---------- Phone notifications (Web Push) ----------

pub async fn api_push_config(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let key = crate::push::public_key(&state.db, &state.cfg)
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Notifications are unavailable"))?;
    let devices = state.db.list_push_subscriptions(&user.id).map_err(db_err)?.len();
    Ok(Json(json!({ "public_key": key, "devices": devices })))
}

#[derive(Deserialize)]
pub struct PushKeysIn {
    pub p256dh: String,
    pub auth: String,
}

#[derive(Deserialize)]
pub struct PushSubscribeIn {
    pub endpoint: String,
    pub keys: Option<PushKeysIn>,
}

pub async fn api_push_subscribe(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<PushSubscribeIn>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if user.id == "local-admin" {
        return Err(err(StatusCode::BAD_REQUEST, "Sign in with Google to get notifications on this device"));
    }
    let keys = body
        .keys
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Subscription keys are missing"))?;
    if body.endpoint.len() > 1024 || !crate::push::endpoint_allowed(&body.endpoint) {
        return Err(err(StatusCode::BAD_REQUEST, "This browser's push service isn't supported"));
    }
    if !crate::push::keys_valid(&keys.p256dh, &keys.auth) {
        return Err(err(StatusCode::BAD_REQUEST, "Subscription keys are invalid"));
    }
    state
        .db
        .upsert_push_subscription(&user.id, &body.endpoint, &keys.p256dh, &keys.auth)
        .map_err(db_err)?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn api_push_unsubscribe(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<PushSubscribeIn>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    state
        .db
        .delete_user_push_subscription(&user.id, &body.endpoint)
        .map_err(db_err)?;
    Ok(Json(json!({ "ok": true })))
}

/// "Send me a test" so people can see what a notification looks like right after turning it on.
pub async fn api_push_test(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let notice = crate::push::Notice {
        title: "Notifications are on".into(),
        body: "You'll hear from FrameHub when a friend's photo is waiting for your OK.".into(),
        url: "/".into(),
        tag: "framehub-test".into(),
    };
    crate::push::notify_users(&state.db, &state.cfg, std::slice::from_ref(&user.id), &notice).await;
    Ok(Json(json!({ "ok": true })))
}

/// Admins hear about frames whose battery behaves oddly (fast drain, sudden drop), at most
/// once every 3 days per frame and kind, so they can go take a look.
fn alert_on_unusual_battery(state: &Arc<AppState>, frame: &FrameRow) {
    let health = state.db.battery_health(&frame.id);
    let (kind, body) = match health.status.as_str() {
        "fast_drain" => (
            "fast_drain",
            format!(
                "Losing about {}% a day on battery. That's much faster than it should; worth a look.",
                health.pct_per_day.unwrap_or_default()
            ),
        ),
        "sudden_drop" => (
            "sudden_drop",
            "Its battery dropped suddenly while unplugged. Could be a bad battery or a stuck wake-up.".to_string(),
        ),
        _ => return,
    };
    let key = format!("battery_alert:{}:{kind}", frame.id);
    let recent = state
        .db
        .setting_get(&key)
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok())
        .is_some_and(|t| (Utc::now() - t.with_timezone(&Utc)).num_hours() < 72);
    if recent {
        return;
    }
    let _ = state.db.setting_set(&key, Some(&Utc::now().to_rfc3339()));
    if state.diary_is_on() {
        let _ = state.db.diary_record("alert", &format!("device:{}", frame.slug), kind, "triggered", None, &body);
    }
    let admins = state.db.admin_user_ids().unwrap_or_default();
    if admins.is_empty() {
        return;
    }
    let notice = crate::push::Notice {
        title: format!("{}: battery needs a look", frame.name),
        body,
        url: "/?admin=frames".into(),
        tag: format!("battery-odd-{}", frame.id),
    };
    let st = state.clone();
    tokio::spawn(async move { crate::push::notify_users(&st.db, &st.cfg, &admins, &notice).await });
}

// ---------- Silent-frame watch (admin opt-in per frame) ----------

#[derive(Deserialize)]
pub struct WatchIn {
    pub watch: bool,
}

pub async fn api_admin_watch_frame(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(frame_id): Path<String>,
    Json(body): Json<WatchIn>,
) -> Result<Json<Value>, ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let frame = state
        .db
        .get_frame(&frame_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    crate::ops::audit(
        &state,
        &admin,
        format!("Turned {} the gone-quiet alert for {}", if body.watch { "on" } else { "off" }, frame.name),
    );
    let key = format!("offline_watch:{frame_id}");
    state.db.setting_set(&key, if body.watch { Some("1") } else { None }).map_err(db_err)?;
    if !body.watch {
        let _ = state.db.setting_set(&format!("offline_alerted:{frame_id}"), None);
    }
    Ok(Json(json!({ "watch_offline": body.watch })))
}

/// Runs every few minutes: pings admins once when a watched frame goes quiet.
pub async fn check_silent_frames(state: &Arc<AppState>) {
    let admins = state.db.admin_user_ids().unwrap_or_default();
    for (frame, hours) in state.db.silent_watched_frames().unwrap_or_default() {
        let key = format!("offline_alerted:{}", frame.id);
        if state.db.setting_get(&key).is_some() {
            continue;
        }
        let _ = state.db.setting_set(&key, frame.last_seen_at.as_deref().or(Some("?")));
        if state.diary_is_on() {
            let _ = state.db.diary_record("alert", &format!("device:{}", frame.slug), "silent", "triggered", None,
                &format!("{} quiet for {hours}h", frame.name));
        }
        let notice = crate::push::Notice {
            title: format!("{} has gone quiet", frame.name),
            body: format!(
                "No check-in for {hours} hours (it usually checks in every {}h). Battery, Wi-Fi or power may need a look.",
                frame.refresh_hours.max(1)
            ),
            url: "/?admin=frames".into(),
            tag: format!("silent-{}", frame.id),
        };
        crate::push::notify_users(&state.db, &state.cfg, &admins, &notice).await;
    }
}

/// A watched frame that was reported quiet just checked in: say so, and re-arm the alert.
fn note_frame_back(state: &Arc<AppState>, frame: &FrameRow) {
    let key = format!("offline_alerted:{}", frame.id);
    if state.db.setting_get(&key).is_none() {
        return;
    }
    let _ = state.db.setting_set(&key, None);
    let admins = state.db.admin_user_ids().unwrap_or_default();
    let notice = crate::push::Notice {
        title: format!("{} is back", frame.name),
        body: "It just checked in again.".into(),
        url: "/?admin=frames".into(),
        tag: format!("silent-{}", frame.id),
    };
    let st = state.clone();
    tokio::spawn(async move { crate::push::notify_users(&st.db, &st.cfg, &admins, &notice).await });
}

// ---------- Errors from people's browsers ----------

#[derive(Deserialize)]
pub struct ClientErrorIn {
    pub message: String,
    pub source: Option<String>,
    pub line: Option<i64>,
    pub col: Option<i64>,
    pub page: Option<String>,
}

pub async fn api_client_error(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<ClientErrorIn>,
) -> Result<StatusCode, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let clip = |s: &str, n: usize| -> String { s.chars().filter(|c| !c.is_control()).take(n).collect() };
    let message = clip(body.message.trim(), 300);
    if message.is_empty() {
        return Ok(StatusCode::NO_CONTENT);
    }
    // Keep only our own script's file name (no query strings, no third-party URLs).
    let source = body
        .source
        .as_deref()
        .and_then(|s| s.rsplit('/').next())
        .map(|s| clip(s.split(['?', '#']).next().unwrap_or(""), 60))
        .unwrap_or_default();
    let page = clip(body.page.as_deref().unwrap_or(""), 60);
    let agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(short_agent)
        .unwrap_or_default();
    let uid = if user.id == "local-admin" { "local-admin".to_string() } else { user.id.clone() };
    let _ = state.db.record_client_error(&uid, &message, &source, body.line, body.col, &page, &agent);
    Ok(StatusCode::NO_CONTENT)
}

/// "iPhone · Safari", "Android · Chrome", "Mac · Chrome"... enough to reproduce, nothing more.
pub fn short_agent(ua: &str) -> String {
    let device = if ua.contains("iPhone") {
        "iPhone"
    } else if ua.contains("iPad") {
        "iPad"
    } else if ua.contains("Android") {
        "Android"
    } else if ua.contains("Mac OS") {
        "Mac"
    } else if ua.contains("Windows") {
        "Windows"
    } else if ua.contains("Linux") {
        "Linux"
    } else {
        "Other"
    };
    let browser = if ua.contains("Edg/") {
        "Edge"
    } else if ua.contains("FBAN") || ua.contains("FB_IAB") || ua.contains("Messenger") {
        "Facebook in-app"
    } else if ua.contains("Instagram") {
        "Instagram in-app"
    } else if ua.contains("CriOS") || ua.contains("Chrome/") {
        "Chrome"
    } else if ua.contains("FxiOS") || ua.contains("Firefox/") {
        "Firefox"
    } else if ua.contains("Safari/") {
        "Safari"
    } else {
        "Other"
    };
    format!("{device} · {browser}")
}

/// Tells the people who can approve it (not the sender) that a friend photo needs their OK.
/// A photo marked NSFW says so, in each person's own wording, and never shows a picture.
fn notify_pending_friend_photo(state: &Arc<AppState>, frame: &FrameRow, photo: &PhotoRow) {
    let sender_id = photo.sender_user_id.as_deref().unwrap_or("");
    let sender_name = &photo.sender_name;
    let recipients: Vec<String> = if photo.is_sensitive {
        state.db.nsfw_reviewer_ids(&frame.id, sender_id)
    } else {
        state.db.frame_approver_ids(&frame.id)
    }
    .unwrap_or_default()
    .into_iter()
    .filter(|id| id != sender_id)
    .collect();
    let notices: Vec<(String, crate::push::Notice)> = recipients
        .into_iter()
        .map(|id| {
            let marked = if photo.is_sensitive {
                format!(" marked {}", state.db.user_sensitive_label(&id))
            } else {
                String::new()
            };
            let pending = state.db.count_pending_friend_photos(&frame.id, &id).unwrap_or(1).max(1);
            let (title, body) = if pending > 1 {
                (
                    format!("{pending} photos are waiting for your OK"),
                    format!("Newest from {sender_name}{marked}, for {}. Tap to review.", frame.name),
                )
            } else {
                (
                    format!("{sender_name} sent you a photo{marked}"),
                    format!("It's waiting for your OK before it shows on {}. Tap to review.", frame.name),
                )
            };
            let notice = crate::push::Notice {
                title,
                body,
                url: format!("/?frame={}&review=1", urlencoding::encode(&frame.id)),
                tag: format!("pending-{}", frame.id),
            };
            (id, notice)
        })
        .collect();
    let st = state.clone();
    tokio::spawn(async move {
        for (id, notice) in notices {
            crate::push::notify_users(&st.db, &st.cfg, &[id], &notice).await;
        }
    });
}

/// 403 unless this frame member may see this photo (by id or media path).
fn require_photo_visible(state: &AppState, frame_id: &str, key: &str, user_id: &str) -> Result<(), ApiError> {
    if state.db.can_user_see_photo(frame_id, key, user_id).map_err(db_err)? {
        Ok(())
    } else {
        Err(err(StatusCode::FORBIDDEN, "You do not have permission to view this photo"))
    }
}

fn note_notice(frame: &FrameRow, note_id: &str, title: String, body: &str) -> crate::push::Notice {
    crate::push::Notice {
        title,
        body: body.trim().to_string(),
        url: format!("/?frame={}&notes=1", urlencoding::encode(&frame.id)),
        // One tag per conversation: a newer reply replaces the older notification.
        tag: format!("note-{note_id}"),
    }
}

/// Tells a frame's owners and editors (not the author) about a new note.
fn notify_new_note(state: &Arc<AppState>, frame: &FrameRow, note: &crate::db::FrameNoteRow) {
    let to: Vec<String> = state
        .db
        .frame_approver_ids(&frame.id)
        .unwrap_or_default()
        .into_iter()
        .filter(|id| id != &note.author_user_id)
        .collect();
    if to.is_empty() {
        return;
    }
    let notice = note_notice(frame, &note.id, format!("{} left a note on {}", note.author_name, frame.name), &note.body);
    let st = state.clone();
    tokio::spawn(async move { crate::push::notify_users(&st.db, &st.cfg, &to, &notice).await });
}

/// Tells the note's author and earlier repliers (not the person replying) about a reply.
/// `note` holds the comments from before this reply.
fn notify_note_reply(
    state: &Arc<AppState>,
    frame: &FrameRow,
    note: &crate::db::FrameNoteRow,
    actor_id: &str,
    actor_name: &str,
    reply: &str,
) {
    let mut to: Vec<String> = Vec::new();
    for id in std::iter::once(&note.author_user_id).chain(note.comments.iter().map(|c| &c.author_user_id)) {
        if id != actor_id && !to.contains(id) && state.db.can_hear_note_reply(note, actor_id, id) {
            to.push(id.clone());
        }
    }
    if to.is_empty() {
        return;
    }
    let (author, others): (Vec<String>, Vec<String>) = to.into_iter().partition(|id| id == &note.author_user_id);
    let mine = note_notice(frame, &note.id, format!("{actor_name} replied to your note"), reply);
    let also = note_notice(frame, &note.id, format!("{actor_name} also replied on {}", frame.name), reply);
    let st = state.clone();
    tokio::spawn(async move {
        crate::push::notify_users(&st.db, &st.cfg, &author, &mine).await;
        crate::push::notify_users(&st.db, &st.cfg, &others, &also).await;
    });
}

// ---------- Protected Media ----------

pub async fn serve_media(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(rel_path): Path<String>,
) -> Result<Response, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    // Only the exact stored form ("slug/file.ext") is served. Variants like "slug//file",
    // "slug/./file" or a trailing "/" would open the same file but slip past the
    // sensitive-photo lookup below, which matches the stored path exactly.
    if !is_canonical_media_path(&rel_path) {
        return Err(err(StatusCode::NOT_FOUND, "Media not found"));
    }
    let slug = rel_path.split('/').next().unwrap_or("");
    let frame = state
        .db
        .get_frame_by_slug(slug)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Media not found"))?;
    auth::require_frame_access(&user, &frame.id, "viewer", &state.db).map_err(from_auth_err)?;
    require_photo_visible(&state, &frame.id, &rel_path, &user.id)?;

    let target = safe_join(&state.cfg.media_dir, &rel_path)?;
    let bytes = fs::read(&target).map_err(|_| err(StatusCode::NOT_FOUND, "Media not found"))?;
    let mime = mime_guess::from_path(&target).first_or_octet_stream();
    Ok((
        [
            (header::CONTENT_TYPE, mime.as_ref().to_string()),
            (header::CACHE_CONTROL, "private, max-age=86400".to_string()),
        ],
        bytes,
    )
        .into_response())
}

// ---------- Frames CRUD, Adoption & Encrypted Wi-Fi ----------

pub async fn api_list_frames(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let local_mode = user.id == "local-admin";
    let mut frames = state
        .db
        .list_frames(Some(&user.id), local_mode)
        .map_err(db_err)?;
    // Only count photos this person can actually review.
    for f in frames.iter_mut().filter(|f| f.pending_friend_photos > 0) {
        f.pending_friend_photos = state.db.count_pending_friend_photos(&f.id, &user.id).map_err(db_err)?;
    }
    let serialized: Vec<Value> = frames
        .iter()
        .map(|f| serialize_frame(f, local_mode || user.is_admin(), true, None))
        .collect();
    Ok(Json(json!({ "frames": serialized })))
}

#[derive(Deserialize)]
pub struct FrameCreateIn {
    pub name: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default = "default_landscape")]
    pub orientation: String,
    #[serde(default = "default_refresh")]
    pub refresh_hours: i64,
    #[serde(default = "default_true")]
    pub shuffle: bool,
    #[serde(default)]
    pub adoptable: bool,
    #[serde(default = "default_profile")]
    pub display_profile: String,
    #[serde(default)]
    pub board_id: Option<String>,
    #[serde(default)]
    pub is_nsfw: bool,
}

fn default_landscape() -> String {
    "landscape".to_string()
}
fn default_refresh() -> i64 {
    24
}
fn default_true() -> bool {
    true
}
fn default_profile() -> String {
    "spectra6_73".to_string()
}

pub async fn api_create_frame(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<FrameCreateIn>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 60 {
        return Err(err(StatusCode::BAD_REQUEST, "Frame name must be 1..60 chars"));
    }
    let mut frame = state
        .db
        .create_frame(
            name,
            &body.subtitle,
            &body.orientation,
            body.refresh_hours,
            body.shuffle,
            body.adoptable,
            &body.display_profile,
            body.is_nsfw,
        )
        .map_err(db_err)?;
    if let Some(ref bid) = body.board_id {
        if !bid.trim().is_empty() {
            let resolved = resolve_board_spec(Some(bid));
            if let Some(f2) = state.db.set_frame_board_id(&frame.id, resolved.board_id).map_err(db_err)? {
                frame = f2;
            }
        }
    }
    // If creating a personal (non-adoptable) frame, grant the creator explicit owner membership.
    // Adoptable frames stay unowned until the recipient claims them (preserving recipient privacy).
    let role_override = if !body.adoptable && admin.id != "local-admin" {
        let _ = state.db.grant_frame_owner(&frame.id, &admin.id, &admin.id);
        "owner"
    } else {
        "admin"
    };
    crate::ops::audit(&state, &admin, format!("Created the frame {}", frame.name));
    Ok((
        StatusCode::CREATED,
        Json(json!({ "frame": serialize_frame(&frame, true, !body.adoptable, Some(role_override)) })),
    ))
}

#[derive(Deserialize)]
pub struct AdoptFrameIn {
    pub code: String,
}

pub async fn api_adopt_frame(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<AdoptFrameIn>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let adopted = state
        .db
        .adopt_frame_by_code(&body.code, &user.id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Invalid or already claimed adoption code"))?;
    Ok(Json(json!({
        "frame": serialize_frame(&adopted, user.is_admin(), true, Some("owner"))
    })))
}

#[derive(Deserialize)]
pub struct FrameUpdateIn {
    pub name: Option<String>,
    pub subtitle: Option<String>,
    pub orientation: Option<String>,
    pub refresh_hours: Option<i64>,
    pub shuffle: Option<bool>,
    pub allow_open_wifi: Option<bool>,
    pub allow_friend_notes: Option<bool>,
    pub display_profile: Option<String>,
    pub board_id: Option<String>,
    pub is_nsfw: Option<bool>,
    pub guest_mode: Option<bool>,
    pub friend_photo_mode: Option<String>,
    pub firmware_channel: Option<String>,
    pub checkin_minutes: Option<i64>,
    #[serde(default)]
    pub rotate_token: bool,
}

/// Battery slider steps (minutes between "anything new?" check-ins; 0 = only when the
/// photo changes). Plugged in, frames check in every USB_CHECKIN_MINUTES regardless.
pub const CHECKIN_STEPS: [i64; 5] = [0, 360, 180, 60, 15];
pub const USB_CHECKIN_MINUTES: i64 = 5;

/// "Plugged in" only while the frame is still checking in like a plugged-in frame does
/// (every few minutes). After it's unplugged it sleeps without saying so, so a stale
/// USB flag must not keep saying "Plugged in".
pub fn frame_plugged_in(f: &FrameRow) -> bool {
    if f.usb_power != Some(true) {
        return false;
    }
    let Some(seen) = f.last_seen_at.as_deref().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()) else {
        return false;
    };
    chrono::Utc::now().signed_duration_since(seen) <= chrono::Duration::minutes(USB_CHECKIN_MINUTES * 4)
}

pub async fn api_update_frame(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(frame_id): Path<String>,
    Json(body): Json<FrameUpdateIn>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let before = state
        .db
        .get_frame(&frame_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;

    let member_role = auth::require_frame_access(&user, &frame_id, "editor", &state.db);
    let (eff_role, fleet_ops_only) = match member_role {
        Ok(r) => (r, false),
        Err(e) => {
            // Non-member Admins may ONLY apply fleet-ops moderation (NSFW tag or OTA channel),
            // never mutate a user's personal frame metadata, token, or privacy settings.
            if user.is_admin() {
                let only_fleet_ops = (body.is_nsfw.is_some()
                    || body.firmware_channel.is_some()
                    || body.board_id.is_some())
                    && body.name.is_none()
                    && body.subtitle.is_none()
                    && body.orientation.is_none()
                    && body.refresh_hours.is_none()
                    && body.shuffle.is_none()
                    && body.allow_open_wifi.is_none()
                    && body.allow_friend_notes.is_none()
                    && body.display_profile.is_none()
                    && body.guest_mode.is_none()
                    && body.friend_photo_mode.is_none()
                    && body.checkin_minutes.is_none()
                    && !body.rotate_token;
                if only_fleet_ops {
                    ("admin".to_string(), true)
                } else {
                    return Err(from_auth_err(e));
                }
            } else {
                return Err(from_auth_err(e));
            }
        }
    };

    let is_owner_or_local = eff_role == "owner" || eff_role == "admin";
    if !user.is_admin() && (body.firmware_channel.is_some() || body.board_id.is_some()) {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Admin privileges required for firmware OTA channel or hardware board",
        ));
    }
    if !is_owner_or_local
        && (body.rotate_token || body.is_nsfw.is_some() || body.friend_photo_mode.is_some())
    {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Only the frame's owner can change hiding, the frame token, or friend photo settings",
        ));
    }
    if let Some(ref n) = body.name {
        if n.trim().is_empty() || n.trim().len() > 60 {
            return Err(err(StatusCode::BAD_REQUEST, "Frame name must be 1..60 chars"));
        }
    }
    if body.checkin_minutes.is_some_and(|m| !CHECKIN_STEPS.contains(&m)) {
        return Err(err(StatusCode::BAD_REQUEST, "Unsupported check-in interval"));
    }
    let new_token = if body.rotate_token {
        Some(crypto::random_token_urlsafe(24))
    } else {
        None
    };

    let mut updated = state
        .db
        .update_frame(
            &frame_id,
            body.name.as_deref(),
            body.subtitle.as_deref(),
            body.orientation.as_deref(),
            body.refresh_hours,
            body.shuffle,
            None,
            new_token.as_deref(),
            body.allow_open_wifi,
            body.firmware_channel.as_deref(),
            body.display_profile.as_deref(),
            body.allow_friend_notes,
            body.is_nsfw,
        )
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;

    if body.rotate_token {
        crate::ops::audit(&state, &user, format!("Made a new device token for {}", updated.name));
    }
    if let Some(m) = body.checkin_minutes {
        updated = state
            .db
            .set_frame_checkin_minutes(&frame_id, m)
            .map_err(db_err)?
            .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    }
    if body.guest_mode.is_some() || body.friend_photo_mode.is_some() {
        updated = state
            .db
            .update_frame_privacy(
                &frame_id,
                body.guest_mode,
                body.friend_photo_mode.as_deref(),
            )
            .map_err(db_err)?
            .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    }
    if let Some(ref bid) = body.board_id {
        if !bid.trim().is_empty() {
            let resolved = resolve_board_spec(Some(bid));
            updated = state
                .db
                .set_frame_board_id(&frame_id, resolved.board_id)
                .map_err(db_err)?
                .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
        }
    }

    // Photos are stored at the screen's exact size, so a new screen type needs new renders.
    if updated.display_profile != before.display_profile {
        state.db.mark_frame_photos_stale(&frame_id).map_err(db_err)?;
        let st = state.clone();
        tokio::task::spawn_blocking(move || rerender_stale_photos(&st));
    }

    crate::ops::audit_frame(&state, &user, &before, &updated);
    Ok(Json(json!({
        "frame": serialize_frame(&updated, user.is_admin(), !fleet_ops_only, Some(&eff_role))
    })))
}

pub async fn api_delete_frame(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(frame_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let existing = state
        .db
        .get_frame(&frame_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    if !user.is_admin() {
        auth::require_frame_access(&user, &frame_id, "owner", &state.db).map_err(from_auth_err)?;
    }
    let photos = state.db.delete_frame(&frame_id).map_err(db_err)?;
    for p in photos {
        for rel in [&p.original_rel, &p.preview_rel, &p.bin_rel, &p.gz_rel] {
            safe_unlink(&state.cfg.media_dir, rel);
        }
    }
    crate::ops::audit(&state, &user, format!("Deleted the frame {}", existing.name));
    Ok(Json(json!({ "status": "deleted" })))
}

// ---------- Frame Owner Member Management (Within Privacy Circle) ----------

pub async fn api_list_frame_members(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(frame_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if state.db.get_frame(&frame_id).map_err(db_err)?.is_none() {
        return Err(err(StatusCode::NOT_FOUND, "Frame not found"));
    }
    let eff_role =
        auth::require_frame_access(&user, &frame_id, "viewer", &state.db).map_err(from_auth_err)?;
    let can_manage = eff_role == "owner" || eff_role == "admin";
    let mut members = state.db.list_frame_members(&frame_id).map_err(db_err)?;
    if !can_manage {
        // Two people a frame is shared with may be from different circles, so they don't get
        // each other's names from here.
        members.retain(|m| m.user_id == user.id);
    }
    let eligible_peers = if can_manage {
        state
            .db
            .list_eligible_circle_peers(&user.id, &frame_id)
            .map_err(db_err)?
    } else {
        Vec::new()
    };
    Ok(Json(json!({
        "members": members,
        "eligible_peers": eligible_peers,
        "can_manage": can_manage,
    })))
}

/// Owner view: friends who can send photos to this frame, each with "ask" | "auto" | "block".
pub async fn api_list_friend_senders(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(frame_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if state.db.get_frame(&frame_id).map_err(db_err)?.is_none() {
        return Err(err(StatusCode::NOT_FOUND, "Frame not found"));
    }
    auth::require_frame_access(&user, &frame_id, "owner", &state.db).map_err(from_auth_err)?;
    let senders = state.db.list_frame_friend_senders(&frame_id).map_err(db_err)?;
    Ok(Json(json!({ "senders": senders })))
}

#[derive(Deserialize)]
pub struct FriendSenderRuleIn {
    pub rule: String,
}

pub async fn api_set_friend_sender_rule(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((frame_id, target_id)): Path<(String, String)>,
    Json(body): Json<FriendSenderRuleIn>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let frame = state
        .db
        .get_frame(&frame_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    auth::require_frame_access(&user, &frame_id, "owner", &state.db).map_err(from_auth_err)?;
    let rule = match body.rule.as_str() {
        "ask" | "auto" | "block" => body.rule.as_str(),
        _ => return Err(err(StatusCode::BAD_REQUEST, "Rule must be ask, auto, or block")),
    };
    let senders = state.db.list_frame_friend_senders(&frame_id).map_err(db_err)?;
    let Some(sender) = senders.iter().find(|s| s.user_id == target_id) else {
        return Err(err(StatusCode::NOT_FOUND, "That person isn't a friend who can send to this frame"));
    };
    state.db.set_frame_friend_rule(&frame_id, &target_id, rule).map_err(db_err)?;
    if user.is_admin() && sender.rule != rule {
        let what = match rule {
            "auto" => "Always allow",
            "block" => "Block",
            _ => "Follow the usual setting for",
        };
        crate::ops::audit(&state, &user, format!("{what} photos from {} on {}", sender.name, frame.name));
    }
    Ok(Json(json!({ "user_id": target_id, "rule": rule })))
}

#[derive(Deserialize)]
pub struct FrameMemberUpsertIn {
    pub user_id: String,
    #[serde(default = "default_editor")]
    pub role: String,
    #[serde(default)]
    pub can_view_sensitive: bool,
}

#[derive(Deserialize)]
pub struct FrameMemberPatchIn {
    pub role: Option<String>,
    pub can_view_sensitive: Option<bool>,
}

/// Logs who an admin shared a frame with, or stopped sharing it with.
fn audit_sharing(
    state: &AppState,
    who: &auth::SessionUser,
    frame_id: &str,
    before: &[crate::db::FrameMemberDetail],
    after: &[crate::db::FrameMemberDetail],
) {
    let Ok(Some(frame)) = state.db.get_frame(frame_id) else { return };
    if !who.is_admin() {
        return;
    }
    let name = |m: &crate::db::FrameMemberDetail| {
        if m.name.trim().is_empty() { m.email.clone() } else { m.name.clone() }
    };
    let can = |role: &str| match role {
        "owner" => "owner",
        "viewer" => "can view",
        _ => "can view and upload",
    };
    for m in after {
        match before.iter().find(|b| b.user_id == m.user_id) {
            None => crate::ops::audit(state, who, format!("Shared {} with {} ({})", frame.name, name(m), can(&m.role))),
            Some(b) => {
                if b.role != m.role {
                    crate::ops::audit(state, who, format!("Changed {} on {} to: {}", name(m), frame.name, can(&m.role)));
                }
                if b.can_view_sensitive != m.can_view_sensitive {
                    let turned = if m.can_view_sensitive { "on" } else { "off" };
                    crate::ops::audit(state, who, format!("Turned {turned} hidden photos for {} on {}", name(m), frame.name));
                }
            }
        }
    }
    for m in before.iter().filter(|b| !after.iter().any(|m| m.user_id == b.user_id)) {
        crate::ops::audit(state, who, format!("Stopped sharing {} with {}", frame.name, name(m)));
    }
}

pub async fn api_add_frame_member(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(frame_id): Path<String>,
    Json(body): Json<FrameMemberUpsertIn>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if state.db.get_frame(&frame_id).map_err(db_err)?.is_none() {
        return Err(err(StatusCode::NOT_FOUND, "Frame not found"));
    }
    auth::require_frame_access(&user, &frame_id, "owner", &state.db).map_err(from_auth_err)?;
    let role = match body.role.as_str() {
        "viewer" => "viewer",
        "owner" => "owner",
        _ => "editor",
    };
    let before = state.db.list_frame_members(&frame_id).map_err(db_err)?;
    let ok = state
        .db
        .owner_upsert_frame_member(&frame_id, &user.id, &body.user_id, role, body.can_view_sensitive)
        .map_err(db_err)?;
    if !ok {
        return Err(err(
            StatusCode::FORBIDDEN,
            "You can only share this frame with people you are allowed to connect with",
        ));
    }
    let members = state.db.list_frame_members(&frame_id).map_err(db_err)?;
    audit_sharing(&state, &user, &frame_id, &before, &members);
    let eligible_peers = state
        .db
        .list_eligible_circle_peers(&user.id, &frame_id)
        .map_err(db_err)?;
    Ok(Json(json!({
        "members": members,
        "eligible_peers": eligible_peers,
    })))
}

pub async fn api_update_frame_member(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((frame_id, target_user_id)): Path<(String, String)>,
    Json(body): Json<FrameMemberPatchIn>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if state.db.get_frame(&frame_id).map_err(db_err)?.is_none() {
        return Err(err(StatusCode::NOT_FOUND, "Frame not found"));
    }
    auth::require_frame_access(&user, &frame_id, "owner", &state.db).map_err(from_auth_err)?;
    let before = state.db.list_frame_members(&frame_id).map_err(db_err)?;
    match state.db.owner_update_frame_member(
        &frame_id,
        &target_user_id,
        body.role.as_deref(),
        body.can_view_sensitive,
    ) {
        Ok(true) => {}
        Ok(false) => return Err(err(StatusCode::NOT_FOUND, "Member not found")),
        Err(msg) => return Err(err(StatusCode::BAD_REQUEST, msg)),
    }
    let members = state.db.list_frame_members(&frame_id).map_err(db_err)?;
    audit_sharing(&state, &user, &frame_id, &before, &members);
    let eligible_peers = state
        .db
        .list_eligible_circle_peers(&user.id, &frame_id)
        .map_err(db_err)?;
    Ok(Json(json!({
        "members": members,
        "eligible_peers": eligible_peers,
    })))
}

pub async fn api_remove_frame_member(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((frame_id, target_user_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if state.db.get_frame(&frame_id).map_err(db_err)?.is_none() {
        return Err(err(StatusCode::NOT_FOUND, "Frame not found"));
    }
    auth::require_frame_access(&user, &frame_id, "owner", &state.db).map_err(from_auth_err)?;
    let before = state.db.list_frame_members(&frame_id).map_err(db_err)?;
    match state.db.owner_remove_frame_member(&frame_id, &target_user_id) {
        Ok(true) => {}
        Ok(false) => return Err(err(StatusCode::NOT_FOUND, "Member not found")),
        Err(msg) => return Err(err(StatusCode::BAD_REQUEST, msg)),
    }
    let members = state.db.list_frame_members(&frame_id).map_err(db_err)?;
    audit_sharing(&state, &user, &frame_id, &before, &members);
    let eligible_peers = state
        .db
        .list_eligible_circle_peers(&user.id, &frame_id)
        .map_err(db_err)?;
    Ok(Json(json!({
        "members": members,
        "eligible_peers": eligible_peers,
    })))
}

pub async fn api_get_frame_wifi(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(frame_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let frame = state
        .db
        .get_frame(&frame_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    auth::require_frame_access(&user, &frame_id, "editor", &state.db).map_err(from_auth_err)?;
    let nets = state.db.list_frame_wifi(&frame_id, false).map_err(db_err)?;
    // What the board itself reported at its last check-in: names only, never passwords.
    let on_frame_ssids: Vec<String> = frame
        .board_wifi_ssids
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    Ok(Json(json!({
        "networks": nets,
        "on_frame": {
            "ssids": on_frame_ssids,
            "connected": frame.wifi_ssid,
            "reported_at": frame.board_wifi_reported_at,
            "rssi": frame.rssi,
        },
        "allow_open_wifi": frame.allow_open_wifi,
        "wifi_version": frame.wifi_version,
        "max_networks": crate::db::MAX_WIFI_NETWORKS,
    })))
}

#[derive(Deserialize)]
pub struct WifiNetworkIn {
    pub id: Option<String>,
    pub preset_id: Option<String>,
    pub ssid: String,
    pub password: Option<String>,
}

#[derive(Deserialize)]
pub struct FrameWifiUpdateIn {
    #[serde(default)]
    pub networks: Vec<WifiNetworkIn>,
    pub allow_open_wifi: Option<bool>,
}

pub async fn api_put_frame_wifi(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(frame_id): Path<String>,
    Json(body): Json<FrameWifiUpdateIn>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let before = state
        .db
        .get_frame(&frame_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    let eff_role =
        auth::require_frame_access(&user, &frame_id, "editor", &state.db).map_err(from_auth_err)?;
    let items: Vec<_> = body
        .networks
        .into_iter()
        .map(|n| (n.id, n.preset_id, n.ssid, n.password))
        .collect();
    let (updated, nets) = state
        .db
        .set_frame_wifi(&frame_id, &items, body.allow_open_wifi, user.is_admin())
        .map_err(db_err)?;
    crate::ops::audit_frame(&state, &user, &before, &updated);
    if user.is_admin() && updated.wifi_version != before.wifi_version {
        crate::ops::audit(&state, &user, format!("Saved Wi-Fi networks for {}", updated.name));
    }
    Ok(Json(json!({
        "frame": serialize_frame(&updated, user.is_admin(), true, Some(&eff_role)),
        "networks": nets,
        "allow_open_wifi": updated.allow_open_wifi,
        "wifi_version": updated.wifi_version,
    })))
}

pub async fn api_list_wifi_presets(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let _admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let presets = state.db.list_wifi_presets().map_err(db_err)?;
    Ok(Json(json!({ "presets": presets })))
}

#[derive(Deserialize)]
pub struct WifiPresetCreateIn {
    pub label: String,
    pub ssid: String,
    #[serde(default)]
    pub password: String,
}

pub async fn api_create_wifi_preset(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<WifiPresetCreateIn>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if body.label.trim().is_empty() || body.ssid.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Label and SSID are required"));
    }
    let preset = state
        .db
        .create_wifi_preset(&body.label, &body.ssid, &body.password)
        .map_err(db_err)?;
    crate::ops::audit(&state, &admin, format!("Saved the Wi-Fi network {}", body.label.trim()));
    Ok((StatusCode::CREATED, Json(json!({ "preset": preset }))))
}

/// Admin-only: a saved network's password, so USB setup can write it to a new board
/// (the board can't fetch it from the server until it's online).
pub async fn api_wifi_preset_secret(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(preset_id): Path<String>,
) -> Result<Response, ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let Some((ssid, password)) = state.db.wifi_preset_secret(&preset_id).map_err(db_err)? else {
        return Err(err(StatusCode::NOT_FOUND, "Wi-Fi preset not found"));
    };
    crate::ops::audit(&state, &admin, format!("Looked up the password for the Wi-Fi network {ssid}"));
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "ssid": ssid, "password": password })),
    )
        .into_response())
}

pub async fn api_delete_wifi_preset(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(preset_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if !state.db.delete_wifi_preset(&preset_id).map_err(db_err)? {
        return Err(err(StatusCode::NOT_FOUND, "Wi-Fi preset not found"));
    }
    crate::ops::audit(&state, &admin, "Deleted a saved Wi-Fi network");
    Ok(Json(json!({ "status": "deleted" })))
}

// ---------- Admin Console ----------

pub async fn api_admin_overview(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let _admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let frames = state.db.list_frames(None, true).map_err(db_err)?;
    let users = state.db.list_users_with_memberships().map_err(db_err)?;
    let presets = state.db.list_wifi_presets().map_err(db_err)?;
    let circles = state.db.list_circles().map_err(db_err)?;
    let invites = state.db.list_invite_links().map_err(db_err)?;
    let base = auth::request_base_url(&headers, &state.cfg);
    let invites_json: Vec<Value> = invites
        .into_iter()
        .map(|inv| {
            let url = format!("{base}/invite/{}", inv.token);
            let mut v = serde_json::to_value(&inv).unwrap_or(json!({}));
            if let Some(m) = v.as_object_mut() {
                m.insert("url".to_string(), json!(url));
            }
            v
        })
        .collect();
    let now = Utc::now();

    let mut online_count = 0i64;
    let mut low_bat_count = 0i64;
    let mut adoptable_count = 0i64;
    let mut total_photos = 0i64;

    for f in &frames {
        total_photos += f.photo_count;
        if f.adoptable {
            adoptable_count += 1;
        }
        if let Some(bp) = f.battery_pct {
            if bp <= state.cfg.low_battery_threshold {
                low_bat_count += 1;
            }
        }
        if let Some(ref ls) = f.last_seen_at {
            if let Ok(dt) = DateTime::parse_from_rfc3339(ls) {
                let window_secs = (f.refresh_hours * 2).max(48) * 3600;
                if (now - dt.with_timezone(&Utc)).num_seconds() <= window_secs {
                    online_count += 1;
                }
            }
        }
    }

    // Zero snooping: Fleet Overview shows ops metadata only (no photo cover previews).
    let serialized_frames: Vec<Value> = frames
        .iter()
        .map(|f| serialize_frame(f, true, false, Some("admin")))
        .collect();

    Ok(Json(json!({
        "stats": {
            "total_frames": frames.len(),
            "online_frames": online_count,
            "low_battery_frames": low_bat_count,
            "adoptable_frames": adoptable_count,
            "total_users": users.len(),
            "total_photos": total_photos,
            "latest_firmware": FIRMWARE_VERSION,
        },
        "frames": serialized_frames,
        "users": users,
        "circles": circles,
        "invites": invites_json,
        "wifi_presets": presets,
    })))
}

pub async fn api_admin_metrics(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let _admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let live = state.metrics.snapshot();
    let db_stats = state.db.collect_observability_stats().map_err(db_err)?;
    let engagement = state.db.engagement_stats().map_err(db_err)?;
    let client_errors = state.db.client_error_summary().unwrap_or_else(|e| {
        tracing::warn!("client error summary failed: {e}");
        json!({ "total_7d": 0, "groups": [] })
    });
    let ops = crate::ops::overview(&state, &db_stats, &client_errors);
    let base = auth::request_base_url(&headers, &state.cfg);
    Ok(Json(json!({
        "generated_at": crate::db::utc_now_iso(),
        "engagement": engagement,
        "version": {
            "commit": state.cfg.app_commit,
            "latest_firmware": FIRMWARE_VERSION,
            "runtime": "rust-axum",
        },
        "prometheus_url": format!("{base}/metrics"),
        "metrics_token_configured": !state.cfg.metrics_token().is_empty(),
        "live": live,
        "db": db_stats,
        "ops": ops,
        "client_errors": client_errors,
    })))
}

fn prom_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', " ")
}

/// Prometheus text exposition format (`GET /metrics`).
/// Fail-closed: requires EITHER a valid `Authorization: Bearer <METRICS_TOKEN>` OR an Admin session.
pub async fn serve_prometheus_metrics(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let mut authorized = false;
    let configured_token = state.cfg.metrics_token();
    if !configured_token.is_empty() {
        if let Some(auth_hdr) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
            if let Some(tok) = auth_hdr.strip_prefix("Bearer ").map(|s| s.trim()) {
                if crypto::constant_time_eq(tok.as_bytes(), configured_token.as_bytes()) {
                    authorized = true;
                }
            }
        }
    }
    if !authorized {
        let _admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    }

    let live = state.metrics.snapshot();
    let db = state.db.collect_observability_stats().map_err(db_err)?;

    let mut out = String::with_capacity(4096);
    use std::fmt::Write;
    let _ = writeln!(out, "# HELP framehub_uptime_seconds Server process uptime in seconds");
    let _ = writeln!(out, "# TYPE framehub_uptime_seconds gauge");
    let _ = writeln!(out, "framehub_uptime_seconds {}", live.uptime_seconds);

    let _ = writeln!(out, "# HELP framehub_process_rss_bytes Resident set size in bytes");
    let _ = writeln!(out, "# TYPE framehub_process_rss_bytes gauge");
    let _ = writeln!(out, "framehub_process_rss_bytes {}", live.process_rss_bytes);

    let _ = writeln!(out, "# HELP framehub_http_requests_total Total HTTP requests by status class");
    let _ = writeln!(out, "# TYPE framehub_http_requests_total counter");
    let _ = writeln!(out, "framehub_http_requests_total{{class=\"2xx\"}} {}", live.status_2xx);
    let _ = writeln!(out, "framehub_http_requests_total{{class=\"3xx\"}} {}", live.status_3xx);
    let _ = writeln!(out, "framehub_http_requests_total{{class=\"4xx\"}} {}", live.status_4xx);
    let _ = writeln!(out, "framehub_http_requests_total{{class=\"5xx\"}} {}", live.status_5xx);

    let _ = writeln!(out, "# HELP framehub_http_latency_ms Request latency percentiles in milliseconds");
    let _ = writeln!(out, "# TYPE framehub_http_latency_ms gauge");
    let _ = writeln!(out, "framehub_http_latency_ms{{quantile=\"0.5\"}} {}", live.latency_p50_ms);
    let _ = writeln!(out, "framehub_http_latency_ms{{quantile=\"0.95\"}} {}", live.latency_p95_ms);
    let _ = writeln!(out, "framehub_http_latency_ms{{quantile=\"0.99\"}} {}", live.latency_p99_ms);

    let _ = writeln!(out, "# HELP framehub_security_blocks_total Security middleware blocks");
    let _ = writeln!(out, "# TYPE framehub_security_blocks_total counter");
    let _ = writeln!(out, "framehub_security_blocks_total{{type=\"rate_limit\"}} {}", live.rate_limited_total);
    let _ = writeln!(out, "framehub_security_blocks_total{{type=\"csrf\"}} {}", live.csrf_blocked_total);
    let _ = writeln!(out, "framehub_security_blocks_total{{type=\"auth_fail\"}} {}", live.auth_failures_total);

    let _ = writeln!(out, "# HELP framehub_dither_jobs_total Total e-ink image dithering renders");
    let _ = writeln!(out, "# TYPE framehub_dither_jobs_total counter");
    let _ = writeln!(out, "framehub_dither_jobs_total {}", live.dither_jobs_total);
    let _ = writeln!(out, "# HELP framehub_dither_avg_ms Average e-ink dither duration in ms");
    let _ = writeln!(out, "# TYPE framehub_dither_avg_ms gauge");
    let _ = writeln!(out, "framehub_dither_avg_ms {:.2}", live.dither_avg_ms);

    let _ = writeln!(out, "# HELP framehub_device_syncs_total Device API activity counters");
    let _ = writeln!(out, "# TYPE framehub_device_syncs_total counter");
    let _ = writeln!(out, "framehub_device_syncs_total{{kind=\"manifest\"}} {}", live.device_manifest_syncs_total);
    let _ = writeln!(out, "framehub_device_syncs_total{{kind=\"photo\"}} {}", live.device_photo_downloads_total);
    let _ = writeln!(out, "framehub_device_syncs_total{{kind=\"ota\"}} {}", live.device_ota_downloads_total);
    let _ = writeln!(out, "framehub_device_syncs_total{{kind=\"telemetry\"}} {}", live.device_telemetry_pings_total);

    let _ = writeln!(out, "# HELP framehub_frames_total Frame fleet counts by state");
    let _ = writeln!(out, "# TYPE framehub_frames_total gauge");
    let _ = writeln!(out, "framehub_frames_total{{state=\"total\"}} {}", db.total_frames);
    let _ = writeln!(out, "framehub_frames_total{{state=\"online\"}} {}", db.online_frames);
    let _ = writeln!(out, "framehub_frames_total{{state=\"overdue\"}} {}", db.overdue_frames);
    let _ = writeln!(out, "framehub_frames_total{{state=\"unpaired\"}} {}", db.unpaired_frames);
    let _ = writeln!(out, "framehub_frames_total{{state=\"low_battery\"}} {}", db.low_battery_frames);

    let _ = writeln!(out, "# HELP framehub_photos_total Total stored photos");
    let _ = writeln!(out, "# TYPE framehub_photos_total gauge");
    let _ = writeln!(out, "framehub_photos_total {}", db.total_photos);

    let _ = writeln!(out, "# HELP framehub_users_total Total users");
    let _ = writeln!(out, "# TYPE framehub_users_total gauge");
    let _ = writeln!(out, "framehub_users_total {}", db.total_users);

    let _ = writeln!(out, "# HELP framehub_storage_bytes Storage usage in bytes");
    let _ = writeln!(out, "# TYPE framehub_storage_bytes gauge");
    let _ = writeln!(out, "framehub_storage_bytes{{kind=\"sqlite_db\"}} {}", db.db_file_bytes);
    let _ = writeln!(out, "framehub_storage_bytes{{kind=\"media_disk\"}} {}", db.total_media_disk_bytes);
    let _ = writeln!(out, "framehub_storage_bytes{{kind=\"eink_gz\"}} {}", db.total_eink_gz_bytes);

    let _ = writeln!(out, "# HELP framehub_frame_battery_pct Latest battery percentage per frame");
    let _ = writeln!(out, "# TYPE framehub_frame_battery_pct gauge");
    for fh in &db.frame_health {
        if let Some(pct) = fh.battery_pct {
            let _ = writeln!(
                out,
                "framehub_frame_battery_pct{{slug=\"{}\",name=\"{}\"}} {}",
                prom_escape(&fh.slug),
                prom_escape(&fh.name),
                pct
            );
        }
    }

    let _ = writeln!(out, "# HELP framehub_frame_rssi_dbm Latest Wi-Fi RSSI in dBm per frame");
    let _ = writeln!(out, "# TYPE framehub_frame_rssi_dbm gauge");
    for fh in &db.frame_health {
        if let Some(rssi) = fh.rssi {
            let _ = writeln!(
                out,
                "framehub_frame_rssi_dbm{{slug=\"{}\",name=\"{}\"}} {}",
                prom_escape(&fh.slug),
                prom_escape(&fh.name),
                rssi
            );
        }
    }

    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        out,
    )
        .into_response())
}

// ---------- Usage Diary (Argus-style Admin-only Action & UX Field Diary) ----------

#[derive(Deserialize)]
pub struct UsageToggleIn {
    pub on: bool,
    pub days: Option<i64>,
}

#[derive(Deserialize)]
pub struct UsageEventIn {
    pub kind: String,
    #[serde(default)]
    pub page: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub outcome: String,
    pub ms: Option<i64>,
    #[serde(default)]
    pub detail: String,
}

#[derive(Deserialize)]
pub struct UsageEventsBatchIn {
    pub events: Vec<UsageEventIn>,
}

#[derive(Deserialize)]
pub struct UsageEventsQuery {
    pub since: Option<f64>,
    pub limit: Option<i64>,
    pub kind: Option<String>,
}

pub async fn api_usage_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let _admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let status = state.db.diary_status().map_err(db_err)?;
    state.sync_diary_until();
    Ok(Json(serde_json::to_value(status).unwrap_or(json!({}))))
}

pub async fn api_usage_put(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<UsageToggleIn>,
) -> Result<Json<Value>, ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let status = if body.on {
        state
            .db
            .diary_start(body.days.unwrap_or(crate::db::Database::DIARY_DEFAULT_DAYS))
            .map_err(db_err)?
    } else {
        state.db.diary_stop().map_err(db_err)?
    };
    state.sync_diary_until();
    crate::ops::audit(&state, &admin, if body.on { "Turned on the usage diary" } else { "Turned off the usage diary" });
    Ok(Json(serde_json::to_value(status).unwrap_or(json!({}))))
}

pub async fn api_usage_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let status = state.db.diary_forget().map_err(db_err)?;
    state.sync_diary_until();
    crate::ops::audit(&state, &admin, "Erased the usage diary");
    Ok(Json(serde_json::to_value(status).unwrap_or(json!({}))))
}

pub async fn api_usage_token(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let token = state.db.diary_new_token().map_err(db_err)?;
    let base = auth::request_base_url(&headers, &state.cfg);
    crate::ops::audit(&state, &admin, "Made a new diary access token");
    Ok(Json(json!({
        "token": token,
        "events_url": format!("{base}/api/usage/events"),
    })))
}

pub async fn api_usage_post_events(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<UsageEventsBatchIn>,
) -> Result<Json<Value>, ApiError> {
    let _admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if !state.diary_is_on() {
        return Ok(Json(json!({ "recorded": 0, "on": false })));
    }
    let mut recorded = 0usize;
    for ev in body.events.into_iter().take(50) {
        // Browser only writes page, error, or note (server writes action)
        if !matches!(ev.kind.as_str(), "page" | "error" | "note") {
            continue;
        }
        if state
            .db
            .diary_record(&ev.kind, &ev.page, &ev.name, &ev.outcome, ev.ms, &ev.detail)
            .unwrap_or(false)
        {
            recorded += 1;
        }
    }
    Ok(Json(json!({ "recorded": recorded, "on": true })))
}

/// Read-only diary feed: accessible via Admin session OR a scoped `Authorization: Bearer fhdy_...` read token.
pub async fn api_usage_get_events(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<UsageEventsQuery>,
) -> Result<Json<Value>, ApiError> {
    let token_ok = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|h| state.db.diary_token_ok(h))
        .unwrap_or(false);
    if !token_ok {
        let _admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    }
    let status = state.db.diary_status().map_err(db_err)?;
    let entries = state
        .db
        .diary_entries(
            q.since.unwrap_or(0.0).max(0.0),
            q.limit.unwrap_or(500),
            q.kind.as_deref(),
        )
        .map_err(db_err)?;
    Ok(Json(json!({
        "generated_at": crate::db::utc_now_iso(),
        "status": status,
        "events": entries,
    })))
}

#[derive(Deserialize)]
pub struct InviteCreateIn {
    #[serde(default)]
    pub label: String,
    pub circle_id: Option<String>,
    pub frame_id: Option<String>,
    #[serde(default = "default_editor")]
    pub frame_role: String,
    #[serde(default = "default_true")]
    pub social_enabled: bool,
    #[serde(default = "default_one")]
    pub max_uses: i64,
    pub expires_days: Option<i64>,
}

fn default_one() -> i64 {
    1
}

pub async fn api_admin_list_invites(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let _admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let base = auth::request_base_url(&headers, &state.cfg);
    let list: Vec<Value> = state
        .db
        .list_invite_links()
        .map_err(db_err)?
        .into_iter()
        .map(|inv| {
            let url = format!("{base}/invite/{}", inv.token);
            let mut v = serde_json::to_value(&inv).unwrap_or(json!({}));
            if let Some(m) = v.as_object_mut() {
                m.insert("url".to_string(), json!(url));
            }
            v
        })
        .collect();
    Ok(Json(json!({ "invites": list })))
}

pub async fn api_admin_create_invite(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<InviteCreateIn>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let inv = state
        .db
        .create_invite_link(
            &body.label,
            body.circle_id.as_deref(),
            body.frame_id.as_deref(),
            &body.frame_role,
            body.social_enabled,
            body.max_uses,
            body.expires_days,
            &admin.email,
        )
        .map_err(db_err)?;
    let label = body.label.trim();
    crate::ops::audit(
        &state,
        &admin,
        if label.is_empty() { "Created an invite link".to_string() } else { format!("Created an invite link for {label}") },
    );
    let base = auth::request_base_url(&headers, &state.cfg);
    let url = format!("{base}/invite/{}", inv.token);
    let mut v = serde_json::to_value(&inv).unwrap_or(json!({}));
    if let Some(m) = v.as_object_mut() {
        m.insert("url".to_string(), json!(url));
    }
    Ok((StatusCode::CREATED, Json(json!({ "invite": v, "url": url }))))
}

pub async fn api_admin_delete_invite(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(invite_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if !state.db.delete_invite_link(&invite_id).map_err(db_err)? {
        return Err(err(StatusCode::NOT_FOUND, "Invite link not found"));
    }
    crate::ops::audit(&state, &admin, "Deleted an invite link");
    Ok(Json(json!({ "status": "deleted" })))
}

pub async fn api_admin_list_circles(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let _admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    Ok(Json(json!({ "circles": state.db.list_circles().map_err(db_err)? })))
}

#[derive(Deserialize)]
pub struct CircleCreateIn {
    pub name: String,
    /// "friends" or "family" (the default): which options to start from.
    #[serde(default)]
    pub preset: String,
}

/// Only the fields sent are changed.
#[derive(Deserialize)]
pub struct CircleUpdateIn {
    pub name: Option<String>,
    pub allow_photos: Option<bool>,
    pub allow_notes: Option<bool>,
    pub allow_nsfw: Option<bool>,
    pub show_members: Option<bool>,
    pub hidden_wording: Option<bool>,
}

pub async fn api_admin_update_circle(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(circle_id): Path<String>,
    Json(body): Json<CircleUpdateIn>,
) -> Result<Json<Value>, ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let circles = state.db.list_circles().map_err(db_err)?;
    let mut c = circles
        .iter()
        .find(|c| c.id == circle_id)
        .cloned()
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Circle not found"))?;
    let before = c.clone();
    if let Some(name) = body.name {
        let name: String = name.trim().chars().take(50).collect();
        if name.is_empty() {
            return Err(err(StatusCode::BAD_REQUEST, "Circle name required"));
        }
        if circles.iter().any(|o| o.id != c.id && o.name.to_lowercase() == name.to_lowercase()) {
            return Err(err(StatusCode::CONFLICT, "Another circle already has that name"));
        }
        c.name = name;
    }
    let o = &mut c.options;
    o.allow_photos = body.allow_photos.unwrap_or(o.allow_photos);
    o.allow_notes = body.allow_notes.unwrap_or(o.allow_notes);
    o.allow_nsfw = body.allow_nsfw.unwrap_or(o.allow_nsfw);
    o.show_members = body.show_members.unwrap_or(o.show_members);
    o.hidden_wording = body.hidden_wording.unwrap_or(o.hidden_wording);
    state.db.update_circle(&c.id, &c.name, c.options).map_err(db_err)?;
    if c.name != before.name {
        crate::ops::audit(&state, &admin, format!("Renamed the circle {} to {}", before.name, c.name));
    }
    let (o, b) = (c.options, before.options);
    for (now, was, label) in [
        (o.allow_photos, b.allow_photos, "sending photos"),
        (o.allow_notes, b.allow_notes, "leaving notes"),
        (o.allow_nsfw, b.allow_nsfw, "photos marked NSFW"),
        (o.show_members, b.show_members, "seeing who's in the circle"),
        (o.hidden_wording, b.hidden_wording, "\"Hidden\" wording"),
    ] {
        if now != was {
            let turned = if now { "on" } else { "off" };
            crate::ops::audit(&state, &admin, format!("Turned {turned} {label} for the circle {}", c.name));
        }
    }
    Ok(Json(json!({ "circle": c })))
}

pub async fn api_admin_create_circle(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<CircleCreateIn>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if body.name.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Circle name required"));
    }
    let options = if body.preset == "friends" {
        crate::db::CircleOptions::FRIENDS
    } else {
        crate::db::CircleOptions::FAMILY
    };
    let c = state.db.create_circle_with(&body.name, options).map_err(db_err)?;
    crate::ops::audit(&state, &admin, format!("Created the circle {}", c.name));
    Ok((StatusCode::CREATED, Json(json!({ "circle": c }))))
}

pub async fn api_admin_delete_circle(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(circle_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let name = state
        .db
        .list_circles()
        .map_err(db_err)?
        .into_iter()
        .find(|c| c.id == circle_id)
        .map(|c| c.name)
        .unwrap_or_default();
    if !state.db.delete_circle(&circle_id).map_err(db_err)? {
        return Err(err(StatusCode::NOT_FOUND, "Circle not found"));
    }
    crate::ops::audit(&state, &admin, format!("Deleted the circle {name}"));
    Ok(Json(json!({ "status": "deleted" })))
}

#[derive(Deserialize)]
pub struct UserCirclesUpdateIn {
    #[serde(default)]
    pub circle_ids: Vec<String>,
}

pub async fn api_admin_set_user_circles(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(user_id): Path<String>,
    Json(body): Json<UserCirclesUpdateIn>,
) -> Result<Json<Value>, ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let who = state
        .db
        .get_user(&user_id)
        .map_err(db_err)?
        .map(|u| if u.name.trim().is_empty() { u.email } else { u.name })
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "User not found"))?;
    let circles = state
        .db
        .set_user_circles(&user_id, &body.circle_ids)
        .map_err(db_err)?;
    let list = circles.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ");
    crate::ops::audit(
        &state,
        &admin,
        format!("Set {who}'s circles to {}", if list.is_empty() { "none" } else { &list }),
    );
    Ok(Json(json!({ "circles": circles })))
}

pub async fn api_admin_list_users(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let _admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    Ok(Json(json!({ "users": state.db.list_users_with_memberships().map_err(db_err)? })))
}

#[derive(Deserialize)]
pub struct AdminUserCreateIn {
    pub email: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_user_role")]
    pub role: String,
    #[serde(default)]
    pub frame_ids: Vec<String>,
    #[serde(default)]
    pub circle_ids: Vec<String>,
}

fn default_user_role() -> String {
    "user".to_string()
}

pub async fn api_admin_create_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<AdminUserCreateIn>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if !body.email.contains('@') {
        return Err(err(StatusCode::BAD_REQUEST, "Valid email required"));
    }
    let (user, existed) = state
        .db
        .create_or_find_invited_user(&body.email, &body.name, &body.role)
        .map_err(db_err)?;
    if existed {
        // Already has an account: only add the chosen frames and circles, never replace or
        // lower what they have.
        for fid in &body.frame_ids {
            let _ = state.db.add_frame_membership_keep_higher(fid, &user.id, "editor", &admin.email);
        }
        for cid in &body.circle_ids {
            let _ = state.db.ensure_user_in_circle(&user.id, cid);
            if admin.id != "local-admin" && admin.social_enabled {
                let _ = state.db.ensure_user_in_circle(&admin.id, cid);
            }
        }
    } else if !body.frame_ids.is_empty() {
        let mems: Vec<_> = body
            .frame_ids
            .into_iter()
            .map(|fid| (fid, "editor".to_string()))
            .collect();
        let _ = state
            .db
            .set_user_frame_memberships(&user.id, &mems, &admin.email);
    }
    if !existed && !body.circle_ids.is_empty() {
        let _ = state.db.set_user_circles(&user.id, &body.circle_ids);
        if admin.id != "local-admin" && admin.social_enabled {
            for cid in &body.circle_ids {
                let _ = state.db.ensure_user_in_circle(&admin.id, cid);
            }
        }
    }
    // Introduce newly pre-invited users to Friends with a pending welcome request from the inviter
    let _ = state.db.seed_welcome_friend_request(&admin.id, &user.id);
    let who = if user.name.trim().is_empty() { &user.email } else { &user.name };
    crate::ops::audit(&state, &admin, format!("{} {who}", if existed { "Added more access for" } else { "Invited" }));
    let full = state
        .db
        .list_users_with_memberships()
        .map_err(db_err)?
        .into_iter()
        .find(|u| u.id == user.id)
        .unwrap_or(user);
    Ok((StatusCode::CREATED, Json(json!({ "user": full }))))
}

#[derive(Deserialize)]
pub struct AdminUserUpdateIn {
    pub role: Option<String>,
    pub is_active: Option<bool>,
    pub social_enabled: Option<bool>,
    pub name: Option<String>,
}

pub async fn api_admin_update_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(user_id): Path<String>,
    Json(body): Json<AdminUserUpdateIn>,
) -> Result<Json<Value>, ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if user_id == admin.id && body.is_active == Some(false) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Cannot disable your own admin account",
        ));
    }
    let before = state
        .db
        .get_user(&user_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "User not found"))?;
    let updated = state
        .db
        .update_user(
            &user_id,
            body.role.as_deref(),
            body.is_active,
            body.social_enabled,
            body.name.as_deref(),
        )
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "User not found"))?;
    let who = if updated.name.trim().is_empty() { &updated.email } else { &updated.name };
    if updated.role != before.role {
        let what = if updated.role == "admin" { "Made {} an admin" } else { "Removed {} as an admin" };
        crate::ops::audit(&state, &admin, what.replace("{}", who));
    }
    if updated.is_active != before.is_active {
        let turned = if updated.is_active { "on" } else { "off" };
        crate::ops::audit(&state, &admin, format!("Turned {turned} {who}'s account"));
    }
    if updated.social_enabled != before.social_enabled {
        let turned = if updated.social_enabled { "on" } else { "off" };
        crate::ops::audit(&state, &admin, format!("Turned {turned} friends and notes for {who}"));
    }
    if updated.name != before.name {
        crate::ops::audit(&state, &admin, format!("Renamed {} to {who}", if before.name.is_empty() { &before.email } else { &before.name }));
    }
    let full = state
        .db
        .list_users_with_memberships()
        .map_err(db_err)?
        .into_iter()
        .find(|u| u.id == user_id)
        .unwrap_or(updated);
    Ok(Json(json!({ "user": full })))
}

#[derive(Deserialize)]
pub struct MembershipIn {
    pub frame_id: String,
    #[serde(default = "default_editor")]
    pub role: String,
}
fn default_editor() -> String {
    "editor".to_string()
}

#[derive(Deserialize)]
pub struct AdminUserFramesUpdateIn {
    #[serde(default)]
    pub memberships: Vec<MembershipIn>,
}

pub async fn api_admin_set_user_frames(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(user_id): Path<String>,
    Json(body): Json<AdminUserFramesUpdateIn>,
) -> Result<Json<Value>, ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let who = state
        .db
        .get_user(&user_id)
        .map_err(db_err)?
        .map(|u| if u.name.trim().is_empty() { u.email } else { u.name })
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "User not found"))?;
    let mems: Vec<_> = body
        .memberships
        .into_iter()
        .map(|m| (m.frame_id, m.role))
        .collect();
    let frames = state
        .db
        .set_user_frame_memberships(&user_id, &mems, &admin.email)
        .map_err(db_err)?;
    let mut list = Vec::new();
    for (fid, role) in &mems {
        if let Ok(Some(f)) = state.db.get_frame(fid) {
            list.push(format!("{} ({role})", f.name));
        }
    }
    crate::ops::audit(
        &state,
        &admin,
        format!("Set {who}'s frames to {}", if list.is_empty() { "none".to_string() } else { list.join(", ") }),
    );
    Ok(Json(json!({ "frames": frames })))
}

#[derive(Deserialize)]
pub struct AdoptableToggleIn {
    #[serde(default = "default_true")]
    pub adoptable: bool,
    #[serde(default)]
    pub regenerate: bool,
}

pub async fn api_admin_toggle_adoptable(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(frame_id): Path<String>,
    Json(body): Json<AdoptableToggleIn>,
) -> Result<Json<Value>, ApiError> {
    let admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let updated = state
        .db
        .set_frame_adoptable(&frame_id, body.adoptable, body.regenerate)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    let what = if body.regenerate {
        format!("Made a new claim code for {}", updated.name)
    } else if body.adoptable {
        format!("Made {} claimable", updated.name)
    } else {
        format!("Turned off claiming for {}", updated.name)
    };
    crate::ops::audit(&state, &admin, what);
    Ok(Json(json!({ "frame": serialize_frame(&updated, true, false, Some("admin")) })))
}

// ---------- Segregated Friends, Board Notes & Comments ----------

pub async fn api_list_friends(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if !user.social_enabled {
        return Ok(Json(json!({
            "social_enabled": false,
            "accepted": [],
            "incoming": [],
            "outgoing": []
        })));
    }
    if user.id == "local-admin" {
        return Ok(Json(json!({
            "social_enabled": true,
            "accepted": [],
            "incoming": [],
            "outgoing": []
        })));
    }
    let list = state.db.list_friendships_for_user(&user.id).map_err(db_err)?;
    Ok(Json(json!({
        "social_enabled": true,
        "accepted": list.accepted,
        "incoming": list.incoming,
        "outgoing": list.outgoing,
    })))
}

#[derive(Deserialize)]
pub struct FriendRequestIn {
    /// Fallback: request by email (non-enumerating response).
    #[serde(default)]
    pub email: Option<String>,
    /// One-tap request from the circle directory.
    #[serde(default)]
    pub user_id: Option<String>,
}

/// Everyone in the caller's circles (names + avatars only) with friendship state.
pub async fn api_circle_directory(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if !user.social_enabled || user.id == "local-admin" {
        return Ok(Json(json!({ "members": [], "circles": [], "hidden": user.circle_hidden })));
    }
    let members = state.db.list_circle_directory(&user.id).map_err(db_err)?;
    let circles = state.db.list_user_circle_names(&user.id).map_err(db_err)?;
    Ok(Json(json!({
        "members": members,
        "circles": circles,
        "hidden": user.circle_hidden,
    })))
}

#[derive(Deserialize)]
pub struct MySocialIn {
    pub hidden_from_circle: bool,
}

pub async fn api_update_my_social(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<MySocialIn>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if user.id == "local-admin" {
        return Err(err(StatusCode::BAD_REQUEST, "Not available for the local admin account"));
    }
    state
        .db
        .set_user_circle_hidden(&user.id, body.hidden_from_circle)
        .map_err(db_err)?;
    Ok(Json(json!({ "hidden_from_circle": body.hidden_from_circle })))
}

pub async fn api_request_friend(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<FriendRequestIn>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if !user.social_enabled {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Social features are disabled on this account",
        ));
    }
    if let Some(target_id) = body.user_id.as_deref().filter(|s| !s.is_empty()) {
        // Directory requests only reach people already listed to the caller, so an
        // explicit answer reveals nothing new.
        let relation = if user.id == "local-admin" {
            None
        } else {
            state.db.request_friend_in_circle(&user.id, target_id).map_err(db_err)?
        };
        let relation = relation.ok_or_else(|| err(StatusCode::NOT_FOUND, "That person isn't in your circle"))?;
        return Ok(Json(json!({ "status": "ok", "relation": relation })));
    }
    let email = body.email.as_deref().map(str::trim).unwrap_or("");
    if email.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Enter an email address"));
    }
    if user.id != "local-admin" {
        let _ = state.db.create_friend_request(&user.id, email);
    }
    // Non-enumerating response prevents probing cross-circle or non-existent emails
    Ok(Json(json!({
        "status": "ok",
        "message": "Friend request sent if eligible"
    })))
}

#[derive(Deserialize)]
pub struct FriendRespondIn {
    pub action: String,
}

pub async fn api_respond_friend(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(friendship_id): Path<String>,
    Json(body): Json<FriendRespondIn>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if body.action != "accept" && body.action != "decline" {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid action"));
    }
    let status = state
        .db
        .respond_friend_request(&friendship_id, &user.id, &body.action)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Friend request not found"))?;
    Ok(Json(json!({ "friendship": { "id": friendship_id, "status": status } })))
}

pub async fn api_delete_friend(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(friendship_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if !state
        .db
        .delete_friendship(&friendship_id, &user.id)
        .map_err(db_err)?
    {
        return Err(err(StatusCode::NOT_FOUND, "Friendship not found"));
    }
    Ok(Json(json!({ "status": "removed" })))
}

pub async fn api_list_frame_notes(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(frame_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if state.db.get_frame(&frame_id).map_err(db_err)?.is_none() {
        return Err(err(StatusCode::NOT_FOUND, "Frame not found"));
    }
    let role = auth::require_social_or_frame_access(&user, &frame_id, &state.db).map_err(from_auth_err)?;
    let notes = if role == "friend" {
        state.db.list_frame_notes_for_friend(&frame_id, &user.id).map_err(db_err)?
    } else {
        state.db.list_frame_notes(&frame_id).map_err(db_err)?
    };
    Ok(Json(json!({ "notes": notes })))
}

#[derive(Deserialize)]
pub struct FrameNoteCreateIn {
    pub body: String,
    pub photo_id: Option<String>,
    #[serde(default = "default_true")]
    pub show_on_screen: bool,
}

pub async fn api_create_frame_note(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(frame_id): Path<String>,
    Json(body): Json<FrameNoteCreateIn>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let frame = state
        .db
        .get_frame(&frame_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    let role =
        auth::require_social_or_frame_access(&user, &frame_id, &state.db).map_err(from_auth_err)?;
    if role == "viewer" {
        return Err(err(StatusCode::FORBIDDEN, "Viewers cannot post frame notes"));
    }
    if body.body.trim().is_empty() || body.body.chars().count() > 180 {
        return Err(err(StatusCode::BAD_REQUEST, "Note must be 1..180 characters"));
    }

    let overlay = frame_draws_note_overlay(&frame);
    // A note only ever goes on an approved photo its author may see: older firmware shows
    // that photo on the screen along with the note.
    let can_use = |p: &PhotoRow| {
        p.approval_status == "approved"
            && (!p.is_sensitive || state.db.can_user_see_photo(&frame_id, &p.id, &user.id).unwrap_or(false))
    };
    let mut target_photo = None;
    if let Some(ref pid) = body.photo_id {
        target_photo = state.db.get_photo(&frame_id, pid).map_err(db_err)?.filter(can_use);
    }
    if target_photo.is_none() && !overlay {
        let mut photos = state.db.list_photos(&frame_id).map_err(db_err)?;
        photos.retain(can_use);
        if let Some(ref pinned) = frame.pinned_photo_id {
            target_photo = photos.iter().find(|p| &p.id == pinned).cloned();
        }
        if target_photo.is_none() {
            target_photo = photos.into_iter().next();
        }
    }

    if body.show_on_screen {
        let prev_notes = state.db.list_frame_notes(&frame_id).map_err(db_err)?;
        for prev in prev_notes {
            if prev.show_on_screen {
                if let Some(ref prev_pid) = prev.photo_id {
                    if target_photo.as_ref().map(|p| p.id.as_str()) != Some(prev_pid.as_str()) {
                        if let Ok(Some(pp)) = state.db.get_photo(&frame_id, prev_pid) {
                            rerender_photo_with_note(&state, &frame, &pp, "");
                        }
                    }
                }
            }
        }
    }

    let author_name = if !user.name.trim().is_empty() {
        user.name.trim().to_string()
    } else {
        user.email
            .split('@')
            .next()
            .unwrap_or("Friend")
            .to_string()
    };

    let note = state
        .db
        .create_frame_note(
            &frame_id,
            target_photo.as_ref().map(|p| p.id.as_str()),
            &user.id,
            &author_name,
            &body.body,
            body.show_on_screen,
        )
        .map_err(db_err)?;

    if body.show_on_screen {
        let _ = state.db.clear_other_onscreen_notes(&frame_id, &note.id);
    }
    // Overlay frames draw the note over whatever photo is showing: nothing to bake or pin.
    if body.show_on_screen && !overlay {
        if let Some(ref tp) = target_photo {
            let placard = format!("{} - {}", note.body, author_name);
            rerender_photo_with_note(&state, &frame, tp, &placard);
            let _ = state.db.update_frame(
                &frame_id,
                None,
                None,
                None,
                None,
                None,
                Some(Some(tp.id.as_str())),
                None,
                None,
                None,
                None,
                None,
                None,
            );
        }
    }

    notify_new_note(&state, &frame, &note);
    Ok((StatusCode::CREATED, Json(json!({ "note": note }))))
}

pub async fn api_delete_frame_note(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((frame_id, note_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let frame = state
        .db
        .get_frame(&frame_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    let note = state
        .db
        .get_frame_note(&note_id)
        .map_err(db_err)?
        .filter(|n| n.frame_id == frame_id)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Note not found"))?;

    if note.author_user_id != user.id {
        auth::require_frame_access(&user, &frame_id, "editor", &state.db).map_err(from_auth_err)?;
    }

    let _ = state.db.delete_frame_note(&note_id).map_err(db_err)?;
    if note.show_on_screen {
        if let Some(ref pid) = note.photo_id {
            if let Ok(Some(photo)) = state.db.get_photo(&frame_id, pid) {
                rerender_photo_with_note(&state, &frame, &photo, "");
            }
        }
    }
    Ok(Json(json!({ "status": "deleted" })))
}

#[derive(Deserialize)]
pub struct NoteCommentCreateIn {
    pub body: String,
}

pub async fn api_add_note_comment(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(note_id): Path<String>,
    Json(body): Json<NoteCommentCreateIn>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let note = state
        .db
        .get_frame_note(&note_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Note not found"))?;
    let role = auth::require_social_or_frame_access(&user, &note.frame_id, &state.db).map_err(from_auth_err)?;
    // A friend can't reply to (and so confirm the existence of) a note they can't see.
    if role == "friend" && !state.db.note_visible_to_friend(&note, &user.id) {
        return Err(err(StatusCode::NOT_FOUND, "Note not found"));
    }
    if body.body.trim().is_empty() || body.body.chars().count() > 280 {
        return Err(err(StatusCode::BAD_REQUEST, "Comment must be 1..280 characters"));
    }
    if note.comments.len() >= 50 {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Comment limit reached on this note (max 50)",
        ));
    }
    let author_name = if !user.name.trim().is_empty() {
        user.name.trim().to_string()
    } else {
        user.email.split('@').next().unwrap_or("Member").to_string()
    };
    let comment = state
        .db
        .add_note_comment(&note_id, &user.id, &author_name, &body.body)
        .map_err(db_err)?;
    if let Ok(Some(frame)) = state.db.get_frame(&note.frame_id) {
        notify_note_reply(&state, &frame, &note, &user.id, &author_name, &body.body);
    }
    Ok((StatusCode::CREATED, Json(json!({ "comment": comment }))))
}

// ---------- Photos Upload, Preview, Pin, Delete ----------

pub async fn api_list_photos(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(frame_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if state.db.get_frame(&frame_id).map_err(db_err)?.is_none() {
        return Err(err(StatusCode::NOT_FOUND, "Frame not found"));
    }
    let eff_role =
        auth::require_frame_access(&user, &frame_id, "viewer", &state.db).map_err(from_auth_err)?;
    purge_expired_and_unlink(&state, &frame_id);
    let frame = state
        .db
        .get_frame(&frame_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    let can_see_sensitive = state
        .db
        .can_user_view_sensitive(&frame_id, &user.id)
        .map_err(db_err)?;
    let mut photos = state.db.list_photos(&frame_id).map_err(db_err)?;
    if eff_role == "viewer" {
        photos.retain(|p| p.approval_status != "pending");
    }
    photos.retain(|p| {
        !p.is_sensitive || state.db.can_user_see_photo(&frame_id, &p.id, &user.id).unwrap_or(false)
    });
    Ok(Json(json!({
        "frame": serialize_frame(&frame, user.is_admin(), true, Some(&eff_role)),
        "can_view_sensitive": can_see_sensitive,
        "photos": photos.iter().map(serialize_photo).collect::<Vec<_>>(),
    })))
}

async fn read_multipart_fields(mut mp: Multipart) -> Result<(Vec<u8>, HashMap<String, String>), ApiError> {
    let mut file_bytes: Vec<u8> = Vec::new();
    let mut fields: HashMap<String, String> = HashMap::new();

    while let Some(field) = mp
        .next_field()
        .await
        .map_err(|_| err(StatusCode::BAD_REQUEST, "Invalid multipart upload"))?
    {
        let name = field.name().unwrap_or("").to_string();
        if name == "file" {
            let data = field
                .bytes()
                .await
                .map_err(|_| err(StatusCode::BAD_REQUEST, "Upload exceeded size limit"))?;
            if data.len() > MAX_UPLOAD_BYTES {
                return Err(err(StatusCode::PAYLOAD_TOO_LARGE, "Image exceeds 15 MB limit"));
            }
            file_bytes = data.to_vec();
        } else if let Ok(txt) = field.text().await {
            fields.insert(name, txt);
        }
    }
    Ok((file_bytes, fields))
}

fn parse_opts(fields: &HashMap<String, String>) -> ProcessOptions {
    let f = |k: &str, def: f64| -> f64 {
        fields
            .get(k)
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(def)
    };
    let raw_rot: i32 = fields
        .get("rotate_deg")
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(0);
    let rotate_deg = (raw_rot.rem_euclid(360) as u16 / 90) * 90;
    let fit_mode = match fields.get("fit_mode").map(|s| s.as_str()) {
        Some("contain") => "contain",
        Some("auto") => "auto",
        _ => "fill",
    };
    let matte_color = match fields.get("matte_color").map(|s| s.as_str()) {
        Some("black") => "black",
        _ => "white",
    };
    ProcessOptions {
        orientation: fields
            .get("orientation")
            .cloned()
            .unwrap_or_else(|| "landscape".to_string()),
        rotate_deg,
        fit_mode: fit_mode.to_string(),
        matte_color: matte_color.to_string(),
        crop_x: f("crop_x", 0.0),
        crop_y: f("crop_y", 0.0),
        crop_w: f("crop_w", 1.0),
        crop_h: f("crop_h", 1.0),
        brightness: f("brightness", 1.0),
        contrast: f("contrast", imaging::DEFAULT_CONTRAST),
        saturation: f("saturation", imaging::DEFAULT_SATURATION),
        display_profile: fields
            .get("display_profile")
            .cloned()
            .unwrap_or_else(|| "spectra6_73".to_string()),
        note_text: fields.get("note_text").cloned().unwrap_or_default(),
    }
}

pub async fn api_preview_photo(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    mp: Multipart,
) -> Result<Response, ApiError> {
    let _user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let (raw, fields) = read_multipart_fields(mp).await?;
    let opts = parse_opts(&fields);
    let processed = tokio::task::spawn_blocking(move || imaging::process_photo_bytes(&raw, &opts))
        .await
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Worker error"))?
        .map_err(|m| err(StatusCode::BAD_REQUEST, m))?;

    Ok(([(header::CONTENT_TYPE, "image/png")], processed.preview_png).into_response())
}

pub async fn api_upload_photo(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    mp: Multipart,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let (raw, fields) = read_multipart_fields(mp).await?;
    if raw.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Image file is required"));
    }
    // Each frame at most once (a repeated id used to add one photo per repeat, past the cap).
    let mut target_ids: Vec<String> = Vec::new();
    for x in fields.get("frame_ids").map(|s| s.split(',').collect::<Vec<_>>()).unwrap_or_default() {
        let x = x.trim();
        if !x.is_empty() && !target_ids.iter().any(|t| t == x) {
            target_ids.push(x.to_string());
        }
    }
    if target_ids.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Select at least one frame album"));
    }
    if target_ids.len() > 50 {
        return Err(err(StatusCode::BAD_REQUEST, "Too many frames in one upload"));
    }

    let mut frames = Vec::new();
    let max_photos_per_frame: i64 = std::env::var("MAX_PHOTOS_PER_FRAME")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(250);
    for fid in &target_ids {
        let f = state
            .db
            .get_frame(fid)
            .map_err(db_err)?
            .ok_or_else(|| err(StatusCode::NOT_FOUND, format!("Frame {fid} not found")))?;
        let eff_role =
            auth::require_frame_access(&user, fid, "editor", &state.db).map_err(from_auth_err)?;
        if eff_role != "admin" && f.photo_count >= max_photos_per_frame {
            return Err(err(
                StatusCode::BAD_REQUEST,
                format!(
                    "Photo limit reached for '{}' (max {} photos per frame)",
                    f.name, max_photos_per_frame
                ),
            ));
        }
        frames.push(f);
    }

    let caption: String = fields
        .get("caption")
        .map(|s| s.trim().chars().take(140).collect())
        .unwrap_or_default();
    let pin_immediately = fields
        .get("pin_immediately")
        .map(|s| s.eq_ignore_ascii_case("true") || s == "1")
        .unwrap_or(false);
    let is_sensitive = fields
        .get("is_sensitive")
        .map(|s| s.eq_ignore_ascii_case("true") || s == "1")
        .unwrap_or(false);
    let base_opts = parse_opts(&fields);
    let orient = if base_opts.orientation == "portrait" {
        "portrait".to_string()
    } else {
        "landscape".to_string()
    };

    // Process once per unique display_profile across selected frames
    let unique_profiles: Vec<String> = {
        let mut v = Vec::new();
        for f in &frames {
            if !v.contains(&f.display_profile) {
                v.push(f.display_profile.clone());
            }
        }
        v
    };

    let mut processed_map: HashMap<String, imaging::ProcessedPhoto> = HashMap::new();
    for prof_id in unique_profiles {
        let raw_clone = raw.clone();
        let in_len = raw_clone.len();
        let mut opts = base_opts.clone();
        opts.display_profile = prof_id.clone();
        let t0 = std::time::Instant::now();
        let res = tokio::task::spawn_blocking(move || imaging::process_photo_bytes(&raw_clone, &opts))
            .await
            .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Image worker failed"))?;
        let elapsed = t0.elapsed().as_millis() as u64;
        match res {
            Ok(p) => {
                state.metrics.record_dither(elapsed, in_len, p.eink_gz.len(), true);
                processed_map.insert(prof_id, p);
            }
            Err(m) => {
                state.metrics.record_dither(elapsed, in_len, 0, false);
                state.db.count_today("photo_failed");
                return Err(err(StatusCode::BAD_REQUEST, m));
            }
        }
    }

    let now = crate::db::utc_now_iso();
    let mut created = Vec::new();

    for frame in frames {
        let proc = processed_map
            .get(&frame.display_profile)
            .ok_or_else(|| err(StatusCode::INTERNAL_SERVER_ERROR, "Missing rendered output"))?;
        let photo_id = Uuid::new_v4().to_string();
        let frame_dir = state.cfg.media_dir.join(&frame.slug);
        fs::create_dir_all(&frame_dir).map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Storage error"))?;

        let orig_rel = format!("{}/{}_orig.jpg", frame.slug, photo_id);
        let prev_rel = format!("{}/{}_eink.png", frame.slug, photo_id);
        let bin_rel = format!("{}/{}.bin", frame.slug, photo_id);
        let gz_rel = format!("{}/{}.bin.gz", frame.slug, photo_id);

        fs::write(state.cfg.media_dir.join(&orig_rel), &proc.original_jpeg)
            .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Write failed"))?;
        fs::write(state.cfg.media_dir.join(&prev_rel), &proc.preview_png)
            .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Write failed"))?;
        fs::write(state.cfg.media_dir.join(&bin_rel), &proc.eink_bin)
            .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Write failed"))?;
        fs::write(state.cfg.media_dir.join(&gz_rel), &proc.eink_gz)
            .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Write failed"))?;

        let record = PhotoRow {
            id: photo_id.clone(),
            frame_id: frame.id.clone(),
            caption: caption.clone(),
            sha256: proc.sha256.clone(),
            orientation: orient.clone(),
            width: proc.width as i64,
            height: proc.height as i64,
            original_rel: orig_rel,
            preview_rel: prev_rel,
            bin_rel,
            gz_rel,
            bytes_raw: proc.eink_bin.len() as i64,
            bytes_gz: proc.eink_gz.len() as i64,
            pinned: pin_immediately,
            is_sensitive,
            approval_status: "approved".to_string(),
            sender_user_id: None,
            sender_name: String::new(),
            expires_at: None,
            created_at: now.clone(),
        };
        state.db.insert_photo(&record).map_err(db_err)?;
        {
            let mut saved = base_opts.clone();
            saved.display_profile = frame.display_profile.clone();
            save_render_opts(&state, &photo_id, &saved);
        }
        if pin_immediately {
            let _ = state.db.update_frame(
                &frame.id,
                None,
                None,
                None,
                None,
                None,
                Some(Some(photo_id.as_str())),
                None,
                None,
                None,
                None,
                None,
                None,
            );
        }
        created.push(serialize_photo(&record));
    }

    Ok((StatusCode::CREATED, Json(json!({ "photos": created }))))
}

#[derive(Deserialize)]
pub struct PhotoEditIn {
    pub caption: Option<String>,
    #[serde(default = "default_landscape")]
    pub orientation: String,
    #[serde(default)]
    pub rotate_deg: i32,
    #[serde(default = "default_fill")]
    pub fit_mode: String,
    #[serde(default = "default_white")]
    pub matte_color: String,
    #[serde(default)]
    pub crop_x: f64,
    #[serde(default)]
    pub crop_y: f64,
    #[serde(default = "default_one_f64")]
    pub crop_w: f64,
    #[serde(default = "default_one_f64")]
    pub crop_h: f64,
    #[serde(default = "default_one_f64")]
    pub brightness: f64,
    #[serde(default = "default_contrast")]
    pub contrast: f64,
    #[serde(default = "default_saturation")]
    pub saturation: f64,
    pub is_sensitive: Option<bool>,
}

fn default_fill() -> String {
    "fill".to_string()
}
fn default_white() -> String {
    "white".to_string()
}
fn default_one_f64() -> f64 {
    1.0
}
fn default_contrast() -> f64 {
    imaging::DEFAULT_CONTRAST
}
fn default_saturation() -> f64 {
    imaging::DEFAULT_SATURATION
}

pub async fn api_edit_photo(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((frame_id, photo_id)): Path<(String, String)>,
    Json(body): Json<PhotoEditIn>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let frame = state
        .db
        .get_frame(&frame_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    auth::require_frame_access(&user, &frame_id, "editor", &state.db).map_err(from_auth_err)?;
    let photo = state
        .db
        .get_photo(&frame_id, &photo_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Photo not found"))?;
    require_photo_visible(&state, &frame_id, &photo_id, &user.id)?;

    let orig_path = safe_join(&state.cfg.media_dir, &photo.original_rel)?;
    let raw_orig = fs::read(&orig_path)
        .map_err(|_| err(StatusCode::NOT_FOUND, "Original source photo missing"))?;

    // Preserve any active on-screen board note placard attached to this photo
    let note_text = active_note_text(&state, &frame_id, &photo.id);

    let orient = if body.orientation == "portrait" {
        "portrait".to_string()
    } else {
        "landscape".to_string()
    };
    let rotate_deg = (body.rotate_deg.rem_euclid(360) as u16 / 90) * 90;
    let fit_mode = match body.fit_mode.as_str() {
        "contain" => "contain",
        "auto" => "auto",
        _ => "fill",
    };
    let matte_color = if body.matte_color == "black" {
        "black"
    } else {
        "white"
    };

    let opts = ProcessOptions {
        orientation: orient.clone(),
        rotate_deg,
        fit_mode: fit_mode.to_string(),
        matte_color: matte_color.to_string(),
        crop_x: if body.crop_x.is_finite() { body.crop_x } else { 0.0 },
        crop_y: if body.crop_y.is_finite() { body.crop_y } else { 0.0 },
        crop_w: if body.crop_w.is_finite() { body.crop_w } else { 1.0 },
        crop_h: if body.crop_h.is_finite() { body.crop_h } else { 1.0 },
        brightness: if body.brightness.is_finite() { body.brightness } else { 1.0 },
        contrast: if body.contrast.is_finite() { body.contrast } else { imaging::DEFAULT_CONTRAST },
        saturation: if body.saturation.is_finite() { body.saturation } else { imaging::DEFAULT_SATURATION },
        display_profile: frame.display_profile.clone(),
        note_text,
    };

    let saved_opts = opts.clone();
    let in_len = raw_orig.len();
    let t0 = std::time::Instant::now();
    let res = tokio::task::spawn_blocking(move || imaging::process_photo_bytes(&raw_orig, &opts))
        .await
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Image worker failed"))?;
    let elapsed = t0.elapsed().as_millis() as u64;
    let processed = match res {
        Ok(p) => {
            state.metrics.record_dither(elapsed, in_len, p.eink_gz.len(), true);
            p
        }
        Err(m) => {
            state.metrics.record_dither(elapsed, in_len, 0, false);
            state.db.count_today("photo_failed");
            return Err(err(StatusCode::BAD_REQUEST, m));
        }
    };

    fs::write(state.cfg.media_dir.join(&photo.preview_rel), &processed.preview_png)
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Write failed"))?;
    fs::write(state.cfg.media_dir.join(&photo.bin_rel), &processed.eink_bin)
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Write failed"))?;
    fs::write(state.cfg.media_dir.join(&photo.gz_rel), &processed.eink_gz)
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Write failed"))?;

    state
        .db
        .update_photo_edit(
            &photo.id,
            body.caption.as_deref(),
            &orient,
            processed.width as i64,
            processed.height as i64,
            &processed.sha256,
            processed.eink_bin.len() as i64,
            processed.eink_gz.len() as i64,
        )
        .map_err(db_err)?;

    save_render_opts(&state, &photo.id, &saved_opts);

    if let Some(sens) = body.is_sensitive {
        state
            .db
            .set_photo_sensitive(&frame_id, &photo_id, sens)
            .map_err(db_err)?;
    }

    let updated = state
        .db
        .get_photo(&frame_id, &photo_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Photo not found"))?;

    Ok(Json(json!({ "photo": serialize_photo(&updated) })))
}

#[derive(Deserialize)]
pub struct ApprovePhotoIn {
    #[serde(default = "default_true")]
    pub pin_next: bool,
}

pub async fn api_approve_photo(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((frame_id, photo_id)): Path<(String, String)>,
    body: Option<Json<ApprovePhotoIn>>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if state.db.get_frame(&frame_id).map_err(db_err)?.is_none() {
        return Err(err(StatusCode::NOT_FOUND, "Frame not found"));
    }
    auth::require_frame_access(&user, &frame_id, "editor", &state.db).map_err(from_auth_err)?;
    require_photo_visible(&state, &frame_id, &photo_id, &user.id)?;
    let pin_next = body.map(|b| b.pin_next).unwrap_or(true);
    if !state
        .db
        .approve_photo(&frame_id, &photo_id, pin_next)
        .map_err(db_err)?
    {
        return Err(err(StatusCode::NOT_FOUND, "Photo not found"));
    }
    let updated = state
        .db
        .get_photo(&frame_id, &photo_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Photo not found"))?;
    Ok(Json(json!({ "photo": serialize_photo(&updated) })))
}

pub async fn api_keep_photo(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((frame_id, photo_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if state.db.get_frame(&frame_id).map_err(db_err)?.is_none() {
        return Err(err(StatusCode::NOT_FOUND, "Frame not found"));
    }
    auth::require_frame_access(&user, &frame_id, "editor", &state.db).map_err(from_auth_err)?;
    require_photo_visible(&state, &frame_id, &photo_id, &user.id)?;
    if !state
        .db
        .keep_photo_permanently(&frame_id, &photo_id)
        .map_err(db_err)?
    {
        return Err(err(StatusCode::NOT_FOUND, "Photo not found"));
    }
    let updated = state
        .db
        .get_photo(&frame_id, &photo_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Photo not found"))?;
    Ok(Json(json!({ "photo": serialize_photo(&updated) })))
}

/// Write-only temporary friend photo drop.
/// Accepted friends in a shared Privacy Circle can drop a brief photo onto a friend's frame
/// when that frame's `friend_photo_mode` is `approve` or `auto` — without ever gaining read access.
pub async fn api_friend_drop_photo(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(frame_id): Path<String>,
    mp: Multipart,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if !user.social_enabled {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Social features are disabled on this account",
        ));
    }
    let frame = state
        .db
        .get_frame(&frame_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    let Some(mode) = state
        .db
        .can_friend_drop_photo(&frame_id, &user.id)
        .map_err(db_err)?
    else {
        return Err(err(
            StatusCode::FORBIDDEN,
            "This frame is not accepting friend photo drops from you",
        ));
    };

    purge_expired_and_unlink(&state, &frame_id);

    let max_photos_per_frame: i64 = std::env::var("MAX_PHOTOS_PER_FRAME")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(250);
    if frame.photo_count >= max_photos_per_frame {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "This frame's album is currently full",
        ));
    }

    let (raw, fields) = read_multipart_fields(mp).await?;
    if raw.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Image file is required"));
    }

    let caption: String = fields
        .get("caption")
        .map(|s| s.trim().chars().take(140).collect())
        .unwrap_or_default();
    // Marked by the sender. Refuse rather than quietly dropping the mark.
    let is_sensitive = fields.get("is_sensitive").is_some_and(|v| v == "true" || v == "1");
    if is_sensitive && state.db.nsfw_reviewer_ids(&frame_id, &user.id).map_err(db_err)?.is_empty() {
        return Err(err(
            StatusCode::FORBIDDEN,
            format!("You can't send photos marked {} to this frame", user.sensitive_label),
        ));
    }
    let duration_hours: i64 = fields
        .get("duration_hours")
        .and_then(|s| s.parse::<i64>().ok())
        .map(|h| match h {
            24 | 72 | 168 => h,
            _ => h.clamp(1, 168),
        })
        .unwrap_or(24);
    let expires_at = (chrono::Utc::now() + chrono::Duration::hours(duration_hours)).to_rfc3339();

    let mut opts = parse_opts(&fields);
    opts.orientation = frame.orientation.clone();
    opts.display_profile = frame.display_profile.clone();
    let orient = if opts.orientation == "portrait" {
        "portrait".to_string()
    } else {
        "landscape".to_string()
    };

    let saved_opts = opts.clone();
    let in_len = raw.len();
    let t0 = std::time::Instant::now();
    let res = tokio::task::spawn_blocking(move || imaging::process_photo_bytes(&raw, &opts))
        .await
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Image worker failed"))?;
    let elapsed = t0.elapsed().as_millis() as u64;
    let proc = match res {
        Ok(p) => {
            state.metrics.record_dither(elapsed, in_len, p.eink_gz.len(), true);
            p
        }
        Err(m) => {
            state.metrics.record_dither(elapsed, in_len, 0, false);
            state.db.count_today("photo_failed");
            return Err(err(StatusCode::BAD_REQUEST, m));
        }
    };

    let now = crate::db::utc_now_iso();
    let photo_id = Uuid::new_v4().to_string();
    let frame_dir = state.cfg.media_dir.join(&frame.slug);
    fs::create_dir_all(&frame_dir).map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Storage error"))?;

    let orig_rel = format!("{}/{}_orig.jpg", frame.slug, photo_id);
    let prev_rel = format!("{}/{}_eink.png", frame.slug, photo_id);
    let bin_rel = format!("{}/{}.bin", frame.slug, photo_id);
    let gz_rel = format!("{}/{}.bin.gz", frame.slug, photo_id);

    fs::write(state.cfg.media_dir.join(&orig_rel), &proc.original_jpeg)
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Write failed"))?;
    fs::write(state.cfg.media_dir.join(&prev_rel), &proc.preview_png)
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Write failed"))?;
    fs::write(state.cfg.media_dir.join(&bin_rel), &proc.eink_bin)
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Write failed"))?;
    fs::write(state.cfg.media_dir.join(&gz_rel), &proc.eink_gz)
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Write failed"))?;

    let sender_name = if !user.name.trim().is_empty() {
        user.name.trim().to_string()
    } else {
        user.email.split('@').next().unwrap_or("Friend").to_string()
    };
    // "Always allow" never covers a marked photo: those need an OK every time.
    let auto = mode == "auto" && !is_sensitive;
    let approval_status = if auto { "approved" } else { "pending" };
    let pinned = auto;

    let record = PhotoRow {
        id: photo_id.clone(),
        frame_id: frame.id.clone(),
        caption,
        sha256: proc.sha256.clone(),
        orientation: orient,
        width: proc.width as i64,
        height: proc.height as i64,
        original_rel: orig_rel,
        preview_rel: prev_rel,
        bin_rel,
        gz_rel,
        bytes_raw: proc.eink_bin.len() as i64,
        bytes_gz: proc.eink_gz.len() as i64,
        pinned,
        is_sensitive,
        approval_status: approval_status.to_string(),
        sender_user_id: Some(user.id.clone()),
        sender_name,
        expires_at: Some(expires_at.clone()),
        created_at: now,
    };
    state.db.insert_photo(&record).map_err(db_err)?;
    save_render_opts(&state, &record.id, &saved_opts);

    if approval_status == "pending" {
        notify_pending_friend_photo(&state, &frame, &record);
    }

    if auto {
        let _ = state.db.update_frame(
            &frame.id,
            None,
            None,
            None,
            None,
            None,
            Some(Some(photo_id.as_str())),
            None,
            None,
            None,
            None,
            None,
            None,
        );
    }

    // Write-only confirmation: return status metadata only (never album URLs or existing photos)
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "drop": {
                "id": photo_id,
                "frame_id": frame.id,
                "approval_status": approval_status,
                "duration_hours": duration_hours,
                "expires_at": expires_at,
            }
        })),
    ))
}

pub async fn api_pin_photo(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((frame_id, photo_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let frame = state
        .db
        .get_frame(&frame_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    let eff_role =
        auth::require_frame_access(&user, &frame_id, "editor", &state.db).map_err(from_auth_err)?;
    require_photo_visible(&state, &frame_id, &photo_id, &user.id)?;
    if state
        .db
        .get_photo(&frame_id, &photo_id)
        .map_err(db_err)?
        .is_none()
    {
        return Err(err(StatusCode::NOT_FOUND, "Photo not found"));
    }

    let new_pinned = if frame.pinned_photo_id.as_deref() == Some(photo_id.as_str()) {
        None
    } else {
        Some(photo_id.as_str())
    };
    let updated = state
        .db
        .update_frame(
            &frame_id,
            None,
            None,
            None,
            None,
            None,
            Some(new_pinned),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;

    Ok(Json(json!({
        "frame": serialize_frame(&updated, user.is_admin(), true, Some(&eff_role)),
        "pinned_photo_id": new_pinned,
    })))
}

/// The settings a photo was last rendered with (crop, rotation, tone), so the editor opens
/// where the person left it instead of from defaults.
pub async fn api_get_photo_render_opts(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((frame_id, photo_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let frame = state
        .db
        .get_frame(&frame_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Frame not found"))?;
    auth::require_frame_access(&user, &frame_id, "editor", &state.db).map_err(from_auth_err)?;
    require_photo_visible(&state, &frame_id, &photo_id, &user.id)?;
    let photo = state
        .db
        .get_photo(&frame_id, &photo_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Photo not found"))?;
    let saved = state.db.get_photo_render_opts(&photo.id).map_err(db_err)?.is_some();
    let opts = stored_render_opts(&state, &frame, &photo);
    Ok(Json(json!({ "saved": saved, "render_opts": opts })))
}

pub async fn api_delete_photo(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((frame_id, photo_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let user = auth::require_user(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    if state.db.get_frame(&frame_id).map_err(db_err)?.is_none() {
        return Err(err(StatusCode::NOT_FOUND, "Frame not found"));
    }
    auth::require_frame_access(&user, &frame_id, "editor", &state.db).map_err(from_auth_err)?;
    require_photo_visible(&state, &frame_id, &photo_id, &user.id)?;
    let removed = state
        .db
        .delete_photo(&frame_id, &photo_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Photo not found"))?;
    for rel in [
        &removed.original_rel,
        &removed.preview_rel,
        &removed.bin_rel,
        &removed.gz_rel,
    ] {
        safe_unlink(&state.cfg.media_dir, rel);
    }
    Ok(Json(json!({ "status": "deleted" })))
}

// ---------- ESP32 Device Sync API ----------

#[derive(Deserialize)]
pub struct TokenQuery {
    pub token: Option<String>,
}

pub async fn device_manifest(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Query(q): Query<TokenQuery>,
) -> Result<Json<Value>, ApiError> {
    let frame = auth_device(&state, &slug, &headers, q.token.as_deref())?;
    state.metrics.record_device_manifest(&frame.slug);
    purge_expired_and_unlink(&state, &frame.id);
    let _ = state
        .db
        .record_telemetry(&frame.id, None, None, None, None, None, None, None);
    let photos: Vec<PhotoRow> = state
        .db
        .list_photos(&frame.id)
        .map_err(db_err)?
        .into_iter()
        .filter(|p| p.approval_status == "approved" && (!frame.guest_mode || !p.is_sensitive))
        .collect();
    let effective_pinned = frame.pinned_photo_id.as_ref().filter(|pid| {
        photos.iter().any(|p| &p.id == *pid)
    }).cloned();
    let base = auth::request_base_url(&headers, &state.cfg);
    let wifi_list = state.db.list_frame_wifi(&frame.id, true).map_err(db_err)?;
    let fw_info = ota_firmware_info(&state, &frame.firmware_channel, frame.board_id.as_deref());

    let wifi_json: Vec<Value> = wifi_list
        .into_iter()
        .map(|w| json!({ "ssid": w.ssid, "pass": w.pass.unwrap_or_default() }))
        .collect();

    let fw_json = fw_info.map(|(_, ver, board, chan, size, sha)| {
        json!({
            "version": ver,
            "board": board,
            "channel": chan,
            "sha256": sha,
            "size": size,
            "url": format!("{base}/api/device/{slug}/firmware.bin"),
        })
    });

    let overlay_json = note_overlay_bytes(&state, &frame).map(|bytes| {
        json!({
            "sha256": hex::encode(Sha256::digest(&bytes)),
            "url": format!("{base}/api/device/{slug}/note-overlay.bin"),
        })
    });

    let photos_json: Vec<Value> = photos
        .into_iter()
        .map(|p| {
            json!({
                "id": p.id,
                "sha256": p.sha256,
                "width": p.width,
                "height": p.height,
                "bytes_raw": p.bytes_raw,
                "bytes_gz": p.bytes_gz,
                "url_bin": format!("{base}/api/device/{slug}/photos/{}.bin", p.id),
                "url_gz": format!("{base}/api/device/{slug}/photos/{}.bin.gz", p.id),
            })
        })
        .collect();

    Ok(Json(json!({
        "frame": {
            "id": frame.id,
            "slug": frame.slug,
            "name": frame.name,
            "orientation": frame.orientation,
            "refresh_hours": frame.refresh_hours,
            "checkin_minutes": frame.checkin_minutes,
            "usb_checkin_minutes": USB_CHECKIN_MINUTES,
            "shuffle": frame.shuffle,
            "allow_open_wifi": frame.allow_open_wifi,
            "wifi_version": frame.wifi_version,
            "firmware_channel": frame.firmware_channel,
            "adoptable": frame.adoptable,
            "adoption_code": if frame.adoptable { frame.adoption_code } else { None },
            "pinned_photo_id": effective_pinned,
            // Changes on every "show next", even for the same photo (firmware 2.4.6+).
            "pin_token": effective_pinned.as_ref().map(|id| format!("{id}@{}", frame.pinned_at.clone().unwrap_or_default())),
        },
        "wifi": wifi_json,
        "firmware": fw_json,
        "photos": photos_json,
        "note_overlay": overlay_json,
    })))
}

/// The note overlay, gzipped (a few KB) for frames that keep their files packed.
pub async fn device_note_overlay_gz(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Query(q): Query<TokenQuery>,
) -> Result<Response, ApiError> {
    let frame = auth_device(&state, &slug, &headers, q.token.as_deref())?;
    let bytes = note_overlay_bytes(&state, &frame).ok_or_else(|| err(StatusCode::NOT_FOUND, "No note on screen"))?;
    let packed = imaging::gzip(&bytes).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("application/gzip")),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        packed,
    )
        .into_response())
}

/// The on-screen note as a transparent full-screen overlay (see imaging::render_note_overlay).
pub async fn device_note_overlay(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Query(q): Query<TokenQuery>,
) -> Result<Response, ApiError> {
    let frame = auth_device(&state, &slug, &headers, q.token.as_deref())?;
    let bytes = note_overlay_bytes(&state, &frame).ok_or_else(|| err(StatusCode::NOT_FOUND, "No note on screen"))?;
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream")),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        bytes,
    )
        .into_response())
}

pub async fn device_photo_file(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((slug, file_name)): Path<(String, String)>,
    Query(q): Query<TokenQuery>,
) -> Result<Response, ApiError> {
    let frame = auth_device(&state, &slug, &headers, q.token.as_deref())?;
    let (photo_id, is_gz) = if let Some(pid) = file_name.strip_suffix(".bin.gz") {
        (pid, true)
    } else if let Some(pid) = file_name.strip_suffix(".bin") {
        (pid, false)
    } else {
        return Err(err(StatusCode::NOT_FOUND, "Photo asset not found"));
    };

    let photo = state
        .db
        .get_photo(&frame.id, photo_id)
        .map_err(db_err)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "Photo not found"))?;
    if photo.approval_status != "approved" || (frame.guest_mode && photo.is_sensitive) {
        return Err(err(StatusCode::NOT_FOUND, "Photo not available on display"));
    }
    let rel = if is_gz { &photo.gz_rel } else { &photo.bin_rel };
    let path = safe_join(&state.cfg.media_dir, rel)?;
    let bytes = fs::read(&path).map_err(|_| err(StatusCode::NOT_FOUND, "Payload missing"))?;
    state.metrics.record_device_photo_download();

    if is_gz {
        Ok((
            [
                (header::CONTENT_TYPE, "application/gzip".to_string()),
                (
                    header::HeaderName::from_static("x-uncompressed-size"),
                    photo.bytes_raw.to_string(),
                ),
            ],
            bytes,
        )
            .into_response())
    } else {
        Ok(([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response())
    }
}

pub async fn device_firmware_ota(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Query(q): Query<TokenQuery>,
) -> Result<Response, ApiError> {
    let frame = auth_device(&state, &slug, &headers, q.token.as_deref())?;
    let (path, ver, board, _chan, _size, sha) =
        ota_firmware_info(&state, &frame.firmware_channel, frame.board_id.as_deref())
            .ok_or_else(|| err(StatusCode::NOT_FOUND, "OTA firmware binary unavailable"))?;
    let bytes = fs::read(&path).map_err(|_| err(StatusCode::NOT_FOUND, "OTA binary missing"))?;
    state.metrics.record_device_ota(&frame.slug, &board);
    if state.diary_is_on() {
        let _ = state.db.diary_record(
            "alert",
            &format!("device:{}", frame.slug),
            "ota_download",
            "sent",
            None,
            &format!("Served firmware v{ver} ({board})"),
        );
    }
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::HeaderName::from_static("x-firmware-version"), ver),
            (header::HeaderName::from_static("x-firmware-sha256"), sha),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct TelemetryIn {
    pub battery_pct: Option<i64>,
    pub battery_mv: Option<i64>,
    pub rssi: Option<i64>,
    pub cached_count: Option<i64>,
    pub current_photo_id: Option<String>,
    pub firmware_version: Option<String>,
    pub board_id: Option<String>,
    /// "sdcard" | "littlefs" (firmware >= 2.4.4)
    pub storage: Option<String>,
    pub storage_total_kb: Option<i64>,
    pub storage_used_kb: Option<i64>,
    /// Network the device is connected to right now (firmware >= 2.4.5).
    pub wifi_ssid: Option<String>,
    /// Names of all networks saved on the board, priority order. Never passwords.
    pub wifi_saved: Option<Vec<String>>,
    /// Power details for this wake (firmware >= 2.4.6).
    pub usb_power: Option<bool>,
    /// "timer" | "key" | "usb" | "boot" | "checkin"
    pub wake_reason: Option<String>,
    /// Previous full wake: time awake, and the part spent redrawing the screen.
    pub awake_ms: Option<i64>,
    pub refresh_ms: Option<i64>,
    /// This wake: time to join Wi-Fi.
    pub wifi_ms: Option<i64>,
    /// Why the chip last started: "deepsleep" | "poweron" | "crash" | "brownout" | "watchdog" | "software" | "other"
    pub reset_reason: Option<String>,
}

/// SSIDs are at most 32 bytes; drop control characters so a hostile name can't
/// smuggle anything odd into the UI or logs.
fn clean_ssid(raw: &str) -> Option<String> {
    let mut out = String::new();
    for c in raw.chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > 32 {
            break;
        }
        out.push(c);
    }
    let out = out.trim().to_string();
    (!out.is_empty()).then_some(out)
}

pub async fn device_telemetry(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Query(q): Query<TokenQuery>,
    Json(body): Json<TelemetryIn>,
) -> Result<Json<Value>, ApiError> {
    let frame = auth_device(&state, &slug, &headers, q.token.as_deref())?;
    let clean_ident = |opt: Option<&str>, max_len: usize| -> Option<String> {
        opt.map(|s| {
            s.chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                .take(max_len)
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
    };
    let clean_fw = clean_ident(body.firmware_version.as_deref(), 32);
    let clean_board = clean_ident(body.board_id.as_deref(), 64);

    // Firmware <= 2.4.1 read the PMIC's battery ADC before it settled after deep sleep
    // and reported a phantom "0% / 0 mV". A real LiPo can never sit at 0 mV, so treat
    // any sub-2.5 V sample as "unknown" rather than raising a false low-battery alert.
    let battery_valid = body.battery_mv.map(|mv| mv >= 2500).unwrap_or(true);
    let (battery_pct, battery_mv) = if battery_valid {
        (body.battery_pct, body.battery_mv)
    } else {
        (None, None)
    };

    let updated = state
        .db
        .record_telemetry(
            &frame.id,
            battery_pct,
            battery_mv,
            body.rssi,
            body.cached_count,
            body.current_photo_id.as_deref(),
            clean_fw.as_deref(),
            clean_board.as_deref(),
        )
        .map_err(db_err)?;
    if let (Some(kind), Some(total), Some(used)) = (body.storage.as_deref(), body.storage_total_kb, body.storage_used_kb) {
        if matches!(kind, "sdcard" | "littlefs") && total > 0 {
            let _ = state.db.set_frame_storage(&frame.id, kind, total, used);
        }
    }
    if let Some(saved) = body.wifi_saved.as_ref() {
        let mut names: Vec<String> = Vec::new();
        for n in saved.iter().filter_map(|s| clean_ssid(s)) {
            if !names.contains(&n) && names.len() < crate::db::MAX_WIFI_NETWORKS {
                names.push(n);
            }
        }
        let connected = body.wifi_ssid.as_deref().and_then(clean_ssid);
        let _ = state.db.set_frame_board_wifi(&frame.id, connected.as_deref(), &names);
    }
    let wake_reason = body
        .wake_reason
        .as_deref()
        .filter(|r| matches!(*r, "timer" | "key" | "usb" | "boot" | "checkin"));
    let _ = state.db.record_power_details(
        &frame.id,
        body.usb_power,
        wake_reason,
        body.awake_ms,
        body.wifi_ms,
        body.refresh_ms,
        body.reset_reason.as_deref().filter(|r| {
            matches!(*r, "deepsleep" | "poweron" | "crash" | "brownout" | "watchdog" | "software" | "other")
        }),
    );
    state
        .metrics
        .record_device_telemetry(&frame.slug, battery_pct, body.rssi);

    if let Some(ref fr) = updated {
        note_frame_back(&state, fr);
        if battery_pct.is_some() {
            alert_on_unusual_battery(&state, fr);
        }
    }

    if let (Some(ref fr), Some(pct)) = (&updated, battery_pct) {
        let thresh = state.cfg.low_battery_threshold;
        if pct >= thresh + 10 && fr.low_battery_alerted_at.is_some() {
            let _ = state.db.set_low_battery_alerted(&fr.id, None);
            if state.diary_is_on() {
                let _ = state.db.diary_record(
                    "alert",
                    &format!("device:{}", fr.slug),
                    "low_battery",
                    "resolved",
                    None,
                    &format!("{} recharged to {pct}%", fr.name),
                );
            }
        } else if pct <= thresh && fr.low_battery_alerted_at.is_none() {
            if state.diary_is_on() {
                let _ = state.db.diary_record(
                    "alert",
                    &format!("device:{}", fr.slug),
                    "low_battery",
                    "triggered",
                    None,
                    &format!("{} dropped to {pct}%", fr.name),
                );
            }
            let _ = state
                .db
                .set_low_battery_alerted(&fr.id, Some(&crate::db::utc_now_iso()));
            let mut to = state.db.frame_approver_ids(&fr.id).unwrap_or_default();
            for a in state.db.admin_user_ids().unwrap_or_default() {
                if !to.contains(&a) {
                    to.push(a);
                }
            }
            let notice = crate::push::Notice {
                title: format!("{} is low on battery", fr.name),
                body: format!("{pct}% left. Plug it in when you get a chance."),
                url: format!("/?frame={}", urlencoding::encode(&fr.id)),
                tag: format!("battery-{}", fr.id),
            };
            let st = state.clone();
            tokio::spawn(async move { crate::push::notify_users(&st.db, &st.cfg, &to, &notice).await });

            let webhook = state.cfg.low_battery_webhook_url.clone();
            if !webhook.is_empty() {
                let payload = json!({
                    "event": "low_battery",
                    "frame_id": fr.id,
                    "frame_name": fr.name,
                    "slug": fr.slug,
                    "battery_pct": pct,
                    "battery_mv": fr.battery_mv,
                    "message": format!("{} battery is low ({pct}%). Time to charge!", fr.name),
                });
                tokio::spawn(async move {
                    if let Ok(cli) = reqwest::Client::builder()
                        .timeout(std::time::Duration::from_secs(6))
                        .build()
                    {
                        let _ = cli.post(webhook).json(&payload).send().await;
                    }
                });
            }
        }
    }

    Ok(Json(json!({
        "status": "ok",
        "last_seen_at": updated.and_then(|f| f.last_seen_at),
    })))
}

// ---------- Browser USB Flasher (Multi-Board ESP Web Tools) ----------

#[derive(Deserialize)]
pub struct BoardQuery {
    pub board: Option<String>,
}

pub async fn firmware_status(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<BoardQuery>,
) -> Result<Json<Value>, ApiError> {
    let _admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let spec = resolve_board_spec(q.board.as_deref());
    let dir = board_fw_dir(&state, spec);
    let mut present = Vec::new();
    let mut missing = Vec::new();
    for &(name, _) in spec.parts {
        if dir.join(name).is_file() {
            present.push(name);
        } else {
            missing.push(name);
        }
    }
    let fw_bytes = fs::metadata(dir.join("firmware.bin"))
        .map(|m| m.len())
        .unwrap_or(0);

    let boards: Vec<Value> = BOARD_SPECS
        .iter()
        .map(|b| {
            let bd = board_fw_dir(&state, b);
            let ok = b.parts.iter().all(|(n, _)| bd.join(n).is_file());
            json!({
                "key": b.key,
                "board_id": b.board_id,
                "name": b.name,
                "chip_family": b.chip_family,
                "available": ok,
            })
        })
        .collect();

    Ok(Json(json!({
        "available": missing.is_empty(),
        "version": FIRMWARE_VERSION,
        "board_key": spec.key,
        "board_id": spec.board_id,
        "board": spec.name,
        "chip_family": spec.chip_family,
        "present": present,
        "missing": missing,
        "firmware_bytes": fw_bytes,
        "boards": boards,
    })))
}

pub async fn firmware_manifest(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<BoardQuery>,
) -> Result<Json<Value>, ApiError> {
    let _admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    let spec = resolve_board_spec(q.board.as_deref());
    let dir = board_fw_dir(&state, spec);
    let missing: Vec<&str> = spec
        .parts
        .iter()
        .filter(|(name, _)| !dir.join(name).is_file())
        .map(|(name, _)| *name)
        .collect();
    if !missing.is_empty() {
        return Err(err(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("Compiled firmware binaries missing for {}: {}", spec.key, missing.join(", ")),
        ));
    }
    let parts: Vec<Value> = spec
        .parts
        .iter()
        .map(|(name, offset)| {
            json!({
                "path": format!("/api/firmware/files/{}/{name}", spec.key),
                "offset": offset,
            })
        })
        .collect();
    Ok(Json(json!({
        "name": format!("FrameHub — {}", spec.name),
        "version": FIRMWARE_VERSION,
        "new_install_prompt_erase": false,
        "builds": [{
            "chipFamily": spec.chip_family,
            "parts": parts,
        }],
    })))
}

fn serve_board_firmware_file(
    state: &AppState,
    board_key: Option<&str>,
    filename: &str,
) -> Result<Response, ApiError> {
    let spec = resolve_board_spec(board_key);
    if !spec.parts.iter().any(|(n, _)| *n == filename) {
        return Err(err(StatusCode::NOT_FOUND, "Firmware file not found"));
    }
    let dir = board_fw_dir(state, spec);
    let path = safe_join(&dir, filename)?;
    let bytes = fs::read(&path).map_err(|_| err(StatusCode::NOT_FOUND, "Firmware binary missing"))?;
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, bytes.len())
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .unwrap())
}

pub async fn firmware_file(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(filename): Path<String>,
) -> Result<Response, ApiError> {
    let _admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    serve_board_firmware_file(&state, None, &filename)
}

pub async fn firmware_board_file(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((board_key, filename)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let _admin = auth::require_admin(&headers, &state.cfg, &state.db).map_err(from_auth_err)?;
    serve_board_firmware_file(&state, Some(&board_key), &filename)
}

#[cfg(test)]
mod credit_tests {
    use super::site_credit;

    #[test]
    fn credit_needs_name_and_https_url() {
        std::env::set_var("CREDIT_NAME", "Sam Example");
        std::env::set_var("CREDIT_URL", "http://example.com");
        assert!(site_credit().is_null(), "plain http is refused");
        std::env::set_var("CREDIT_URL", "javascript:alert(1)");
        assert!(site_credit().is_null());
        std::env::set_var("CREDIT_URL", "https://example.com/about");
        assert_eq!(site_credit()["name"], "Sam Example");
        assert_eq!(site_credit()["url"], "https://example.com/about");
        std::env::set_var("CREDIT_NAME", "  ");
        assert!(site_credit().is_null(), "blank name hides the credit");
        std::env::remove_var("CREDIT_NAME");
        std::env::remove_var("CREDIT_URL");
    }
}

#[cfg(test)]
mod overlay_version_tests {
    use super::parse_semver;

    #[test]
    fn semver_parsing() {
        assert_eq!(parse_semver("2.4.6"), Some((2, 4, 6)));
        assert_eq!(parse_semver("v2.10"), Some((2, 10, 0)));
        assert!(parse_semver("2.4.5").unwrap() < (2, 4, 6));
        assert!(parse_semver("2.10.0").unwrap() > (2, 4, 6));
        assert_eq!(parse_semver("garbage"), None);
    }
}
