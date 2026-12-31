#![recursion_limit = "256"]

pub mod auth;
pub mod battery;
pub mod config;
pub mod crypto;
pub mod db;
pub mod displays;
pub mod imaging;
pub mod metrics;
pub mod ops;
pub mod push;
pub mod routes;
pub mod security;

use axum::extract::DefaultBodyLimit;
use axum::middleware;
use axum::routing::{delete, get, head, patch, post, put};
use axum::Router;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use crate::config::{AppConfig, MAX_UPLOAD_BYTES};
use crate::db::Database;
use crate::metrics::MetricsCollector;
use crate::security::RateLimiter;

pub struct AppState {
    pub cfg: AppConfig,
    pub db: Database,
    pub limiter: RateLimiter,
    pub metrics: MetricsCollector,
    pub diary_until_secs: AtomicI64,
    pub disable_rate_limit: bool,
}

impl AppState {
    pub fn new(cfg: AppConfig) -> Result<Arc<Self>, String> {
        let db = Database::open(&cfg)?;
        let until = db.diary_until_secs();
        Ok(Arc::new(Self {
            cfg,
            db,
            limiter: RateLimiter::new(),
            metrics: MetricsCollector::new(),
            diary_until_secs: AtomicI64::new(until),
            disable_rate_limit: false,
        }))
    }

    pub fn diary_is_on(&self) -> bool {
        let until = self.diary_until_secs.load(Ordering::Relaxed);
        if until <= 0 {
            return false;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        now < until
    }

    pub fn sync_diary_until(&self) {
        self.diary_until_secs
            .store(self.db.diary_until_secs(), Ordering::Relaxed);
    }
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        // Static UI, PWA & Health
        .route("/", get(routes::serve_index))
        .route("/privacy", get(routes::serve_privacy))
        .route("/static/{*path}", get(routes::serve_static))
        .route("/manifest.webmanifest", get(routes::serve_manifest))
        .route("/sw.js", get(routes::serve_sw))
        .route("/health", get(routes::health))
        .route("/api/health", get(routes::health))
        .route("/metrics", get(routes::serve_prometheus_metrics))
        .route("/api/displays", get(routes::api_displays))
        // Auth & Google SSO (invite-only)
        .route("/invite/{token}", get(routes::auth_invite_landing))
        .route("/api/auth/status", get(routes::auth_status))
        .route("/api/device/{slug}/note-overlay.bin", get(routes::device_note_overlay))
        .route("/api/auth/google/start", get(routes::auth_google_start))
        .route("/api/auth/google/callback", get(routes::auth_google_callback))
        .route("/api/auth/login", post(routes::auth_login))
        .route("/api/auth/logout", post(routes::auth_logout))
        .route("/api/me/tour", post(routes::api_update_my_tour))
        .route("/api/push/config", get(routes::api_push_config))
        .route("/api/push/subscribe", post(routes::api_push_subscribe))
        .route("/api/push/unsubscribe", post(routes::api_push_unsubscribe))
        .route("/api/push/test", post(routes::api_push_test))
        // Protected Media
        .route("/media/{*rel_path}", get(routes::serve_media))
        // Frames & Encrypted Wi-Fi
        .route("/api/frames", get(routes::api_list_frames).post(routes::api_create_frame))
        .route("/api/frames/adopt", post(routes::api_adopt_frame))
        .route(
            "/api/frames/{frame_id}",
            patch(routes::api_update_frame).delete(routes::api_delete_frame),
        )
        .route(
            "/api/frames/{frame_id}/members",
            get(routes::api_list_frame_members).post(routes::api_add_frame_member),
        )
        .route(
            "/api/frames/{frame_id}/members/{user_id}",
            patch(routes::api_update_frame_member).delete(routes::api_remove_frame_member),
        )
        .route(
            "/api/frames/{frame_id}/friend-senders",
            get(routes::api_list_friend_senders),
        )
        .route(
            "/api/frames/{frame_id}/friend-senders/{user_id}",
            put(routes::api_set_friend_sender_rule),
        )
        .route(
            "/api/frames/{frame_id}/friend-drop",
            post(routes::api_friend_drop_photo),
        )
        .route(
            "/api/frames/{frame_id}/wifi",
            get(routes::api_get_frame_wifi).put(routes::api_put_frame_wifi),
        )
        .route(
            "/api/wifi/presets",
            get(routes::api_list_wifi_presets).post(routes::api_create_wifi_preset),
        )
        .route("/api/wifi/presets/{preset_id}", delete(routes::api_delete_wifi_preset))
        .route("/api/wifi/presets/{preset_id}/secret", get(routes::api_wifi_preset_secret))
        // Admin Console & Usage Diary
        .route("/api/admin/overview", get(routes::api_admin_overview))
        .route("/api/admin/metrics", get(routes::api_admin_metrics))
        .route(
            "/api/usage",
            get(routes::api_usage_get)
                .put(routes::api_usage_put)
                .delete(routes::api_usage_delete),
        )
        .route("/api/usage/token", post(routes::api_usage_token))
        .route(
            "/api/usage/events",
            get(routes::api_usage_get_events).post(routes::api_usage_post_events),
        )
        .route(
            "/api/admin/invites",
            get(routes::api_admin_list_invites).post(routes::api_admin_create_invite),
        )
        .route("/api/admin/invites/{invite_id}", delete(routes::api_admin_delete_invite))
        .route(
            "/api/admin/circles",
            get(routes::api_admin_list_circles).post(routes::api_admin_create_circle),
        )
        .route(
            "/api/admin/circles/{circle_id}",
            patch(routes::api_admin_update_circle).delete(routes::api_admin_delete_circle),
        )
        .route("/api/admin/users/{user_id}/circles", put(routes::api_admin_set_user_circles))
        .route(
            "/api/admin/users",
            get(routes::api_admin_list_users).post(routes::api_admin_create_user),
        )
        .route("/api/admin/users/{user_id}", patch(routes::api_admin_update_user))
        .route("/api/admin/users/{user_id}/frames", put(routes::api_admin_set_user_frames))
        .route("/api/admin/frames/{frame_id}/adoptable", post(routes::api_admin_toggle_adoptable))
        .route("/api/admin/frames/{frame_id}/insights", get(routes::api_admin_frame_insights))
        .route("/api/admin/frames/{frame_id}/watch", put(routes::api_admin_watch_frame))
        .route("/api/client-errors", post(routes::api_client_error))
        // Segregated Friends, Board Notes & Threaded Comments
        .route("/api/circle", get(routes::api_circle_directory))
        .route("/api/me/social", put(routes::api_update_my_social))
        .route("/api/friends", get(routes::api_list_friends))
        .route("/api/friends/request", post(routes::api_request_friend))
        .route("/api/friends/{friendship_id}/respond", post(routes::api_respond_friend))
        .route("/api/friends/{friendship_id}", delete(routes::api_delete_friend))
        .route(
            "/api/frames/{frame_id}/notes",
            get(routes::api_list_frame_notes).post(routes::api_create_frame_note),
        )
        .route("/api/frames/{frame_id}/notes/{note_id}", delete(routes::api_delete_frame_note))
        .route("/api/notes/{note_id}/comments", post(routes::api_add_note_comment))
        // Photos Studio
        .route("/api/frames/{frame_id}/photos", get(routes::api_list_photos))
        .route("/api/photos/preview", post(routes::api_preview_photo))
        .route("/api/photos/upload", post(routes::api_upload_photo))
        .route("/api/frames/{frame_id}/photos/{photo_id}/pin", post(routes::api_pin_photo))
        .route(
            "/api/frames/{frame_id}/photos/{photo_id}/approve",
            post(routes::api_approve_photo),
        )
        .route(
            "/api/frames/{frame_id}/photos/{photo_id}/keep",
            post(routes::api_keep_photo),
        )
        .route(
            "/api/frames/{frame_id}/photos/{photo_id}",
            put(routes::api_edit_photo).delete(routes::api_delete_photo),
        )
        .route(
            "/api/frames/{frame_id}/photos/{photo_id}/render-opts",
            get(routes::api_get_photo_render_opts),
        )
        // ESP32 Device Sync API
        .route("/api/device/{slug}/manifest", get(routes::device_manifest))
        .route("/api/device/{slug}/photos/{file_name}", get(routes::device_photo_file))
        .route("/api/device/{slug}/firmware.bin", get(routes::device_firmware_ota))
        .route("/api/device/{slug}/telemetry", post(routes::device_telemetry))
        // Browser USB Flasher (multi-board)
        .route("/api/firmware/status", get(routes::firmware_status))
        .route("/api/firmware/manifest.json", get(routes::firmware_manifest))
        .route(
            "/api/firmware/files/{filename}",
            get(routes::firmware_file).route_layer(axum::middleware::from_fn(noop_layer)),
        )
        .route("/api/firmware/files/{filename}", head(routes::firmware_file))
        .route(
            "/api/firmware/files/{board_key}/{filename}",
            get(routes::firmware_board_file).route_layer(axum::middleware::from_fn(noop_layer)),
        )
        .route(
            "/api/firmware/files/{board_key}/{filename}",
            head(routes::firmware_board_file),
        )
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES + 256 * 1024))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            security::security_middleware,
        ))
        .with_state(state)
}

async fn noop_layer(
    req: axum::http::Request<axum::body::Body>,
    next: middleware::Next,
) -> axum::response::Response {
    next.run(req).await
}

/// Offline self-test suite runnable via `framehub --self-test` (used in Docker CI with `--network none`).
pub async fn run_self_tests() -> Result<(), String> {
    use axum::body::Body;
    use axum::http::{header, Method, Request, StatusCode};
    use http_body_util::BodyExt;
    use image::codecs::jpeg::JpegEncoder;
    use image::{ColorType, ImageEncoder, Rgb, RgbImage};
    use serde_json::{json, Value};
    use tower::ServiceExt;

    let tmp_root = std::env::temp_dir().join(format!("framehub_selftest_{}", uuid::Uuid::new_v4()));
    let _ = std::fs::create_dir_all(&tmp_root);

    let env_cfg = AppConfig::from_env();
    let mut cfg = AppConfig::for_test(tmp_root.clone(), env_cfg.static_dir, env_cfg.firmware_dir);
    cfg.admin_password_override = Some("SuperSecretAdmin!99".to_string());
    let state = AppState::new(cfg.clone())?;
    let app = build_router(state.clone());

    let send = |app: &Router, req: Request<Body>| {
        let app = app.clone();
        async move {
            let resp = app.oneshot(req).await.expect("oneshot failed");
            let status = resp.status();
            let hdrs = resp.headers().clone();
            let bytes = resp.into_body().collect().await.unwrap().to_bytes().to_vec();
            (status, hdrs, bytes)
        }
    };

    // 1. Health & Security Headers
    let (st, hdrs, body) = send(
        &app,
        Request::builder().uri("/api/health").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "health status");
    assert!(hdrs.contains_key("content-security-policy"), "CSP header missing");
    assert_eq!(hdrs.get("x-frame-options").unwrap(), "DENY");
    assert_eq!(hdrs.get("x-content-type-options").unwrap(), "nosniff");
    let hjson: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(hjson["engine"], "rust-axum");

    // 2. Unauthenticated blocked + CSRF cross-site blocked
    let (st, _, _) = send(&app, Request::builder().uri("/api/frames").body(Body::empty()).unwrap()).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri("/api/auth/login")
            .header(header::HOST, "frames.example.com")
            .header(header::ORIGIN, "https://evil.attacker.example")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"password":"SuperSecretAdmin!99"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "Cross-origin CSRF must be rejected");

    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri("/api/auth/login")
            .header("sec-fetch-site", "cross-site")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"password":"SuperSecretAdmin!99"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "Sec-Fetch-Site cross-site must be rejected");

    // 3a. The admin password only works from the home network.
    let login = |peer: Option<&str>, via_tunnel: bool| {
        let mut b = Request::builder()
            .method(Method::POST)
            .uri("/api/auth/login")
            .header(header::HOST, "frames.example.com")
            .header(header::ORIGIN, "https://frames.example.com")
            .header(header::CONTENT_TYPE, "application/json");
        if via_tunnel {
            b = b.header("cf-connecting-ip", "203.0.113.50");
        }
        if let Some(p) = peer {
            b = b.extension(axum::extract::ConnectInfo(p.parse::<std::net::SocketAddr>().unwrap()));
        }
        b.body(Body::from(r#"{"password":"SuperSecretAdmin!99"}"#)).unwrap()
    };
    assert_eq!(send(&app, login(Some("203.0.113.9:40000"), false)).await.0, StatusCode::FORBIDDEN, "public internet");
    assert_eq!(send(&app, login(Some("172.20.0.5:40000"), true)).await.0, StatusCode::FORBIDDEN, "through the Cloudflare tunnel");
    assert_eq!(send(&app, login(None, false)).await.0, StatusCode::FORBIDDEN, "unknown peer");
    let status_for = |peer: &str, via_tunnel: bool| {
        let mut b = Request::builder().uri("/api/auth/status");
        if via_tunnel {
            b = b.header("cf-connecting-ip", "203.0.113.50");
        }
        b.extension(axum::extract::ConnectInfo(peer.parse::<std::net::SocketAddr>().unwrap()))
            .body(Body::empty())
            .unwrap()
    };
    let (_, _, sb) = send(&app, status_for("172.20.0.5:40000", true)).await;
    assert_eq!(serde_json::from_slice::<Value>(&sb).unwrap()["password_enabled"], false, "public sign-in hides the password");
    let (_, _, sb) = send(&app, status_for("10.0.0.20:40000", false)).await;
    assert_eq!(serde_json::from_slice::<Value>(&sb).unwrap()["password_enabled"], true, "home network offers it");

    // 3b. Login with valid password from the home network -> HttpOnly session cookie
    let (st, hdrs, _) = send(&app, login(Some("10.0.0.20:40000"), false)).await;
    assert_eq!(st, StatusCode::OK);
    let admin_cookie = hdrs
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // 4. Path traversal defense on /static and /media
    let (st, _, _) = send(
        &app,
        Request::builder()
            .uri("/static/..%2F..%2Fetc%2Fpasswd")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(st == StatusCode::FORBIDDEN || st == StatusCode::NOT_FOUND);

    // 5. Disguised SVG/HTML upload & Decompression bomb rejected BEFORE decoding
    let svg_payload = b"<svg xmlns='http://www.w3.org/2000/svg' onload='alert(1)'></svg>";
    assert!(imaging::process_photo_bytes(svg_payload, &imaging::ProcessOptions::default()).is_err());

    // Craft minimal PNG header claiming 15000x15000 (225 MP decompression bomb)
    let mut bomb_png = Vec::new();
    bomb_png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    bomb_png.extend_from_slice(&13u32.to_be_bytes());
    bomb_png.extend_from_slice(b"IHDR");
    bomb_png.extend_from_slice(&15000u32.to_be_bytes());
    bomb_png.extend_from_slice(&15000u32.to_be_bytes());
    bomb_png.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
    let bomb_err = imaging::process_photo_bytes(&bomb_png, &imaging::ProcessOptions::default())
        .err()
        .unwrap_or_default();
    assert!(
        bomb_err.contains("safety limits") || bomb_err.contains("unreadable"),
        "Decompression bomb must be rejected: {bomb_err}"
    );

    // 6. Multi-display 1bpp mono + 4bpp Spectra 6 + placard rendering
    let mut sample = RgbImage::new(640, 400);
    for (x, y, px) in sample.enumerate_pixels_mut() {
        *px = Rgb([(x % 255) as u8, (y % 255) as u8, 120]);
    }
    let mut jpg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpg, 90)
        .encode(sample.as_raw(), 640, 400, ColorType::Rgb8.into())
        .unwrap();

    let s6 = imaging::process_photo_bytes(&jpg, &imaging::ProcessOptions::default())?;
    assert_eq!(s6.eink_bin.len(), 800 * 480 / 2);

    let mono_opts = imaging::ProcessOptions {
        display_profile: "mono_75".to_string(),
        note_text: "Hello from Rust - Devin".to_string(),
        ..Default::default()
    };
    let mono = imaging::process_photo_bytes(&jpg, &mono_opts)?;
    assert_eq!(mono.eink_bin.len(), 800 * 480 / 8);

    // 6b. Calibrated Spectra 6 dithering: flat fields of a panel ink must come out as
    // (almost entirely) that ink, and neutral options keep flat fields clean.
    let flat_codes = |rgb: [u8; 3]| -> Result<Vec<u8>, String> {
        let img = RgbImage::from_pixel(800, 480, Rgb(rgb));
        let mut buf = Vec::new();
        image::codecs::png::PngEncoder::new(&mut buf)
            .write_image(img.as_raw(), 800, 480, ColorType::Rgb8.into())
            .map_err(|e| e.to_string())?;
        let neutral = imaging::ProcessOptions { contrast: 1.0, saturation: 1.0, ..Default::default() };
        let out = imaging::process_photo_bytes(&buf, &neutral)?;
        Ok(out.eink_bin.iter().flat_map(|b| [b >> 4, b & 0x0F]).collect())
    };
    let share = |codes: &[u8], code: u8| codes.iter().filter(|&&c| c == code).count() as f64 / codes.len() as f64;
    let white = flat_codes([255, 255, 255])?;
    assert!(share(&white, 0x1) > 0.99, "white field should be white ink");
    let black = flat_codes([0, 0, 0])?;
    assert!(share(&black, 0x0) > 0.99, "black field should be black ink");
    let panel_green = flat_codes([44, 134, 62])?;
    assert!(share(&panel_green, 0x6) > 0.9, "palette-green field should be green ink");
    let panel_blue = flat_codes([34, 82, 178])?;
    assert!(share(&panel_blue, 0x5) > 0.9, "palette-blue field should be blue ink");

    // 7. AES-256-GCM Wi-Fi encryption round-trip + OTA manifest
    let enc = crypto::encrypt_secret("VanHotspotSecret!2026", &cfg)?;
    assert!(enc.starts_with("v1:"));
    assert!(!enc.contains("VanHotspotSecret"));
    assert_eq!(crypto::decrypt_secret(&enc, &cfg)?, "VanHotspotSecret!2026");

    // 8. RBAC + Privacy Circles + NSFW Tagging + SQLi resilience
    let circles = state.db.list_circles()?;
    let fam_id = circles.iter().find(|c| c.name == "Family").unwrap().id.clone();
    let fr_id = circles.iter().find(|c| c.name == "Friends").unwrap().id.clone();

    let parent = state.db.create_invited_user("parent@example.com", "Parent", "user")?;
    let buddy1 = state.db.create_invited_user("buddy1@example.com", "Buddy1", "user")?;
    let buddy2 = state.db.create_invited_user("buddy2@example.com", "Buddy2", "user")?;
    state.db.set_user_circles(&parent.id, &[fam_id])?;
    state.db.set_user_circles(&buddy1.id, &[fr_id.clone()])?;
    state.db.set_user_circles(&buddy2.id, &[fr_id])?;

    let frame = state
        .db
        .create_frame("Buddy1 Frame'; DROP TABLE frames;--", "", "landscape", 24, true, true, "spectra6_73", false)?;
    let code = frame.adoption_code.clone().unwrap();

    let buddy1_cookie = format!("{}={}", auth::SESSION_COOKIE, auth::create_session_cookie(&cfg, &buddy1.id));
    let buddy2_cookie = format!("{}={}", auth::SESSION_COOKIE, auth::create_session_cookie(&cfg, &buddy2.id));
    let parent_cookie = format!("{}={}", auth::SESSION_COOKIE, auth::create_session_cookie(&cfg, &parent.id));

    // Buddy1 adopts frame; code burns immediately
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri("/api/frames/adopt")
            .header(header::COOKIE, &buddy1_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"code": code}).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Parent CANNOT friend Buddy1 (separate circles) & CANNOT view notes
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri("/api/friends/request")
            .header(header::COOKIE, &parent_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"email":"buddy1@example.com"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK); // non-enumerating
    assert!(state.db.list_friendships_for_user(&buddy1.id)?.incoming.is_empty());

    let (st, _, _) = send(
        &app,
        Request::builder()
            .uri(format!("/api/frames/{}/notes", frame.id))
            .header(header::COOKIE, &parent_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Buddy2 & Buddy1 (same circle) become friends, post note + comment
    state.db.create_friend_request(&buddy2.id, "buddy1@example.com")?;
    let inc = state.db.list_friendships_for_user(&buddy1.id)?.incoming;
    assert_eq!(inc.len(), 1);
    state.db.respond_friend_request(&inc[0].friendship_id, &buddy1.id, "accept")?;

    // 8b. Circle directory: members see each other (names only, never emails),
    // one-tap requests, hide-me opt-out, no re-nagging after a decline.
    let club = state.db.create_circle("Book Club")?;
    let carol = state.db.create_invited_user("carol@example.com", "Carol", "user")?;
    let dave = state.db.create_invited_user("dave@example.com", "Dave", "user")?;
    let erin = state.db.create_invited_user("erin@example.com", "Erin", "user")?;
    for u in [&carol, &dave, &erin] {
        state.db.set_user_circles(&u.id, &[club.id.clone()])?;
    }
    let cookie_for = |uid: &str| format!("{}={}", auth::SESSION_COOKIE, auth::create_session_cookie(&cfg, uid));
    let (carol_c, dave_c, erin_c) = (cookie_for(&carol.id), cookie_for(&dave.id), cookie_for(&erin.id));
    let directory = |cookie: String| {
        let app = app.clone();
        async move {
            let (st, _, body) = send(
                &app,
                Request::builder().uri("/api/circle").header(header::COOKIE, cookie).body(Body::empty()).unwrap(),
            )
            .await;
            assert_eq!(st, StatusCode::OK);
            serde_json::from_slice::<Value>(&body).unwrap()
        }
    };
    let relation_of = |dir: &Value, uid: &str| -> Option<String> {
        dir["members"].as_array().unwrap().iter()
            .find(|m| m["user_id"] == uid)
            .map(|m| m["relation"].as_str().unwrap().to_string())
    };
    let request = |cookie: String, uid: String| {
        let app = app.clone();
        async move {
            let (st, _, body) = send(
                &app,
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/friends/request")
                    .header(header::COOKIE, cookie)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({ "user_id": uid }).to_string()))
                    .unwrap(),
            )
            .await;
            (st, serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null))
        }
    };

    let dir = directory(dave_c.clone()).await;
    assert_eq!(dir["circles"], json!(["Book Club"]));
    assert_eq!(dir["members"].as_array().unwrap().len(), 2);
    assert!(!dir.to_string().contains("@example.com"), "directory must not expose emails");
    assert_eq!(relation_of(&dir, &carol.id).as_deref(), Some("none"));

    // Erin hides herself: gone from Dave's list and not reachable by one-tap.
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::PUT)
            .uri("/api/me/social")
            .header(header::COOKIE, &erin_c)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"hidden_from_circle":true}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(relation_of(&directory(dave_c.clone()).await, &erin.id), None);
    assert_eq!(request(dave_c.clone(), erin.id.clone()).await.0, StatusCode::NOT_FOUND);
    assert_eq!(directory(erin_c.clone()).await["hidden"], json!(true));

    // Someone outside the circle can't one-tap Carol.
    assert_eq!(request(parent_cookie.clone(), carol.id.clone()).await.0, StatusCode::NOT_FOUND);

    // Dave -> Carol; Carol sees it as incoming.
    let (st, body) = request(dave_c.clone(), carol.id.clone()).await;
    assert_eq!((st, body["relation"].as_str()), (StatusCode::OK, Some("requested")));
    assert_eq!(relation_of(&directory(carol_c.clone()).await, &dave.id).as_deref(), Some("incoming"));

    // Carol declines; Dave tapping again doesn't re-send it.
    let pending = state.db.list_friendships_for_user(&carol.id)?.incoming;
    state.db.respond_friend_request(&pending[0].friendship_id, &carol.id, "decline")?;
    assert_eq!(relation_of(&directory(dave_c.clone()).await, &carol.id).as_deref(), Some("requested"));
    request(dave_c.clone(), carol.id.clone()).await;
    assert!(state.db.list_friendships_for_user(&carol.id)?.incoming.is_empty());

    // Carol changes her mind and asks Dave; Dave tapping Add accepts it.
    assert_eq!(request(carol_c.clone(), dave.id.clone()).await.1["relation"], "requested");
    assert_eq!(relation_of(&directory(dave_c.clone()).await, &carol.id).as_deref(), Some("incoming"));
    assert_eq!(request(dave_c.clone(), carol.id.clone()).await.1["relation"], "friends");
    assert_eq!(relation_of(&directory(carol_c.clone()).await, &dave.id).as_deref(), Some("friends"));

    let (st, _, nbody) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/frames/{}/notes", frame.id))
            .header(header::COOKIE, &buddy2_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"body":"Rust backend rocks!","show_on_screen":true}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let note_id = serde_json::from_slice::<Value>(&nbody).unwrap()["note"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Parent blocked from commenting on Buddy2's note
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/notes/{note_id}/comments"))
            .header(header::COOKIE, &parent_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"body":"Sneak"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Non-owner (Buddy2) blocked from NSFW toggle; Owner (Buddy1) blocked from Admin OTA channel;
    // Admin fleet-ops tags NSFW -> frame hidden from friend list
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::PATCH)
            .uri(format!("/api/frames/{}", frame.id))
            .header(header::COOKIE, &buddy2_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"is_nsfw":true}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::PATCH)
            .uri(format!("/api/frames/{}", frame.id))
            .header(header::COOKIE, &buddy1_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"firmware_channel":"canary"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::PATCH)
            .uri(format!("/api/frames/{}", frame.id))
            .header(header::COOKIE, &admin_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"is_nsfw":true}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let b2_acc = state.db.list_friendships_for_user(&buddy2.id)?.accepted;
    assert!(b2_acc[0].frames.as_ref().unwrap().is_empty());

    // 9. Brute-force rate limiter lockout on /api/frames/adopt (after 8 attempts -> 429!)
    let mut got_429 = false;
    for _ in 0..10 {
        let (st, _, _) = send(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/frames/adopt")
                .header("cf-connecting-ip", "203.0.113.42")
                .header(header::COOKIE, &buddy2_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"code":"AAA-BBB"}"#))
                .unwrap(),
        )
        .await;
        if st == StatusCode::TOO_MANY_REQUESTS {
            got_429 = true;
            break;
        }
    }
    assert!(got_429, "Adoption code brute-force limiter must trigger 429");

    // 10. Multi-board USB Flasher manifests (ESP32-S3 @ 0x0000 vs ESP32-S2 @ 0x1000) & per-board OTA routing
    let (st, _, s2_body) = send(
        &app,
        Request::builder()
            .uri("/api/firmware/manifest.json?board=inky_feather_s2")
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    if st == StatusCode::OK {
        let s2_json: Value = serde_json::from_slice(&s2_body).unwrap();
        assert_eq!(s2_json["builds"][0]["chipFamily"], "ESP32-S2");
        assert_eq!(s2_json["builds"][0]["parts"][0]["offset"], 0x1000);
        // Record inky-impression-73-feather-s2 telemetry and confirm device manifest advertises S2 OTA board
        let _ = state.db.record_telemetry(
            &frame.id,
            Some(90),
            None,
            None,
            None,
            None,
            Some("2.4.4"),
            Some("inky-impression-73-feather-s2"),
        );
        let (mst, _, mbody) = send(
            &app,
            Request::builder()
                .uri(format!("/api/device/{}/manifest", frame.slug))
                .header(header::AUTHORIZATION, format!("Bearer {}", frame.token))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(mst, StatusCode::OK);
        let mjson: Value = serde_json::from_slice(&mbody).unwrap();
        assert_eq!(mjson["firmware"]["board"], "inky-impression-73-feather-s2");
    }

    // 11. Invite-Only Links: admin generates Circle+Social+Frame invite -> landing sets signed cookie -> single-use burn -> revoke
    let circles2 = state.db.list_circles()?;
    let fam2 = circles2.iter().find(|c| c.name == "Family").unwrap().id.clone();
    let (st, _, inv_body) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri("/api/admin/invites")
            .header(header::COOKIE, &admin_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "label": "Parents Invite",
                    "circle_id": fam2,
                    "frame_id": frame.id,
                    "frame_role": "editor",
                    "social_enabled": false,
                    "max_uses": 1,
                    "expires_days": 7
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let inv_json: Value = serde_json::from_slice(&inv_body).unwrap();
    let inv_tok = inv_json["invite"]["token"].as_str().unwrap().to_string();
    let inv_id = inv_json["invite"]["id"].as_str().unwrap().to_string();

    // Valid invite link redirects to /?invite=1 with signed HttpOnly cookie
    let (st, hdrs, _) = send(
        &app,
        Request::builder()
            .uri(format!("/invite/{inv_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(hdrs.get(header::LOCATION).unwrap(), "/?invite=1");
    assert!(hdrs.get(header::SET_COOKIE).unwrap().to_str().unwrap().contains("framehub_invite="));

    // Consuming the single-use invite assigns Family circle + social_enabled=false + frame access, then burns it!
    let mom = state.db.upsert_google_user("mom@example.com", "Mom", "", "sub-mom", false)?;
    assert!(state.db.consume_invite_for_user(&inv_id, &mom.id, true)?);
    let mom_refreshed = state.db.list_users_with_memberships()?.into_iter().find(|u| u.id == mom.id).unwrap();
    assert!(!mom_refreshed.social_enabled);
    assert!(mom_refreshed.circles.iter().any(|c| c.name == "Family"));
    assert!(mom_refreshed.frames.iter().any(|f| f.frame_id == frame.id));
    // Second person CANNOT reuse the burned 1/1 invite link!
    assert!(state.db.get_valid_invite_by_token(&inv_tok)?.is_none());
    let (st, hdrs, _) = send(
        &app,
        Request::builder()
            .uri(format!("/invite/{inv_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(hdrs.get(header::LOCATION).unwrap(), "/?auth_error=invite_invalid");
    // ...but the person already signed in who re-opens their old link just lands in the app.
    let (st, mom_hdrs, _) = send(
        &app,
        Request::builder()
            .uri(format!("/invite/{inv_tok}"))
            .header(header::COOKIE, format!("{}={}", auth::SESSION_COOKIE, auth::create_session_cookie(&cfg, &mom.id)))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(mom_hdrs.get(header::LOCATION).unwrap(), "/");

    // 12. Red-Team Regression Checks: shared /invite/* rate-limit bucket, strict telemetry sanitization, tight CSP img-src
    let csp = hdrs
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(csp.contains("https://*.googleusercontent.com"));
    assert!(!csp.contains("img-src 'self' data: blob: https:;"));

    // Probing 10 DIFFERENT /invite/* guesses from the same IP must hit 429 on the shared bucket!
    let mut inv_429 = false;
    for i in 0..10 {
        let (st, _, _) = send(
            &app,
            Request::builder()
                .uri(format!("/invite/brute-guess-{i}"))
                .header("cf-connecting-ip", "198.51.100.77")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        if st == StatusCode::TOO_MANY_REQUESTS {
            inv_429 = true;
            break;
        }
    }
    assert!(inv_429, "Shared /invite/* rate-limit bucket must block token spraying");

    // Malicious HTML in device telemetry firmware_version is stripped strictly to [A-Za-z0-9._-]
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/device/{}/telemetry", frame.slug))
            .header(header::AUTHORIZATION, format!("Bearer {}", frame.token))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"firmware_version":"2.4<script>alert(1)</script>"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let sanitized_fw = state.db.get_frame(&frame.id)?.unwrap().firmware_version.unwrap_or_default();
    assert!(!sanitized_fw.contains('<') && !sanitized_fw.contains('>'));

    // 13. Photo Rotate (90/180/270), Matte Border Fit (contain + white/black border), and Editor Reposition PUT
    let mut tall = RgbImage::new(300, 600);
    for (_, _, px) in tall.enumerate_pixels_mut() {
        *px = Rgb([195, 42, 34]); // solid red portrait photo
    }
    let mut tall_jpg = Vec::new();
    JpegEncoder::new_with_quality(&mut tall_jpg, 90)
        .encode(tall.as_raw(), 300, 600, ColorType::Rgb8.into())
        .unwrap();

    // Auto matte puts a crisp white border on the sides when fitting a portrait photo into a landscape 800x480 frame
    let matte_opts = imaging::ProcessOptions {
        orientation: "landscape".to_string(),
        fit_mode: "auto".to_string(),
        matte_color: "white".to_string(),
        ..Default::default()
    };
    let matted = imaging::process_photo_bytes(&tall_jpg, &matte_opts)?;
    let matted_png = image::load_from_memory(&matted.preview_png).unwrap().to_rgb8();
    // Left border pixel (4, 240) must be warm white matte, center (400, 240) must be red photo!
    assert!(matted_png.get_pixel(4, 240)[0] > 220 && matted_png.get_pixel(4, 240)[2] > 200);
    assert!(matted_png.get_pixel(400, 240)[0] > 150 && matted_png.get_pixel(400, 240)[2] < 80);

    // Rotate 90 degrees turns the 300x600 portrait into a 600x300 landscape (fills 800x480 with red at x=4!)
    let rot_opts = imaging::ProcessOptions {
        orientation: "landscape".to_string(),
        rotate_deg: 90,
        fit_mode: "fill".to_string(),
        ..Default::default()
    };
    let rotated = imaging::process_photo_bytes(&tall_jpg, &rot_opts)?;
    let rotated_png = image::load_from_memory(&rotated.preview_png).unwrap().to_rgb8();
    assert!(rotated_png.get_pixel(4, 240)[0] > 150 && rotated_png.get_pixel(4, 240)[2] < 80);

    // Non-admin editor (Buddy1) can edit/rotate/matte an already-uploaded photo via PUT!
    let pid = uuid::Uuid::new_v4().to_string();
    let frame_dir = cfg.media_dir.join(&frame.slug);
    std::fs::create_dir_all(&frame_dir).unwrap();
    let orig_rel = format!("{}/{}_orig.jpg", frame.slug, pid);
    let prev_rel = format!("{}/{}_eink.png", frame.slug, pid);
    let bin_rel = format!("{}/{}.bin", frame.slug, pid);
    let gz_rel = format!("{}/{}.bin.gz", frame.slug, pid);
    std::fs::write(cfg.media_dir.join(&orig_rel), &matted.original_jpeg).unwrap();
    std::fs::write(cfg.media_dir.join(&prev_rel), &matted.preview_png).unwrap();
    std::fs::write(cfg.media_dir.join(&bin_rel), &matted.eink_bin).unwrap();
    std::fs::write(cfg.media_dir.join(&gz_rel), &matted.eink_gz).unwrap();
    state.db.insert_photo(&db::PhotoRow {
        id: pid.clone(),
        frame_id: frame.id.clone(),
        caption: "Before edit".to_string(),
        sha256: matted.sha256.clone(),
        orientation: "landscape".to_string(),
        width: 800,
        height: 480,
        original_rel: orig_rel,
        preview_rel: prev_rel,
        bin_rel,
        gz_rel,
        bytes_raw: matted.eink_bin.len() as i64,
        bytes_gz: matted.eink_gz.len() as i64,
        pinned: false,
        is_sensitive: false,
        approval_status: "approved".to_string(),
        sender_user_id: None,
        sender_name: String::new(),
        expires_at: None,
        created_at: db::utc_now_iso(),
    })?;

    // 13a. Pipeline upgrade: a legacy photo (no saved settings, render_version 0) is
    // re-rendered with safe "auto" fit, gets a new hash, and is then up to date.
    assert!(state.db.get_photo_render_opts(&pid)?.is_none());
    let (upgraded, upgrade_failed) = routes::rerender_stale_photos(&state);
    assert!(upgraded >= 1 && upgrade_failed == 0);
    // (This test photo was originally matted; "auto" fit picks the same mat, so the
    // upgraded render reproduces it exactly instead of cropping.)
    let after_upgrade = state.db.get_photo(&frame.id, &pid)?.unwrap();
    assert_eq!(after_upgrade.sha256, matted.sha256);
    let legacy_opts: imaging::ProcessOptions =
        serde_json::from_str(&state.db.get_photo_render_opts(&pid)?.unwrap()).map_err(|e| e.to_string())?;
    assert_eq!(legacy_opts.fit_mode, "auto");
    assert!(state.db.photos_needing_render(imaging::RENDER_VERSION)?.is_empty());

    // 13a-2. Changing the frame's screen type re-renders its photos at the new size, and
    // changing back gives exactly the old render.
    for (screen, size, bytes) in [("spectra6_709", (1600, 1200), 960_000), ("spectra6_73", (800, 480), 192_000)] {
        state.db.update_frame(&frame.id, None, None, None, None, None, None, None, None, None, Some(screen), None, None)?;
        state.db.mark_frame_photos_stale(&frame.id)?;
        assert_eq!(routes::rerender_stale_photos(&state).1, 0);
        let p = state.db.get_photo(&frame.id, &pid)?.unwrap();
        assert_eq!((p.width, p.height), size);
        assert_eq!(p.bytes_raw, bytes);
        assert_eq!(std::fs::metadata(cfg.media_dir.join(&p.bin_rel)).unwrap().len() as i64, bytes);
    }
    assert_eq!(state.db.get_photo(&frame.id, &pid)?.unwrap().sha256, matted.sha256);

    // 13b. A photo still on the untouched v2 defaults (contrast 1.0 / saturation 1.1)
    // moves to the current defaults on upgrade; a hand-tuned photo keeps its settings.
    let v2_defaults = imaging::ProcessOptions {
        contrast: imaging::V2_DEFAULT_CONTRAST,
        saturation: imaging::V2_DEFAULT_SATURATION,
        fit_mode: "contain".to_string(),
        ..Default::default()
    };
    state.db.set_photo_render(&pid, &serde_json::to_string(&v2_defaults).unwrap(), 2)?;
    let (n, _) = routes::rerender_stale_photos(&state);
    assert_eq!(n, 1);
    let migrated: imaging::ProcessOptions =
        serde_json::from_str(&state.db.get_photo_render_opts(&pid)?.unwrap()).map_err(|e| e.to_string())?;
    assert_eq!(migrated.saturation, imaging::DEFAULT_SATURATION);
    assert_eq!(migrated.contrast, imaging::DEFAULT_CONTRAST);
    assert_eq!(migrated.fit_mode, "contain");
    let tuned = imaging::ProcessOptions { saturation: 1.6, contrast: 1.0, ..Default::default() };
    state.db.set_photo_render(&pid, &serde_json::to_string(&tuned).unwrap(), 2)?;
    routes::rerender_stale_photos(&state);
    let kept: imaging::ProcessOptions =
        serde_json::from_str(&state.db.get_photo_render_opts(&pid)?.unwrap()).map_err(|e| e.to_string())?;
    assert_eq!(kept.saturation, 1.6);

    let (st, _, edit_body) = send(
        &app,
        Request::builder()
            .method(Method::PUT)
            .uri(format!("/api/frames/{}/photos/{}", frame.id, pid))
            .header(header::COOKIE, &buddy1_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "caption": "Rotated & framed!",
                    "orientation": "landscape",
                    "rotate_deg": 90,
                    "fit_mode": "contain",
                    "matte_color": "black"
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ej: Value = serde_json::from_slice(&edit_body).unwrap();
    assert_eq!(ej["photo"]["caption"], "Rotated & framed!");
    assert_ne!(ej["photo"]["sha256"], matted.sha256);
    // Edit settings are saved so later re-renders (notes, upgrades) keep the user's framing.
    let saved: imaging::ProcessOptions =
        serde_json::from_str(&state.db.get_photo_render_opts(&pid)?.unwrap()).map_err(|e| e.to_string())?;
    assert_eq!(saved.rotate_deg, 90);
    assert_eq!(saved.fit_mode, "contain");
    assert_eq!(saved.matte_color, "black");
    assert!(saved.note_text.is_empty());

    // 14. Observability Metrics Dashboard API + Prometheus /metrics fail-closed RBAC + telemetry history
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/device/{}/telemetry", frame.slug))
            .header(header::AUTHORIZATION, format!("Bearer {}", frame.token))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "battery_pct": 82,
                    "battery_mv": 4010,
                    "rssi": -58,
                    "cached_count": 1,
                    "firmware_version": "2.4.2",
                    "storage": "sdcard",
                    "storage_total_kb": 15259648,
                    "storage_used_kb": 32992,
                    "wifi_ssid": "Home Net",
                    "wifi_saved": ["Home Net", "Phone\u{7} Hotspot", "Home Net", "", "A-very-long-network-name-over-32-bytes"]
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Legacy firmware phantom battery sample (0% / 0 mV read before the PMIC ADC settled)
    // must be ignored: the last real reading stays and no low-battery alert is raised.
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/device/{}/telemetry", frame.slug))
            .header(header::AUTHORIZATION, format!("Bearer {}", frame.token))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "battery_pct": 0, "battery_mv": 0, "rssi": -60, "firmware_version": "2.4.1" })
                    .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let with_storage = state.db.get_frame(&frame.id).unwrap().unwrap();
    assert_eq!(with_storage.storage_kind.as_deref(), Some("sdcard"));
    assert_eq!(with_storage.storage_total_kb, Some(15259648));
    assert_eq!(with_storage.storage_used_kb, Some(32992));
    // Saved Wi-Fi names are kept (cleaned, de-duplicated, clipped to 32 bytes) and
    // survive a later check-in from older firmware that doesn't report them.
    assert_eq!(with_storage.wifi_ssid.as_deref(), Some("Home Net"));
    let saved: Vec<String> = serde_json::from_str(with_storage.board_wifi_ssids.as_deref().unwrap()).unwrap();
    assert_eq!(saved, vec!["Home Net", "Phone Hotspot", "A-very-long-network-name-over-32"]);
    assert!(with_storage.board_wifi_reported_at.is_some());
    let after_phantom = state.db.get_frame(&frame.id).unwrap().unwrap();
    assert_eq!(after_phantom.battery_pct, Some(82));
    assert_eq!(after_phantom.battery_mv, Some(4010));
    assert!(after_phantom.low_battery_alerted_at.is_none());

    // Unauthenticated & non-admin MUST be blocked from /api/admin/metrics and /metrics
    let (st, _, _) = send(&app, Request::builder().uri("/api/admin/metrics").body(Body::empty()).unwrap()).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _, _) = send(
        &app,
        Request::builder()
            .uri("/api/admin/metrics")
            .header(header::COOKIE, &buddy1_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _, _) = send(&app, Request::builder().uri("/metrics").body(Body::empty()).unwrap()).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Admin gets full observability JSON including latency, dither stats, 7d rollup & telemetry history!
    let (st, _, mb) = send(
        &app,
        Request::builder()
            .uri("/api/admin/metrics")
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let mj: Value = serde_json::from_slice(&mb).unwrap();
    assert!(mj["live"]["requests_total"].as_u64().unwrap_or(0) >= 10);
    assert!(mj["live"]["dither_jobs_total"].as_u64().unwrap_or(0) >= 1);
    assert_eq!(mj["db"]["daily_activity_7d"].as_array().unwrap().len(), 7);
    assert!(mj["db"]["telemetry_samples_total"].as_i64().unwrap_or(0) >= 1);

    // Admin gets valid Prometheus text exposition on /metrics
    let (st, hdrs, pb) = send(
        &app,
        Request::builder()
            .uri("/metrics")
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(hdrs
        .get(header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("text/plain"));
    let prom_txt = String::from_utf8_lossy(&pb);
    assert!(prom_txt.contains("framehub_http_requests_total"));
    assert!(prom_txt.contains("framehub_frame_battery_pct"));

    // 15. Usage Diary (Argus-style Admin-only field diary + scoped fhdy_ read token)
    // Non-admin & unauthenticated MUST be blocked from /api/usage and /api/usage/events
    let (st, _, _) = send(&app, Request::builder().uri("/api/usage").body(Body::empty()).unwrap()).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _, _) = send(
        &app,
        Request::builder()
            .uri("/api/usage")
            .header(header::COOKIE, &buddy1_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Off by default; Admin turns it on for 21 days
    let (st, _, ub) = send(
        &app,
        Request::builder()
            .uri("/api/usage")
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let uj: Value = serde_json::from_slice(&ub).unwrap();
    assert_eq!(uj["on"], false);

    let (st, _, ub2) = send(
        &app,
        Request::builder()
            .method(Method::PUT)
            .uri("/api/usage")
            .header(header::COOKIE, &admin_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "on": true, "days": 21 }).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let uj2: Value = serde_json::from_slice(&ub2).unwrap();
    assert_eq!(uj2["on"], true);

    // Trigger a mutating API call (auto-recorded as 'action') + post a browser 'note' & 'error'
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri("/api/admin/circles")
            .header(header::COOKIE, &admin_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "name": "DiaryTestCircle" }).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri("/api/usage/events")
            .header(header::COOKIE, &admin_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "events": [
                        { "kind": "note", "page": "gallery:travel-frame", "name": "390x844", "detail": "Button felt cramped on mobile" },
                        { "kind": "error", "page": "modal:upload", "detail": "Upload timed out" }
                    ]
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Generate scoped read-only Bearer token and read ONLY /api/usage/events (cannot read /api/admin/overview!)
    let (st, _, tb) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri("/api/usage/token")
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let tj: Value = serde_json::from_slice(&tb).unwrap();
    let diary_tok = tj["token"].as_str().unwrap().to_string();
    assert!(diary_tok.starts_with("fhdy_"));

    let (st, _, eb) = send(
        &app,
        Request::builder()
            .uri("/api/usage/events")
            .header(header::AUTHORIZATION, format!("Bearer {diary_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ej2: Value = serde_json::from_slice(&eb).unwrap();
    let evs = ej2["events"].as_array().unwrap();
    assert!(evs.iter().any(|e| e["kind"] == "note" && e["detail"] == "Button felt cramped on mobile"));
    assert!(evs.iter().any(|e| e["kind"] == "action"));

    // Read token MUST NOT grant access to admin endpoints
    let (st, _, _) = send(
        &app,
        Request::builder()
            .uri("/api/admin/overview")
            .header(header::AUTHORIZATION, format!("Bearer {diary_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Delete entries revokes read token & clears diary
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::DELETE)
            .uri("/api/usage")
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send(
        &app,
        Request::builder()
            .uri("/api/usage/events")
            .header(header::AUTHORIZATION, format!("Bearer {diary_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // 16. Legacy Python-schema frame_wifi_networks migration (missing preset_id) + unpaired slug auto-sync
    {
        let leg_dir = tmp_root.join("legacy_db_test");
        std::fs::create_dir_all(&leg_dir).unwrap();
        let leg_db = leg_dir.join("framehub.db");
        {
            let c = rusqlite::Connection::open(&leg_db).unwrap();
            c.execute_batch(
                "CREATE TABLE frame_wifi_networks (
                    id TEXT PRIMARY KEY,
                    frame_id TEXT NOT NULL,
                    priority INTEGER NOT NULL DEFAULT 0,
                    ssid TEXT NOT NULL,
                    password_enc TEXT NOT NULL DEFAULT '',
                    has_password INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL
                );",
            )
            .unwrap();
        }
        let leg_cfg = AppConfig::for_test(leg_dir, cfg.static_dir.clone(), cfg.firmware_dir.clone());
        let migrated = Database::open(&leg_cfg)?;
        let f0 = migrated.list_frames(None, true)?[0].clone();
        // Must succeed with zero SQL errors after auto-migration!
        assert!(migrated.list_frame_wifi(&f0.id, false)?.is_empty());
        // Renaming an unpaired frame auto-updates its slug cleanly
        let renamed = migrated
            .update_frame(&f0.id, Some("769 House! <3"), None, None, None, None, None, None, None, None, None, None, None)?
            .unwrap();
        assert_eq!(renamed.slug, "769-house-3");
    }

    // 17. Zero-Snooping Admin Isolation: real SSO Admin CANNOT view Buddy1's adopted photos/media or personal frame list
    let sso_admin = state
        .db
        .create_invited_user("ops-admin@example.com", "Ops Admin", "admin")?;
    let sso_admin_cookie = format!(
        "{}={}",
        auth::SESSION_COOKIE,
        auth::create_session_cookie(&cfg, &sso_admin.id)
    );
    let (st, _, list_b) = send(
        &app,
        Request::builder()
            .uri("/api/frames")
            .header(header::COOKIE, &sso_admin_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_personal_frames = serde_json::from_slice::<Value>(&list_b).unwrap()["frames"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        !admin_personal_frames.iter().any(|f| f["id"] == frame.id),
        "Buddy1's adopted frame must NOT appear in Admin's personal frame list"
    );

    let (st, _, _) = send(
        &app,
        Request::builder()
            .uri(format!("/api/frames/{}/photos", frame.id))
            .header(header::COOKIE, &sso_admin_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "Non-member Admin must get 403 on friend's photos");

    let (st, _, _) = send(
        &app,
        Request::builder()
            .uri(format!("/media/{}/{}_eink.png", frame.slug, pid))
            .header(header::COOKIE, &sso_admin_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "Non-member Admin must get 403 on friend's media");

    let (st, _, ov_b) = send(
        &app,
        Request::builder()
            .uri("/api/admin/overview")
            .header(header::COOKIE, &sso_admin_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ov_json: Value = serde_json::from_slice(&ov_b).unwrap();
    for f in ov_json["frames"].as_array().unwrap() {
        assert!(
            f["cover_preview_url"].is_null(),
            "Admin fleet overview must never expose photo cover thumbnails"
        );
    }

    // Non-member Admin cannot rename Buddy1's frame
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::PATCH)
            .uri(format!("/api/frames/{}", frame.id))
            .header(header::COOKIE, &sso_admin_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"name":"Hijacked"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 18. Owner Sovereignty: Buddy1 controls own NSFW, Guest Mode, Friend Photo Mode, and Circle co-members
    let (st, _, upd_b) = send(
        &app,
        Request::builder()
            .method(Method::PATCH)
            .uri(format!("/api/frames/{}", frame.id))
            .header(header::COOKIE, &buddy1_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"is_nsfw":false,"guest_mode":true,"friend_photo_mode":"approve"}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let upd_j: Value = serde_json::from_slice(&upd_b).unwrap();
    assert_eq!(upd_j["frame"]["is_nsfw"], false);
    assert_eq!(upd_j["frame"]["guest_mode"], true);
    assert_eq!(upd_j["frame"]["friend_photo_mode"], "approve");

    // Buddy1 can add Buddy2 (same Privacy Circle) as editor, but CANNOT add Parent (different circle)
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/frames/{}/members", frame.id))
            .header(header::COOKIE, &buddy1_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"user_id": parent.id, "role": "editor"}).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "Owner must not add outsider outside shared Circle");

    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/frames/{}/members", frame.id))
            .header(header::COOKIE, &buddy1_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"user_id": buddy2.id, "role": "editor"}).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Remove Buddy2 so Buddy2 returns to pure write-only friend status for Suite #20
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::DELETE)
            .uri(format!("/api/frames/{}/members/{}", frame.id, buddy2.id))
            .header(header::COOKIE, &buddy1_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 19. Per-Photo Sensitive Flag + Guest Mode filtering on ESP32 Device Manifest
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::PUT)
            .uri(format!("/api/frames/{}/photos/{}", frame.id, pid))
            .header(header::COOKIE, &buddy1_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "caption": "Private photo",
                    "orientation": "landscape",
                    "is_sensitive": true
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // With guest_mode=true, sensitive photo MUST be excluded from device manifest and download!
    let (st, _, mb) = send(
        &app,
        Request::builder()
            .uri(format!("/api/device/{}/manifest", frame.slug))
            .header(header::AUTHORIZATION, format!("Bearer {}", frame.token))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let mj: Value = serde_json::from_slice(&mb).unwrap();
    assert!(
        !mj["photos"].as_array().unwrap().iter().any(|p| p["id"] == pid),
        "Guest Mode must hide sensitive photo from ESP32 manifest"
    );
    let (st, _, _) = send(
        &app,
        Request::builder()
            .uri(format!("/api/device/{}/photos/{}.bin", frame.slug, pid))
            .header(header::AUTHORIZATION, format!("Bearer {}", frame.token))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND, "Guest Mode must block direct device download of sensitive photo");

    // Disable guest_mode -> sensitive photo returns to device manifest
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::PATCH)
            .uri(format!("/api/frames/{}", frame.id))
            .header(header::COOKIE, &buddy1_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"guest_mode":false}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, mb2) = send(
        &app,
        Request::builder()
            .uri(format!("/api/device/{}/manifest", frame.slug))
            .header(header::AUTHORIZATION, format!("Bearer {}", frame.token))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let mj2: Value = serde_json::from_slice(&mb2).unwrap();
    assert!(mj2["photos"].as_array().unwrap().iter().any(|p| p["id"] == pid));

    // 20. Write-Only Temporary Friend Photo Drops (approve queue -> owner approve -> keep permanently; auto mode)
    // Confirm Buddy2 still has ZERO read access to Buddy1's album
    let (st, _, _) = send(
        &app,
        Request::builder()
            .uri(format!("/api/frames/{}/photos", frame.id))
            .header(header::COOKIE, &buddy2_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "Friend must have zero read access to album");

    let build_drop_mp = |boundary: &str, img: &[u8], caption: &str, hours: &str| -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"caption\"\r\n\r\n{caption}\r\n"
            )
            .as_bytes(),
        );
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"duration_hours\"\r\n\r\n{hours}\r\n"
            )
            .as_bytes(),
        );
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"drop.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n"
            )
            .as_bytes(),
        );
        out.extend_from_slice(img);
        out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        out
    };

    // 20p. Phone notifications: the frame owner turns them on; a pending friend photo pings them.
    crate::push::test_sink_enable();
    let push_req = |method: Method, uri: &str, cookie: &str, body: String| {
        Request::builder()
            .method(method)
            .uri(uri)
            .header(header::COOKIE, cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap()
    };
    let (st, _, cb) = send(&app, push_req(Method::GET, "/api/push/config", &buddy1_cookie, String::new())).await;
    assert_eq!(st, StatusCode::OK);
    let pk = serde_json::from_slice::<Value>(&cb).unwrap()["public_key"].as_str().unwrap().to_string();
    assert_eq!(pk.len(), 87, "65-byte P-256 key, base64url");
    let (_, _, cb2) = send(&app, push_req(Method::GET, "/api/push/config", &buddy2_cookie, String::new())).await;
    assert_eq!(serde_json::from_slice::<Value>(&cb2).unwrap()["public_key"], pk.as_str(), "one key for the site");
    {
        use base64::Engine;
        use p256::elliptic_curve::sec1::ToSec1Point;
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let ua = crate::push::new_secret_key();
        let p256dh = b64.encode(ua.public_key().to_sec1_point(false).as_bytes());
        let auth = b64.encode([7u8; 16]);
        let sub = |ep: &str| json!({ "endpoint": ep, "keys": { "p256dh": p256dh, "auth": auth } }).to_string();
        // Only real push services are accepted (no making the server call arbitrary URLs).
        for bad in ["http://fcm.googleapis.com/x", "https://127.0.0.1/x", "https://attacker.example/fcm.googleapis.com"] {
            let (st, _, _) = send(&app, push_req(Method::POST, "/api/push/subscribe", &buddy1_cookie, sub(bad))).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}");
        }
        let (st, _, _) = send(
            &app,
            push_req(Method::POST, "/api/push/subscribe", &buddy1_cookie,
                json!({ "endpoint": "https://fcm.googleapis.com/fcm/send/t1", "keys": { "p256dh": "AAAA", "auth": auth } }).to_string()),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "bad keys rejected");
        let (st, _, _) = send(&app, push_req(Method::POST, "/api/push/subscribe", &buddy1_cookie, sub("https://fcm.googleapis.com/fcm/send/t1"))).await;
        assert_eq!(st, StatusCode::OK);
        let (_, _, cb) = send(&app, push_req(Method::GET, "/api/push/config", &buddy1_cookie, String::new())).await;
        assert_eq!(serde_json::from_slice::<Value>(&cb).unwrap()["devices"], 1);
        // Signed out: no subscribing.
        let (st, _, _) = send(&app, push_req(Method::POST, "/api/push/subscribe", "", sub("https://fcm.googleapis.com/fcm/send/t2"))).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        // Someone else can't remove buddy1's device.
        let (st, _, _) = send(&app, push_req(Method::POST, "/api/push/unsubscribe", &buddy2_cookie, sub("https://fcm.googleapis.com/fcm/send/t1"))).await;
        assert_eq!(st, StatusCode::OK);
        let (_, _, cb) = send(&app, push_req(Method::GET, "/api/push/config", &buddy1_cookie, String::new())).await;
        assert_eq!(serde_json::from_slice::<Value>(&cb).unwrap()["devices"], 1);
    }
    let _ = crate::push::test_sink_take();

    let bnd = "----FrameHubDropBoundary99";
    let drop_body = build_drop_mp(bnd, &jpg, "Surprise from Buddy2!", "24");
    let (st, _, db_resp) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/frames/{}/friend-drop", frame.id))
            .header(header::COOKIE, &buddy2_cookie)
            .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={bnd}"))
            .body(Body::from(drop_body))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let drop_j: Value = serde_json::from_slice(&db_resp).unwrap();
    assert_eq!(drop_j["drop"]["approval_status"], "pending");
    let drop_id = drop_j["drop"]["id"].as_str().unwrap().to_string();

    // The owner got exactly one notification that deep-links to the review screen; the sender none.
    let mut pushed = Vec::new();
    for _ in 0..50 {
        pushed = crate::push::test_sink_take();
        if !pushed.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(pushed.len(), 1, "{pushed:?}");
    let pj: Value = serde_json::from_str(&pushed[0].1).unwrap();
    assert!(pj["title"].as_str().unwrap().contains("sent you a photo"), "{pj}");
    assert_eq!(pj["url"], format!("/?frame={}&review=1", frame.id));
    assert_eq!(pj["tag"], format!("pending-{}", frame.id));

    // Pending drop MUST NOT appear in device manifest yet
    let (st, _, mb3) = send(
        &app,
        Request::builder()
            .uri(format!("/api/device/{}/manifest", frame.slug))
            .header(header::AUTHORIZATION, format!("Bearer {}", frame.token))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let mj3: Value = serde_json::from_slice(&mb3).unwrap();
    assert!(!mj3["photos"].as_array().unwrap().iter().any(|p| p["id"] == drop_id));

    // Buddy1 approves & pins it -> now appears & pinned on device manifest!
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/frames/{}/photos/{}/approve", frame.id, drop_id))
            .header(header::COOKIE, &buddy1_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"pin_next":true}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, mb4) = send(
        &app,
        Request::builder()
            .uri(format!("/api/device/{}/manifest", frame.slug))
            .header(header::AUTHORIZATION, format!("Bearer {}", frame.token))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let mj4: Value = serde_json::from_slice(&mb4).unwrap();
    assert!(mj4["photos"].as_array().unwrap().iter().any(|p| p["id"] == drop_id));
    assert_eq!(mj4["frame"]["pinned_photo_id"], drop_id);

    // Buddy1 clicks Keep -> expires_at becomes null
    let (st, _, keep_b) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/frames/{}/photos/{}/keep", frame.id, drop_id))
            .header(header::COOKIE, &buddy1_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let keep_j: Value = serde_json::from_slice(&keep_b).unwrap();
    assert!(keep_j["photo"]["expires_at"].is_null());

    // Parent (different Circle) MUST be blocked from dropping onto Buddy1's frame
    let drop_parent = build_drop_mp(bnd, &jpg, "Nope", "24");
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/frames/{}/friend-drop", frame.id))
            .header(header::COOKIE, &parent_cookie)
            .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={bnd}"))
            .body(Body::from(drop_parent))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Auto mode -> next friend drop is immediately approved & pinned
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::PATCH)
            .uri(format!("/api/frames/{}", frame.id))
            .header(header::COOKIE, &buddy1_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"friend_photo_mode":"auto"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let drop_auto = build_drop_mp(bnd, &jpg, "Instant drop!", "72");
    let (st, _, auto_b) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/frames/{}/friend-drop", frame.id))
            .header(header::COOKIE, &buddy2_cookie)
            .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={bnd}"))
            .body(Body::from(drop_auto))
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let auto_j: Value = serde_json::from_slice(&auto_b).unwrap();
    assert_eq!(auto_j["drop"]["approval_status"], "approved");

    // 20b. Per-friend rules: back to "ask me first", then always-allow and block one friend.
    let patch_mode = |mode: &str| {
        Request::builder()
            .method(Method::PATCH)
            .uri(format!("/api/frames/{}", frame.id))
            .header(header::COOKIE, &buddy1_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "friend_photo_mode": mode }).to_string()))
            .unwrap()
    };
    assert_eq!(send(&app, patch_mode("approve")).await.0, StatusCode::OK);
    let list_req = |cookie: &str| {
        Request::builder()
            .uri(format!("/api/frames/{}/friend-senders", frame.id))
            .header(header::COOKIE, cookie)
            .body(Body::empty())
            .unwrap()
    };
    let (st, _, sb) = send(&app, list_req(&buddy1_cookie)).await;
    assert_eq!(st, StatusCode::OK);
    let sj: Value = serde_json::from_slice(&sb).unwrap();
    let b2 = sj["senders"].as_array().unwrap().iter().find(|x| x["user_id"] == buddy2.id.as_str()).cloned().unwrap();
    assert_eq!(b2["rule"], "ask");
    assert!(b2.get("email").is_none(), "sender list never exposes emails");
    assert_eq!(send(&app, list_req(&buddy2_cookie)).await.0, StatusCode::FORBIDDEN, "only owners see the list");

    let set_rule = |uid: &str, rule: &str| {
        Request::builder()
            .method(Method::PUT)
            .uri(format!("/api/frames/{}/friend-senders/{}", frame.id, uid))
            .header(header::COOKIE, &buddy1_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "rule": rule }).to_string()))
            .unwrap()
    };
    assert_eq!(send(&app, set_rule(&parent.id, "auto")).await.0, StatusCode::NOT_FOUND, "not a friend");
    assert_eq!(send(&app, set_rule(&buddy2.id, "maybe")).await.0, StatusCode::BAD_REQUEST);
    let drop_req = |cap: &str| {
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/frames/{}/friend-drop", frame.id))
            .header(header::COOKIE, &buddy2_cookie)
            .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={bnd}"))
            .body(Body::from(build_drop_mp(bnd, &jpg, cap, "24")))
            .unwrap()
    };
    let (st, _, db_) = send(&app, drop_req("asks first")).await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(serde_json::from_slice::<Value>(&db_).unwrap()["drop"]["approval_status"], "pending");

    assert_eq!(send(&app, set_rule(&buddy2.id, "auto")).await.0, StatusCode::OK);
    let (st, _, db_) = send(&app, drop_req("trusted")).await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(serde_json::from_slice::<Value>(&db_).unwrap()["drop"]["approval_status"], "approved");

    assert_eq!(send(&app, set_rule(&buddy2.id, "block")).await.0, StatusCode::OK);
    assert_eq!(send(&app, drop_req("blocked")).await.0, StatusCode::FORBIDDEN);
    let b2_view = state.db.list_friendships_for_user(&buddy2.id)?;
    for fr in b2_view.accepted.iter().flat_map(|f| f.frames.clone().unwrap_or_default()) {
        if fr.id == frame.id {
            assert_eq!(fr.friend_photo_mode, "off", "blocked friend sees photos as off");
        }
    }
    assert_eq!(send(&app, set_rule(&buddy2.id, "ask")).await.0, StatusCode::OK);
    let (_, _, sb) = send(&app, list_req(&buddy1_cookie)).await;
    let sj: Value = serde_json::from_slice(&sb).unwrap();
    assert!(sj["senders"].as_array().unwrap().iter().any(|x| x["user_id"] == buddy2.id.as_str() && x["rule"] == "ask"));

    // 20c. Firmware 2.4.6+ draws the on-screen note itself, over whatever photo is showing:
    // no photo is re-rendered or pinned, and the manifest carries a transparent overlay.
    let tele = |fw: &str| {
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/device/{}/telemetry", frame.slug))
            .header(header::AUTHORIZATION, format!("Bearer {}", frame.token))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "firmware_version": fw }).to_string()))
            .unwrap()
    };
    assert_eq!(send(&app, tele("2.4.6")).await.0, StatusCode::OK);
    let set_board = |board: &str| {
        Request::builder()
            .method(Method::PATCH)
            .uri(format!("/api/frames/{}", frame.id))
            .header(header::COOKIE, &sso_admin_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "board_id": board }).to_string()))
            .unwrap()
    };
    // (Earlier steps may or may not have recorded a board, depending on which firmware builds exist.)
    let board_before = state.db.get_frame(&frame.id)?.unwrap().board_id;
    assert_eq!(send(&app, set_board("photopainter_73")).await.0, StatusCode::OK);
    let shas_before: Vec<(String, String)> = state.db.list_photos(&frame.id)?.into_iter().map(|p| (p.id, p.sha256)).collect();
    let pinned_before = state.db.get_frame(&frame.id)?.unwrap().pinned_photo_id;
    let post_note = |text: &str| {
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/frames/{}/notes", frame.id))
            .header(header::COOKIE, &buddy1_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "body": text, "show_on_screen": true }).to_string()))
            .unwrap()
    };
    let manifest = || {
        Request::builder()
            .uri(format!("/api/device/{}/manifest", frame.slug))
            .header(header::AUTHORIZATION, format!("Bearer {}", frame.token))
            .body(Body::empty())
            .unwrap()
    };
    let (st, _, nb) = send(&app, post_note("Safe travels")).await;
    assert_eq!(st, StatusCode::CREATED);
    let first_note: Value = serde_json::from_slice(&nb).unwrap();
    assert!(first_note["note"]["photo_id"].is_null(), "overlay notes aren't tied to a photo");
    let (st, _, mb) = send(&app, manifest()).await;
    assert_eq!(st, StatusCode::OK);
    let mj: Value = serde_json::from_slice(&mb).unwrap();
    let ov_sha = mj["note_overlay"]["sha256"].as_str().unwrap().to_string();
    assert!(mj["note_overlay"]["url"].as_str().unwrap().ends_with("/note-overlay.bin"));
    let (st, _, ob) = send(
        &app,
        Request::builder()
            .uri(format!("/api/device/{}/note-overlay.bin", frame.slug))
            .header(header::AUTHORIZATION, format!("Bearer {}", frame.token))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ob.len(), 192_000, "full 800x480 4-bit overlay");
    let see_through = ob.iter().filter(|&&b| b == 0xFF).count();
    assert!(see_through > 150_000 && see_through < 192_000, "mostly transparent with a caption bar: {see_through}");
    let shas_after: Vec<(String, String)> = state.db.list_photos(&frame.id)?.into_iter().map(|p| (p.id, p.sha256)).collect();
    assert_eq!(shas_before, shas_after, "no photo was re-rendered");
    assert_eq!(state.db.get_frame(&frame.id)?.unwrap().pinned_photo_id, pinned_before, "nothing got pinned");

    // "Show next" on the same photo twice must still reach the frame: the pin token changes.
    // Pick a photo the frame actually receives (list order can differ between machines).
    let (_, _, mb) = send(&app, manifest()).await;
    let pin_pid = serde_json::from_slice::<Value>(&mb).unwrap()["photos"][0]["id"]
        .as_str()
        .expect("manifest has a photo")
        .to_string();
    let pin_once = || {
        state
            .db
            .update_frame(&frame.id, None, None, None, None, None, Some(Some(pin_pid.as_str())), None, None, None, None, None, None)
            .unwrap();
    };
    pin_once();
    let (_, _, mb) = send(&app, manifest()).await;
    let tok1 = serde_json::from_slice::<Value>(&mb).unwrap()["frame"]["pin_token"].as_str().unwrap().to_string();
    assert!(tok1.starts_with(&format!("{pin_pid}@")), "{tok1}");
    std::thread::sleep(std::time::Duration::from_millis(5));
    pin_once();
    let (_, _, mb) = send(&app, manifest()).await;
    let tok2 = serde_json::from_slice::<Value>(&mb).unwrap()["frame"]["pin_token"].as_str().unwrap().to_string();
    assert_ne!(tok1, tok2, "re-pinning the same photo makes a new token");

    // A newer note replaces it (only one note on screen), deleting it clears the overlay.
    let (_, _, nb2) = send(&app, post_note("Home soon")).await;
    let second_id = serde_json::from_slice::<Value>(&nb2).unwrap()["note"]["id"].as_str().unwrap().to_string();
    let on_screen: Vec<_> = state.db.list_frame_notes(&frame.id)?.into_iter().filter(|n| n.show_on_screen).collect();
    assert_eq!(on_screen.len(), 1);
    assert_eq!(on_screen[0].id, second_id);
    let (_, _, mb) = send(&app, manifest()).await;
    let mj: Value = serde_json::from_slice(&mb).unwrap();
    assert_ne!(mj["note_overlay"]["sha256"].as_str().unwrap(), ov_sha, "new text, new overlay");
    let (st, _, _) = send(
        &app,
        Request::builder()
            .method(Method::DELETE)
            .uri(format!("/api/frames/{}/notes/{}", frame.id, second_id))
            .header(header::COOKIE, &buddy1_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, _, mb) = send(&app, manifest()).await;
    assert!(serde_json::from_slice::<Value>(&mb).unwrap()["note_overlay"].is_null());
    // Feather S2 boards have no room for an overlay file: they keep the baked-in note.
    assert_eq!(send(&app, set_board("inky_feather_s2")).await.0, StatusCode::OK);
    let (_, _, nb3) = send(&app, post_note("Baked for the S2")).await;
    assert!(!serde_json::from_slice::<Value>(&nb3).unwrap()["note"]["photo_id"].is_null(), "S2 note is baked into a photo");
    let (_, _, mb) = send(&app, manifest()).await;
    assert!(serde_json::from_slice::<Value>(&mb).unwrap()["note_overlay"].is_null(), "no overlay for S2");
    assert_eq!(send(&app, tele("2.4.5")).await.0, StatusCode::OK);
    if let Some(b) = board_before.as_deref() {
        state.db.set_frame_board_id(&frame.id, b)?;
    }

    // 21. Welcome Friend Request on Pre-Invite & Invite Link + Clean Ownership Handoff on Adoption
    {
        let fr_circle = state
            .db
            .list_circles()?
            .into_iter()
            .find(|c| c.name == "Friends")
            .unwrap()
            .id;

        // A) Pre-inviting a user via POST /api/admin/users with a Circle seeds an incoming friend request from sso_admin
        let (st, _, pre_b) = send(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/users")
                .header(header::COOKIE, &sso_admin_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "newfriend@example.com",
                        "name": "New Friend",
                        "role": "user",
                        "circle_ids": [fr_circle]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let nf_id = serde_json::from_slice::<Value>(&pre_b).unwrap()["user"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let nf_cookie = format!(
            "{}={}",
            auth::SESSION_COOKIE,
            auth::create_session_cookie(&cfg, &nf_id)
        );
        let (st, _, fr_b) = send(
            &app,
            Request::builder()
                .uri("/api/friends")
                .header(header::COOKIE, &nf_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let fr_j: Value = serde_json::from_slice(&fr_b).unwrap();
        let inc = fr_j["incoming"].as_array().unwrap();
        assert_eq!(inc.len(), 1, "Pre-invited user should immediately see a friend request from inviter");
        assert_eq!(inc[0]["email"], "ops-admin@example.com");

        // B) Invite Link with social_enabled=true created by sso_admin also seeds a welcome friend request
        let (st, _, il_b) = send(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/invites")
                .header(header::COOKIE, &sso_admin_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "label": "Friend Link",
                        "circle_id": fr_circle,
                        "social_enabled": true,
                        "max_uses": 2
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let link_id = serde_json::from_slice::<Value>(&il_b).unwrap()["invite"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let link_user = state
            .db
            .upsert_google_user("linkfriend@example.com", "Link Friend", "", "sub-linkfr", false)?;
        assert!(state.db.consume_invite_for_user(&link_id, &link_user.id, true)?);
        let link_inc = state.db.list_friendships_for_user(&link_user.id)?.incoming;
        assert_eq!(link_inc.len(), 1, "Invite-link user should get a welcome friend request from inviter");
        assert_eq!(link_inc[0].email, "ops-admin@example.com");

        // C) Clean Ownership Handoff: sso_admin creates a personal frame, later clicks Make Adoptable,
        // and New Friend claims it -> sso_admin immediately loses access (403) & frame vanishes from Home!
        let (st, _, hf_b) = send(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/frames")
                .header(header::COOKIE, &sso_admin_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"name": "Gift Frame", "adoptable": false}).to_string()))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let gift_id = serde_json::from_slice::<Value>(&hf_b).unwrap()["frame"]["id"]
            .as_str()
            .unwrap()
            .to_string();

        // Confirm sso_admin initially owns Gift Frame
        let (st, _, _) = send(
            &app,
            Request::builder()
                .uri(format!("/api/frames/{gift_id}/photos"))
                .header(header::COOKIE, &sso_admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Toggle Make Adoptable -> get claim code -> New Friend adopts it
        let (st, _, ad_b) = send(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/frames/{gift_id}/adoptable"))
                .header(header::COOKIE, &sso_admin_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"adoptable":true,"regenerate":true}"#))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let gift_code = serde_json::from_slice::<Value>(&ad_b).unwrap()["frame"]["adoption_code"]
            .as_str()
            .unwrap()
            .to_string();

        let (st, _, _) = send(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/frames/adopt")
                .header(header::COOKIE, &nf_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"code": gift_code}).to_string()))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // sso_admin must now get 403 on Gift Frame's photos!
        let (st, _, _) = send(
            &app,
            Request::builder()
                .uri(format!("/api/frames/{gift_id}/photos"))
                .header(header::COOKIE, &sso_admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN, "Previous owner must lose access immediately on adoption handoff");

        // 22. Guided Onboarding Tour state persisted per-user via /api/auth/status & POST /api/me/tour
        let (st, _, s1) = send(
            &app,
            Request::builder()
                .uri("/api/auth/status")
                .header(header::COOKIE, &nf_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            serde_json::from_slice::<Value>(&s1).unwrap()["user"]["tour_completed"],
            false
        );

        let (st, _, _) = send(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/me/tour")
                .header(header::COOKIE, &nf_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"completed":true}"#))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, s2) = send(
            &app,
            Request::builder()
                .uri("/api/auth/status")
                .header(header::COOKIE, &nf_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            serde_json::from_slice::<Value>(&s2).unwrap()["user"]["tour_completed"],
            true
        );

        // 23. Context-aware NSFW vs Sensitive label + Per-Member can_view_sensitive (OFF by default!)
        // Buddy2 is in Friends-only -> "NSFW"; Parent is in Family -> family-friendly "Hidden"
        let (st, _, b2s) = send(
            &app,
            Request::builder()
                .uri("/api/auth/status")
                .header(header::COOKIE, &buddy2_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(serde_json::from_slice::<Value>(&b2s).unwrap()["user"]["sensitive_label"], "NSFW");

        let (st, _, ps) = send(
            &app,
            Request::builder()
                .uri("/api/auth/status")
                .header(header::COOKIE, &parent_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(serde_json::from_slice::<Value>(&ps).unwrap()["user"]["sensitive_label"], "Hidden");

        // Buddy1 shares frame with Buddy2 as Viewer (can_view_sensitive defaults to false!)
        let (st, _, _) = send(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/frames/{}/members", frame.id))
                .header(header::COOKIE, &buddy1_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"user_id": buddy2.id, "role": "viewer"}).to_string(),
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Buddy2 MUST NOT see the sensitive photo `pid` in /photos AND gets 403 on /media/*!
        let (st, _, b2p) = send(
            &app,
            Request::builder()
                .uri(format!("/api/frames/{}/photos", frame.id))
                .header(header::COOKIE, &buddy2_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let b2_photos = serde_json::from_slice::<Value>(&b2p).unwrap()["photos"]
            .as_array()
            .unwrap()
            .clone();
        assert!(
            !b2_photos.iter().any(|p| p["id"] == pid),
            "NSFW/sensitive photo must be hidden from shared viewer by default"
        );
        let (st, _, _) = send(
            &app,
            Request::builder()
                .uri(format!("/media/{}/{}_eink.png", frame.slug, pid))
                .header(header::COOKIE, &buddy2_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN, "Direct /media access to NSFW photo must return 403");
        // Odd spellings of the same path must not slip past the sensitive check.
        for variant in [
            format!("/media/{}/{}_eink.png/", frame.slug, pid),
            format!("/media/{}//{}_eink.png", frame.slug, pid),
            format!("/media/{}/./{}_eink.png", frame.slug, pid),
        ] {
            let (st, _, _) = send(
                &app,
                Request::builder()
                    .uri(&variant)
                    .header(header::COOKIE, &buddy2_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
            assert_ne!(st, StatusCode::OK, "{variant} must not serve a sensitive photo");
        }

        // Buddy1 explicitly enables can_view_sensitive=true for Buddy2 -> now Buddy2 CAN view it!
        let (st, _, _) = send(
            &app,
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/frames/{}/members/{}", frame.id, buddy2.id))
                .header(header::COOKIE, &buddy1_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"can_view_sensitive":true}"#))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, _, b2p2) = send(
            &app,
            Request::builder()
                .uri(format!("/api/frames/{}/photos", frame.id))
                .header(header::COOKIE, &buddy2_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(
            serde_json::from_slice::<Value>(&b2p2).unwrap()["photos"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["id"] == pid),
            "Explicitly permitted friend should now see the NSFW photo"
        );
        let (st, _, _) = send(
            &app,
            Request::builder()
                .uri(format!("/media/{}/{}_eink.png", frame.slug, pid))
                .header(header::COOKIE, &buddy2_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // 24. Board-aware flash cache budget (16MB PhotoPainter vs 4MB Feather S2) & /api/displays boards registry
        let (st, _, disp_b) = send(&app, Request::builder().uri("/api/displays").body(Body::empty()).unwrap()).await;
        assert_eq!(st, StatusCode::OK);
        let disp_j: Value = serde_json::from_slice(&disp_b).unwrap();
        let boards = disp_j["boards"].as_array().unwrap();
        assert!(boards.iter().any(|b| b["key"] == "inky_feather_s2" && b["flash_budget_bytes"] == 850_000));
        assert!(boards.iter().any(|b| b["key"] == "photopainter_73" && b["flash_budget_bytes"] == 11_500_000));

        let (st, _, s2_fb) = send(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/frames")
                .header(header::COOKIE, &sso_admin_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Inky Feather Test",
                        "board_id": "inky_feather_s2",
                        "adoptable": false
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let s2_fj: Value = serde_json::from_slice(&s2_fb).unwrap();
        assert_eq!(s2_fj["frame"]["board_id"], "inky-impression-73-feather-s2");
        assert_eq!(s2_fj["frame"]["flash_budget_bytes"], 850_000);
        let s2_fid = s2_fj["frame"]["id"].as_str().unwrap();

        let (st, _, s3_fb) = send(
            &app,
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/frames/{s2_fid}"))
                .header(header::COOKIE, &sso_admin_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"board_id":"photopainter_73"}"#))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            serde_json::from_slice::<Value>(&s3_fb).unwrap()["frame"]["flash_budget_bytes"],
            11_500_000
        );
    }

    // 25. Circles stay apart on notes: a friend from one of the owner's circles never sees
    // notes or comments written by a friend from another circle (list, Home preview, replies).
    {
        let kin = state.db.create_circle("Kin")?;
        let pals = state.db.create_circle("Pals")?;
        let host = state.db.create_invited_user("host25@example.com", "Host", "user")?;
        let kid = state.db.create_invited_user("kid25@example.com", "Kid", "user")?;
        let pal = state.db.create_invited_user("pal25@example.com", "Pal", "user")?;
        state.db.set_user_circles(&host.id, &[kin.id.clone(), pals.id.clone()])?;
        state.db.set_user_circles(&kid.id, &[kin.id.clone()])?;
        state.db.set_user_circles(&pal.id, &[pals.id.clone()])?;
        for (who, email) in [(&kid.id, "host25@example.com"), (&pal.id, "host25@example.com")] {
            state.db.create_friend_request(who, email)?;
        }
        for inc in state.db.list_friendships_for_user(&host.id)?.incoming {
            state.db.respond_friend_request(&inc.friendship_id, &host.id, "accept")?;
        }
        let hf = state.db.create_frame("Host Wall", "", "landscape", 24, true, false, "spectra6_73", false)?;
        state.db.grant_frame_owner(&hf.id, &host.id, "test")?;

        let ck = |uid: &str| format!("{}={}", auth::SESSION_COOKIE, auth::create_session_cookie(&cfg, uid));
        let (host_c, kid_c, pal_c) = (ck(&host.id), ck(&kid.id), ck(&pal.id));
        let post = |uri: String, cookie: String, body: Value| {
            let app = app.clone();
            async move {
                send(
                    &app,
                    Request::builder()
                        .method(Method::POST)
                        .uri(uri)
                        .header(header::COOKIE, cookie)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
            }
        };
        let get_json = |uri: String, cookie: String| {
            let app = app.clone();
            async move {
                let (st, _, b) = send(&app, Request::builder().uri(uri).header(header::COOKIE, cookie).body(Body::empty()).unwrap()).await;
                assert_eq!(st, StatusCode::OK);
                serde_json::from_slice::<Value>(&b).unwrap()
            }
        };
        let notes_uri = format!("/api/frames/{}/notes", hf.id);
        let note_id = |b: &[u8]| serde_json::from_slice::<Value>(b).unwrap()["note"]["id"].as_str().unwrap().to_string();

        let (st, _, hb) = post(notes_uri.clone(), host_c.clone(), json!({ "body": "From the host", "show_on_screen": false })).await;
        assert_eq!(st, StatusCode::CREATED, "{}", String::from_utf8_lossy(&hb));
        let host_note = note_id(&hb);
        let (st, _, pb) = post(notes_uri.clone(), pal_c.clone(), json!({ "body": "From a pal", "show_on_screen": false })).await;
        assert_eq!(st, StatusCode::CREATED);
        let pal_note = note_id(&pb);
        let (st, _, _) = post(format!("/api/notes/{host_note}/comments"), pal_c.clone(), json!({ "body": "pal reply" })).await;
        assert_eq!(st, StatusCode::CREATED);
        let (st, _, _) = post(notes_uri.clone(), kid_c.clone(), json!({ "body": "From kin", "show_on_screen": false })).await;
        assert_eq!(st, StatusCode::CREATED);

        let bodies = |v: &Value| -> Vec<String> {
            v["notes"].as_array().unwrap().iter().map(|n| n["body"].as_str().unwrap().to_string()).collect()
        };
        // The kin friend sees the host's note and their own, not the pal's note or the pal's reply.
        let kid_view = get_json(notes_uri.clone(), kid_c.clone()).await;
        let kb = bodies(&kid_view);
        assert!(kb.contains(&"From the host".into()) && kb.contains(&"From kin".into()), "{kb:?}");
        assert!(!kb.contains(&"From a pal".into()), "cross-circle note leaked: {kb:?}");
        let hn = kid_view["notes"].as_array().unwrap().iter().find(|n| n["id"] == host_note.as_str()).unwrap();
        assert!(hn["comments"].as_array().unwrap().is_empty(), "cross-circle reply leaked");
        // ...and can't reply to the hidden note.
        let (st, _, _) = post(format!("/api/notes/{pal_note}/comments"), kid_c.clone(), json!({ "body": "hi?" })).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        // The pal is likewise shielded from kin.
        let pb2 = bodies(&get_json(notes_uri.clone(), pal_c.clone()).await);
        assert!(!pb2.contains(&"From kin".into()) && pb2.contains(&"From a pal".into()), "{pb2:?}");
        // The owner sees everything.
        assert_eq!(bodies(&get_json(notes_uri.clone(), host_c.clone()).await).len(), 3);

        // Home's friend-frame card: count and latest preview follow the same rule.
        let fr = get_json("/api/friends".into(), kid_c.clone()).await;
        let card = fr["accepted"].as_array().unwrap().iter()
            .flat_map(|p| p["frames"].as_array().cloned().unwrap_or_default())
            .find(|f| f["id"] == hf.id.as_str())
            .expect("host frame on kid's home");
        assert_eq!(card["note_count"], 2, "{card}");
        assert_ne!(card["latest_note_author"], "Pal", "{card}");
        let fr = get_json("/api/friends".into(), pal_c.clone()).await;
        let card = fr["accepted"].as_array().unwrap().iter()
            .flat_map(|p| p["frames"].as_array().cloned().unwrap_or_default())
            .find(|f| f["id"] == hf.id.as_str())
            .unwrap();
        assert_ne!(card["latest_note_author"], "Kid", "{card}");
        assert_eq!(card["note_count"], 2, "{card}");
    }

    // 25c. Circle options, and friend photos marked NSFW.
    {
        crate::push::test_sink_enable();
        let ck = |uid: &str| format!("{}={}", auth::SESSION_COOKIE, auth::create_session_cookie(&cfg, uid));
        let mk = |n: &str| state.db.create_invited_user(&format!("{n}25c@example.com"), n, "user");
        let boss = state.db.create_invited_user("boss25c@example.com", "Boss", "admin")?;
        let (own, pal, gran, sis) = (mk("Olive")?, mk("Pat")?, mk("Gran")?, mk("Sis")?);
        let call = |method: &'static str, uri: String, uid: &str, body: Value| {
            let (app, cookie) = (app.clone(), ck(uid));
            async move {
                let (st, _, b) = send(
                    &app,
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .header(header::COOKIE, cookie)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await;
                (st, serde_json::from_slice::<Value>(&b).unwrap_or(Value::Null))
            }
        };

        // The built-in circles kept their behaviour; a new one starts from the chosen preset.
        let circles = state.db.list_circles()?;
        let opts = |n: &str| circles.iter().find(|c| c.name == n).unwrap().options;
        assert_eq!(opts("Friends"), crate::db::CircleOptions::FRIENDS);
        assert_eq!(opts("Family"), crate::db::CircleOptions::FAMILY);
        let (st, v) = call("POST", "/api/admin/circles".into(), &boss.id, json!({ "name": "Crew", "preset": "friends" })).await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(v["circle"]["allow_nsfw"], true);
        let crew = v["circle"]["id"].as_str().unwrap().to_string();
        let kin = state.db.create_circle("Kin25c")?;
        assert_eq!(kin.options, crate::db::CircleOptions::FAMILY);

        // Olive's frame: Gran (family only) and Sis (crew, but may not see NSFW) co-edit it.
        state.db.set_user_circles(&own.id, &[crew.clone(), kin.id.clone()])?;
        state.db.set_user_circles(&pal.id, &[crew.clone()])?;
        state.db.set_user_circles(&gran.id, &[kin.id.clone()])?;
        state.db.set_user_circles(&sis.id, &[crew.clone()])?;
        state.db.create_friend_request(&pal.id, "olive25c@example.com")?;
        state.db.create_friend_request(&gran.id, "olive25c@example.com")?;
        for inc in state.db.list_friendships_for_user(&own.id)?.incoming {
            state.db.respond_friend_request(&inc.friendship_id, &own.id, "accept")?;
        }
        let f = state.db.create_frame("Olive Den", "", "landscape", 24, true, false, "spectra6_73", false)?;
        state.db.grant_frame_owner(&f.id, &own.id, "test")?;
        state.db.owner_upsert_frame_member(&f.id, &own.id, &gran.id, "editor", true)?;
        state.db.owner_upsert_frame_member(&f.id, &own.id, &sis.id, "editor", false)?;
        for u in [&own, &gran, &sis] {
            state.db.upsert_push_subscription(&u.id, &format!("https://fcm.googleapis.com/fcm/send/c-{}", u.id), "k", "a")?;
        }
        let seen = |uid: &str| {
            state.db.list_friendships_for_user(uid).unwrap().accepted.into_iter()
                .flat_map(|p| p.frames.unwrap_or_default()).find(|x| x.id == f.id)
        };
        let v = seen(&pal.id).unwrap();
        assert!(v.allow_nsfw && v.notes_allowed && v.friend_photo_mode == "approve");

        let drop = |uid: &str, sensitive: bool| {
            let (app, cookie) = (app.clone(), ck(uid));
            let mut body = Vec::new();
            if sensitive {
                body.extend_from_slice(
                    format!("--{bnd}\r\nContent-Disposition: form-data; name=\"is_sensitive\"\r\n\r\ntrue\r\n").as_bytes(),
                );
            }
            body.extend_from_slice(&build_drop_mp(bnd, &jpg, "psst", "24"));
            let uri = format!("/api/frames/{}/friend-drop", f.id);
            async move {
                let _ = crate::push::test_sink_take();
                let (st, _, b) = send(
                    &app,
                    Request::builder()
                        .method(Method::POST)
                        .uri(uri)
                        .header(header::COOKIE, cookie)
                        .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={bnd}"))
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await;
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                let got: std::collections::BTreeMap<String, Value> = crate::push::test_sink_take()
                    .into_iter()
                    .map(|(u, p)| (u, serde_json::from_str(&p).unwrap()))
                    .collect();
                (st, serde_json::from_slice::<Value>(&b).unwrap_or(Value::Null), got)
            }
        };

        // Even with "always allow" on, a marked photo waits. Only Olive hears about it.
        state.db.set_frame_friend_rule(&f.id, &pal.id, "auto")?;
        let (st, v, got) = drop(&pal.id, true).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        assert_eq!(v["drop"]["approval_status"], "pending");
        let pid = v["drop"]["id"].as_str().unwrap().to_string();
        assert_eq!(got.keys().collect::<Vec<_>>(), [&own.id], "{got:?}");
        // Olive is also in a circle that says "Hidden", so that's her word.
        assert_eq!(got[&own.id]["title"], "Pat sent you a photo marked Hidden");
        assert_eq!(state.db.user_sensitive_label(&pal.id), "NSFW");

        // Olive can review it. Gran and Sis can't see, count, open, approve or delete it.
        let photos_uri = format!("/api/frames/{}/photos", f.id);
        let (_, v) = call("GET", photos_uri.clone(), &own.id, json!({})).await;
        let p = v["photos"].as_array().unwrap().iter().find(|p| p["id"] == pid.as_str()).cloned().unwrap();
        assert_eq!(p["is_sensitive"], true);
        let media = p["preview_url"].as_str().unwrap().split('?').next().unwrap().to_string();
        assert_eq!(call("GET", media.clone(), &own.id, json!({})).await.0, StatusCode::OK);
        let pending = |v: &Value| {
            v["frames"].as_array().unwrap().iter().find(|x| x["id"] == f.id.as_str()).unwrap()["pending_friend_photos"].clone()
        };
        assert_eq!(pending(&call("GET", "/api/frames".into(), &own.id, json!({})).await.1), 1);
        for u in [&gran.id, &sis.id] {
            let (_, v) = call("GET", photos_uri.clone(), u, json!({})).await;
            assert!(v["photos"].as_array().unwrap().is_empty(), "marked photo leaked");
            assert_eq!(pending(&call("GET", "/api/frames".into(), u, json!({})).await.1), 0);
            assert_eq!(call("GET", media.clone(), u, json!({})).await.0, StatusCode::FORBIDDEN);
            assert_eq!(call("POST", format!("{photos_uri}/{pid}/approve"), u, json!({})).await.0, StatusCode::FORBIDDEN);
            assert_eq!(call("DELETE", format!("{photos_uri}/{pid}"), u, json!({})).await.0, StatusCode::FORBIDDEN);
        }
        assert_eq!(call("POST", format!("{photos_uri}/{pid}/approve"), &own.id, json!({})).await.0, StatusCode::OK);

        // Family can't send marked photos (refused, not silently unmarked); plain ones still work.
        assert!(!seen(&gran.id).is_some_and(|v| v.allow_nsfw));
        state.db.owner_remove_frame_member(&f.id, &gran.id)?;
        assert_eq!(drop(&gran.id, true).await.0, StatusCode::FORBIDDEN);
        assert_eq!(drop(&gran.id, false).await.0, StatusCode::CREATED);

        // Turning a circle's options off takes effect right away, for that circle only.
        let patch = format!("/api/admin/circles/{crew}");
        assert_eq!(call("PATCH", patch.clone(), &own.id, json!({ "allow_nsfw": false })).await.0, StatusCode::FORBIDDEN);
        assert_eq!(call("PATCH", patch.clone(), &boss.id, json!({ "allow_nsfw": false })).await.0, StatusCode::OK);
        assert!(!seen(&pal.id).unwrap().allow_nsfw);
        assert_eq!(drop(&pal.id, true).await.0, StatusCode::FORBIDDEN);
        let notes_uri = format!("/api/frames/{}/notes", f.id);
        assert_eq!(call("POST", notes_uri.clone(), &pal.id, json!({ "body": "hi" })).await.0, StatusCode::CREATED);
        call("PATCH", patch.clone(), &boss.id, json!({ "allow_notes": false })).await;
        assert_eq!(call("POST", notes_uri.clone(), &pal.id, json!({ "body": "hi" })).await.0, StatusCode::FORBIDDEN);
        let v = seen(&pal.id).unwrap();
        assert!(!v.notes_allowed && v.latest_note_body.is_none() && v.friend_photo_mode == "auto");
        call("PATCH", patch.clone(), &boss.id, json!({ "allow_photos": false })).await;
        assert!(seen(&pal.id).is_none(), "nothing left to offer, so the frame isn't listed");
        assert_eq!(drop(&pal.id, false).await.0, StatusCode::FORBIDDEN);
        assert!(seen(&gran.id).unwrap().notes_allowed, "the other circle is untouched");

        // Member list off: they no longer see each other. Wording follows the switch, not the name.
        assert!(state.db.list_circle_directory(&pal.id)?.iter().any(|m| m.user_id == sis.id));
        call("PATCH", patch.clone(), &boss.id, json!({ "show_members": false, "hidden_wording": true })).await;
        assert!(state.db.list_circle_directory(&pal.id)?.is_empty());
        assert!(state.db.request_friend_in_circle(&pal.id, &sis.id)?.is_none());
        assert_eq!(state.db.user_sensitive_label(&pal.id), "Hidden");

        // Renaming keeps members and options; duplicate and empty names are refused.
        let (st, v) = call("PATCH", patch.clone(), &boss.id, json!({ "name": "Road Crew" })).await;
        assert_eq!((st, &v["circle"]["name"], &v["circle"]["allow_photos"]), (StatusCode::OK, &json!("Road Crew"), &json!(false)));
        assert_eq!(call("PATCH", patch.clone(), &boss.id, json!({ "name": "family" })).await.0, StatusCode::CONFLICT);
        assert_eq!(call("PATCH", patch.clone(), &boss.id, json!({ "name": " " })).await.0, StatusCode::BAD_REQUEST);
    }

    // 25d. Health: what admins did, server history, and only real problems are flagged.
    {
        let boss = state.db.get_user_by_email("boss25c@example.com")?.unwrap();
        let pat = state.db.get_user_by_email("pat25c@example.com")?.unwrap();
        let metrics = |uid: &str| {
            let (app, cookie) = (app.clone(), format!("{}={}", auth::SESSION_COOKIE, auth::create_session_cookie(&cfg, uid)));
            async move {
                let req = Request::builder().uri("/api/admin/metrics").header(header::COOKIE, cookie).body(Body::empty()).unwrap();
                let (st, _, b) = send(&app, req).await;
                (st, serde_json::from_slice::<Value>(&b).unwrap_or(Value::Null))
            }
        };
        assert_eq!(metrics(&pat.id).await.0, StatusCode::FORBIDDEN);
        let (st, v) = metrics(&boss.id).await;
        assert_eq!(st, StatusCode::OK);
        let log: Vec<String> = v["ops"]["admin_log"].as_array().unwrap().iter()
            .map(|r| format!("{}: {}", r["actor"].as_str().unwrap(), r["what"].as_str().unwrap())).collect();
        for want in [
            "Boss: Created the circle Crew",
            "Boss: Turned off leaving notes for the circle Crew",
            "Boss: Renamed the circle Crew to Road Crew",
        ] {
            assert!(log.iter().any(|l| l == want), "missing {want:?} in {log:#?}");
        }
        assert!(v["ops"]["notifications_7d"]["sent"].as_i64().unwrap() > 0);
        assert!(v["ops"]["disk"]["total_bytes"].as_u64().unwrap() > 0);
        let titles = |v: &Value| -> Vec<String> {
            v["ops"]["checks"].as_array().unwrap().iter().map(|c| c["title"].as_str().unwrap().to_string()).collect()
        };
        assert!(!titles(&v).iter().any(|t| t.contains("server error")), "{:?}", titles(&v));

        // The settings form sends every setting on each save: only real changes are logged.
        let porch = state.db.create_frame("Porch", "", "landscape", 24, false, false, "spectra6_73", false)?;
        state.db.add_frame_membership_keep_higher(&porch.id, &boss.id, "owner", "test")?;
        let save = |uid: &str, method: &str, path: &str, body: Value| {
            let app = app.clone();
            let req = Request::builder()
                .method(method)
                .uri(format!("/api/frames/{}{path}", porch.id))
                .header(header::COOKIE, format!("{}={}", auth::SESSION_COOKIE, auth::create_session_cookie(&cfg, uid)))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            async move { send(&app, req).await.0 }
        };
        let logged = || -> Vec<String> {
            let mut l: Vec<String> = state.db.ops_recent(&["admin"], 40).iter().map(|r| json!(r)["what"].as_str().unwrap().to_string())
                .filter(|w| w.contains("Porch") || w.contains("Deck")).collect();
            l.reverse();
            l
        };
        let form = json!({
            "name": "Porch", "subtitle": "", "orientation": "landscape", "refresh_hours": 24,
            "checkin_minutes": porch.checkin_minutes, "shuffle": porch.shuffle, "guest_mode": porch.guest_mode,
            "allow_friend_notes": porch.allow_friend_notes, "friend_photo_mode": porch.friend_photo_mode,
            "is_nsfw": porch.is_nsfw, "firmware_channel": "stable", "display_profile": "spectra6_73",
        });
        assert_eq!(save(&boss.id, "PATCH", "", form.clone()).await, StatusCode::OK);
        assert_eq!(logged(), Vec::<String>::new(), "saving without changes logs nothing");
        let mut edit = form.clone();
        for (k, v) in [
            ("name", json!("Deck")), ("subtitle", json!("by the secret door")), ("refresh_hours", json!(12)),
            ("checkin_minutes", json!(if porch.checkin_minutes == 60 { 15 } else { 60 })), ("shuffle", json!(!porch.shuffle)),
        ] {
            edit[k] = v;
        }
        assert_eq!(save(&boss.id, "PATCH", "", edit.clone()).await, StatusCode::OK);
        let l = logged();
        assert_eq!(l.len(), 5, "{l:#?}");
        assert_eq!(l[0], "Renamed the frame Porch to Deck");
        assert_eq!(l[1], "Changed the location text for Deck");
        assert_eq!(l[2], "Set photo changes for Deck to every 12 hours (was daily)");
        assert!(l[3].starts_with("Set checking for new photos for Deck to every"), "{l:#?}");
        // A refused save changes and logs nothing.
        let mut bad = edit.clone();
        bad["checkin_minutes"] = json!(7);
        bad["name"] = json!("Nope");
        assert_eq!(save(&boss.id, "PATCH", "", bad).await, StatusCode::BAD_REQUEST);
        assert_eq!(state.db.get_frame(&porch.id)?.unwrap().name, "Deck");
        let wifi = json!({ "networks": [{ "ssid": "SecretNet", "password": "longenough" }], "allow_open_wifi": false });
        assert_eq!(save(&boss.id, "PUT", "/wifi", wifi).await, StatusCode::OK);
        assert_eq!(logged().last().unwrap(), "Saved Wi-Fi networks for Deck");
        // An owner who isn't an admin: their settings are their business.
        state.db.add_frame_membership_keep_higher(&porch.id, &pat.id, "owner", "test")?;
        let n = logged().len();
        assert_eq!(save(&pat.id, "PATCH", "", json!({ "refresh_hours": 48 })).await, StatusCode::OK);
        assert_eq!(logged().len(), n);
        assert_eq!(save(&boss.id, "PATCH", &format!("/members/{}", pat.id), json!({ "role": "viewer" })).await, StatusCode::OK);
        assert_eq!(save(&boss.id, "DELETE", &format!("/members/{}", pat.id), json!({})).await, StatusCode::OK);
        let l = logged();
        assert_eq!(&l[n..], ["Changed Pat on Deck to: can view", "Turned off hidden photos for Pat on Deck", "Stopped sharing Deck with Pat"]);

        // Repeats of one error share a line but still count.
        for _ in 0..3 {
            state.db.ops_add("error", "", "GET /api/frames failed (500)");
        }
        let (_, v) = metrics(&boss.id).await;
        assert!(titles(&v).iter().any(|t| t == "3 server errors in the last day"), "{:?}", titles(&v));
        let errs: Vec<&Value> = v["ops"]["server_log"].as_array().unwrap().iter().filter(|r| r["kind"] == "error").collect();
        assert_eq!((errs.len(), &errs[0]["n"]), (1, &json!(3)));
        state.db.ops_prune();
        assert_eq!(state.db.ops_recent(&["error"], 5).len(), 1, "recent rows survive pruning");
    }

    // 25e. Who can see what: a co-editor without permission for hidden photos, a viewer, a
    // friend and an admin each get only their part. Every leak is listed, not just the first.
    {
        let boss = state.db.get_user_by_email("boss25c@example.com")?.unwrap();
        let mk = |n: &str| state.db.create_invited_user(&format!("{}25e@example.com", n.to_lowercase()), n, "user");
        let (own, ed, view, pal) = (mk("Owen")?, mk("Edie")?, mk("Vera")?, mk("Paula")?);
        let club = state.db.create_circle("Club25e")?;
        let home = state.db.create_circle("Home25e")?;
        state.db.set_user_circles(&own.id, &[club.id.clone(), home.id.clone()])?;
        state.db.set_user_circles(&ed.id, &[home.id.clone()])?;
        state.db.set_user_circles(&view.id, &[club.id.clone()])?;
        state.db.set_user_circles(&pal.id, &[club.id.clone()])?;
        let f = state.db.create_frame("Owen Hall", "", "landscape", 24, true, false, "spectra6_73", false)?;
        state.db.grant_frame_owner(&f.id, &own.id, "test")?;
        state.db.owner_upsert_frame_member(&f.id, &own.id, &ed.id, "editor", false)?;
        state.db.owner_upsert_frame_member(&f.id, &own.id, &view.id, "viewer", false)?;
        state.db.create_friend_request(&pal.id, "owen25e@example.com")?;
        let call = |method: &'static str, uri: String, uid: &str, body: Value| {
            let app = app.clone();
            let req = Request::builder()
                .method(method)
                .uri(uri)
                .header(header::COOKIE, format!("{}={}", auth::SESSION_COOKIE, auth::create_session_cookie(&cfg, uid)))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            async move {
                let (st, _, b) = send(&app, req).await;
                (st, serde_json::from_slice::<Value>(&b).unwrap_or(Value::Null))
            }
        };
        let base = format!("/api/frames/{}", f.id);
        let photo = |id: &str, sensitive: bool, status: &str, at: &str| crate::db::PhotoRow {
            id: id.into(), frame_id: f.id.clone(), caption: String::new(), sha256: "0".repeat(64), orientation: "landscape".into(),
            width: 800, height: 480, original_rel: format!("{}/{id}_o.jpg", f.slug), preview_rel: format!("{}/{id}_p.png", f.slug),
            bin_rel: format!("{}/{id}.bin", f.slug), gz_rel: format!("{}/{id}.bin.gz", f.slug), bytes_raw: 1, bytes_gz: 1, pinned: false,
            is_sensitive: sensitive, approval_status: status.into(), sender_user_id: None, sender_name: String::new(),
            expires_at: None, created_at: at.into(),
        };
        state.db.insert_photo(&photo("p25e-plain", false, "approved", "2026-01-01T00:00:00Z"))?;
        state.db.insert_photo(&photo("p25e-hidden", true, "approved", "2026-01-02T00:00:00Z"))?;
        state.db.insert_photo(&photo("p25e-waiting", false, "pending", "2026-01-03T00:00:00Z"))?;
        let mut leaks: Vec<&str> = Vec::new();
        let mut check = |ok: bool, what: &'static str| if !ok { leaks.push(what) };

        // The friend list of someone you asked, before they've said yes.
        let (_, v) = call("GET", "/api/friends".into(), &pal.id, json!({})).await;
        assert_eq!(v["outgoing"][0]["name"], "Owen", "{v}");
        check(v["outgoing"][0]["email"] == "", "a friend request shows the other person's email before they accept");
        let inc = state.db.list_friendships_for_user(&own.id)?.incoming.remove(0);
        state.db.respond_friend_request(&inc.friendship_id, &own.id, "accept")?;

        // Hidden photos: a co-editor who may not see them can't act on them either.
        let hid = format!("{base}/photos/p25e-hidden");
        assert_eq!(call("GET", format!("{hid}/render-opts"), &own.id, json!({})).await.0, StatusCode::OK);
        check(call("GET", format!("{hid}/render-opts"), &ed.id, json!({})).await.0 == StatusCode::FORBIDDEN, "co-editor reads a hidden photo's crop settings");
        check(call("POST", format!("{hid}/pin"), &ed.id, json!({})).await.0 == StatusCode::FORBIDDEN, "co-editor puts a hidden photo on the screen");
        state.db.update_frame(&f.id, None, None, None, None, None, Some(None), None, None, None, None, None, None)?;

        // A friend's note goes on a photo that's meant to be seen (older firmware bakes it in and pins it).
        for (pid, what) in [
            (json!("p25e-hidden"), "a friend's note puts a hidden photo on the screen"),
            (Value::Null, "a friend's note picks a photo that's still waiting for approval"),
        ] {
            let (st, v) = call("POST", format!("{base}/notes"), &pal.id, json!({ "body": "hi", "photo_id": pid })).await;
            assert_eq!(st, StatusCode::CREATED, "{v}");
            let pinned = state.db.get_frame(&f.id)?.unwrap().pinned_photo_id;
            check(pinned.as_deref() == Some("p25e-plain") && v["note"]["photo_id"] == "p25e-plain", what);
            state.db.update_frame(&f.id, None, None, None, None, None, Some(None), None, None, None, None, None, None)?;
        }

        // Members from different circles don't learn about each other from the member list.
        let members = |v: &Value| v["members"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(members(&call("GET", format!("{base}/members"), &own.id, json!({})).await.1).len(), 3);
        for (u, me) in [(&view, "Vera"), (&ed, "Edie")] {
            let (_, v) = call("GET", format!("{base}/members"), &u.id, json!({})).await;
            check(members(&v) == [me], "someone a frame is shared with sees everyone else's name and email");
        }
        // Home Wi-Fi names are for people who can change them.
        assert_eq!(call("GET", format!("{base}/wifi"), &ed.id, json!({})).await.0, StatusCode::OK);
        check(call("GET", format!("{base}/wifi"), &view.id, json!({})).await.0 == StatusCode::FORBIDDEN, "a viewer sees the frame's Wi-Fi names");

        // Admins run the fleet; what people write to each other isn't part of that.
        for n in state.db.list_frame_notes(&f.id)? {
            state.db.delete_frame_note(&n.id)?;
        }
        state.db.create_frame_note(&f.id, None, &own.id, "Owen", "private words 25e", false)?;
        let (st, v) = call("GET", "/api/admin/overview".into(), &boss.id, json!({})).await;
        assert_eq!(st, StatusCode::OK);
        check(!v.to_string().contains("private words 25e"), "the admin fleet list includes the latest note on every frame");
        let (_, v) = call("GET", "/api/frames".into(), &own.id, json!({})).await;
        assert!(v.to_string().contains("private words 25e"), "the owner still sees it");

        // Nothing at all for admins or friends who aren't on the frame.
        for u in [&boss, &pal] {
            for path in ["/photos", "/members", "/wifi", "/friend-senders", "/photos/p25e-plain/render-opts"] {
                let (st, _) = call("GET", format!("{base}{path}"), &u.id, json!({})).await;
                assert_eq!(st, StatusCode::FORBIDDEN, "{} {path}", u.name);
            }
        }
        for path in ["/api/admin/metrics", "/api/admin/overview", "/api/admin/circles", "/api/admin/users", "/api/usage/events", "/metrics"] {
            assert_eq!(call("GET", path.into(), &own.id, json!({})).await.0, StatusCode::FORBIDDEN, "{path}");
        }
        assert!(leaks.is_empty(), "{leaks:#?}");
    }

    // 25b. Notes and replies notify the right people, and never across circles.
    {
        crate::push::test_sink_enable();
        let near = state.db.create_circle("Near")?;
        let far = state.db.create_circle("Far")?;
        let mk = |n: &str| state.db.create_invited_user(&format!("{n}25b@example.com"), n, "user");
        let (host, ann, bob, zed) = (mk("Host")?, mk("Ann")?, mk("Bob")?, mk("Zed")?);
        state.db.set_user_circles(&host.id, &[near.id.clone(), far.id.clone()])?;
        state.db.set_user_circles(&ann.id, &[near.id.clone()])?;
        state.db.set_user_circles(&bob.id, &[near.id.clone()])?;
        state.db.set_user_circles(&zed.id, &[far.id.clone()])?;
        for u in [&ann, &bob, &zed] {
            state.db.create_friend_request(&u.id, "host25b@example.com")?;
        }
        for inc in state.db.list_friendships_for_user(&host.id)?.incoming {
            state.db.respond_friend_request(&inc.friendship_id, &host.id, "accept")?;
        }
        let f = state.db.create_frame("Note Bench", "", "landscape", 24, true, false, "spectra6_73", false)?;
        state.db.grant_frame_owner(&f.id, &host.id, "test")?;
        for u in [&host, &ann, &bob, &zed] {
            state.db.upsert_push_subscription(&u.id, &format!("https://fcm.googleapis.com/fcm/send/n-{}", u.id), "k", "a")?;
        }
        // Posts, then returns (user, title, payload) for everything pushed, sorted by user.
        let post = |uid: &str, uri: String, text: &str| {
            let app = app.clone();
            let cookie = format!("{}={}", auth::SESSION_COOKIE, auth::create_session_cookie(&cfg, uid));
            let body = json!({ "body": text, "show_on_screen": false }).to_string();
            async move {
                let _ = crate::push::test_sink_take();
                let (st, _, b) = send(
                    &app,
                    Request::builder()
                        .method(Method::POST)
                        .uri(uri)
                        .header(header::COOKIE, cookie)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await;
                assert_eq!(st, StatusCode::CREATED, "{}", String::from_utf8_lossy(&b));
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                let got: std::collections::BTreeMap<String, Value> = crate::push::test_sink_take()
                    .into_iter()
                    .map(|(u, p)| (u, serde_json::from_str(&p).unwrap()))
                    .collect();
                (serde_json::from_slice::<Value>(&b).unwrap(), got)
            }
        };
        let notes_uri = format!("/api/frames/{}/notes", f.id);

        // The owner's own note pings nobody.
        let (v, got) = post(&host.id, notes_uri.clone(), "Hello all").await;
        assert!(got.is_empty(), "{got:?}");
        let replies = format!("/api/notes/{}/comments", v["note"]["id"].as_str().unwrap());
        let tag = format!("note-{}", v["note"]["id"].as_str().unwrap());

        // A friend's note pings the owner only, with the text and a link to the notes.
        let (_, got) = post(&ann.id, notes_uri.clone(), "Nice frame").await;
        assert_eq!(got.keys().collect::<Vec<_>>(), [&host.id], "{got:?}");
        assert_eq!(got[&host.id]["title"], "Ann left a note on Note Bench");
        assert_eq!(got[&host.id]["body"], "Nice frame");
        assert_eq!(got[&host.id]["url"], format!("/?frame={}&notes=1", f.id));

        // Replies ping the author, then earlier repliers too; never the replier.
        let (_, got) = post(&ann.id, replies.clone(), "one").await;
        assert_eq!(got.keys().collect::<Vec<_>>(), [&host.id], "{got:?}");
        assert_eq!(got[&host.id]["title"], "Ann replied to your note");
        assert_eq!(got[&host.id]["tag"], tag.as_str());
        let (_, got) = post(&bob.id, replies.clone(), "two").await;
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[&ann.id]["title"], "Bob also replied on Note Bench");
        assert_eq!(got[&ann.id]["tag"], tag.as_str());

        // Someone from another circle replies: only the owner hears it.
        let (_, got) = post(&zed.id, replies.clone(), "three").await;
        assert_eq!(got.keys().collect::<Vec<_>>(), [&host.id], "cross-circle reply leaked: {got:?}");
        // ...and that person isn't told about replies they can't see.
        let (_, got) = post(&ann.id, replies.clone(), "four").await;
        assert!(got.contains_key(&host.id) && got.contains_key(&bob.id) && !got.contains_key(&zed.id), "{got:?}");

        // Once friends lose access to the frame's notes, they stop hearing about them.
        {
            let conn = rusqlite::Connection::open(&cfg.db_path).map_err(|e| e.to_string())?;
            conn.execute("UPDATE frames SET allow_friend_notes = 0 WHERE id = ?1", rusqlite::params![f.id]).map_err(|e| e.to_string())?;
        }
        let (_, got) = post(&host.id, replies.clone(), "five").await;
        assert!(got.is_empty(), "{got:?}");
    }

    // 26. Battery health: power details stored, health in the fleet API, alerts by phone.
    {
        crate::push::test_sink_enable();
        let _ = crate::push::test_sink_take();
        let owner = state.db.create_invited_user("batt-owner@example.com", "Batt Owner", "user")?;
        let bf = state.db.create_frame("Battery Bench", "", "landscape", 12, true, false, "spectra6_73", false)?;
        state.db.grant_frame_owner(&bf.id, &owner.id, "test")?;
        let keys = |n: u8| (format!("https://fcm.googleapis.com/fcm/send/batt-{n}"), "k".to_string(), "a".to_string());
        let (e1, k1, a1) = keys(1);
        state.db.upsert_push_subscription(&owner.id, &e1, &k1, &a1)?;
        let (e2, k2, a2) = keys(2);
        state.db.upsert_push_subscription(&sso_admin.id, &e2, &k2, &a2)?;

        let tele = |body: Value| {
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/device/{}/telemetry", bf.slug))
                .header(header::AUTHORIZATION, format!("Bearer {}", bf.token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let drain = |want: usize| async move {
            let mut got = Vec::new();
            for _ in 0..60 {
                got.extend(crate::push::test_sink_take());
                if got.len() >= want {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            got
        };

        // A 2.4.6-style check-in: power details land on the history row.
        let (st, _, _) = send(&app, tele(json!({
            "battery_pct": 90, "battery_mv": 4050, "usb_power": false, "wake_reason": "key",
            "awake_ms": 41000, "refresh_ms": 27000, "wifi_ms": 2400, "firmware_version": "2.4.6"
        }))).await;
        assert_eq!(st, StatusCode::OK);
        // Bogus wake reasons are dropped, not stored.
        let (st, _, _) = send(&app, tele(json!({ "battery_pct": 90, "battery_mv": 4049, "wake_reason": "<script>" }))).await;
        assert_eq!(st, StatusCode::OK);

        // Seed two days of fast drain (6 checks/day, 3% each) and one fresh reading: admins get one alert.
        {
            let conn = rusqlite::Connection::open(&cfg.db_path).map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM telemetry_history WHERE frame_id = ?1", rusqlite::params![bf.id]).map_err(|e| e.to_string())?;
            for i in 0..12i64 {
                let at = (chrono::Utc::now() - chrono::Duration::hours(48 - i * 4)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                conn.execute(
                    "INSERT INTO telemetry_history (frame_id, battery_pct, battery_mv, recorded_at, usb_power) VALUES (?1, ?2, ?3, ?4, 0)",
                    rusqlite::params![bf.id, 95 - i * 3, 4150 - i * 25, at],
                ).map_err(|e| e.to_string())?;
            }
        }
        let (st, _, _) = send(&app, tele(json!({ "battery_pct": 58, "battery_mv": 3840, "usb_power": false }))).await;
        assert_eq!(st, StatusCode::OK);
        let got = drain(1).await;
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].0, sso_admin.id, "unusual-drain alerts go to admins only");
        assert!(got[0].1.contains("battery needs a look"), "{}", got[0].1);
        // Same problem again soon after: no repeat alert.
        let (st, _, _) = send(&app, tele(json!({ "battery_pct": 57, "battery_mv": 3835, "usb_power": false }))).await;
        assert_eq!(st, StatusCode::OK);
        assert!(drain(1).await.is_empty(), "no alert storm");

        // Fleet API carries the analysis and the power averages.
        let (st, _, mb) = send(
            &app,
            Request::builder().uri("/api/admin/metrics").header(header::COOKIE, &sso_admin_cookie).body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let mj: Value = serde_json::from_slice(&mb).unwrap();
        let row = mj["db"]["frame_health"].as_array()
            .expect("frame health list")
            .iter()
            .find(|f| f["id"] == bf.id.as_str())
            .cloned()
            .unwrap();
        assert_eq!(row["battery"]["status"], "fast_drain", "{}", row["battery"]);
        assert!(row["battery"]["pct_per_day"].as_f64().unwrap() > 15.0);

        // The frame's own page in Admin: same analysis plus the history, for admins only.
        let insights = |id: &str, cookie: Option<&str>| {
            let mut r = Request::builder().uri(format!("/api/admin/frames/{id}/insights"));
            if let Some(c) = cookie {
                r = r.header(header::COOKIE, c);
            }
            r.body(Body::empty()).unwrap()
        };
        assert_eq!(send(&app, insights(&bf.id, None)).await.0, StatusCode::UNAUTHORIZED);
        let plain = state.db.create_invited_user("plain@example.com", "Plain Person", "user")?;
        let plain_c = format!("{}={}", auth::SESSION_COOKIE, auth::create_session_cookie(&cfg, &plain.id));
        assert_eq!(send(&app, insights(&bf.id, Some(&plain_c))).await.0, StatusCode::FORBIDDEN);
        assert_eq!(send(&app, insights("nope", Some(&sso_admin_cookie))).await.0, StatusCode::NOT_FOUND);
        let (st, _, b) = send(&app, insights(&bf.id, Some(&sso_admin_cookie))).await;
        assert_eq!(st, StatusCode::OK);
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(v["battery"]["status"], "fast_drain", "{v}");
        assert_eq!(v["battery_points"].as_array().unwrap().len(), 14);
        assert_eq!(v["recent"][0]["battery_pct"], 57);
        assert!(v["longest_gap_hours"].as_f64().unwrap() >= 3.9, "{v}");
        assert!(!String::from_utf8_lossy(&b).contains(&bf.token), "no device token in the page data");

        // Low battery: owner and admin both hear about it, once.
        let (st, _, _) = send(&app, tele(json!({ "battery_pct": 15, "battery_mv": 3600, "usb_power": false }))).await;
        assert_eq!(st, StatusCode::OK);
        let got: Vec<(String, String)> = drain(2).await.into_iter().filter(|(_, p)| p.contains("low on battery")).collect();
        let who: std::collections::HashSet<_> = got.iter().map(|(u, _)| u.clone()).collect();
        assert!(who.contains(&owner.id) && who.contains(&sso_admin.id), "{got:?}");
        let (st, _, _) = send(&app, tele(json!({ "battery_pct": 14, "battery_mv": 3590 }))).await;
        assert_eq!(st, StatusCode::OK);
        assert!(drain(1).await.iter().all(|(_, p)| !p.contains("low on battery")), "low alert only once");
    }

    // 27. Admin-only silent-frame watch, app error capture, and reboot reasons.
    {
        crate::push::test_sink_enable();
        let _ = crate::push::test_sink_take();
        let owner = state.db.create_invited_user("watch-owner@example.com", "Watch Owner", "user")?;
        let wf = state.db.create_frame("Watch Bench", "", "landscape", 12, true, false, "spectra6_73", false)?;
        state.db.grant_frame_owner(&wf.id, &owner.id, "test")?;
        state.db.upsert_push_subscription(&owner.id, "https://fcm.googleapis.com/fcm/send/w-1", "k", "a")?;
        state.db.upsert_push_subscription(&sso_admin.id, "https://fcm.googleapis.com/fcm/send/w-2", "k", "a")?;
        let owner_c = format!("{}={}", auth::SESSION_COOKIE, auth::create_session_cookie(&cfg, &owner.id));
        let put_watch = |cookie: String, on: bool| {
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/admin/frames/{}/watch", wf.id))
                .header(header::COOKIE, cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "watch": on }).to_string()))
                .unwrap()
        };
        let tele = |body: Value| {
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/device/{}/telemetry", wf.slug))
                .header(header::AUTHORIZATION, format!("Bearer {}", wf.token))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let set_last_seen = |hours_ago: i64| -> Result<(), String> {
            let conn = rusqlite::Connection::open(&cfg.db_path).map_err(|e| e.to_string())?;
            let at = (chrono::Utc::now() - chrono::Duration::hours(hours_ago)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            conn.execute("UPDATE frames SET last_seen_at = ?1 WHERE id = ?2", rusqlite::params![at, wf.id]).map_err(|e| e.to_string())?;
            Ok(())
        };

        // Owners can't turn on fleet alerts; only admins can.
        assert_eq!(send(&app, put_watch(owner_c.clone(), true)).await.0, StatusCode::FORBIDDEN);
        // Not watched: silence alone pings nobody.
        set_last_seen(40)?;
        routes::check_silent_frames(&state).await;
        assert!(crate::push::test_sink_take().is_empty(), "unwatched frames stay quiet");
        // Watched + quiet past two missed check-ins: one ping, to admins only, and no repeats.
        assert_eq!(send(&app, put_watch(sso_admin_cookie.clone(), true)).await.0, StatusCode::OK);
        routes::check_silent_frames(&state).await;
        routes::check_silent_frames(&state).await;
        let got = crate::push::test_sink_take();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].0, sso_admin.id);
        assert!(got[0].1.contains("has gone quiet"), "{}", got[0].1);
        // It checks in again: "is back", and the alert re-arms.
        assert_eq!(send(&app, tele(json!({ "battery_pct": 80, "battery_mv": 3990, "reset_reason": "brownout" }))).await.0, StatusCode::OK);
        let mut back = Vec::new();
        for _ in 0..50 {
            back.extend(crate::push::test_sink_take());
            if !back.is_empty() { break; }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(back.iter().any(|(u, p)| u == &sso_admin.id && p.contains("is back")), "{back:?}");
        // Within the window: nothing.
        set_last_seen(3)?;
        routes::check_silent_frames(&state).await;
        assert!(crate::push::test_sink_take().is_empty());

        // Odd reset reasons are kept out; a brownout shows up in the fleet view, and so does the watch flag.
        assert_eq!(send(&app, tele(json!({ "battery_pct": 80, "battery_mv": 3989, "reset_reason": "<b>" }))).await.0, StatusCode::OK);
        let (_, _, mb) = send(&app, Request::builder().uri("/api/admin/metrics").header(header::COOKIE, &sso_admin_cookie).body(Body::empty()).unwrap()).await;
        let mj: Value = serde_json::from_slice(&mb).unwrap();
        let row = mj["db"]["frame_health"].as_array().unwrap().iter().find(|f| f["id"] == wf.id.as_str()).cloned().unwrap();
        assert_eq!(row["watch_offline"], true);
        assert_eq!(row["power"]["bad_resets"]["brownout"], 1, "{}", row["power"]);

        // App errors from people's phones: stored (trimmed, no URLs), grouped for the admin, capped per person.
        let err_req = |cookie: &str, msg: &str| {
            Request::builder()
                .method(Method::POST)
                .uri("/api/client-errors")
                .header(header::COOKIE, cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::USER_AGENT, "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) Version/18.1 Mobile Safari/604.1")
                .body(Body::from(json!({
                    "message": msg, "source": "https://frames.example/static/app.js?v=50", "line": 1234, "col": 9, "page": "frame"
                }).to_string()))
                .unwrap()
        };
        assert_eq!(send(&app, err_req("", "x")).await.0, StatusCode::UNAUTHORIZED);
        for _ in 0..25 {
            assert_eq!(send(&app, err_req(&owner_c, "TypeError: cannot read 'id' of undefined")).await.0, StatusCode::NO_CONTENT);
        }
        let (_, _, mb) = send(&app, Request::builder().uri("/api/admin/metrics").header(header::COOKIE, &sso_admin_cookie).body(Body::empty()).unwrap()).await;
        let ce = serde_json::from_slice::<Value>(&mb).unwrap()["client_errors"].clone();
        assert_eq!(ce["total_7d"], 20, "per-person hourly cap: {ce}");
        let g = &ce["groups"][0];
        assert_eq!(g["source"], "app.js", "{g}");
        assert_eq!(g["agent"], "iPhone · Safari");
        assert_eq!(g["someone"], "Watch Owner");
        // Non-admins can't read them.
        let (st, _, _) = send(&app, Request::builder().uri("/api/admin/metrics").header(header::COOKIE, &owner_c).body(Body::empty()).unwrap()).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }

    // 28. Refused requests show who sent them (path, country, bot/browser, IP) in Recent events.
    {
        let (st, _, _) = send(
            &app,
            Request::builder()
                .uri("/wp-admin/setup.php?x=1")
                .header(header::USER_AGENT, "curl/8.5.0")
                .header("cf-connecting-ip", "203.0.113.77")
                .header("cf-ipcountry", "NL")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, _, _) = send(
            &app,
            Request::builder()
                .uri("/api/admin/metrics")
                .header(header::USER_AGENT, "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5) AppleWebKit/605.1.15 Chrome/131.0 Safari/537.36")
                .header("cf-connecting-ip", "198.51.100.4")
                .header("cf-ipcountry", "US")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        let evs = state.metrics.snapshot().recent_events;
        let probe = evs.iter().find(|e| e.origin.as_ref().is_some_and(|o| o.path == "/wp-admin/setup.php")).expect("probe event");
        let o = probe.origin.as_ref().unwrap();
        assert_eq!((o.agent.as_str(), o.country.as_str(), o.ip.as_str(), o.via.as_str()), ("bot (curl)", "NL", "203.0.113.77", "internet"));
        assert_eq!(probe.status, 404);
        let auth = evs.iter().find(|e| e.origin.as_ref().is_some_and(|o| o.path == "/api/admin/metrics" && o.ip == "198.51.100.4")).expect("auth event");
        assert_eq!(auth.origin.as_ref().unwrap().agent, "Mac · Chrome");
        assert!(auth.detail.contains("not signed in"), "{}", auth.detail);
        // Device check-ins never land here, even when refused.
        let (st, _, _) = send(&app, Request::builder().uri("/api/device/nope/manifest").body(Body::empty()).unwrap()).await;
        assert_ne!(st, StatusCode::OK);
        assert!(!state.metrics.snapshot().recent_events.iter().any(|e| e.origin.as_ref().is_some_and(|o| o.path.starts_with("/api/device/"))));
    }

    // 29. Review fixes: presets stay admin-only, invites never demote, per-frame grants survive
    //     admin edits, Wi-Fi saves are all-or-nothing, renamed frames keep their old slug.
    {
        let adm = state.db.create_invited_user("rev29-admin@example.com", "Rev Admin", "admin")?;
        let own = state.db.create_invited_user("rev29-owner@example.com", "Rev Owner", "user")?;
        let fa = state.db.create_frame("Rev Admin Frame", "", "landscape", 24, true, false, "spectra6_73", false)?;
        let fb = state.db.create_frame("Rev Owner Frame", "", "landscape", 24, true, false, "spectra6_73", false)?;
        state.db.grant_frame_owner(&fa.id, &adm.id, "test")?;
        state.db.grant_frame_owner(&fb.id, &own.id, "test")?;
        let preset = state.db.create_wifi_preset("Grandma", "GrandmaNet", "grandma-secret")?;

        // (a) A non-admin can't attach a preset they weren't given; an admin can.
        let nets = vec![(None, Some(preset.id.clone()), String::new(), None)];
        let (_, got) = state.db.set_frame_wifi(&fb.id, &nets, None, false)?;
        assert!(got.iter().all(|n| n.preset_id.is_none()), "owner attached an admin preset");
        let manifest_pw = state.db.list_frame_wifi(&fb.id, true)?;
        assert!(manifest_pw.iter().all(|n| n.pass.as_deref().unwrap_or("") != "grandma-secret"));
        let (_, got) = state.db.set_frame_wifi(&fa.id, &nets, None, true)?;
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].preset_id.as_deref(), Some(preset.id.as_str()));
        // ...and a non-admin re-saving a frame that already has it keeps it.
        let keep = vec![(Some(got[0].id.clone()), Some(preset.id.clone()), String::new(), None)];
        let (_, got2) = state.db.set_frame_wifi(&fa.id, &keep, None, false)?;
        assert_eq!(got2[0].preset_id.as_deref(), Some(preset.id.as_str()));

        // (b) A save that can't finish leaves the old networks in place: borrowing another
        //     frame's row id no longer collides, and the frame still has its network.
        let (_, home) = state.db.set_frame_wifi(&fb.id, &[(None, None, "HomeNet".into(), Some("pw-home".into()))], None, false)?;
        let steal = vec![(Some(got2[0].id.clone()), None, "Other".into(), Some("x".into()))];
        state.db.set_frame_wifi(&fb.id, &steal, None, false)?;
        assert_eq!(state.db.list_frame_wifi(&fa.id, false)?.len(), 1, "other frame's row untouched");
        assert!(!home.is_empty());

        // (c) Admin edits of someone's frame list keep "can see sensitive" on frames that stay.
        state.db.owner_update_frame_member(&fb.id, &adm.id, None, None).ok();
        state.db.set_user_frame_memberships(&own.id, &[(fb.id.clone(), "owner".into())], "test")?;
        let viewer = state.db.create_invited_user("rev29-viewer@example.com", "Rev Viewer", "user")?;
        state.db.set_user_frame_memberships(&viewer.id, &[(fb.id.clone(), "viewer".into())], "test")?;
        assert!(state.db.owner_update_frame_member(&fb.id, &viewer.id, None, Some(true))?);
        assert!(state.db.can_user_view_sensitive(&fb.id, &viewer.id)?);
        state.db.set_user_frame_memberships(&viewer.id, &[(fb.id.clone(), "viewer".into()), (fa.id.clone(), "editor".into())], "admin")?;
        assert!(state.db.can_user_view_sensitive(&fb.id, &viewer.id)?, "grant survived the admin save");

        // (d) Inviting an existing account (or re-using an invite link) never demotes.
        let (same, existed) = state.db.create_or_find_invited_user("rev29-admin@example.com", "", "user")?;
        assert!(existed);
        assert_eq!(same.role, "admin");
        state.db.add_frame_membership_keep_higher(&fb.id, &own.id, "editor", "test")?;
        assert_eq!(state.db.get_membership_role(&fb.id, &own.id)?.as_deref(), Some("owner"));
        let link = state.db.create_invite_link("rev29", None, Some(&fb.id), "viewer", false, 5, None, "rev29-admin@example.com")?;
        assert!(state.db.consume_invite_for_user(&link.id, &own.id, false)?);
        assert_eq!(state.db.get_membership_role(&fb.id, &own.id)?.as_deref(), Some("owner"));
        assert!(state.db.get_user(&own.id)?.unwrap().social_enabled, "existing account keeps its social flag");

        // (e) Friend notes are off on 18+ frames.
        state.db.update_frame(&fb.id, None, None, None, None, None, None, None, None, None, None, Some(true), Some(true))?;
        assert!(!state.db.is_friend_of_frame_editor(&fb.id, &adm.id)?);

        // (f) Renaming a frame before its first check-in keeps the old slug working.
        let old_slug = fb.slug.clone();
        let renamed = state.db.update_frame(&fb.id, Some("Rev Owner Kitchen"), None, None, None, None, None, None, None, None, None, None, None)?.unwrap();
        assert_ne!(renamed.slug, old_slug);
        assert_eq!(state.db.get_frame_by_slug(&old_slug)?.map(|f| f.id), Some(fb.id.clone()));
        let clash = state.db.create_frame("Rev Owner Frame", "", "landscape", 24, true, false, "spectra6_73", false)?;
        assert_ne!(clash.slug, old_slug, "a new frame can't take a slug a board may still use");
    }

    // 30. Server review fixes: repeated frame ids, wild crop values, push key recovery,
    //     push hosts, bounded route stats.
    {
        let up = state.db.create_invited_user("rev30-up@example.com", "Rev Uploader", "user")?;
        let uf = state.db.create_frame("Rev Upload Frame", "", "landscape", 24, true, false, "spectra6_73", false)?;
        state.db.grant_frame_owner(&uf.id, &up.id, "test")?;
        let up_cookie = cookie_for(&up.id);
        let bnd = "rev30bnd";
        let mut body = Vec::new();
        let ids = std::iter::repeat_n(uf.id.as_str(), 6).collect::<Vec<_>>().join(",");
        for (k, v) in [("frame_ids", ids.as_str()), ("crop_x", "0.99"), ("crop_y", "5"), ("crop_w", "1"), ("crop_h", "1")] {
            body.extend_from_slice(format!("--{bnd}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
        }
        body.extend_from_slice(format!("--{bnd}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n").as_bytes());
        body.extend_from_slice(&jpg);
        body.extend_from_slice(format!("\r\n--{bnd}--\r\n").as_bytes());
        let (st, _, rb) = send(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/photos/upload")
                .header(header::COOKIE, &up_cookie)
                .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={bnd}"))
                .body(Body::from(body))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{}", String::from_utf8_lossy(&rb));
        assert_eq!(state.db.list_photos(&uf.id)?.len(), 1, "a repeated frame id adds one photo, and wild crops don't crash");

        // Push key unreadable after a secret change: a fresh key, old subscriptions dropped.
        state.db.upsert_push_subscription(&up.id, "https://fcm.googleapis.com/fcm/send/rev30", "p", "a")?;
        state.db.setting_set("push_vapid_private", Some("not-decryptable"))?;
        let (st, _, cb) = send(&app, Request::builder().uri("/api/push/config").header(header::COOKIE, &up_cookie).body(Body::empty()).unwrap()).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(serde_json::from_slice::<Value>(&cb).unwrap()["public_key"].as_str().map(|k| k.len()), Some(87));
        assert!(state.db.list_push_subscriptions(&up.id)?.is_empty());

        assert!(crate::push::endpoint_allowed("https://jmt17.google.com/fcm/send/abc"));
        assert!(!crate::push::endpoint_allowed("https://evilgoogle.com/x"));
        assert!(!crate::push::endpoint_allowed("http://fcm.googleapis.com/x"));
        use crate::metrics::MetricsCollector as M;
        assert_eq!(M::normalize_route("/api/auth/zzz-random"), "/api/auth/*");
        assert_eq!(M::normalize_route("/api/photos/zzz-random"), "/api/photos/*");
        assert_eq!(M::normalize_route("/api/auth/login"), "/api/auth/login");
    }

    // 31. Adoption numbers: in-app browser and home-screen visits are noted (dates only),
    //     and the admin Health page counts people with notifications on.
    {
        let adm = state.db.create_invited_user("rev31-admin@example.com", "Rev Admin", "admin")?;
        let ia = state.db.create_invited_user("rev31-ia@example.com", "Rev Messenger", "user")?;
        let hs = state.db.create_invited_user("rev31-hs@example.com", "Rev Homescreen", "user")?;
        let status = |cookie: String, uri: &str, ua: &str| {
            Request::builder().uri(uri).header(header::COOKIE, cookie).header(header::USER_AGENT, ua).body(Body::empty()).unwrap()
        };
        let messenger = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 Mobile/22B83 [FBAN/MessengerForiOS;FBAV/480.0]";
        let safari = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) Version/18.1 Mobile Safari/604.1";
        let (_, _, before) = send(&app, Request::builder().uri("/api/admin/metrics").header(header::COOKIE, cookie_for(&adm.id)).body(Body::empty()).unwrap()).await;
        let e0 = serde_json::from_slice::<Value>(&before).unwrap()["engagement"].clone();
        assert_eq!(send(&app, status(cookie_for(&ia.id), "/api/auth/status", messenger)).await.0, StatusCode::OK);
        assert_eq!(send(&app, status(cookie_for(&hs.id), "/api/auth/status?app=1", safari)).await.0, StatusCode::OK);
        assert_eq!(send(&app, status(cookie_for(&hs.id), "/api/auth/status", safari)).await.0, StatusCode::OK);
        state.db.upsert_push_subscription(&hs.id, "https://fcm.googleapis.com/fcm/send/rev31", "p", "a")?;
        let (st, _, mb) = send(&app, Request::builder().uri("/api/admin/metrics").header(header::COOKIE, cookie_for(&adm.id)).body(Body::empty()).unwrap()).await;
        assert_eq!(st, StatusCode::OK);
        let e = serde_json::from_slice::<Value>(&mb).unwrap()["engagement"].clone();
        let d = |k: &str| e[k].as_i64().unwrap() - e0[k].as_i64().unwrap();
        assert_eq!(d("people"), 0, "{e}");
        assert_eq!(d("inapp_30d"), 1, "{e}");
        assert_eq!(d("inapp_without_notifications_30d"), 1, "{e}");
        assert_eq!(d("homescreen_30d"), 1, "{e}");
        assert_eq!(d("notifications_on"), 1, "{e}");
        assert!(routes::is_inapp_browser("Mozilla/5.0 (Linux; Android 14) [FB_IAB/Orca-Android;FBAV/480.0]"));
        assert!(routes::is_inapp_browser("Mozilla/5.0 (iPhone) Instagram 350.0"));
        assert!(!routes::is_inapp_browser(safari));
        let (_, _, nb) = send(&app, Request::builder().uri("/api/admin/metrics").header(header::COOKIE, cookie_for(&ia.id)).body(Body::empty()).unwrap()).await;
        assert!(serde_json::from_slice::<Value>(&nb).map(|v| v.get("engagement").is_none()).unwrap_or(true), "non-admins can't read it");
    }

    // 32. Power modes: the manifest carries the battery and plugged-in check-in intervals,
    //     only the slider's steps are accepted, and "plugged in" follows fresh telemetry.
    {
        let ow = state.db.create_invited_user("rev32-owner@example.com", "Rev Owner", "user")?;
        let fr = state.db.create_frame("Rev Power Frame", "", "landscape", 24, true, false, "spectra6_73", false)?;
        state.db.grant_frame_owner(&fr.id, &ow.id, "test")?;
        let oc = cookie_for(&ow.id);
        let manifest = || Request::builder().uri(format!("/api/device/{}/manifest", fr.slug))
            .header(header::AUTHORIZATION, format!("Bearer {}", fr.token)).body(Body::empty()).unwrap();
        let (st, _, mb) = send(&app, manifest()).await;
        assert_eq!(st, StatusCode::OK);
        let m = serde_json::from_slice::<Value>(&mb).unwrap();
        assert_eq!(m["frame"]["checkin_minutes"], 0);
        assert_eq!(m["frame"]["usb_checkin_minutes"], routes::USB_CHECKIN_MINUTES);
        let patch = |body: &'static str| Request::builder().method(Method::PATCH).uri(format!("/api/frames/{}", fr.id))
            .header(header::COOKIE, &oc).header(header::CONTENT_TYPE, "application/json").body(Body::from(body)).unwrap();
        assert_eq!(send(&app, patch(r#"{"checkin_minutes":7}"#)).await.0, StatusCode::BAD_REQUEST);
        let (st, _, ub) = send(&app, patch(r#"{"checkin_minutes":60}"#)).await;
        assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&ub));
        let (_, _, mb) = send(&app, manifest()).await;
        assert_eq!(serde_json::from_slice::<Value>(&mb).unwrap()["frame"]["checkin_minutes"], 60);

        let tele = |usb: bool| Request::builder().method(Method::POST).uri(format!("/api/device/{}/telemetry", fr.slug))
            .header(header::AUTHORIZATION, format!("Bearer {}", fr.token)).header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(format!(r#"{{"battery_pct":80,"battery_mv":4050,"usb_power":{usb},"wake_reason":"checkin"}}"#))).unwrap();
        let plugged = |app: Router| { let oc = oc.clone(); let id = fr.id.clone(); async move {
            let (_, _, lb) = send(&app, Request::builder().uri("/api/frames").header(header::COOKIE, oc).body(Body::empty()).unwrap()).await;
            let v = serde_json::from_slice::<Value>(&lb).unwrap();
            let list = v.as_array().cloned().or_else(|| v["frames"].as_array().cloned()).unwrap_or_default();
            list.iter().find(|f| f["id"] == id.as_str()).map(|f| f["plugged_in"].clone()).unwrap_or(Value::Null)
        }};
        assert_eq!(send(&app, tele(true)).await.0, StatusCode::OK);
        assert_eq!(plugged(app.clone()).await, true);
        let f = state.db.get_frame(&fr.id)?.unwrap();
        assert!(routes::frame_plugged_in(&f));
        let mut old = f.clone();
        old.last_seen_at = Some((chrono::Utc::now() - chrono::Duration::hours(2)).to_rfc3339());
        assert!(!routes::frame_plugged_in(&old), "a stale USB flag isn't 'plugged in'");
        assert_eq!(send(&app, tele(false)).await.0, StatusCode::OK);
        assert_eq!(plugged(app.clone()).await, false);
    }

    let _ = std::fs::remove_dir_all(&tmp_root);
    println!("FrameHub Rust self-test & security suite: ALL 32 SUITES PASSED");
    Ok(())
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn full_functional_and_security_suite() {
        crate::run_self_tests().await.expect("self tests failed");
    }
}
