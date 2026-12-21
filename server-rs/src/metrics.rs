//! Real-time in-memory observability & Prometheus telemetry engine for FrameHub.
//! Zero external metrics crate dependencies, lock-free atomic counters, bounded ring buffers,
//! and strict secret-free event logging.

use chrono::Utc;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const LATENCY_WINDOW: usize = 1000;
const MINUTE_BUCKETS: usize = 60;
const RECENT_EVENTS_MAX: usize = 50;

#[derive(Clone, Debug, Serialize)]
pub struct MinuteBucket {
    pub minute_epoch: i64,
    pub label: String,
    pub requests: u64,
    pub errors: u64,
    pub device_syncs: u64,
    pub latency_sum_ms: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct RouteStat {
    pub route: String,
    pub requests: u64,
    pub errors: u64,
    pub avg_ms: f64,
    pub max_ms: u64,
}

#[derive(Clone, Debug)]
struct RouteAccum {
    requests: u64,
    errors: u64,
    latency_sum_ms: u64,
    max_ms: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ObsEvent {
    pub ts: String,
    pub category: String, // "security" | "error" | "device" | "photo" | "auth"
    pub severity: String, // "info" | "warn" | "error"
    pub route: String,
    pub status: u16,
    pub detail: String,
    /// Who sent a refused request (admin-only view, memory only, cleared on restart).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<EventOrigin>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct EventOrigin {
    /// Exact path asked for (no query string).
    pub path: String,
    /// "home" (direct on the LAN) or "internet" (through Cloudflare).
    pub via: String,
    /// Two-letter country from Cloudflare, when known.
    pub country: String,
    pub ip: String,
    /// "iPhone · Safari", "bot (curl)", "no browser"...
    pub agent: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct LiveMetricsSnapshot {
    pub uptime_seconds: u64,
    pub process_rss_bytes: u64,
    pub requests_total: u64,
    pub status_2xx: u64,
    pub status_3xx: u64,
    pub status_4xx: u64,
    pub status_5xx: u64,
    pub rate_limited_total: u64,
    pub csrf_blocked_total: u64,
    pub auth_failures_total: u64,
    pub latency_avg_ms: f64,
    pub latency_p50_ms: u64,
    pub latency_p95_ms: u64,
    pub latency_p99_ms: u64,
    pub dither_jobs_total: u64,
    pub dither_errors_total: u64,
    pub dither_avg_ms: f64,
    pub dither_last_ms: u64,
    pub bytes_ingested_total: u64,
    pub bytes_eink_gz_total: u64,
    pub device_manifest_syncs_total: u64,
    pub device_photo_downloads_total: u64,
    pub device_ota_downloads_total: u64,
    pub device_telemetry_pings_total: u64,
    pub timeline_60m: Vec<MinuteBucket>,
    pub routes: Vec<RouteStat>,
    pub recent_events: Vec<ObsEvent>,
}

pub struct MetricsCollector {
    started_at: Instant,
    requests_total: AtomicU64,
    status_2xx: AtomicU64,
    status_3xx: AtomicU64,
    status_4xx: AtomicU64,
    status_5xx: AtomicU64,
    rate_limited_total: AtomicU64,
    csrf_blocked_total: AtomicU64,
    auth_failures_total: AtomicU64,
    dither_jobs_total: AtomicU64,
    dither_errors_total: AtomicU64,
    dither_total_ms: AtomicU64,
    dither_last_ms: AtomicU64,
    bytes_ingested_total: AtomicU64,
    bytes_eink_gz_total: AtomicU64,
    device_manifest_syncs_total: AtomicU64,
    device_photo_downloads_total: AtomicU64,
    device_ota_downloads_total: AtomicU64,
    device_telemetry_pings_total: AtomicU64,
    latencies: Mutex<VecDeque<u64>>,
    minute_buckets: Mutex<VecDeque<MinuteBucket>>,
    routes: Mutex<HashMap<String, RouteAccum>>,
    events: Mutex<VecDeque<ObsEvent>>,
}

impl Default for MetricsCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl MetricsCollector {
    pub fn new() -> Self {
        Self {
            started_at: Instant::now(),
            requests_total: AtomicU64::new(0),
            status_2xx: AtomicU64::new(0),
            status_3xx: AtomicU64::new(0),
            status_4xx: AtomicU64::new(0),
            status_5xx: AtomicU64::new(0),
            rate_limited_total: AtomicU64::new(0),
            csrf_blocked_total: AtomicU64::new(0),
            auth_failures_total: AtomicU64::new(0),
            dither_jobs_total: AtomicU64::new(0),
            dither_errors_total: AtomicU64::new(0),
            dither_total_ms: AtomicU64::new(0),
            dither_last_ms: AtomicU64::new(0),
            bytes_ingested_total: AtomicU64::new(0),
            bytes_eink_gz_total: AtomicU64::new(0),
            device_manifest_syncs_total: AtomicU64::new(0),
            device_photo_downloads_total: AtomicU64::new(0),
            device_ota_downloads_total: AtomicU64::new(0),
            device_telemetry_pings_total: AtomicU64::new(0),
            latencies: Mutex::new(VecDeque::with_capacity(LATENCY_WINDOW)),
            minute_buckets: Mutex::new(VecDeque::with_capacity(MINUTE_BUCKETS)),
            routes: Mutex::new(HashMap::new()),
            events: Mutex::new(VecDeque::with_capacity(RECENT_EVENTS_MAX)),
        }
    }

    pub fn normalize_route(path: &str) -> String {
        if path == "/health" || path == "/api/health" {
            "/health".to_string()
        } else if path == "/metrics" {
            "/metrics".to_string()
        } else if path.starts_with("/api/device/") {
            if path.ends_with("/manifest") {
                "/api/device/:slug/manifest".to_string()
            } else if path.ends_with("/telemetry") {
                "/api/device/:slug/telemetry".to_string()
            } else if path.ends_with("/firmware.bin") {
                "/api/device/:slug/firmware.bin".to_string()
            } else {
                "/api/device/:slug/photos/*".to_string()
            }
        } else if path.starts_with("/api/photos/") {
            match path {
                "/api/photos/upload" | "/api/photos/preview" => path.to_string(),
                _ => "/api/photos/*".to_string(),
            }
        } else if path.starts_with("/api/frames/") && path.contains("/photos") {
            "/api/frames/:id/photos".to_string()
        } else if path.starts_with("/api/frames/") && path.contains("/notes") {
            "/api/frames/:id/notes".to_string()
        } else if path.starts_with("/api/frames/") && path.ends_with("/wifi") {
            "/api/frames/:id/wifi".to_string()
        } else if path.starts_with("/api/frames") {
            "/api/frames".to_string()
        } else if path.starts_with("/api/admin/metrics") {
            "/api/admin/metrics".to_string()
        } else if path.starts_with("/api/admin/") {
            "/api/admin/*".to_string()
        } else if path.starts_with("/api/auth/") {
            // Known auth routes keep their own row; anything else shares one (bounded).
            match path {
                "/api/auth/status" | "/api/auth/login" | "/api/auth/logout" | "/api/auth/google/start"
                | "/api/auth/google/callback" | "/api/auth/tour" | "/api/auth/me" => path.to_string(),
                _ => "/api/auth/*".to_string(),
            }
        } else if path.starts_with("/api/friends") || path.starts_with("/api/notes/") {
            "/api/social/*".to_string()
        } else if path.starts_with("/api/firmware/") {
            "/api/firmware/*".to_string()
        } else if path.starts_with("/invite/") {
            "/invite/:token".to_string()
        } else if path.starts_with("/media/") {
            "/media/*".to_string()
        } else if path.starts_with("/static/") || path == "/" || path == "/sw.js" || path == "/manifest.webmanifest" {
            "static/ui".to_string()
        } else {
            "/other".to_string()
        }
    }

    pub fn record_request(&self, method: &str, path: &str, status: u16, elapsed_ms: u64) {
        self.requests_total.fetch_add(1, Ordering::Relaxed);
        match status {
            200..=299 => {
                self.status_2xx.fetch_add(1, Ordering::Relaxed);
            }
            300..=399 => {
                self.status_3xx.fetch_add(1, Ordering::Relaxed);
            }
            400..=499 => {
                self.status_4xx.fetch_add(1, Ordering::Relaxed);
            }
            _ => {
                self.status_5xx.fetch_add(1, Ordering::Relaxed);
            }
        }

        let is_error = status >= 400;
        let is_device = path.starts_with("/api/device/");
        let group = Self::normalize_route(path);

        if status == 401 || (status == 403 && (path.starts_with("/api/") || path.starts_with("/invite/"))) {
            self.auth_failures_total.fetch_add(1, Ordering::Relaxed);
        }

        // Record latency ring buffer
        {
            let mut lats = self.latencies.lock().unwrap_or_else(|e| e.into_inner());
            if lats.len() >= LATENCY_WINDOW {
                lats.pop_front();
            }
            lats.push_back(elapsed_ms);
        }

        // Record per-minute bucket
        let now_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let minute_epoch = (now_sec / 60) * 60;
        {
            let mut buckets = self.minute_buckets.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(last) = buckets.back_mut() {
                if last.minute_epoch == minute_epoch {
                    last.requests += 1;
                    if is_error {
                        last.errors += 1;
                    }
                    if is_device {
                        last.device_syncs += 1;
                    }
                    last.latency_sum_ms += elapsed_ms;
                } else {
                    if buckets.len() >= MINUTE_BUCKETS {
                        buckets.pop_front();
                    }
                    buckets.push_back(MinuteBucket {
                        minute_epoch,
                        label: Utc::now().format("%H:%M").to_string(),
                        requests: 1,
                        errors: u64::from(is_error),
                        device_syncs: u64::from(is_device),
                        latency_sum_ms: elapsed_ms,
                    });
                }
            } else {
                buckets.push_back(MinuteBucket {
                    minute_epoch,
                    label: Utc::now().format("%H:%M").to_string(),
                    requests: 1,
                    errors: u64::from(is_error),
                    device_syncs: u64::from(is_device),
                    latency_sum_ms: elapsed_ms,
                });
            }
        }

        // Record route group breakdown (bounded to normalized groups)
        {
            let mut map = self.routes.lock().unwrap_or_else(|e| e.into_inner());
            let acc = map.entry(group.clone()).or_insert(RouteAccum {
                requests: 0,
                errors: 0,
                latency_sum_ms: 0,
                max_ms: 0,
            });
            acc.requests += 1;
            if is_error {
                acc.errors += 1;
            }
            acc.latency_sum_ms += elapsed_ms;
            if elapsed_ms > acc.max_ms {
                acc.max_ms = elapsed_ms;
            }
        }

        // Record notable events automatically (5xx or 401/403 on protected routes)
        if status >= 500 {
            self.push_event(
                "error",
                "error",
                &group,
                status,
                &format!("{method} server error ({elapsed_ms} ms)"),
            );
        }
    }

    pub fn record_rate_limit(&self, path: &str, origin: EventOrigin) {
        self.rate_limited_total.fetch_add(1, Ordering::Relaxed);
        let group = Self::normalize_route(path);
        self.push_event_from("security", "warn", &group, 429, "Rate limit triggered", Some(origin));
    }

    pub fn record_csrf_block(&self, path: &str, reason: &str, origin: EventOrigin) {
        self.csrf_blocked_total.fetch_add(1, Ordering::Relaxed);
        let group = Self::normalize_route(path);
        self.push_event_from("security", "warn", &group, 403, reason, Some(origin));
    }

    /// A refused request (not signed in, not allowed, or a path that doesn't exist).
    pub fn record_refused(&self, method: &str, path: &str, status: u16, origin: EventOrigin) {
        let group = Self::normalize_route(path);
        let what = match status {
            401 => "not signed in",
            403 => "not allowed",
            404 => "no such page",
            _ => "refused",
        };
        let category = if status == 404 { "probe" } else { "auth" };
        self.push_event_from(category, "warn", &group, status, &format!("{method} {what}"), Some(origin));
    }

    pub fn record_dither(&self, elapsed_ms: u64, in_bytes: usize, out_gz_bytes: usize, ok: bool) {
        if ok {
            self.dither_jobs_total.fetch_add(1, Ordering::Relaxed);
            self.dither_total_ms.fetch_add(elapsed_ms, Ordering::Relaxed);
            self.dither_last_ms.store(elapsed_ms, Ordering::Relaxed);
            self.bytes_ingested_total
                .fetch_add(in_bytes as u64, Ordering::Relaxed);
            self.bytes_eink_gz_total
                .fetch_add(out_gz_bytes as u64, Ordering::Relaxed);
        } else {
            self.dither_errors_total.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn record_device_manifest(&self, slug: &str) {
        self.device_manifest_syncs_total
            .fetch_add(1, Ordering::Relaxed);
        self.push_event(
            "device",
            "info",
            "/api/device/:slug/manifest",
            200,
            &format!("Frame '{slug}' synced manifest"),
        );
    }

    pub fn record_device_photo_download(&self) {
        self.device_photo_downloads_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_device_ota(&self, slug: &str, board: &str) {
        self.device_ota_downloads_total
            .fetch_add(1, Ordering::Relaxed);
        self.push_event(
            "device",
            "info",
            "/api/device/:slug/firmware.bin",
            200,
            &format!("OTA firmware served to '{slug}' ({board})"),
        );
    }

    pub fn record_device_telemetry(&self, slug: &str, battery_pct: Option<i64>, rssi: Option<i64>) {
        self.device_telemetry_pings_total
            .fetch_add(1, Ordering::Relaxed);
        let batt = battery_pct
            .map(|b| format!("{b}%"))
            .unwrap_or_else(|| "—".to_string());
        let sig = rssi
            .map(|r| format!("{r} dBm"))
            .unwrap_or_else(|| "—".to_string());
        self.push_event(
            "device",
            "info",
            "/api/device/:slug/telemetry",
            200,
            &format!("Telemetry '{slug}': bat {batt}, Wi-Fi {sig}"),
        );
    }

    pub fn push_event(&self, category: &str, severity: &str, route: &str, status: u16, detail: &str) {
        self.push_event_from(category, severity, route, status, detail, None);
    }

    pub fn push_event_from(
        &self,
        category: &str,
        severity: &str,
        route: &str,
        status: u16,
        detail: &str,
        origin: Option<EventOrigin>,
    ) {
        let mut evs = self.events.lock().unwrap_or_else(|e| e.into_inner());
        if evs.len() >= RECENT_EVENTS_MAX {
            evs.pop_back();
        }
        evs.push_front(ObsEvent {
            ts: Utc::now().to_rfc3339(),
            category: category.to_string(),
            severity: severity.to_string(),
            route: route.to_string(),
            status,
            detail: detail.chars().take(120).collect(),
            origin,
        });
    }

    pub fn snapshot(&self) -> LiveMetricsSnapshot {
        let lats_vec: Vec<u64> = {
            let l = self.latencies.lock().unwrap_or_else(|e| e.into_inner());
            let mut v: Vec<u64> = l.iter().copied().collect();
            v.sort_unstable();
            v
        };
        let latency_avg_ms = if lats_vec.is_empty() {
            0.0
        } else {
            let sum: u64 = lats_vec.iter().sum();
            ((sum as f64 / lats_vec.len() as f64) * 10.0).round() / 10.0
        };
        let pct = |p: f64| -> u64 {
            if lats_vec.is_empty() {
                return 0;
            }
            let idx = (((lats_vec.len() - 1) as f64) * p).round() as usize;
            lats_vec[idx.min(lats_vec.len() - 1)]
        };

        let dither_jobs = self.dither_jobs_total.load(Ordering::Relaxed);
        let dither_total_ms = self.dither_total_ms.load(Ordering::Relaxed);
        let dither_avg_ms = if dither_jobs == 0 {
            0.0
        } else {
            ((dither_total_ms as f64 / dither_jobs as f64) * 10.0).round() / 10.0
        };

        // Build contiguous 30-minute timeline (last 30 minutes ending now, filled with 0s for quiet minutes)
        let now_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let cur_min = (now_sec / 60) * 60;
        let bucket_map: HashMap<i64, MinuteBucket> = {
            let b = self.minute_buckets.lock().unwrap_or_else(|e| e.into_inner());
            b.iter().map(|m| (m.minute_epoch, m.clone())).collect()
        };
        let mut timeline_60m = Vec::with_capacity(30);
        for offset in (0..30).rev() {
            let me = cur_min - offset * 60;
            if let Some(found) = bucket_map.get(&me) {
                timeline_60m.push(found.clone());
            } else {
                let dt = chrono::DateTime::from_timestamp(me, 0)
                    .map(|d| d.format("%H:%M").to_string())
                    .unwrap_or_default();
                timeline_60m.push(MinuteBucket {
                    minute_epoch: me,
                    label: dt,
                    requests: 0,
                    errors: 0,
                    device_syncs: 0,
                    latency_sum_ms: 0,
                });
            }
        }

        let mut routes: Vec<RouteStat> = {
            let map = self.routes.lock().unwrap_or_else(|e| e.into_inner());
            map.iter()
                .map(|(k, v)| RouteStat {
                    route: k.clone(),
                    requests: v.requests,
                    errors: v.errors,
                    avg_ms: if v.requests == 0 {
                        0.0
                    } else {
                        ((v.latency_sum_ms as f64 / v.requests as f64) * 10.0).round() / 10.0
                    },
                    max_ms: v.max_ms,
                })
                .collect()
        };
        routes.sort_by(|a, b| b.requests.cmp(&a.requests));

        let recent_events: Vec<ObsEvent> = {
            let evs = self.events.lock().unwrap_or_else(|e| e.into_inner());
            evs.iter().cloned().collect()
        };

        LiveMetricsSnapshot {
            uptime_seconds: self.started_at.elapsed().as_secs(),
            process_rss_bytes: read_process_rss_bytes(),
            requests_total: self.requests_total.load(Ordering::Relaxed),
            status_2xx: self.status_2xx.load(Ordering::Relaxed),
            status_3xx: self.status_3xx.load(Ordering::Relaxed),
            status_4xx: self.status_4xx.load(Ordering::Relaxed),
            status_5xx: self.status_5xx.load(Ordering::Relaxed),
            rate_limited_total: self.rate_limited_total.load(Ordering::Relaxed),
            csrf_blocked_total: self.csrf_blocked_total.load(Ordering::Relaxed),
            auth_failures_total: self.auth_failures_total.load(Ordering::Relaxed),
            latency_avg_ms,
            latency_p50_ms: pct(0.50),
            latency_p95_ms: pct(0.95),
            latency_p99_ms: pct(0.99),
            dither_jobs_total: dither_jobs,
            dither_errors_total: self.dither_errors_total.load(Ordering::Relaxed),
            dither_avg_ms,
            dither_last_ms: self.dither_last_ms.load(Ordering::Relaxed),
            bytes_ingested_total: self.bytes_ingested_total.load(Ordering::Relaxed),
            bytes_eink_gz_total: self.bytes_eink_gz_total.load(Ordering::Relaxed),
            device_manifest_syncs_total: self.device_manifest_syncs_total.load(Ordering::Relaxed),
            device_photo_downloads_total: self.device_photo_downloads_total.load(Ordering::Relaxed),
            device_ota_downloads_total: self.device_ota_downloads_total.load(Ordering::Relaxed),
            device_telemetry_pings_total: self.device_telemetry_pings_total.load(Ordering::Relaxed),
            timeline_60m,
            routes,
            recent_events,
        }
    }
}

/// Read current resident set size (RSS) in bytes on Linux without spawning external processes.
fn read_process_rss_bytes() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(content) = std::fs::read_to_string("/proc/self/statm") {
            if let Some(pages_str) = content.split_whitespace().nth(1) {
                if let Ok(pages) = pages_str.parse::<u64>() {
                    return pages * 4096;
                }
            }
        }
    }
    0
}
