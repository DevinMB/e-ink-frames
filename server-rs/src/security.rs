//! Defense-in-depth HTTP security middleware:
//! 1. Strict Security Headers (CSP, HSTS, X-Frame-Options, nosniff, Referrer-Policy, Permissions-Policy, COOP)
//! 2. Cross-Site Request Forgery (CSRF) Origin / Sec-Fetch-Site verification on mutating browser requests
//! 3. Per-IP sliding-window / token-bucket rate limiters (login & claim-code brute-force lockout, upload, social, general API)

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Method, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::AppState;

const CSP_POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; font-src 'self' https://fonts.gstatic.com; img-src 'self' data: blob: https://*.googleusercontent.com https://*.ggpht.com; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; object-src 'none'; form-action 'self'";

/// Most keys tracked before idle ones are dropped. Brute-force buckets ("sensitive:") are
/// never evicted early, so flooding the limiter can't reset someone's login lockout.
const MAX_LIMITER_KEYS: usize = 20_000;

#[derive(Clone)]
pub struct RateLimiter {
    // key -> (that bucket's own window, request times)
    buckets: Arc<Mutex<HashMap<String, (Duration, Vec<Instant>)>>>,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl RateLimiter {
    pub fn new() -> Self {
        Self {
            buckets: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Returns true if allowed, false if rate-limited.
    pub fn check(&self, key: &str, max_requests: usize, window: Duration) -> bool {
        let now = Instant::now();
        let mut map = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > MAX_LIMITER_KEYS {
            // Expire each bucket by its own window (never the caller's).
            map.retain(|_, (w, ts)| {
                ts.retain(|&t| now.duration_since(t) < *w);
                !ts.is_empty()
            });
            // Still too many live keys: drop the least recently used non-sensitive ones.
            if map.len() > MAX_LIMITER_KEYS {
                let mut idle: Vec<(Instant, String)> = map
                    .iter()
                    .filter(|(k, _)| !k.starts_with("sensitive:"))
                    .map(|(k, (_, ts))| (ts.last().copied().unwrap_or(now), k.clone()))
                    .collect();
                idle.sort();
                let excess = map.len() - MAX_LIMITER_KEYS / 2;
                for (_, k) in idle.into_iter().take(excess) {
                    map.remove(&k);
                }
            }
        }
        let (w, entries) = map.entry(key.to_string()).or_insert_with(|| (window, Vec::new()));
        *w = window;
        entries.retain(|&t| now.duration_since(t) < window);
        if entries.len() >= max_requests {
            return false;
        }
        entries.push(now);
        true
    }
}

/// Is the TCP peer our own reverse proxy (the Cloudflare tunnel container)? Only then is
/// its cf-connecting-ip header believable; anyone on the LAN reaching the published port
/// could otherwise send a made-up one. Default: loopback and Docker's 172.16.0.0/12.
/// Override with TRUSTED_PROXY_NETS="172.18.0.0/16,127.0.0.0/8". No peer = in-process.
pub fn is_trusted_proxy(peer: Option<std::net::SocketAddr>) -> bool {
    let Some(p) = peer else { return true };
    let ip = match p.ip() {
        std::net::IpAddr::V6(v) => match v.to_ipv4_mapped() {
            Some(m) => std::net::IpAddr::V4(m),
            None => return v.is_loopback(),
        },
        v4 => v4,
    };
    let std::net::IpAddr::V4(v4) = ip else { return false };
    if v4.is_loopback() {
        return true;
    }
    let nets = std::env::var("TRUSTED_PROXY_NETS").unwrap_or_else(|_| "172.16.0.0/12".to_string());
    nets.split(',').any(|cidr| {
        let mut it = cidr.trim().split('/');
        let (Some(base), Some(bits)) = (it.next(), it.next()) else { return false };
        let (Ok(base), Ok(bits)) = (base.parse::<std::net::Ipv4Addr>(), bits.parse::<u32>()) else { return false };
        if bits > 32 {
            return false;
        }
        let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
        (u32::from(v4) & mask) == (u32::from(base) & mask)
    })
}

/// The client's address for rate limits and logs: Cloudflare's header when the request
/// really came through the tunnel, otherwise the TCP peer itself.
pub fn client_ip(headers: &HeaderMap, peer: Option<std::net::SocketAddr>) -> String {
    if is_trusted_proxy(peer) {
        if let Some(ip) = headers.get("cf-connecting-ip").and_then(|v| v.to_str().ok()) {
            let t = ip.trim();
            if !t.is_empty() && t.len() <= 64 {
                return t.to_string();
            }
        }
    }
    peer.map(|p| p.ip().to_string()).unwrap_or_else(|| "direct".to_string())
}

pub fn is_https(headers: &HeaderMap, public_base: &str) -> bool {
    if public_base.to_ascii_lowercase().starts_with("https://") {
        return true;
    }
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.eq_ignore_ascii_case("https"))
        .unwrap_or(false)
}

fn origin_matches_host(origin: &str, host: &str) -> bool {
    let stripped = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
        .unwrap_or("");
    let origin_host = stripped.split('/').next().unwrap_or("");
    !origin_host.is_empty() && origin_host.eq_ignore_ascii_case(host)
}

/// Who sent a request, in a few plain words, for the admin's Recent events.
pub fn event_origin(headers: &HeaderMap, peer: Option<std::net::SocketAddr>, path: &str) -> crate::metrics::EventOrigin {
    let hv = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").trim().to_string();
    let ua = hv("user-agent");
    let lower = ua.to_ascii_lowercase();
    let bot = ["bot", "crawl", "spider", "curl", "wget", "python", "go-http", "zgrab", "masscan", "scanner", "nmap", "httpclient", "okhttp", "java/", "libwww", "nuclei", "headless"]
        .iter()
        .find(|t| lower.contains(*t));
    let agent = if ua.is_empty() {
        "no browser".to_string()
    } else if let Some(t) = bot {
        format!("bot ({t})")
    } else {
        crate::routes::short_agent(&ua)
    };
    let ip = client_ip(headers, peer);
    let country: String = hv("cf-ipcountry").chars().filter(|c| c.is_ascii_alphabetic()).take(2).collect();
    crate::metrics::EventOrigin {
        path: path.chars().filter(|c| !c.is_control()).take(80).collect(),
        via: if is_home_network(headers, peer) { "home".into() } else { "internet".into() },
        country,
        ip: ip.chars().take(45).collect(),
        agent,
    }
}

pub async fn security_middleware(
    State(state): State<Arc<AppState>>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let started = Instant::now();
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let headers = req.headers().clone();
    let peer = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0);
    let ip = client_ip(&headers, peer);
    let https = is_https(&headers, &state.cfg.public_base_url());

    // 1. CSRF defense on state-changing browser API endpoints (device Bearer endpoints are exempt)
    let is_mutating = matches!(method, Method::POST | Method::PUT | Method::PATCH | Method::DELETE);
    let is_device_api = path.starts_with("/api/device/");
    if is_mutating && !is_device_api {
        // Reject explicit cross-site fetch metadata headers
        if let Some(sfs) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
            if sfs.eq_ignore_ascii_case("cross-site") {
                state.metrics.record_csrf_block(&path, "Cross-site Sec-Fetch-Site blocked", event_origin(&headers, peer, &path));
                state.metrics.record_request(method.as_str(), &path, 403, started.elapsed().as_millis() as u64);
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({"detail": "Cross-site request blocked"})),
                )
                    .into_response();
            }
        }
        // When Origin is sent by browsers, enforce exact match against Host or PUBLIC_BASE_URL
        if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
            let host = headers
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let pub_base = state.cfg.public_base_url();
            let matches_host = !host.is_empty() && origin_matches_host(origin, host);
            let matches_pub = !pub_base.is_empty()
                && origin
                    .trim_end_matches('/')
                    .eq_ignore_ascii_case(pub_base.trim_end_matches('/'));
            if !matches_host && !matches_pub {
                state.metrics.record_csrf_block(&path, "Origin mismatch CSRF blocked", event_origin(&headers, peer, &path));
                state.metrics.record_request(method.as_str(), &path, 403, started.elapsed().as_millis() as u64);
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({"detail": "Origin mismatch (CSRF protection)"})),
                )
                    .into_response();
            }
        }
    }

    // 2. Per-IP Rate Limiting (strict brute-force protection on login, claim codes & invite links!)
    if !state.disable_rate_limit {
        let limited = if path == "/api/auth/login" || path == "/api/frames/adopt" {
            !state
                .limiter
                .check(&format!("sensitive:{path}:{ip}"), 8, Duration::from_secs(300))
        } else if path.starts_with("/invite/") {
            // Single shared bucket per IP across ALL /invite/* guesses (prevents per-token bucket bypass)
            !state
                .limiter
                .check(&format!("sensitive:/invite:{ip}"), 8, Duration::from_secs(300))
        } else if path == "/api/photos/upload" || path == "/api/photos/preview" || path.ends_with("/friend-drop") {
            !state
                .limiter
                .check(&format!("upload:{ip}"), 30, Duration::from_secs(60))
        } else if path.starts_with("/api/friends") || path.contains("/notes") {
            !state
                .limiter
                .check(&format!("social:{ip}"), 45, Duration::from_secs(60))
        } else if path.starts_with("/api/") {
            !state
                .limiter
                .check(&format!("api:{ip}"), 240, Duration::from_secs(60))
        } else {
            false
        };

        if limited {
            state.metrics.record_rate_limit(&path, event_origin(&headers, peer, &path));
            state.metrics.record_request(method.as_str(), &path, 429, started.elapsed().as_millis() as u64);
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, HeaderValue::from_static("60"))],
                Json(json!({"detail": "Too many requests — please wait a moment and try again"})),
            )
                .into_response();
        }
    }

    let mut resp = next.run(req).await;
    let status_u16 = resp.status().as_u16();
    // Refused requests go in Recent events with who sent them. Device check-ins and the
    // signed-out status probe are routine, so they're left out.
    if matches!(status_u16, 401 | 403 | 404)
        && !is_device_api
        && path != "/api/auth/status"
        && path != "/favicon.ico"
    {
        state
            .metrics
            .record_refused(method.as_str(), &path, status_u16, event_origin(&headers, peer, &path));
    }
    let elapsed_ms = started.elapsed().as_millis() as u64;
    state
        .metrics
        .record_request(method.as_str(), &path, status_u16, elapsed_ms);

    // Server errors are kept in the database so they're still there after a restart.
    // 503 is our own "not set up" answer (no Google sign-in, no firmware built), not a failure.
    if status_u16 >= 500 && status_u16 != 503 {
        let group = crate::metrics::MetricsCollector::normalize_route(&path);
        state.db.ops_add("error", "", &format!("{method} {group} failed ({status_u16})"));
    }

    // If Admin Usage Diary is ON, record mutating browser actions & API errors (route + status + ms only, NEVER bodies/secrets!)
    if state.diary_is_on()
        && path.starts_with("/api/")
        && !path.starts_with("/api/usage")
        && !is_device_api
        && (is_mutating || status_u16 >= 400)
    {
        let group = crate::metrics::MetricsCollector::normalize_route(&path);
        let app_page: String = headers
            .get("x-app-page")
            .and_then(|v| v.to_str().ok())
            .map(|s| {
                s.chars()
                    .filter(|c| c.is_ascii_graphic() || *c == ' ')
                    .take(120)
                    .collect()
            })
            .unwrap_or_default();
        let _ = state.db.diary_record(
            "action",
            &app_page,
            &format!("{} {}", method.as_str(), group),
            &status_u16.to_string(),
            Some(elapsed_ms as i64),
            "",
        );
    }
    let h = resp.headers_mut();
    h.insert(
        header::HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(CSP_POLICY),
    );
    h.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("DENY"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    h.insert(
        header::HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static("camera=(), microphone=(), geolocation=(), payment=(), usb=(self), serial=(self)"),
    );
    h.insert(
        header::HeaderName::from_static("cross-origin-opener-policy"),
        HeaderValue::from_static("same-origin"),
    );
    if https {
        h.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000; includeSubDomains"),
        );
    }
    resp
}

/// Headers that mean the request came through Cloudflare or another proxy rather than
/// straight from a device on the home network.
const PROXY_HEADERS: [&str; 6] = ["cf-connecting-ip", "cf-ray", "cf-visitor", "x-forwarded-for", "x-real-ip", "forwarded"];

/// True for private, loopback, and link-local addresses (IPv4, IPv6, and IPv4-mapped IPv6).
pub fn is_private_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => v.is_private() || v.is_loopback() || v.is_link_local(),
        std::net::IpAddr::V6(v) => {
            if let Some(m) = v.to_ipv4_mapped() {
                return m.is_private() || m.is_loopback() || m.is_link_local();
            }
            let first = v.segments()[0];
            v.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

/// A direct connection from the home network: the TCP peer (not a header) is a private
/// address, and nothing says it was relayed through the Cloudflare tunnel or a proxy.
/// The tunnel itself connects from a private Docker address, which is why the header
/// check matters. Set PASSWORD_LOGIN_ANYWHERE=1 to turn this restriction off.
pub fn is_home_network(headers: &HeaderMap, peer: Option<std::net::SocketAddr>) -> bool {
    if std::env::var("PASSWORD_LOGIN_ANYWHERE").map(|v| v == "1").unwrap_or(false) {
        return true;
    }
    if PROXY_HEADERS.iter().any(|h| headers.contains_key(*h)) {
        return false;
    }
    peer.map(|p| is_private_ip(p.ip())).unwrap_or(false)
}

#[cfg(test)]
mod home_network_tests {
    use super::*;
    use axum::http::HeaderValue;
    use std::net::SocketAddr;

    fn peer(s: &str) -> Option<SocketAddr> {
        Some(s.parse().unwrap())
    }

    #[test]
    fn only_direct_private_connections_count() {
        let none = HeaderMap::new();
        assert!(is_home_network(&none, peer("10.0.0.20:5000")));
        assert!(is_home_network(&none, peer("172.20.0.5:5000")));
        assert!(is_home_network(&none, peer("127.0.0.1:5000")));
        assert!(is_home_network(&none, peer("[fd00::12]:5000")));
        assert!(is_home_network(&none, peer("[::ffff:10.0.0.9]:5000")));
        assert!(!is_home_network(&none, peer("203.0.113.9:5000")), "public address");
        assert!(!is_home_network(&none, peer("[2001:db8::1]:5000")), "public IPv6");
        assert!(!is_home_network(&none, None), "unknown peer");
        // Cloudflare's header is believed only from our own proxy.
        let mut cf = HeaderMap::new();
        cf.insert("cf-connecting-ip", HeaderValue::from_static("203.0.113.9"));
        assert_eq!(client_ip(&cf, peer("172.18.0.3:4000")), "203.0.113.9");
        assert_eq!(client_ip(&cf, peer("10.20.30.50:4000")), "10.20.30.50", "LAN device can't pick its IP");
        assert_eq!(client_ip(&HeaderMap::new(), peer("10.20.30.51:4000")), "10.20.30.51", "each LAN device its own bucket");
        for h in PROXY_HEADERS {
            let mut hm = HeaderMap::new();
            hm.insert(h, HeaderValue::from_static("203.0.113.9"));
            assert!(!is_home_network(&hm, peer("172.20.0.5:5000")), "relayed via {h}");
        }
    }
}

#[cfg(test)]
mod limiter_tests {
    use super::*;

    #[test]
    fn flooding_keeps_login_lockouts() {
        let rl = RateLimiter::new();
        let login = "sensitive:/api/auth/login:10.20.30.9";
        for _ in 0..8 {
            assert!(rl.check(login, 8, Duration::from_secs(300)));
        }
        for i in 0..(MAX_LIMITER_KEYS + 50) {
            rl.check(&format!("api:filler-{i}"), 240, Duration::from_secs(60));
        }
        assert!(!rl.check(login, 8, Duration::from_secs(300)), "still locked out");
        assert!(rl.buckets.lock().unwrap().len() <= MAX_LIMITER_KEYS + 1);
    }
}
