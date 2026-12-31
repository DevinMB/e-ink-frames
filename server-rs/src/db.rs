//! Parameterized SQLite WAL database layer (100% drop-in compatible with existing FrameHub DBs).

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

use crate::config::AppConfig;
use crate::crypto;

pub const MAX_WIFI_NETWORKS: usize = 5;
const ADOPTION_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

/// Enough history for the drain rate (14 days, plus the settling time after a charge). Used
/// for every check-in and the frame list; only a frame's own page looks back further.
const BATTERY_RATE_DAYS: i64 = 15;

/// Keeps at most about `max` evenly spaced points, always including the newest. A frame that
/// lives on USB power reports often enough to pile up tens of thousands.
fn thin<T>(points: Vec<T>, max: usize) -> Vec<T> {
    let step = points.len().div_ceil(max).max(1);
    let last = points.len().saturating_sub(1);
    points.into_iter().enumerate().filter(|(i, _)| (last - i) % step == 0).map(|(_, p)| p).collect()
}

#[derive(Clone, Debug, Serialize)]
pub struct TelemetrySample {
    pub battery_pct: Option<i64>,
    pub battery_mv: Option<i64>,
    pub rssi: Option<i64>,
    pub recorded_at: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct FrameHealthRow {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub status: String, // "online" | "overdue" | "unpaired"
    pub last_seen_at: Option<String>,
    pub battery_pct: Option<i64>,
    pub battery_mv: Option<i64>,
    pub rssi: Option<i64>,
    pub firmware_version: Option<String>,
    pub board_id: Option<String>,
    pub display_profile: String,
    pub photo_count: i64,
    pub total_gz_bytes: i64,
    pub refresh_hours: i64,
    pub allow_open_wifi: bool,
    pub history: Vec<TelemetrySample>,
    pub battery: crate::battery::BatteryHealth,
    pub power: PowerStats,
    /// Admin asked to be pinged if this frame goes quiet.
    pub watch_offline: bool,
}

/// Averages of what each wake cost over the last week (firmware 2.4.6+ reports these).
#[derive(Clone, Debug, Default, Serialize)]
pub struct PowerStats {
    pub samples: i64,
    pub avg_awake_s: Option<f64>,
    pub avg_wifi_s: Option<f64>,
    pub avg_refresh_s: Option<f64>,
    /// e.g. {"timer": 12, "key": 3, "usb": 1}
    pub wake_reasons: std::collections::BTreeMap<String, i64>,
    /// Unexpected restarts this week, e.g. {"crash": 1, "brownout": 2}. Empty is good.
    pub bad_resets: std::collections::BTreeMap<String, i64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DailyActivityPoint {
    pub date: String,
    pub photos_uploaded: i64,
    pub notes_posted: i64,
    pub device_pings: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ObservabilityDbStats {
    pub total_frames: i64,
    pub online_frames: i64,
    pub overdue_frames: i64,
    pub unpaired_frames: i64,
    pub low_battery_frames: i64,
    pub adoptable_frames: i64,
    pub nsfw_frames: i64,
    pub total_photos: i64,
    pub total_eink_gz_bytes: i64,
    pub total_media_disk_bytes: u64,
    pub db_file_bytes: u64,
    pub total_users: i64,
    pub active_users_7d: i64,
    pub total_circles: i64,
    pub total_friendships: i64,
    pub total_notes: i64,
    pub total_comments: i64,
    pub active_invites: i64,
    pub invite_redemptions: i64,
    pub telemetry_samples_total: i64,
    pub daily_activity_7d: Vec<DailyActivityPoint>,
    pub frame_health: Vec<FrameHealthRow>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiaryStatus {
    pub on: bool,
    pub started: Option<f64>,
    pub until: Option<f64>,
    pub forget_at: Option<f64>,
    pub entries: i64,
    pub notes: i64,
    pub errors: i64,
    pub token: bool,
    pub days: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiaryEntry {
    pub id: i64,
    pub at: f64,
    pub kind: String,
    pub page: String,
    pub name: String,
    pub outcome: String,
    pub ms: Option<i64>,
    pub detail: String,
}

#[derive(Clone)]
pub struct Database {
    pub(crate) conn: Arc<Mutex<Connection>>,
    cfg: AppConfig,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrameRow {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub subtitle: String,
    pub token: String,
    pub orientation: String,
    pub refresh_hours: i64,
    pub shuffle: bool,
    pub pinned_photo_id: Option<String>,
    /// When pinned_photo_id was last set, so re-pinning the same photo still counts.
    pub pinned_at: Option<String>,
    /// Battery "anything new?" check-ins between photo changes, in minutes (0 = off).
    pub checkin_minutes: i64,
    /// Whether the frame said it was on USB power at its last check-in.
    pub usb_power: Option<bool>,
    pub last_seen_at: Option<String>,
    pub battery_pct: Option<i64>,
    pub battery_mv: Option<i64>,
    pub rssi: Option<i64>,
    pub cached_count: i64,
    pub current_photo_id: Option<String>,
    pub low_battery_alerted_at: Option<String>,
    pub allow_open_wifi: bool,
    pub wifi_version: i64,
    pub firmware_channel: String,
    pub firmware_version: Option<String>,
    pub board_id: Option<String>,
    pub adoptable: bool,
    pub adoption_code: Option<String>,
    pub adopted_by_user_id: Option<String>,
    pub adopted_at: Option<String>,
    pub display_profile: String,
    pub allow_friend_notes: bool,
    pub is_nsfw: bool,
    pub guest_mode: bool,
    pub friend_photo_mode: String, // "off" | "approve" | "auto"
    pub created_at: String,
    pub photo_count: i64,
    pub total_gz_bytes: i64,
    pub cover_preview_rel: Option<String>,
    pub member_count: i64,
    pub user_role: Option<String>,
    pub note_count: i64,
    pub latest_note_body: Option<String>,
    pub latest_note_author: Option<String>,
    pub pending_friend_photos: i64,
    /// Photo storage on the device as last reported ("sdcard" | "littlefs"), in KiB.
    pub storage_kind: Option<String>,
    pub storage_total_kb: Option<i64>,
    pub storage_used_kb: Option<i64>,
    /// Network the device was on at its last check-in, and the names (never passwords)
    /// of every network saved on the board, as a JSON array.
    pub wifi_ssid: Option<String>,
    pub board_wifi_ssids: Option<String>,
    pub board_wifi_reported_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PhotoRow {
    pub id: String,
    pub frame_id: String,
    pub caption: String,
    pub sha256: String,
    pub orientation: String,
    pub width: i64,
    pub height: i64,
    pub original_rel: String,
    pub preview_rel: String,
    pub bin_rel: String,
    pub gz_rel: String,
    pub bytes_raw: i64,
    pub bytes_gz: i64,
    pub pinned: bool,
    pub is_sensitive: bool,
    pub approval_status: String, // "approved" | "pending"
    pub sender_user_id: Option<String>,
    pub sender_name: String,
    pub expires_at: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UserRow {
    pub id: String,
    pub email: String,
    pub name: String,
    pub avatar_url: String,
    pub google_sub: Option<String>,
    pub role: String,
    pub is_active: bool,
    pub social_enabled: bool,
    pub tour_completed: bool,
    /// Opted out of the circle directory (still reachable by email + still sees the directory).
    #[serde(default)]
    pub circle_hidden: bool,
    pub created_at: String,
    pub last_login_at: Option<String>,
    #[serde(default)]
    pub frames: Vec<UserFrameMembership>,
    #[serde(default)]
    pub circles: Vec<CircleBrief>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UserFrameMembership {
    pub frame_id: String,
    pub frame_name: String,
    pub frame_slug: String,
    pub role: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CircleBrief {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CircleRow {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub member_count: i64,
    #[serde(flatten)]
    pub options: CircleOptions,
}

/// What people in a circle can do with each other. Two people who share several circles
/// get a feature if any of those circles allows it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CircleOptions {
    /// Send photos to each other's frames.
    pub allow_photos: bool,
    /// Leave notes on each other's frames.
    pub allow_notes: bool,
    /// Send photos marked NSFW (always blurred first, always need approval).
    pub allow_nsfw: bool,
    /// Members see each other in the circle list.
    pub show_members: bool,
    /// Members see the word "Hidden" instead of "NSFW" everywhere.
    pub hidden_wording: bool,
}

impl CircleOptions {
    pub const FAMILY: Self =
        Self { allow_photos: true, allow_notes: true, allow_nsfw: false, show_members: true, hidden_wording: true };
    pub const FRIENDS: Self =
        Self { allow_photos: true, allow_notes: true, allow_nsfw: true, show_members: true, hidden_wording: false };

    fn from_row(r: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            allow_photos: r.get::<_, i64>("allow_photos")? != 0,
            allow_notes: r.get::<_, i64>("allow_notes")? != 0,
            allow_nsfw: r.get::<_, i64>("allow_nsfw")? != 0,
            show_members: r.get::<_, i64>("show_members")? != 0,
            hidden_wording: r.get::<_, i64>("hidden_wording")? != 0,
        })
    }
}

/// A `CircleOptions` switch checked between two people.
#[derive(Clone, Copy, PartialEq)]
enum CircleFeature {
    Photos,
    Notes,
    Nsfw,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WifiNetworkRow {
    pub id: String,
    pub ssid: String,
    pub priority: i64,
    pub preset_id: Option<String>,
    pub has_password: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pass: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WifiPresetRow {
    pub id: String,
    pub label: String,
    pub ssid: String,
    pub has_password: bool,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FriendFrameBrief {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub note_count: i64,
    pub latest_note_body: Option<String>,
    pub latest_note_author: Option<String>,
    pub friend_photo_mode: String,
    /// So a friend's photo is framed for this frame's shape, not the sender's.
    pub orientation: String,
    pub display_profile: String,
    /// May the viewer leave notes on this frame?
    pub notes_allowed: bool,
    /// May the viewer send this frame a photo marked NSFW?
    pub allow_nsfw: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct FrameMemberDetail {
    pub user_id: String,
    pub name: String,
    pub email: String,
    pub avatar_url: String,
    pub role: String,
    pub can_view_sensitive: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct FrameFriendSender {
    pub user_id: String,
    pub name: String,
    pub avatar_url: String,
    pub rule: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct CirclePeerBrief {
    pub user_id: String,
    pub name: String,
    pub email: String,
    pub avatar_url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FriendPeer {
    pub friendship_id: String,
    pub user_id: String,
    pub name: String,
    pub email: String,
    pub avatar_url: String,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frames: Option<Vec<FriendFrameBrief>>,
}

/// One person in the viewer's circle directory. Never includes email.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CircleMember {
    pub user_id: String,
    pub name: String,
    pub avatar_url: String,
    pub has_frame: bool,
    /// Names of the circles the viewer shares with this person.
    pub circles: Vec<String>,
    /// "none" | "requested" | "incoming" | "friends"
    pub relation: String,
    pub friendship_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FriendshipsList {
    pub accepted: Vec<FriendPeer>,
    pub incoming: Vec<FriendPeer>,
    pub outgoing: Vec<FriendPeer>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NoteCommentRow {
    pub id: String,
    pub note_id: String,
    pub author_user_id: String,
    pub author_name: String,
    pub body: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrameNoteRow {
    pub id: String,
    pub frame_id: String,
    pub photo_id: Option<String>,
    pub author_user_id: String,
    pub author_name: String,
    pub body: String,
    pub show_on_screen: bool,
    pub created_at: String,
    pub comments: Vec<NoteCommentRow>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InviteLinkRow {
    pub id: String,
    pub token: String,
    pub label: String,
    pub circle_id: Option<String>,
    pub circle_name: Option<String>,
    pub frame_id: Option<String>,
    pub frame_name: Option<String>,
    pub frame_role: String,
    pub social_enabled: bool,
    pub max_uses: i64,
    pub use_count: i64,
    pub expires_at: Option<String>,
    pub created_by: String,
    pub created_at: String,
}

pub fn utc_now_iso() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn slugify(value: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in value.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "frame".to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

pub fn generate_adoption_code() -> String {
    // 32 characters divide 256 evenly, so every character is equally likely.
    const _: () = assert!(ADOPTION_ALPHABET.len() == 32);
    let mut raw = [0u8; 6];
    crate::crypto::fill_random(&mut raw);
    let chars: String = raw.iter().map(|b| ADOPTION_ALPHABET[*b as usize % 32] as char).collect();
    format!("{}-{}", &chars[0..3], &chars[3..6])
}

pub fn normalize_adoption_code(code: &str) -> String {
    let clean: String = code
        .to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if clean.len() == 6 {
        format!("{}-{}", &clean[0..3], &clean[3..6])
    } else {
        String::new()
    }
}

fn map_frame_row(row: &Row<'_>, with_stats: bool) -> rusqlite::Result<FrameRow> {
    Ok(FrameRow {
        id: row.get("id")?,
        slug: row.get("slug")?,
        name: row.get("name")?,
        subtitle: row.get::<_, Option<String>>("subtitle")?.unwrap_or_default(),
        token: row.get("token")?,
        orientation: row
            .get::<_, Option<String>>("orientation")?
            .unwrap_or_else(|| "landscape".to_string()),
        refresh_hours: row.get::<_, Option<i64>>("refresh_hours")?.unwrap_or(24),
        shuffle: row.get::<_, Option<i64>>("shuffle")?.unwrap_or(1) != 0,
        pinned_photo_id: row.get("pinned_photo_id")?,
        pinned_at: row.get::<_, Option<String>>("pinned_at").ok().flatten(),
        checkin_minutes: row.get::<_, Option<i64>>("checkin_minutes").ok().flatten().unwrap_or(0),
        usb_power: row.get::<_, Option<i64>>("usb_power").ok().flatten().map(|v| v != 0),
        last_seen_at: row.get("last_seen_at")?,
        battery_pct: row.get("battery_pct")?,
        battery_mv: row.get("battery_mv")?,
        rssi: row.get("rssi")?,
        cached_count: row.get::<_, Option<i64>>("cached_count")?.unwrap_or(0),
        current_photo_id: row.get("current_photo_id")?,
        low_battery_alerted_at: row.get("low_battery_alerted_at")?,
        allow_open_wifi: row.get::<_, Option<i64>>("allow_open_wifi")?.unwrap_or(0) != 0,
        wifi_version: row.get::<_, Option<i64>>("wifi_version")?.unwrap_or(0),
        firmware_channel: row
            .get::<_, Option<String>>("firmware_channel")?
            .unwrap_or_else(|| "stable".to_string()),
        firmware_version: row.get("firmware_version")?,
        board_id: row.get("board_id")?,
        adoptable: row.get::<_, Option<i64>>("adoptable")?.unwrap_or(0) != 0,
        adoption_code: row.get("adoption_code")?,
        adopted_by_user_id: row.get("adopted_by_user_id")?,
        adopted_at: row.get("adopted_at")?,
        display_profile: row
            .get::<_, Option<String>>("display_profile")?
            .unwrap_or_else(|| "spectra6_73".to_string()),
        allow_friend_notes: row.get::<_, Option<i64>>("allow_friend_notes")?.unwrap_or(1) != 0,
        is_nsfw: row.get::<_, Option<i64>>("is_nsfw")?.unwrap_or(0) != 0,
        guest_mode: row.get::<_, Option<i64>>("guest_mode").ok().flatten().unwrap_or(0) != 0,
        friend_photo_mode: row
            .get::<_, Option<String>>("friend_photo_mode")
            .ok()
            .flatten()
            .unwrap_or_else(|| "off".to_string()),
        created_at: row.get("created_at")?,
        photo_count: if with_stats {
            row.get::<_, Option<i64>>("photo_count")?.unwrap_or(0)
        } else {
            0
        },
        total_gz_bytes: if with_stats {
            row.get::<_, Option<i64>>("total_gz_bytes")?.unwrap_or(0)
        } else {
            0
        },
        cover_preview_rel: if with_stats {
            row.get("cover_preview_rel")?
        } else {
            None
        },
        member_count: if with_stats {
            row.get::<_, Option<i64>>("member_count")?.unwrap_or(0)
        } else {
            0
        },
        user_role: if with_stats {
            row.get("user_role").ok().flatten()
        } else {
            None
        },
        note_count: if with_stats {
            row.get::<_, Option<i64>>("note_count").ok().flatten().unwrap_or(0)
        } else {
            0
        },
        latest_note_body: if with_stats {
            row.get("latest_note_body").ok().flatten()
        } else {
            None
        },
        latest_note_author: if with_stats {
            row.get("latest_note_author").ok().flatten()
        } else {
            None
        },
        pending_friend_photos: if with_stats {
            row.get::<_, Option<i64>>("pending_friend_photos")
                .ok()
                .flatten()
                .unwrap_or(0)
        } else {
            0
        },
        storage_kind: row.get::<_, Option<String>>("storage_kind").ok().flatten(),
        storage_total_kb: row.get::<_, Option<i64>>("storage_total_kb").ok().flatten(),
        storage_used_kb: row.get::<_, Option<i64>>("storage_used_kb").ok().flatten(),
        wifi_ssid: row.get::<_, Option<String>>("wifi_ssid").ok().flatten(),
        board_wifi_ssids: row.get::<_, Option<String>>("board_wifi_ssids").ok().flatten(),
        board_wifi_reported_at: row.get::<_, Option<String>>("board_wifi_reported_at").ok().flatten(),
    })
}

fn map_user_row(row: &Row<'_>) -> rusqlite::Result<UserRow> {
    Ok(UserRow {
        id: row.get("id")?,
        email: row.get("email")?,
        name: row.get::<_, Option<String>>("name")?.unwrap_or_default(),
        avatar_url: row.get::<_, Option<String>>("avatar_url")?.unwrap_or_default(),
        google_sub: row.get("google_sub")?,
        role: row.get::<_, Option<String>>("role")?.unwrap_or_else(|| "user".to_string()),
        is_active: row.get::<_, Option<i64>>("is_active")?.unwrap_or(1) != 0,
        social_enabled: row.get::<_, Option<i64>>("social_enabled")?.unwrap_or(1) != 0,
        tour_completed: row.get::<_, Option<String>>("tour_completed_at").ok().flatten().is_some(),
        circle_hidden: row.get::<_, Option<i64>>("circle_hidden").ok().flatten().unwrap_or(0) != 0,
        created_at: row.get("created_at")?,
        last_login_at: row.get("last_login_at")?,
        frames: Vec::new(),
        circles: Vec::new(),
    })
}

impl Database {
    pub fn open(cfg: &AppConfig) -> Result<Self, String> {
        fs::create_dir_all(&cfg.media_dir).map_err(|e| format!("Create media dir: {e}"))?;
        let conn = Connection::open(&cfg.db_path).map_err(|e| format!("Open sqlite: {e}"))?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(|e| format!("Pragma error: {e}"))?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            cfg: cfg.clone(),
        };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS frames (
                id TEXT PRIMARY KEY,
                slug TEXT UNIQUE NOT NULL,
                name TEXT NOT NULL,
                subtitle TEXT DEFAULT '',
                token TEXT NOT NULL,
                orientation TEXT DEFAULT 'landscape',
                refresh_hours INTEGER DEFAULT 24,
                shuffle INTEGER DEFAULT 1,
                pinned_photo_id TEXT,
                last_seen_at TEXT,
                battery_pct INTEGER,
                battery_mv INTEGER,
                rssi INTEGER,
                cached_count INTEGER DEFAULT 0,
                current_photo_id TEXT,
                low_battery_alerted_at TEXT,
                allow_open_wifi INTEGER NOT NULL DEFAULT 0,
                wifi_version INTEGER NOT NULL DEFAULT 0,
                firmware_channel TEXT NOT NULL DEFAULT 'stable',
                firmware_version TEXT,
                board_id TEXT,
                adoptable INTEGER NOT NULL DEFAULT 0,
                adoption_code TEXT,
                adopted_by_user_id TEXT,
                adopted_at TEXT,
                display_profile TEXT NOT NULL DEFAULT 'spectra6_73',
                allow_friend_notes INTEGER NOT NULL DEFAULT 1,
                is_nsfw INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS photos (
                id TEXT PRIMARY KEY,
                frame_id TEXT NOT NULL REFERENCES frames(id) ON DELETE CASCADE,
                caption TEXT DEFAULT '',
                sha256 TEXT NOT NULL,
                orientation TEXT DEFAULT 'landscape',
                width INTEGER NOT NULL,
                height INTEGER NOT NULL,
                original_rel TEXT NOT NULL,
                preview_rel TEXT NOT NULL,
                bin_rel TEXT NOT NULL,
                gz_rel TEXT NOT NULL,
                bytes_raw INTEGER NOT NULL,
                bytes_gz INTEGER NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_photos_frame_created
                ON photos(frame_id, created_at DESC);

            CREATE TABLE IF NOT EXISTS wifi_presets (
                id TEXT PRIMARY KEY,
                label TEXT NOT NULL,
                ssid TEXT NOT NULL,
                password_enc TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS frame_wifi_networks (
                id TEXT PRIMARY KEY,
                frame_id TEXT NOT NULL REFERENCES frames(id) ON DELETE CASCADE,
                ssid TEXT NOT NULL,
                password_enc TEXT NOT NULL DEFAULT '',
                priority INTEGER NOT NULL DEFAULT 0,
                preset_id TEXT REFERENCES wifi_presets(id) ON DELETE SET NULL,
                created_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_frame_wifi_priority
                ON frame_wifi_networks(frame_id, priority ASC);

            CREATE TABLE IF NOT EXISTS users (
                id TEXT PRIMARY KEY,
                email TEXT UNIQUE NOT NULL,
                name TEXT NOT NULL DEFAULT '',
                avatar_url TEXT DEFAULT '',
                google_sub TEXT UNIQUE,
                role TEXT NOT NULL DEFAULT 'user',
                is_active INTEGER NOT NULL DEFAULT 1,
                social_enabled INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL,
                last_login_at TEXT
            );

            CREATE TABLE IF NOT EXISTS frame_memberships (
                frame_id TEXT NOT NULL REFERENCES frames(id) ON DELETE CASCADE,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                role TEXT NOT NULL DEFAULT 'editor',
                granted_by TEXT DEFAULT '',
                created_at TEXT NOT NULL,
                PRIMARY KEY (frame_id, user_id)
            );

            CREATE INDEX IF NOT EXISTS idx_memberships_user
                ON frame_memberships(user_id);

            CREATE TABLE IF NOT EXISTS circles (
                id TEXT PRIMARY KEY,
                name TEXT UNIQUE NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS user_circles (
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                circle_id TEXT NOT NULL REFERENCES circles(id) ON DELETE CASCADE,
                created_at TEXT NOT NULL,
                PRIMARY KEY (user_id, circle_id)
            );

            CREATE TABLE IF NOT EXISTS friendships (
                id TEXT PRIMARY KEY,
                requester_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                addressee_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                status TEXT NOT NULL DEFAULT 'pending',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                UNIQUE (requester_id, addressee_id)
            );

            CREATE TABLE IF NOT EXISTS frame_notes (
                id TEXT PRIMARY KEY,
                frame_id TEXT NOT NULL REFERENCES frames(id) ON DELETE CASCADE,
                photo_id TEXT REFERENCES photos(id) ON DELETE SET NULL,
                author_user_id TEXT NOT NULL,
                author_name TEXT NOT NULL DEFAULT '',
                body TEXT NOT NULL,
                show_on_screen INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_notes_frame_created
                ON frame_notes(frame_id, created_at DESC);

            CREATE TABLE IF NOT EXISTS note_comments (
                id TEXT PRIMARY KEY,
                note_id TEXT NOT NULL REFERENCES frame_notes(id) ON DELETE CASCADE,
                author_user_id TEXT NOT NULL,
                author_name TEXT NOT NULL DEFAULT '',
                body TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_comments_note_created
                ON note_comments(note_id, created_at ASC);

            CREATE TABLE IF NOT EXISTS invite_links (
                id TEXT PRIMARY KEY,
                token TEXT UNIQUE NOT NULL,
                label TEXT NOT NULL DEFAULT '',
                circle_id TEXT REFERENCES circles(id) ON DELETE SET NULL,
                frame_id TEXT REFERENCES frames(id) ON DELETE SET NULL,
                frame_role TEXT NOT NULL DEFAULT 'editor',
                social_enabled INTEGER NOT NULL DEFAULT 1,
                max_uses INTEGER NOT NULL DEFAULT 1,
                use_count INTEGER NOT NULL DEFAULT 0,
                expires_at TEXT,
                created_by TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS telemetry_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                frame_id TEXT NOT NULL REFERENCES frames(id) ON DELETE CASCADE,
                battery_pct INTEGER,
                battery_mv INTEGER,
                rssi INTEGER,
                cached_count INTEGER,
                firmware_version TEXT,
                recorded_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_telemetry_frame_time
                ON telemetry_history(frame_id, recorded_at DESC);
            CREATE INDEX IF NOT EXISTS idx_telemetry_time
                ON telemetry_history(recorded_at DESC);

            CREATE TABLE IF NOT EXISTS frame_friend_rules (
                frame_id TEXT NOT NULL REFERENCES frames(id) ON DELETE CASCADE,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                rule TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                PRIMARY KEY (frame_id, user_id)
            );

            CREATE TABLE IF NOT EXISTS app_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS client_errors (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                at TEXT NOT NULL,
                user_id TEXT NOT NULL,
                message TEXT NOT NULL,
                source TEXT NOT NULL DEFAULT '',
                line INTEGER,
                col INTEGER,
                page TEXT NOT NULL DEFAULT '',
                agent TEXT NOT NULL DEFAULT ''
            );

            CREATE INDEX IF NOT EXISTS idx_client_errors_at ON client_errors(at DESC);

            CREATE TABLE IF NOT EXISTS push_subscriptions (
                endpoint TEXT PRIMARY KEY,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                p256dh TEXT NOT NULL,
                auth TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_push_subs_user
                ON push_subscriptions(user_id);

            CREATE TABLE IF NOT EXISTS usage_diary (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                at REAL NOT NULL,
                kind TEXT NOT NULL,
                page TEXT NOT NULL DEFAULT '',
                name TEXT NOT NULL DEFAULT '',
                outcome TEXT NOT NULL DEFAULT '',
                ms INTEGER,
                detail TEXT NOT NULL DEFAULT ''
            );

            CREATE INDEX IF NOT EXISTS idx_usage_diary_at
                ON usage_diary(at DESC);
            "#,
        )
        .map_err(|e| format!("Schema init error: {e}"))?;

        // Lightweight migrations for older DBs
        let mut frame_cols = HashSet::new();
        {
            let mut stmt = conn
                .prepare("PRAGMA table_info(frames)")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(|e| e.to_string())?;
            for c in rows.flatten() {
                frame_cols.insert(c);
            }
        }
        let migrations = [
            ("low_battery_alerted_at", "ALTER TABLE frames ADD COLUMN low_battery_alerted_at TEXT"),
            ("allow_open_wifi", "ALTER TABLE frames ADD COLUMN allow_open_wifi INTEGER NOT NULL DEFAULT 0"),
            ("wifi_version", "ALTER TABLE frames ADD COLUMN wifi_version INTEGER NOT NULL DEFAULT 0"),
            ("firmware_channel", "ALTER TABLE frames ADD COLUMN firmware_channel TEXT NOT NULL DEFAULT 'stable'"),
            ("firmware_version", "ALTER TABLE frames ADD COLUMN firmware_version TEXT"),
            ("board_id", "ALTER TABLE frames ADD COLUMN board_id TEXT"),
            ("adoptable", "ALTER TABLE frames ADD COLUMN adoptable INTEGER NOT NULL DEFAULT 0"),
            ("adoption_code", "ALTER TABLE frames ADD COLUMN adoption_code TEXT"),
            ("adopted_by_user_id", "ALTER TABLE frames ADD COLUMN adopted_by_user_id TEXT"),
            ("adopted_at", "ALTER TABLE frames ADD COLUMN adopted_at TEXT"),
            ("display_profile", "ALTER TABLE frames ADD COLUMN display_profile TEXT NOT NULL DEFAULT 'spectra6_73'"),
            ("allow_friend_notes", "ALTER TABLE frames ADD COLUMN allow_friend_notes INTEGER NOT NULL DEFAULT 1"),
            ("is_nsfw", "ALTER TABLE frames ADD COLUMN is_nsfw INTEGER NOT NULL DEFAULT 0"),
            ("guest_mode", "ALTER TABLE frames ADD COLUMN guest_mode INTEGER NOT NULL DEFAULT 0"),
            ("friend_photo_mode", "ALTER TABLE frames ADD COLUMN friend_photo_mode TEXT NOT NULL DEFAULT 'approve'"),
            ("storage_kind", "ALTER TABLE frames ADD COLUMN storage_kind TEXT"),
            ("storage_total_kb", "ALTER TABLE frames ADD COLUMN storage_total_kb INTEGER"),
            ("storage_used_kb", "ALTER TABLE frames ADD COLUMN storage_used_kb INTEGER"),
            ("wifi_ssid", "ALTER TABLE frames ADD COLUMN wifi_ssid TEXT"),
            ("board_wifi_ssids", "ALTER TABLE frames ADD COLUMN board_wifi_ssids TEXT"),
            ("board_wifi_reported_at", "ALTER TABLE frames ADD COLUMN board_wifi_reported_at TEXT"),
            ("pinned_at", "ALTER TABLE frames ADD COLUMN pinned_at TEXT"),
            ("checkin_minutes", "ALTER TABLE frames ADD COLUMN checkin_minutes INTEGER NOT NULL DEFAULT 0"),
            ("usb_power", "ALTER TABLE frames ADD COLUMN usb_power INTEGER"),
        ];
        for (col, ddl) in migrations {
            if !frame_cols.contains(col) {
                conn.execute(ddl, []).map_err(|e| e.to_string())?;
            }
        }

        // Every "show next" (even of the same photo again) gets a fresh timestamp, whichever
        // code path sets it, so frames can tell a new request from one they already honored.
        conn.execute_batch(
            "CREATE TRIGGER IF NOT EXISTS trg_frames_pinned_at
             AFTER UPDATE OF pinned_photo_id ON frames
             WHEN NEW.pinned_photo_id IS NOT NULL
             BEGIN
               UPDATE frames SET pinned_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = NEW.id;
             END;",
        )
        .map_err(|e| e.to_string())?;

        // One-time: friend photos default to "ask me first" (was "off"). Owners still approve
        // every photo, so flipping frames that were left at the old default is safe.
        let flipped: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'migr_friend_photo_default_approve'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if flipped.is_none() {
            conn.execute("UPDATE frames SET friend_photo_mode = 'approve' WHERE friend_photo_mode = 'off'", [])
                .map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO app_settings (key, value) VALUES ('migr_friend_photo_default_approve', '1')",
                [],
            )
            .map_err(|e| e.to_string())?;
        }

        // Photo privacy & temporary friend photo drop columns
        let mut photo_cols = HashSet::new();
        {
            let mut stmt = conn
                .prepare("PRAGMA table_info(photos)")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(|e| e.to_string())?;
            for c in rows.flatten() {
                photo_cols.insert(c);
            }
        }
        let photo_migrations = [
            ("is_sensitive", "ALTER TABLE photos ADD COLUMN is_sensitive INTEGER NOT NULL DEFAULT 0"),
            ("approval_status", "ALTER TABLE photos ADD COLUMN approval_status TEXT NOT NULL DEFAULT 'approved'"),
            ("sender_user_id", "ALTER TABLE photos ADD COLUMN sender_user_id TEXT"),
            ("sender_name", "ALTER TABLE photos ADD COLUMN sender_name TEXT NOT NULL DEFAULT ''"),
            ("expires_at", "ALTER TABLE photos ADD COLUMN expires_at TEXT"),
            // Saved edit settings (crop/rotate/fit/tone) as JSON + the pipeline version that
            // produced the current render, so photos can be faithfully re-rendered later.
            ("render_opts", "ALTER TABLE photos ADD COLUMN render_opts TEXT"),
            ("render_version", "ALTER TABLE photos ADD COLUMN render_version INTEGER NOT NULL DEFAULT 0"),
        ];
        for (col, ddl) in photo_migrations {
            if !photo_cols.contains(col) {
                conn.execute(ddl, []).map_err(|e| e.to_string())?;
            }
        }

        let mut user_cols = HashSet::new();
        {
            let mut stmt = conn
                .prepare("PRAGMA table_info(users)")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(|e| e.to_string())?;
            for c in rows.flatten() {
                user_cols.insert(c);
            }
        }
        {
            let mut tcols = HashSet::new();
            let mut stmt = conn
                .prepare("PRAGMA table_info(telemetry_history)")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(|e| e.to_string())?;
            for c in rows.flatten() {
                tcols.insert(c);
            }
            for (col, ddl) in [
                ("usb_power", "ALTER TABLE telemetry_history ADD COLUMN usb_power INTEGER"),
                ("wake_reason", "ALTER TABLE telemetry_history ADD COLUMN wake_reason TEXT"),
                ("awake_ms", "ALTER TABLE telemetry_history ADD COLUMN awake_ms INTEGER"),
                ("wifi_ms", "ALTER TABLE telemetry_history ADD COLUMN wifi_ms INTEGER"),
                ("refresh_ms", "ALTER TABLE telemetry_history ADD COLUMN refresh_ms INTEGER"),
                ("reset_reason", "ALTER TABLE telemetry_history ADD COLUMN reset_reason TEXT"),
            ] {
                if !tcols.contains(col) {
                    conn.execute(ddl, []).map_err(|e| e.to_string())?;
                }
            }
        }

        if !user_cols.contains("social_enabled") {
            conn.execute(
                "ALTER TABLE users ADD COLUMN social_enabled INTEGER NOT NULL DEFAULT 1",
                [],
            )
            .map_err(|e| e.to_string())?;
        }
        if !user_cols.contains("tour_completed_at") {
            conn.execute(
                "ALTER TABLE users ADD COLUMN tour_completed_at TEXT",
                [],
            )
            .map_err(|e| e.to_string())?;
        }
        // Adoption signals (dates only, never browser details): last time someone opened
        // FrameHub inside an app's built-in browser, and last time from the home-screen app.
        for (col, ddl) in [
            ("last_inapp_at", "ALTER TABLE users ADD COLUMN last_inapp_at TEXT"),
            ("last_homescreen_at", "ALTER TABLE users ADD COLUMN last_homescreen_at TEXT"),
        ] {
            if !user_cols.contains(col) {
                conn.execute(ddl, []).map_err(|e| e.to_string())?;
            }
        }
        if !user_cols.contains("circle_hidden") {
            conn.execute(
                "ALTER TABLE users ADD COLUMN circle_hidden INTEGER NOT NULL DEFAULT 0",
                [],
            )
            .map_err(|e| e.to_string())?;
        }

        // Per-member sensitive/NSFW access flag (OFF by default for non-owners)
        let mut fm_cols = HashSet::new();
        {
            let mut stmt = conn
                .prepare("PRAGMA table_info(frame_memberships)")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(|e| e.to_string())?;
            for c in rows.flatten() {
                fm_cols.insert(c);
            }
        }
        if !fm_cols.contains("can_view_sensitive") {
            conn.execute(
                "ALTER TABLE frame_memberships ADD COLUMN can_view_sensitive INTEGER NOT NULL DEFAULT 0",
                [],
            )
            .map_err(|e| e.to_string())?;
        }

        // Migrate legacy Python-created frame_wifi_networks tables missing preset_id
        let mut wifi_cols = HashSet::new();
        {
            let mut stmt = conn
                .prepare("PRAGMA table_info(frame_wifi_networks)")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(|e| e.to_string())?;
            for c in rows.flatten() {
                wifi_cols.insert(c);
            }
        }
        if !wifi_cols.contains("preset_id") {
            conn.execute(
                "ALTER TABLE frame_wifi_networks ADD COLUMN preset_id TEXT",
                [],
            )
            .map_err(|e| e.to_string())?;
        }

        // One-time owner bootstrap: any legacy unowned non-adoptable frames (created before Owner role)
        // grant 'owner' membership to existing active Admin users so their personal frames never disappear.
        // Recorded in app_settings so it never runs again (an ownerless frame later is deliberate).
        let bootstrapped: Option<String> = conn
            .query_row("SELECT value FROM app_settings WHERE key = 'migr_owner_bootstrap'", [], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        if bootstrapped.is_none() {
            let now = utc_now_iso();
            let mut admin_ids = Vec::new();
            {
                let mut stmt = conn
                    .prepare("SELECT id FROM users WHERE role = 'admin' AND is_active = 1")
                    .map_err(|e| e.to_string())?;
                for id in stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?.flatten() {
                    admin_ids.push(id);
                }
            }
            if !admin_ids.is_empty() {
                let mut unowned = Vec::new();
                {
                    let mut stmt = conn
                        .prepare(
                            "SELECT id FROM frames
                             WHERE adoptable = 0 AND adopted_by_user_id IS NULL
                               AND NOT EXISTS (SELECT 1 FROM frame_memberships fm WHERE fm.frame_id = frames.id AND fm.role = 'owner')",
                        )
                        .map_err(|e| e.to_string())?;
                    for fid in stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?.flatten() {
                        unowned.push(fid);
                    }
                }
                for fid in unowned {
                    for aid in &admin_ids {
                        let _ = conn.execute(
                            "INSERT INTO frame_memberships (frame_id, user_id, role, granted_by, created_at)
                             VALUES (?1, ?2, 'owner', 'owner-migration', ?3)
                             ON CONFLICT(frame_id, user_id) DO UPDATE SET role = 'owner'",
                            params![fid, aid, now],
                        );
                    }
                }
            }
            conn.execute("INSERT INTO app_settings (key, value) VALUES ('migr_owner_bootstrap', '1')", [])
                .map_err(|e| e.to_string())?;
        }

        // Old slugs of frames renamed before their first check-in: a board set up over USB
        // still asks for the slug it was given.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS frame_slug_aliases (
                slug TEXT PRIMARY KEY,
                frame_id TEXT NOT NULL REFERENCES frames(id) ON DELETE CASCADE,
                created_at TEXT NOT NULL
            );",
        )
        .map_err(|e| e.to_string())?;

        conn.execute_batch(crate::ops::SCHEMA).map_err(|e| e.to_string())?;

        // Seed Family & Friends circles on first boot
        let c_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM circles", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if c_count == 0 {
            let now = utc_now_iso();
            for name in ["Family", "Friends"] {
                conn.execute(
                    "INSERT INTO circles (id, name, created_at) VALUES (?1, ?2, ?3)",
                    params![Uuid::new_v4().to_string(), name, now],
                )
                .map_err(|e| e.to_string())?;
            }
        }

        // Per-circle options. The defaults match a Family circle (nothing NSFW).
        let mut circle_cols = HashSet::new();
        {
            let mut stmt = conn.prepare("PRAGMA table_info(circles)").map_err(|e| e.to_string())?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1)).map_err(|e| e.to_string())?;
            for c in rows.flatten() {
                circle_cols.insert(c);
            }
        }
        let first_time = !circle_cols.contains("hidden_wording");
        for (col, ddl) in [
            ("allow_photos", "ALTER TABLE circles ADD COLUMN allow_photos INTEGER NOT NULL DEFAULT 1"),
            ("allow_notes", "ALTER TABLE circles ADD COLUMN allow_notes INTEGER NOT NULL DEFAULT 1"),
            ("allow_nsfw", "ALTER TABLE circles ADD COLUMN allow_nsfw INTEGER NOT NULL DEFAULT 0"),
            ("show_members", "ALTER TABLE circles ADD COLUMN show_members INTEGER NOT NULL DEFAULT 1"),
            ("hidden_wording", "ALTER TABLE circles ADD COLUMN hidden_wording INTEGER NOT NULL DEFAULT 1"),
        ] {
            if !circle_cols.contains(col) {
                conn.execute(ddl, []).map_err(|e| e.to_string())?;
            }
        }
        if first_time {
            // The wording used to be guessed from the circle's name; keep what people saw.
            conn.execute(
                "UPDATE circles SET hidden_wording = 0, allow_nsfw = 1
                 WHERE lower(name) LIKE '%friend%' AND lower(name) NOT LIKE '%family%'",
                [],
            )
            .map_err(|e| e.to_string())?;
        }

        // Seed 3 starter frames on first boot
        let f_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM frames", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if f_count == 0 {
            let now = utc_now_iso();
            let starters = [
                ("travel-frame", "Travel Frame", "On the road • offline-cached"),
                ("living-room", "Living Room", "Main gallery display"),
                ("kitchen", "Kitchen", "Family highlights"),
            ];
            for (slug, name, sub) in starters {
                conn.execute(
                    "INSERT INTO frames (id, slug, name, subtitle, token, orientation, refresh_hours, shuffle, friend_photo_mode, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'landscape', 24, 1, 'approve', ?6)",
                    params![
                        Uuid::new_v4().to_string(),
                        slug,
                        name,
                        sub,
                        crypto::random_token_urlsafe(24),
                        now
                    ],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    pub fn list_frames(&self, user_id: Option<&str>, is_admin: bool) -> Result<Vec<FrameRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::new();
        if is_admin {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT f.*,
                           COALESCE(s.photo_count, 0) AS photo_count,
                           COALESCE(s.total_gz_bytes, 0) AS total_gz_bytes,
                           (SELECT p.preview_rel FROM photos p WHERE p.frame_id = f.id AND p.approval_status = 'approved' ORDER BY (p.is_sensitive = 0 AND p.id = (SELECT fx.current_photo_id FROM frames fx WHERE fx.id = p.frame_id)) DESC, p.is_sensitive ASC, p.created_at DESC LIMIT 1) AS cover_preview_rel,
                           (SELECT COUNT(*) FROM frame_memberships fm WHERE fm.frame_id = f.id) AS member_count,
                           (SELECT COUNT(*) FROM frame_notes fn WHERE fn.frame_id = f.id) AS note_count,
                           (SELECT fn.body FROM frame_notes fn WHERE fn.frame_id = f.id ORDER BY fn.created_at DESC LIMIT 1) AS latest_note_body,
                           (SELECT fn.author_name FROM frame_notes fn WHERE fn.frame_id = f.id ORDER BY fn.created_at DESC LIMIT 1) AS latest_note_author,
                           (SELECT COUNT(*) FROM photos p WHERE p.frame_id = f.id AND p.approval_status = 'pending') AS pending_friend_photos,
                           'owner' AS user_role
                    FROM frames f
                    LEFT JOIN (
                        SELECT frame_id, COUNT(*) AS photo_count, SUM(bytes_gz) AS total_gz_bytes
                        FROM photos WHERE approval_status = 'approved' GROUP BY frame_id
                    ) s ON s.frame_id = f.id
                    ORDER BY f.created_at ASC
                    "#,
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| map_frame_row(r, true))
                .map_err(|e| e.to_string())?;
            for r in rows {
                out.push(r.map_err(|e| e.to_string())?);
            }
        } else if let Some(uid) = user_id {
            let mut stmt = conn
                .prepare(
                    r#"
                    SELECT f.*,
                           (SELECT COUNT(*) FROM photos p WHERE p.frame_id = f.id AND p.approval_status = 'approved' AND (fm.role = 'owner' OR COALESCE(fm.can_view_sensitive, 0) = 1 OR p.is_sensitive = 0)) AS photo_count,
                           COALESCE(s.total_gz_bytes, 0) AS total_gz_bytes,
                           (SELECT p.preview_rel FROM photos p WHERE p.frame_id = f.id AND p.approval_status = 'approved' AND (fm.role = 'owner' OR COALESCE(fm.can_view_sensitive, 0) = 1 OR p.is_sensitive = 0) ORDER BY (p.is_sensitive = 0 AND p.id = (SELECT fx.current_photo_id FROM frames fx WHERE fx.id = p.frame_id)) DESC, p.is_sensitive ASC, p.created_at DESC LIMIT 1) AS cover_preview_rel,
                           (SELECT COUNT(*) FROM frame_memberships fm2 WHERE fm2.frame_id = f.id) AS member_count,
                           (SELECT COUNT(*) FROM frame_notes fn WHERE fn.frame_id = f.id) AS note_count,
                           (SELECT fn.body FROM frame_notes fn WHERE fn.frame_id = f.id ORDER BY fn.created_at DESC LIMIT 1) AS latest_note_body,
                           (SELECT fn.author_name FROM frame_notes fn WHERE fn.frame_id = f.id ORDER BY fn.created_at DESC LIMIT 1) AS latest_note_author,
                           (SELECT COUNT(*) FROM photos p WHERE p.frame_id = f.id AND p.approval_status = 'pending') AS pending_friend_photos,
                           fm.role AS user_role
                    FROM frames f
                    INNER JOIN frame_memberships fm ON fm.frame_id = f.id AND fm.user_id = ?1
                    LEFT JOIN (
                        SELECT frame_id, SUM(bytes_gz) AS total_gz_bytes
                        FROM photos WHERE approval_status = 'approved' GROUP BY frame_id
                    ) s ON s.frame_id = f.id
                    ORDER BY f.created_at ASC
                    "#,
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![uid], |r| map_frame_row(r, true))
                .map_err(|e| e.to_string())?;
            for r in rows {
                out.push(r.map_err(|e| e.to_string())?);
            }
        }
        Ok(out)
    }

    pub fn get_frame(&self, frame_id: &str) -> Result<Option<FrameRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            r#"
            SELECT f.*,
                   COALESCE((SELECT COUNT(*) FROM photos p WHERE p.frame_id = f.id AND p.approval_status = 'approved'), 0) AS photo_count,
                   COALESCE((SELECT SUM(p.bytes_gz) FROM photos p WHERE p.frame_id = f.id AND p.approval_status = 'approved'), 0) AS total_gz_bytes,
                   (SELECT p.preview_rel FROM photos p WHERE p.frame_id = f.id AND p.approval_status = 'approved' AND p.is_sensitive = 0 ORDER BY (p.id = (SELECT fx.current_photo_id FROM frames fx WHERE fx.id = p.frame_id)) DESC, p.created_at DESC LIMIT 1) AS cover_preview_rel,
                   (SELECT COUNT(*) FROM frame_memberships fm WHERE fm.frame_id = f.id) AS member_count,
                   NULL AS user_role
            FROM frames f WHERE f.id = ?1
            "#,
            params![frame_id],
            |r| map_frame_row(r, true),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn get_frame_by_slug(&self, slug: &str) -> Result<Option<FrameRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let direct = conn
            .query_row("SELECT * FROM frames WHERE slug = ?1", params![slug], |r| map_frame_row(r, false))
            .optional()
            .map_err(|e| e.to_string())?;
        if direct.is_some() {
            return Ok(direct);
        }
        conn.query_row(
            "SELECT f.* FROM frames f INNER JOIN frame_slug_aliases a ON a.frame_id = f.id WHERE a.slug = ?1",
            params![slug],
            |r| map_frame_row(r, false),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    fn unique_adoption_code(conn: &Connection) -> Result<String, String> {
        for _ in 0..30 {
            let code = generate_adoption_code();
            let exists: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM frames WHERE adoption_code = ?1",
                    params![code],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if exists.is_none() {
                return Ok(code);
            }
        }
        Err("Unable to generate unique adoption code".to_string())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_frame(
        &self,
        name: &str,
        subtitle: &str,
        orientation: &str,
        refresh_hours: i64,
        shuffle: bool,
        adoptable: bool,
        display_profile: &str,
        is_nsfw: bool,
    ) -> Result<FrameRow, String> {
        let frame_id = Uuid::new_v4().to_string();
        let base_slug = slugify(name);
        let mut slug = base_slug.clone();
        let now = utc_now_iso();
        let token = crypto::random_token_urlsafe(24);
        let orient = if orientation == "portrait" {
            "portrait"
        } else {
            "landscape"
        };
        let rhours = refresh_hours.clamp(1, 168);
        let dprof = if display_profile.trim().is_empty() {
            "spectra6_73"
        } else {
            display_profile.trim()
        };

        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let mut suffix = 2u32;
            while conn
                .query_row("SELECT 1 FROM frames WHERE slug = ?1 UNION SELECT 1 FROM frame_slug_aliases WHERE slug = ?1", params![slug], |r| {
                    r.get::<_, i64>(0)
                })
                .optional()
                .map_err(|e| e.to_string())?
                .is_some()
            {
                slug = format!("{base_slug}-{suffix}");
                suffix += 1;
            }
            let code = if adoptable {
                Some(Self::unique_adoption_code(&conn)?)
            } else {
                None
            };
            conn.execute(
                "INSERT INTO frames (id, slug, name, subtitle, token, orientation, refresh_hours, shuffle, adoptable, adoption_code, display_profile, is_nsfw, friend_photo_mode, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'approve', ?13)",
                params![
                    frame_id,
                    slug,
                    name.trim(),
                    subtitle.trim(),
                    token,
                    orient,
                    rhours,
                    if shuffle { 1 } else { 0 },
                    if adoptable { 1 } else { 0 },
                    code,
                    dprof,
                    if is_nsfw { 1 } else { 0 },
                    now
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        self.get_frame(&frame_id)?
            .ok_or_else(|| "Created frame missing".to_string())
    }

    pub fn set_frame_adoptable(
        &self,
        frame_id: &str,
        adoptable: bool,
        regenerate: bool,
    ) -> Result<Option<FrameRow>, String> {
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let existing: Option<Option<String>> = conn
                .query_row(
                    "SELECT adoption_code FROM frames WHERE id = ?1",
                    params![frame_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            let Some(cur_code) = existing else {
                return Ok(None);
            };
            if adoptable {
                let code = match cur_code {
                    Some(c) if !c.is_empty() && !regenerate => c,
                    _ => Self::unique_adoption_code(&conn)?,
                };
                conn.execute(
                    "UPDATE frames SET adoptable = 1, adoption_code = ?1 WHERE id = ?2",
                    params![code, frame_id],
                )
                .map_err(|e| e.to_string())?;
            } else {
                conn.execute(
                    "UPDATE frames SET adoptable = 0, adoption_code = NULL WHERE id = ?1",
                    params![frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        self.get_frame(frame_id)
    }

    pub fn update_frame_privacy(
        &self,
        frame_id: &str,
        guest_mode: Option<bool>,
        friend_photo_mode: Option<&str>,
    ) -> Result<Option<FrameRow>, String> {
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(g) = guest_mode {
                conn.execute(
                    "UPDATE frames SET guest_mode = ?1 WHERE id = ?2",
                    params![if g { 1 } else { 0 }, frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            if let Some(m) = friend_photo_mode {
                let clean = match m {
                    "approve" => "approve",
                    "auto" => "auto",
                    _ => "off",
                };
                conn.execute(
                    "UPDATE frames SET friend_photo_mode = ?1 WHERE id = ?2",
                    params![clean, frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        self.get_frame(frame_id)
    }

    pub fn adopt_frame_by_code(&self, code: &str, user_id: &str) -> Result<Option<FrameRow>, String> {
        let norm = normalize_adoption_code(code);
        if norm.is_empty() {
            return Ok(None);
        }
        let now = utc_now_iso();
        let frame_id: Option<String> = {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let found: Option<String> = conn
                .query_row(
                    "SELECT id FROM frames WHERE adoptable = 1 AND adoption_code = ?1",
                    params![norm],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            let Some(fid) = found else {
                return Ok(None);
            };
            conn.execute(
                "UPDATE frames SET adoptable = 0, adoption_code = NULL, adopted_by_user_id = ?1, adopted_at = ?2 WHERE id = ?3 AND adoptable = 1",
                params![user_id, now, fid],
            )
            .map_err(|e| e.to_string())?;
            if user_id != "local-admin" {
                // Clean ownership handoff: remove any prior owner/editor memberships so the
                // adopting user starts with a 100% private frame.
                conn.execute(
                    "DELETE FROM frame_memberships WHERE frame_id = ?1",
                    params![fid],
                )
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "INSERT INTO frame_memberships (frame_id, user_id, role, granted_by, created_at)
                     VALUES (?1, ?2, 'owner', 'self-adoption', ?3)",
                    params![fid, user_id, now],
                )
                .map_err(|e| e.to_string())?;
            }
            Some(fid)
        };
        match frame_id {
            Some(fid) => self.get_frame(&fid),
            None => Ok(None),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_frame(
        &self,
        frame_id: &str,
        name: Option<&str>,
        subtitle: Option<&str>,
        orientation: Option<&str>,
        refresh_hours: Option<i64>,
        shuffle: Option<bool>,
        pinned_photo_id: Option<Option<&str>>,
        token: Option<&str>,
        allow_open_wifi: Option<bool>,
        firmware_channel: Option<&str>,
        display_profile: Option<&str>,
        allow_friend_notes: Option<bool>,
        is_nsfw: Option<bool>,
    ) -> Result<Option<FrameRow>, String> {
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(v) = name {
                let clean_name = v.trim();
                conn.execute("UPDATE frames SET name = ?1 WHERE id = ?2", params![clean_name, frame_id])
                    .map_err(|e| e.to_string())?;
                // If this frame has never paired with a physical ESP32 yet, also sync its slug cleanly!
                let cur: Option<(String, Option<String>)> = conn
                    .query_row(
                        "SELECT slug, last_seen_at FROM frames WHERE id = ?1",
                        params![frame_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;
                if let Some((old_slug, None)) = cur {
                    let base = slugify(clean_name);
                    if !base.is_empty() && base != old_slug {
                        let mut cand = base.clone();
                        let mut suffix = 2u32;
                        while conn
                            .query_row(
                                "SELECT 1 FROM frames WHERE slug = ?1 AND id != ?2
                                 UNION SELECT 1 FROM frame_slug_aliases WHERE slug = ?1 AND frame_id != ?2",
                                params![cand, frame_id],
                                |r| r.get::<_, i64>(0),
                            )
                            .optional()
                            .map_err(|e| e.to_string())?
                            .is_some()
                        {
                            cand = format!("{base}-{suffix}");
                            suffix += 1;
                        }
                        if cand != old_slug {
                            let old_dir = self.cfg.media_dir.join(&old_slug);
                            let new_dir = self.cfg.media_dir.join(&cand);
                            let move_ok = if old_dir.exists() && !new_dir.exists() {
                                fs::rename(&old_dir, &new_dir).is_ok()
                            } else {
                                !old_dir.exists()
                            };
                            if move_ok {
                                let old_pref = format!("{old_slug}/");
                                let new_pref = format!("{cand}/");
                                let _ = conn.execute(
                                    "UPDATE frames SET slug = ?1 WHERE id = ?2",
                                    params![cand, frame_id],
                                );
                                // Keep answering to the old slug in case a board was already given it.
                                let _ = conn.execute(
                                    "INSERT OR IGNORE INTO frame_slug_aliases (slug, frame_id, created_at) VALUES (?1, ?2, ?3)",
                                    params![old_slug, frame_id, utc_now_iso()],
                                );
                                let _ = conn.execute(
                                    "DELETE FROM frame_slug_aliases WHERE slug = ?1 AND frame_id = ?2",
                                    params![cand, frame_id],
                                );
                                let _ = conn.execute(
                                    "UPDATE photos SET
                                        original_rel = CASE WHEN original_rel LIKE ?1 THEN ?2 || substr(original_rel, ?3) ELSE original_rel END,
                                        preview_rel  = CASE WHEN preview_rel  LIKE ?1 THEN ?2 || substr(preview_rel,  ?3) ELSE preview_rel  END,
                                        bin_rel      = CASE WHEN bin_rel      LIKE ?1 THEN ?2 || substr(bin_rel,      ?3) ELSE bin_rel      END,
                                        gz_rel       = CASE WHEN gz_rel       LIKE ?1 THEN ?2 || substr(gz_rel,       ?3) ELSE gz_rel       END
                                     WHERE frame_id = ?4",
                                    params![format!("{old_pref}%"), new_pref, (old_pref.len() + 1) as i64, frame_id],
                                );
                            }
                        }
                    }
                }
            }
            if let Some(v) = subtitle {
                conn.execute("UPDATE frames SET subtitle = ?1 WHERE id = ?2", params![v.trim(), frame_id])
                    .map_err(|e| e.to_string())?;
            }
            if let Some(v) = orientation {
                let o = if v == "portrait" { "portrait" } else { "landscape" };
                conn.execute("UPDATE frames SET orientation = ?1 WHERE id = ?2", params![o, frame_id])
                    .map_err(|e| e.to_string())?;
            }
            if let Some(v) = refresh_hours {
                conn.execute(
                    "UPDATE frames SET refresh_hours = ?1 WHERE id = ?2",
                    params![v.clamp(1, 168), frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            if let Some(v) = shuffle {
                conn.execute(
                    "UPDATE frames SET shuffle = ?1 WHERE id = ?2",
                    params![if v { 1 } else { 0 }, frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            if let Some(v) = pinned_photo_id {
                conn.execute(
                    "UPDATE frames SET pinned_photo_id = ?1 WHERE id = ?2",
                    params![v, frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            if let Some(v) = token {
                conn.execute("UPDATE frames SET token = ?1 WHERE id = ?2", params![v, frame_id])
                    .map_err(|e| e.to_string())?;
            }
            if let Some(v) = allow_open_wifi {
                conn.execute(
                    "UPDATE frames SET allow_open_wifi = ?1, wifi_version = COALESCE(wifi_version, 0) + 1 WHERE id = ?2",
                    params![if v { 1 } else { 0 }, frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            if let Some(v) = firmware_channel {
                let ch = if v == "canary" { "canary" } else { "stable" };
                conn.execute(
                    "UPDATE frames SET firmware_channel = ?1 WHERE id = ?2",
                    params![ch, frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            if let Some(v) = display_profile {
                conn.execute(
                    "UPDATE frames SET display_profile = ?1 WHERE id = ?2",
                    params![v.trim(), frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            if let Some(v) = allow_friend_notes {
                conn.execute(
                    "UPDATE frames SET allow_friend_notes = ?1 WHERE id = ?2",
                    params![if v { 1 } else { 0 }, frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            if let Some(v) = is_nsfw {
                conn.execute(
                    "UPDATE frames SET is_nsfw = ?1 WHERE id = ?2",
                    params![if v { 1 } else { 0 }, frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        self.get_frame(frame_id)
    }

    pub fn delete_frame(&self, frame_id: &str) -> Result<Vec<PhotoRow>, String> {
        let photos = self.list_photos(frame_id)?;
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute("DELETE FROM frames WHERE id = ?1", params![frame_id])
            .map_err(|e| e.to_string())?;
        Ok(photos)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_telemetry(
        &self,
        frame_id: &str,
        battery_pct: Option<i64>,
        battery_mv: Option<i64>,
        rssi: Option<i64>,
        cached_count: Option<i64>,
        current_photo_id: Option<&str>,
        firmware_version: Option<&str>,
        board_id: Option<&str>,
    ) -> Result<Option<FrameRow>, String> {
        let now = utc_now_iso();
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            conn.execute(
                "UPDATE frames SET last_seen_at = ?1 WHERE id = ?2",
                params![now, frame_id],
            )
            .map_err(|e| e.to_string())?;
            if let Some(v) = battery_pct {
                conn.execute(
                    "UPDATE frames SET battery_pct = ?1 WHERE id = ?2",
                    params![v.clamp(0, 100), frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            if let Some(v) = battery_mv {
                conn.execute("UPDATE frames SET battery_mv = ?1 WHERE id = ?2", params![v, frame_id])
                    .map_err(|e| e.to_string())?;
            }
            if let Some(v) = rssi {
                conn.execute("UPDATE frames SET rssi = ?1 WHERE id = ?2", params![v, frame_id])
                    .map_err(|e| e.to_string())?;
            }
            if let Some(v) = cached_count {
                conn.execute(
                    "UPDATE frames SET cached_count = ?1 WHERE id = ?2",
                    params![v.max(0), frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            if let Some(v) = current_photo_id {
                conn.execute(
                    "UPDATE frames SET current_photo_id = ?1 WHERE id = ?2",
                    params![v, frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            if let Some(v) = firmware_version {
                conn.execute(
                    "UPDATE frames SET firmware_version = ?1 WHERE id = ?2",
                    params![v.trim().chars().take(32).collect::<String>(), frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            if let Some(v) = board_id {
                conn.execute(
                    "UPDATE frames SET board_id = ?1 WHERE id = ?2",
                    params![v.trim().chars().take(64).collect::<String>(), frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            // Append historical telemetry sample (bounded to 90 days)
            let fw_clean = firmware_version.map(|v| v.trim().chars().take(32).collect::<String>());
            let _ = conn.execute(
                "INSERT INTO telemetry_history (frame_id, battery_pct, battery_mv, rssi, cached_count, firmware_version, recorded_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    frame_id,
                    battery_pct.map(|v| v.clamp(0, 100)),
                    battery_mv,
                    rssi,
                    cached_count.map(|v| v.max(0)),
                    fw_clean,
                    now
                ],
            );
            let cutoff = (Utc::now() - chrono::Duration::days(90)).to_rfc3339();
            let _ = conn.execute(
                "DELETE FROM telemetry_history WHERE recorded_at < ?1",
                params![cutoff],
            );
        }
        self.get_frame(frame_id)
    }

    pub fn set_frame_board_id(&self, frame_id: &str, board_id: &str) -> Result<Option<FrameRow>, String> {
        let clean: String = board_id
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            .take(64)
            .collect();
        if !clean.is_empty() {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            conn.execute(
                "UPDATE frames SET board_id = ?1 WHERE id = ?2",
                params![clean, frame_id],
            )
            .map_err(|e| e.to_string())?;
        }
        self.get_frame(frame_id)
    }

    /// Record the device's reported photo storage (kind + capacity/usage in KiB).
    pub fn set_frame_storage(&self, frame_id: &str, kind: &str, total_kb: i64, used_kb: i64) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "UPDATE frames SET storage_kind = ?1, storage_total_kb = ?2, storage_used_kb = ?3 WHERE id = ?4",
            params![kind, total_kb.max(0), used_kb.clamp(0, total_kb.max(0)), frame_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Record the Wi-Fi network names the device reported (firmware >= 2.4.5).
    /// `saved` is the full list of networks stored on the board, in priority order.
    pub fn set_frame_board_wifi(&self, frame_id: &str, connected: Option<&str>, saved: &[String]) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let saved_json = serde_json::to_string(saved).map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE frames SET wifi_ssid = ?1, board_wifi_ssids = ?2, board_wifi_reported_at = ?3 WHERE id = ?4",
            params![connected, saved_json, utc_now_iso(), frame_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn set_low_battery_alerted(&self, frame_id: &str, alerted_at: Option<&str>) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "UPDATE frames SET low_battery_alerted_at = ?1 WHERE id = ?2",
            params![alerted_at, frame_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    // ---------- Photos ----------

    pub fn list_photos(&self, frame_id: &str) -> Result<Vec<PhotoRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let pinned_id: Option<String> = conn
            .query_row(
                "SELECT pinned_photo_id FROM frames WHERE id = ?1",
                params![frame_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .flatten();

        let mut stmt = conn
            .prepare("SELECT * FROM photos WHERE frame_id = ?1 ORDER BY created_at DESC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![frame_id], |r| {
                let id: String = r.get("id")?;
                let pinned = pinned_id.as_deref() == Some(id.as_str());
                Ok(PhotoRow {
                    id,
                    frame_id: r.get("frame_id")?,
                    caption: r.get::<_, Option<String>>("caption")?.unwrap_or_default(),
                    sha256: r.get("sha256")?,
                    orientation: r
                        .get::<_, Option<String>>("orientation")?
                        .unwrap_or_else(|| "landscape".to_string()),
                    width: r.get("width")?,
                    height: r.get("height")?,
                    original_rel: r.get("original_rel")?,
                    preview_rel: r.get("preview_rel")?,
                    bin_rel: r.get("bin_rel")?,
                    gz_rel: r.get("gz_rel")?,
                    bytes_raw: r.get("bytes_raw")?,
                    bytes_gz: r.get("bytes_gz")?,
                    pinned,
                    is_sensitive: r.get::<_, Option<i64>>("is_sensitive").ok().flatten().unwrap_or(0) != 0,
                    approval_status: r
                        .get::<_, Option<String>>("approval_status")
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| "approved".to_string()),
                    sender_user_id: r.get("sender_user_id").ok().flatten(),
                    sender_name: r
                        .get::<_, Option<String>>("sender_name")
                        .ok()
                        .flatten()
                        .unwrap_or_default(),
                    expires_at: r.get("expires_at").ok().flatten(),
                    created_at: r.get("created_at")?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn get_photo(&self, frame_id: &str, photo_id: &str) -> Result<Option<PhotoRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let pinned_id: Option<String> = conn
            .query_row(
                "SELECT pinned_photo_id FROM frames WHERE id = ?1",
                params![frame_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .flatten();
        conn.query_row(
            "SELECT * FROM photos WHERE frame_id = ?1 AND id = ?2",
            params![frame_id, photo_id],
            |r| {
                let id: String = r.get("id")?;
                Ok(PhotoRow {
                    pinned: pinned_id.as_deref() == Some(id.as_str()),
                    id,
                    frame_id: r.get("frame_id")?,
                    caption: r.get::<_, Option<String>>("caption")?.unwrap_or_default(),
                    sha256: r.get("sha256")?,
                    orientation: r
                        .get::<_, Option<String>>("orientation")?
                        .unwrap_or_else(|| "landscape".to_string()),
                    width: r.get("width")?,
                    height: r.get("height")?,
                    original_rel: r.get("original_rel")?,
                    preview_rel: r.get("preview_rel")?,
                    bin_rel: r.get("bin_rel")?,
                    gz_rel: r.get("gz_rel")?,
                    bytes_raw: r.get("bytes_raw")?,
                    bytes_gz: r.get("bytes_gz")?,
                    is_sensitive: r.get::<_, Option<i64>>("is_sensitive").ok().flatten().unwrap_or(0) != 0,
                    approval_status: r
                        .get::<_, Option<String>>("approval_status")
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| "approved".to_string()),
                    sender_user_id: r.get("sender_user_id").ok().flatten(),
                    sender_name: r
                        .get::<_, Option<String>>("sender_name")
                        .ok()
                        .flatten()
                        .unwrap_or_default(),
                    expires_at: r.get("expires_at").ok().flatten(),
                    created_at: r.get("created_at")?,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn insert_photo(&self, p: &PhotoRow) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let status = if p.approval_status == "pending" {
            "pending"
        } else {
            "approved"
        };
        conn.execute(
            "INSERT INTO photos (id, frame_id, caption, sha256, orientation, width, height, original_rel, preview_rel, bin_rel, gz_rel, bytes_raw, bytes_gz, is_sensitive, approval_status, sender_user_id, sender_name, expires_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            params![
                p.id,
                p.frame_id,
                p.caption,
                p.sha256,
                p.orientation,
                p.width,
                p.height,
                p.original_rel,
                p.preview_rel,
                p.bin_rel,
                p.gz_rel,
                p.bytes_raw,
                p.bytes_gz,
                if p.is_sensitive { 1 } else { 0 },
                status,
                p.sender_user_id,
                p.sender_name,
                p.expires_at,
                p.created_at
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn set_photo_sensitive(&self, frame_id: &str, photo_id: &str, is_sensitive: bool) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "UPDATE photos SET is_sensitive = ?1 WHERE id = ?2 AND frame_id = ?3",
            params![if is_sensitive { 1 } else { 0 }, photo_id, frame_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn approve_photo(&self, frame_id: &str, photo_id: &str, pin_next: bool) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let n = conn
            .execute(
                "UPDATE photos SET approval_status = 'approved' WHERE id = ?1 AND frame_id = ?2",
                params![photo_id, frame_id],
            )
            .map_err(|e| e.to_string())?;
        if n > 0 && pin_next {
            let _ = conn.execute(
                "UPDATE frames SET pinned_photo_id = ?1 WHERE id = ?2",
                params![photo_id, frame_id],
            );
        }
        Ok(n > 0)
    }

    pub fn keep_photo_permanently(&self, frame_id: &str, photo_id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let n = conn
            .execute(
                "UPDATE photos SET expires_at = NULL, approval_status = 'approved' WHERE id = ?1 AND frame_id = ?2",
                params![photo_id, frame_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    /// Remove expired temporary friend photos from DB and return their rows so caller can clean disk files.
    pub fn purge_expired_photos(&self, frame_id: &str) -> Result<Vec<PhotoRow>, String> {
        let now = utc_now_iso();
        let all = self.list_photos(frame_id)?;
        let mut removed = Vec::new();
        for p in all {
            if let Some(ref exp) = p.expires_at {
                if exp.as_str() <= now.as_str() {
                    if let Some(del) = self.delete_photo(frame_id, &p.id)? {
                        removed.push(del);
                    }
                }
            }
        }
        Ok(removed)
    }

    /// Persist the edit settings + pipeline version used for a photo's current render.
    pub fn set_photo_render(&self, photo_id: &str, opts_json: &str, version: i64) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "UPDATE photos SET render_opts = ?1, render_version = ?2 WHERE id = ?3",
            params![opts_json, version, photo_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Saved edit settings JSON for a photo, if any were recorded.
    pub fn get_photo_render_opts(&self, photo_id: &str) -> Result<Option<String>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            "SELECT render_opts FROM photos WHERE id = ?1",
            params![photo_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        .map(|o| o.flatten())
        .map_err(|e| e.to_string())
    }

    /// (photo_id, frame_id) for every photo rendered by an older pipeline version.
    /// Queue every photo on a frame for `rerender_stale_photos` (its screen type changed).
    /// Kept in the database, so a restart part-way through picks up where it left off.
    pub fn mark_frame_photos_stale(&self, frame_id: &str) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute("UPDATE photos SET render_version = 0 WHERE frame_id = ?1", params![frame_id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn photos_needing_render(&self, version: i64) -> Result<Vec<(String, String)>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare("SELECT id, frame_id FROM photos WHERE render_version < ?1 ORDER BY created_at")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![version], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    pub fn update_photo_rendered(
        &self,
        photo_id: &str,
        (width, height): (i64, i64),
        sha256: &str,
        bytes_raw: i64,
        bytes_gz: i64,
    ) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "UPDATE photos SET sha256 = ?1, bytes_raw = ?2, bytes_gz = ?3, width = ?5, height = ?6 WHERE id = ?4",
            params![sha256, bytes_raw, bytes_gz, photo_id, width, height],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_photo_edit(
        &self,
        photo_id: &str,
        caption: Option<&str>,
        orientation: &str,
        width: i64,
        height: i64,
        sha256: &str,
        bytes_raw: i64,
        bytes_gz: i64,
    ) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cap) = caption {
            let clean_cap: String = cap.trim().chars().take(140).collect();
            conn.execute(
                "UPDATE photos SET caption = ?1, orientation = ?2, width = ?3, height = ?4, sha256 = ?5, bytes_raw = ?6, bytes_gz = ?7 WHERE id = ?8",
                params![clean_cap, orientation, width, height, sha256, bytes_raw, bytes_gz, photo_id],
            )
            .map_err(|e| e.to_string())?;
        } else {
            conn.execute(
                "UPDATE photos SET orientation = ?1, width = ?2, height = ?3, sha256 = ?4, bytes_raw = ?5, bytes_gz = ?6 WHERE id = ?7",
                params![orientation, width, height, sha256, bytes_raw, bytes_gz, photo_id],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn delete_photo(&self, frame_id: &str, photo_id: &str) -> Result<Option<PhotoRow>, String> {
        let existing = self.get_photo(frame_id, photo_id)?;
        let Some(p) = existing else {
            return Ok(None);
        };
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "DELETE FROM photos WHERE frame_id = ?1 AND id = ?2",
            params![frame_id, photo_id],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE frames SET pinned_photo_id = NULL WHERE id = ?1 AND pinned_photo_id = ?2",
            params![frame_id, photo_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(Some(p))
    }

    // ---------- Users & RBAC ----------

    pub fn get_user(&self, user_id: &str) -> Result<Option<UserRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row("SELECT * FROM users WHERE id = ?1", params![user_id], map_user_row)
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn get_user_by_email(&self, email: &str) -> Result<Option<UserRow>, String> {
        let norm = email.trim().to_lowercase();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            "SELECT * FROM users WHERE lower(email) = ?1",
            params![norm],
            map_user_row,
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn upsert_google_user(
        &self,
        email: &str,
        name: &str,
        avatar_url: &str,
        google_sub: &str,
        promote_admin: bool,
    ) -> Result<UserRow, String> {
        let norm_email = email.trim().to_lowercase();
        let now = utc_now_iso();
        let display = if name.trim().is_empty() {
            norm_email.split('@').next().unwrap_or("User").to_string()
        } else {
            name.trim().to_string()
        };
        let uid: String = {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let existing: Option<(String, String)> = conn
                .query_row(
                    "SELECT id, role FROM users WHERE google_sub = ?1 OR lower(email) = ?2",
                    params![google_sub, norm_email],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;

            if let Some((eid, erole)) = existing {
                let role = if promote_admin { "admin" } else { erole.as_str() };
                conn.execute(
                    "UPDATE users SET email = ?1, name = ?2, avatar_url = ?3, google_sub = ?4, role = ?5, last_login_at = ?6 WHERE id = ?7",
                    params![norm_email, display, avatar_url, google_sub, role, now, eid],
                )
                .map_err(|e| e.to_string())?;
                eid
            } else {
                let nid = Uuid::new_v4().to_string();
                let role = if promote_admin { "admin" } else { "user" };
                conn.execute(
                    "INSERT INTO users (id, email, name, avatar_url, google_sub, role, is_active, social_enabled, created_at, last_login_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 1, ?7, ?8)",
                    params![nid, norm_email, display, avatar_url, google_sub, role, now, now],
                )
                .map_err(|e| e.to_string())?;
                nid
            }
        };
        self.get_user(&uid)?
            .ok_or_else(|| "Upserted user missing".to_string())
    }

    pub fn create_invited_user(&self, email: &str, name: &str, role: &str) -> Result<UserRow, String> {
        self.create_or_find_invited_user(email, name, role).map(|(u, _)| u)
    }

    /// Returns (user, already_existed). An existing account keeps its role (it can be raised to
    /// admin, never lowered) and is re-activated.
    pub fn create_or_find_invited_user(&self, email: &str, name: &str, role: &str) -> Result<(UserRow, bool), String> {
        let norm_email = email.trim().to_lowercase();
        let now = utc_now_iso();
        let clean_role = if role == "admin" { "admin" } else { "user" };
        let mut existed = false;
        let uid: String = {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let existing: Option<String> = conn
                .query_row(
                    "SELECT id FROM users WHERE lower(email) = ?1",
                    params![norm_email],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if let Some(eid) = existing {
                conn.execute(
                    "UPDATE users SET name = CASE WHEN name = '' AND ?1 != '' THEN ?1 ELSE name END,
                                      role = CASE WHEN ?2 = 'admin' THEN 'admin' ELSE role END,
                                      is_active = 1
                     WHERE id = ?3",
                    params![name.trim(), clean_role, eid],
                )
                .map_err(|e| e.to_string())?;
                existed = true;
                eid
            } else {
                let nid = Uuid::new_v4().to_string();
                let disp = if name.trim().is_empty() {
                    norm_email.split('@').next().unwrap_or("Member").to_string()
                } else {
                    name.trim().to_string()
                };
                conn.execute(
                    "INSERT INTO users (id, email, name, avatar_url, google_sub, role, is_active, social_enabled, created_at)
                     VALUES (?1, ?2, ?3, '', NULL, ?4, 1, 1, ?5)",
                    params![nid, norm_email, disp, clean_role, now],
                )
                .map_err(|e| e.to_string())?;
                nid
            }
        };
        let user = self.get_user(&uid)?.ok_or_else(|| "Invited user missing".to_string())?;
        Ok((user, existed))
    }

    /// Add one frame membership without lowering a role the person already has there.
    pub fn add_frame_membership_keep_higher(&self, frame_id: &str, user_id: &str, role: &str, granted_by: &str) -> Result<(), String> {
        let r = match role {
            "owner" => "owner",
            "viewer" => "viewer",
            _ => "editor",
        };
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO frame_memberships (frame_id, user_id, role, granted_by, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5 WHERE EXISTS (SELECT 1 FROM frames WHERE id = ?1)
             ON CONFLICT(frame_id, user_id) DO UPDATE SET role = CASE
                 WHEN frame_memberships.role = 'owner' OR excluded.role = 'owner' THEN 'owner'
                 WHEN frame_memberships.role = 'editor' OR excluded.role = 'editor' THEN 'editor'
                 ELSE 'viewer' END",
            params![frame_id, user_id, r, granted_by, utc_now_iso()],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn update_user(
        &self,
        user_id: &str,
        role: Option<&str>,
        is_active: Option<bool>,
        social_enabled: Option<bool>,
        name: Option<&str>,
    ) -> Result<Option<UserRow>, String> {
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(r) = role {
                if r == "admin" || r == "user" {
                    conn.execute("UPDATE users SET role = ?1 WHERE id = ?2", params![r, user_id])
                        .map_err(|e| e.to_string())?;
                }
            }
            if let Some(v) = is_active {
                conn.execute(
                    "UPDATE users SET is_active = ?1 WHERE id = ?2",
                    params![if v { 1 } else { 0 }, user_id],
                )
                .map_err(|e| e.to_string())?;
            }
            if let Some(v) = social_enabled {
                conn.execute(
                    "UPDATE users SET social_enabled = ?1 WHERE id = ?2",
                    params![if v { 1 } else { 0 }, user_id],
                )
                .map_err(|e| e.to_string())?;
            }
            if let Some(v) = name {
                conn.execute("UPDATE users SET name = ?1 WHERE id = ?2", params![v.trim(), user_id])
                    .map_err(|e| e.to_string())?;
            }
        }
        self.get_user(user_id)
    }

    pub fn set_user_tour_completed(&self, user_id: &str, completed: bool) -> Result<(), String> {
        if user_id == "local-admin" {
            return Ok(());
        }
        let val = if completed { Some(utc_now_iso()) } else { None };
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "UPDATE users SET tour_completed_at = ?1 WHERE id = ?2",
            params![val, user_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_users_with_memberships(&self) -> Result<Vec<UserRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut users = Vec::new();
        {
            let mut stmt = conn
                .prepare("SELECT * FROM users ORDER BY CASE WHEN role = 'admin' THEN 0 ELSE 1 END, created_at ASC")
                .map_err(|e| e.to_string())?;
            let rows = stmt.query_map([], map_user_row).map_err(|e| e.to_string())?;
            for r in rows {
                users.push(r.map_err(|e| e.to_string())?);
            }
        }

        let mut mems_by_user: HashMap<String, Vec<UserFrameMembership>> = HashMap::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT fm.user_id, fm.frame_id, fm.role, f.name, f.slug
                     FROM frame_memberships fm
                     INNER JOIN frames f ON f.id = fm.frame_id
                     ORDER BY f.name ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        UserFrameMembership {
                            frame_id: r.get(1)?,
                            role: r.get(2)?,
                            frame_name: r.get(3)?,
                            frame_slug: r.get(4)?,
                        },
                    ))
                })
                .map_err(|e| e.to_string())?;
            for r in rows.flatten() {
                mems_by_user.entry(r.0).or_default().push(r.1);
            }
        }

        let mut circles_by_user: HashMap<String, Vec<CircleBrief>> = HashMap::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT uc.user_id, c.id, c.name
                     FROM user_circles uc
                     INNER JOIN circles c ON c.id = uc.circle_id
                     ORDER BY c.name ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        CircleBrief {
                            id: r.get(1)?,
                            name: r.get(2)?,
                        },
                    ))
                })
                .map_err(|e| e.to_string())?;
            for r in rows.flatten() {
                circles_by_user.entry(r.0).or_default().push(r.1);
            }
        }

        for u in &mut users {
            u.frames = mems_by_user.remove(&u.id).unwrap_or_default();
            u.circles = circles_by_user.remove(&u.id).unwrap_or_default();
        }
        Ok(users)
    }

    pub fn get_membership_role(&self, frame_id: &str, user_id: &str) -> Result<Option<String>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            "SELECT role FROM frame_memberships WHERE frame_id = ?1 AND user_id = ?2",
            params![frame_id, user_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn set_user_frame_memberships(
        &self,
        user_id: &str,
        memberships: &[(String, String)],
        granted_by: &str,
    ) -> Result<Vec<UserFrameMembership>, String> {
        let now = utc_now_iso();
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let mut valid = HashSet::new();
            {
                let mut stmt = conn.prepare("SELECT id FROM frames").map_err(|e| e.to_string())?;
                for id in stmt
                    .query_map([], |r| r.get::<_, String>(0))
                    .map_err(|e| e.to_string())?
                    .flatten()
                {
                    valid.insert(id);
                }
            }
            // Update in place (keeps can_view_sensitive and who granted it), remove only the
            // frames that left the list, all or nothing.
            let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
            let mut seen = HashSet::new();
            for (fid, role) in memberships {
                if !valid.contains(fid) || !seen.insert(fid.clone()) {
                    continue;
                }
                let r = match role.as_str() {
                    "owner" => "owner",
                    "viewer" => "viewer",
                    _ => "editor",
                };
                tx.execute(
                    "INSERT INTO frame_memberships (frame_id, user_id, role, granted_by, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(frame_id, user_id) DO UPDATE SET role = excluded.role",
                    params![fid, user_id, r, granted_by, now],
                )
                .map_err(|e| e.to_string())?;
            }
            let mut stmt = tx
                .prepare("SELECT frame_id FROM frame_memberships WHERE user_id = ?1")
                .map_err(|e| e.to_string())?;
            let current: Vec<String> = stmt
                .query_map(params![user_id], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .flatten()
                .collect();
            drop(stmt);
            for fid in current.iter().filter(|f| !seen.contains(*f)) {
                tx.execute(
                    "DELETE FROM frame_memberships WHERE user_id = ?1 AND frame_id = ?2",
                    params![user_id, fid],
                )
                .map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())?;
        }
        let all = self.list_users_with_memberships()?;
        Ok(all
            .into_iter()
            .find(|u| u.id == user_id)
            .map(|u| u.frames)
            .unwrap_or_default())
    }

    pub fn grant_frame_owner(&self, frame_id: &str, user_id: &str, granted_by: &str) -> Result<(), String> {
        if user_id == "local-admin" {
            return Ok(());
        }
        let now = utc_now_iso();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO frame_memberships (frame_id, user_id, role, granted_by, created_at)
             VALUES (?1, ?2, 'owner', ?3, ?4)
             ON CONFLICT(frame_id, user_id) DO UPDATE SET role = 'owner'",
            params![frame_id, user_id, granted_by, now],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// May this frame member see this photo? `key` is the photo's id or one of its media paths.
    /// Sensitive photos need the frame's permission. While one is still waiting for approval,
    /// only people who share an NSFW-enabled circle with the sender may see it at all.
    /// Unknown photos return true (the caller answers "not found").
    pub fn can_user_see_photo(&self, frame_id: &str, key: &str, user_id: &str) -> Result<bool, String> {
        let row: Option<(i64, String, Option<String>)> = {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            conn.query_row(
                "SELECT COALESCE(is_sensitive, 0), COALESCE(approval_status, 'approved'), sender_user_id FROM photos
                 WHERE frame_id = ?1 AND (id = ?2 OR original_rel = ?2 OR preview_rel = ?2 OR bin_rel = ?2 OR gz_rel = ?2) LIMIT 1",
                params![frame_id, key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?
        };
        let Some((sensitive, status, sender)) = row else { return Ok(true) };
        if sensitive == 0 {
            return Ok(true);
        }
        if !self.can_user_view_sensitive(frame_id, user_id)? {
            return Ok(false);
        }
        if status != "pending" || user_id == "local-admin" {
            return Ok(true);
        }
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Ok(sender.is_some_and(|s| Self::pair_allows_conn(&conn, &s, user_id, CircleFeature::Nsfw)))
    }

    /// People who may review an NSFW photo from `sender_id` on this frame: active owners and
    /// editors allowed to see sensitive photos who share an NSFW-enabled circle with the sender.
    pub fn nsfw_reviewer_ids(&self, frame_id: &str, sender_id: &str) -> Result<Vec<String>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Self::nsfw_reviewer_ids_conn(&conn, frame_id, sender_id)
    }

    fn nsfw_reviewer_ids_conn(conn: &Connection, frame_id: &str, sender_id: &str) -> Result<Vec<String>, String> {
        let mut stmt = conn
            .prepare(
                "SELECT m.user_id FROM frame_memberships m INNER JOIN users u ON u.id = m.user_id
                 WHERE m.frame_id = ?1 AND u.is_active = 1 AND m.user_id != ?2
                   AND (m.role = 'owner' OR (m.role = 'editor' AND COALESCE(m.can_view_sensitive, 0) = 1))",
            )
            .map_err(|e| e.to_string())?;
        let ids: Vec<String> = stmt
            .query_map(params![frame_id, sender_id], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        Ok(ids
            .into_iter()
            .filter(|id| Self::pair_allows_conn(conn, sender_id, id, CircleFeature::Nsfw))
            .collect())
    }

    pub fn can_user_view_sensitive(&self, frame_id: &str, user_id: &str) -> Result<bool, String> {
        if user_id == "local-admin" {
            return Ok(true);
        }
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let row: Option<(String, i64)> = conn
            .query_row(
                "SELECT role, COALESCE(can_view_sensitive, 0) FROM frame_memberships WHERE frame_id = ?1 AND user_id = ?2",
                params![frame_id, user_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        Ok(matches!(row, Some((r, flag)) if r == "owner" || flag != 0))
    }

    /// "Hidden" for anyone in a circle that uses that wording (and by default); "NSFW" only
    /// for people whose circles all say NSFW.
    pub fn user_sensitive_label(&self, user_id: &str) -> String {
        if user_id == "local-admin" {
            return "Hidden".to_string();
        }
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let (total, plain): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(c.hidden_wording), 0) FROM circles c
                 INNER JOIN user_circles uc ON uc.circle_id = c.id WHERE uc.user_id = ?1",
                params![user_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        if total > 0 && plain == 0 { "NSFW" } else { "Hidden" }.to_string()
    }

    pub fn list_frame_members(&self, frame_id: &str) -> Result<Vec<FrameMemberDetail>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT u.id, u.name, u.email, u.avatar_url, fm.role, COALESCE(fm.can_view_sensitive, 0)
                 FROM frame_memberships fm
                 INNER JOIN users u ON u.id = fm.user_id
                 WHERE fm.frame_id = ?1
                 ORDER BY CASE fm.role WHEN 'owner' THEN 0 WHEN 'editor' THEN 1 ELSE 2 END, u.name ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![frame_id], |r| {
                let role: String = r.get(4)?;
                let flag: i64 = r.get(5)?;
                Ok(FrameMemberDetail {
                    user_id: r.get(0)?,
                    name: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    email: r.get(2)?,
                    avatar_url: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    can_view_sensitive: role == "owner" || flag != 0,
                    role,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    pub fn list_eligible_circle_peers(
        &self,
        owner_user_id: &str,
        frame_id: &str,
    ) -> Result<Vec<CirclePeerBrief>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT DISTINCT u.id, u.name, u.email, u.avatar_url
                 FROM users u
                 INNER JOIN user_circles uc_other ON uc_other.user_id = u.id
                 INNER JOIN user_circles uc_me ON uc_me.circle_id = uc_other.circle_id AND uc_me.user_id = ?1
                 INNER JOIN circles c ON c.id = uc_me.circle_id
                 WHERE u.id != ?1 AND u.is_active = 1
                   AND (c.show_members = 1 OR EXISTS (
                     SELECT 1 FROM friendships f WHERE f.status = 'accepted'
                       AND ((f.requester_id = ?1 AND f.addressee_id = u.id) OR (f.requester_id = u.id AND f.addressee_id = ?1))
                   ))
                   AND NOT EXISTS (
                     SELECT 1 FROM frame_memberships fm WHERE fm.frame_id = ?2 AND fm.user_id = u.id
                   )
                 ORDER BY u.name ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![owner_user_id, frame_id], |r| {
                Ok(CirclePeerBrief {
                    user_id: r.get(0)?,
                    name: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    email: r.get(2)?,
                    avatar_url: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    /// Owner adds/updates a co-editor or viewer STRICTLY within their shared Privacy Circle.
    /// `can_view_sensitive` defaults to `false` unless explicitly granted (owners always see all).
    pub fn owner_upsert_frame_member(
        &self,
        frame_id: &str,
        owner_user_id: &str,
        target_user_id: &str,
        role: &str,
        can_view_sensitive: bool,
    ) -> Result<bool, String> {
        let now = utc_now_iso();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if owner_user_id != "local-admin"
            && !Self::users_share_circle_conn(&conn, owner_user_id, target_user_id)
        {
            return Ok(false);
        }
        let clean_role = match role {
            "viewer" => "viewer",
            "owner" => "owner",
            _ => "editor",
        };
        let sens_flag = if clean_role == "owner" || can_view_sensitive { 1 } else { 0 };
        conn.execute(
            "INSERT INTO frame_memberships (frame_id, user_id, role, can_view_sensitive, granted_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(frame_id, user_id) DO UPDATE SET role = excluded.role, can_view_sensitive = excluded.can_view_sensitive",
            params![frame_id, target_user_id, clean_role, sens_flag, owner_user_id, now],
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    }

    pub fn owner_update_frame_member(
        &self,
        frame_id: &str,
        target_user_id: &str,
        role: Option<&str>,
        can_view_sensitive: Option<bool>,
    ) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let existing_role: Option<String> = conn
            .query_row(
                "SELECT role FROM frame_memberships WHERE frame_id = ?1 AND user_id = ?2",
                params![frame_id, target_user_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(cur_role) = existing_role else {
            return Ok(false);
        };
        if let Some(r) = role {
            let clean = match r {
                "viewer" => "viewer",
                "owner" => "owner",
                _ => "editor",
            };
            if cur_role == "owner" && clean != "owner" {
                let owner_count: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM frame_memberships WHERE frame_id = ?1 AND role = 'owner'",
                        params![frame_id],
                        |row| row.get(0),
                    )
                    .unwrap_or(0);
                if owner_count <= 1 {
                    return Err("Cannot demote the sole owner of a frame".to_string());
                }
            }
            conn.execute(
                "UPDATE frame_memberships SET role = ?1 WHERE frame_id = ?2 AND user_id = ?3",
                params![clean, frame_id, target_user_id],
            )
            .map_err(|e| e.to_string())?;
        }
        if let Some(sens) = can_view_sensitive {
            conn.execute(
                "UPDATE frame_memberships SET can_view_sensitive = ?1 WHERE frame_id = ?2 AND user_id = ?3",
                params![if sens { 1 } else { 0 }, frame_id, target_user_id],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(true)
    }

    pub fn owner_remove_frame_member(&self, frame_id: &str, target_user_id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let owner_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM frame_memberships WHERE frame_id = ?1 AND role = 'owner'",
                params![frame_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let target_role: Option<String> = conn
            .query_row(
                "SELECT role FROM frame_memberships WHERE frame_id = ?1 AND user_id = ?2",
                params![frame_id, target_user_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if target_role.as_deref() == Some("owner") && owner_count <= 1 {
            return Err("Cannot remove the sole owner of a frame".to_string());
        }
        let n = conn
            .execute(
                "DELETE FROM frame_memberships WHERE frame_id = ?1 AND user_id = ?2",
                params![frame_id, target_user_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    // ---------- Encrypted Wi-Fi Networks & Presets ----------

    pub fn list_frame_wifi(
        &self,
        frame_id: &str,
        include_secrets: bool,
    ) -> Result<Vec<WifiNetworkRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT id, ssid, password_enc, priority, preset_id, created_at
                 FROM frame_wifi_networks WHERE frame_id = ?1 ORDER BY priority ASC, created_at ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![frame_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })
            .map_err(|e| e.to_string())?;

        let mut out = Vec::new();
        for row in rows {
            let (id, ssid, pwd_enc, priority, preset_id, created_at) =
                row.map_err(|e| e.to_string())?;
            let pass = if include_secrets {
                let dec = if pwd_enc.is_empty() {
                    String::new()
                } else {
                    crypto::decrypt_secret(&pwd_enc, &self.cfg).unwrap_or_default()
                };
                Some(dec)
            } else {
                None
            };
            out.push(WifiNetworkRow {
                id,
                ssid,
                priority,
                preset_id,
                has_password: !pwd_enc.is_empty(),
                pass,
                created_at,
            });
        }
        Ok(out)
    }

    pub fn set_frame_wifi(
        &self,
        frame_id: &str,
        networks: &[(Option<String>, Option<String>, String, Option<String>)],
        allow_open_wifi: Option<bool>,
        // Admins may attach any saved network. Others may only keep the ones already on this
        // frame: attaching a preset copies its password, which the frame owner can then read.
        allow_any_preset: bool,
    ) -> Result<(FrameRow, Vec<WifiNetworkRow>), String> {
        let now = utc_now_iso();
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let mut existing_by_id: HashMap<String, String> = HashMap::new();
            let mut existing_by_ssid: HashMap<String, String> = HashMap::new();
            let mut existing_presets: HashSet<String> = HashSet::new();
            {
                let mut stmt = conn
                    .prepare("SELECT id, ssid, password_enc, preset_id FROM frame_wifi_networks WHERE frame_id = ?1")
                    .map_err(|e| e.to_string())?;
                for row in stmt
                    .query_map(params![frame_id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, Option<String>>(3)?,
                        ))
                    })
                    .map_err(|e| e.to_string())?
                    .flatten()
                {
                    existing_by_id.insert(row.0, row.2.clone());
                    existing_by_ssid.insert(row.1, row.2);
                    if let Some(pid) = row.3 {
                        existing_presets.insert(pid);
                    }
                }
            }

            let mut presets: HashMap<String, (String, String)> = HashMap::new();
            {
                let mut stmt = conn
                    .prepare("SELECT id, ssid, password_enc FROM wifi_presets")
                    .map_err(|e| e.to_string())?;
                for row in stmt
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })
                    .map_err(|e| e.to_string())?
                    .flatten()
                {
                    presets.insert(row.0, (row.1, row.2));
                }
            }

            // All or nothing: a failed insert must not leave the frame with its networks wiped.
            let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
            tx.execute(
                "DELETE FROM frame_wifi_networks WHERE frame_id = ?1",
                params![frame_id],
            )
            .map_err(|e| e.to_string())?;

            let mut seen_ssids = HashSet::new();
            let mut used_ids: HashSet<String> = HashSet::new();
            let mut priority = 0i64;
            for (opt_id, opt_preset, raw_ssid, opt_pass) in networks.iter().take(MAX_WIFI_NETWORKS) {
                let mut ssid = raw_ssid.trim().chars().take(64).collect::<String>();
                let mut pwd_enc = String::new();

                // Unknown, deleted or not-allowed presets are dropped (kept as a plain network).
                let opt_preset: Option<String> = opt_preset
                    .as_ref()
                    .filter(|pid| presets.contains_key(*pid))
                    .filter(|pid| allow_any_preset || existing_presets.contains(*pid))
                    .cloned();
                if let Some(pid) = opt_preset.as_ref() {
                    if let Some((pssid, ppwd)) = presets.get(pid) {
                        if ssid.is_empty() {
                            ssid = pssid.clone();
                        }
                        pwd_enc = ppwd.clone();
                    }
                }
                if ssid.is_empty() || !seen_ssids.insert(ssid.clone()) {
                    continue;
                }

                if let Some(plain) = opt_pass {
                    pwd_enc = if plain.is_empty() {
                        String::new()
                    } else {
                        crypto::encrypt_secret(plain, &self.cfg)?
                    };
                } else if pwd_enc.is_empty() {
                    if let Some(eid) = opt_id {
                        if let Some(prev) = existing_by_id.get(eid) {
                            pwd_enc = prev.clone();
                        }
                    }
                    if pwd_enc.is_empty() {
                        if let Some(prev) = existing_by_ssid.get(&ssid) {
                            pwd_enc = prev.clone();
                        }
                    }
                }

                // Reuse a row id only if it was this frame's own (ids are a global primary key).
                let row_id = opt_id
                    .as_ref()
                    .filter(|s| existing_by_id.contains_key(*s) && used_ids.insert((*s).clone()))
                    .cloned()
                    .unwrap_or_else(|| Uuid::new_v4().to_string());

                tx.execute(
                    "INSERT INTO frame_wifi_networks (id, frame_id, ssid, password_enc, priority, preset_id, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![row_id, frame_id, ssid, pwd_enc, priority, opt_preset, now],
                )
                .map_err(|e| e.to_string())?;
                priority += 1;
            }

            if let Some(open_wifi) = allow_open_wifi {
                tx.execute(
                    "UPDATE frames SET allow_open_wifi = ?1, wifi_version = COALESCE(wifi_version, 0) + 1 WHERE id = ?2",
                    params![if open_wifi { 1 } else { 0 }, frame_id],
                )
                .map_err(|e| e.to_string())?;
            } else {
                tx.execute(
                    "UPDATE frames SET wifi_version = COALESCE(wifi_version, 0) + 1 WHERE id = ?1",
                    params![frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())?;
        }

        let frame = self
            .get_frame(frame_id)?
            .ok_or_else(|| "Frame not found".to_string())?;
        let nets = self.list_frame_wifi(frame_id, false)?;
        Ok((frame, nets))
    }

    pub fn list_wifi_presets(&self) -> Result<Vec<WifiPresetRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare("SELECT id, label, ssid, password_enc, created_at FROM wifi_presets ORDER BY created_at DESC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                let enc: String = r.get(3)?;
                Ok(WifiPresetRow {
                    id: r.get(0)?,
                    label: r.get(1)?,
                    ssid: r.get(2)?,
                    has_password: !enc.is_empty(),
                    created_at: r.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn create_wifi_preset(
        &self,
        label: &str,
        ssid: &str,
        password: &str,
    ) -> Result<WifiPresetRow, String> {
        let pid = Uuid::new_v4().to_string();
        let now = utc_now_iso();
        let enc = if password.is_empty() {
            String::new()
        } else {
            crypto::encrypt_secret(password, &self.cfg)?
        };
        let clean_label: String = label.trim().chars().take(60).collect();
        let clean_ssid: String = ssid.trim().chars().take(64).collect();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO wifi_presets (id, label, ssid, password_enc, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![pid, clean_label, clean_ssid, enc, now],
        )
        .map_err(|e| e.to_string())?;
        Ok(WifiPresetRow {
            id: pid,
            label: clean_label,
            ssid: clean_ssid,
            has_password: !enc.is_empty(),
            created_at: now,
        })
    }

    /// SSID + plain password of one saved network, for writing to a board over USB.
    pub fn wifi_preset_secret(&self, preset_id: &str) -> Result<Option<(String, String)>, String> {
        let row: Option<(String, String)> = {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            conn.query_row(
                "SELECT ssid, password_enc FROM wifi_presets WHERE id = ?1",
                params![preset_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?
        };
        match row {
            None => Ok(None),
            Some((ssid, enc)) if enc.is_empty() => Ok(Some((ssid, String::new()))),
            Some((ssid, enc)) => Ok(Some((ssid, crypto::decrypt_secret(&enc, &self.cfg)?))),
        }
    }

    pub fn delete_wifi_preset(&self, preset_id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let n = conn
            .execute("DELETE FROM wifi_presets WHERE id = ?1", params![preset_id])
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    // ---------- Privacy Circles, Segregated Friends, Board Notes & Comments ----------

    pub fn list_circles(&self) -> Result<Vec<CircleRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT c.*,
                        (SELECT COUNT(*) FROM user_circles uc WHERE uc.circle_id = c.id) AS member_count
                 FROM circles c ORDER BY c.name ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(CircleRow {
                    id: r.get("id")?,
                    name: r.get("name")?,
                    created_at: r.get("created_at")?,
                    member_count: r.get("member_count")?,
                    options: CircleOptions::from_row(r)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    /// New circles get the family-safe options.
    pub fn create_circle(&self, name: &str) -> Result<CircleRow, String> {
        self.create_circle_with(name, CircleOptions::FAMILY)
    }

    /// Creates a circle, or returns the existing one (unchanged) if the name is taken.
    pub fn create_circle_with(&self, name: &str, o: CircleOptions) -> Result<CircleRow, String> {
        let clean: String = name.trim().chars().take(50).collect();
        if let Some(existing) = self.list_circles()?.into_iter().find(|c| c.name.to_lowercase() == clean.to_lowercase()) {
            return Ok(existing);
        }
        let id = Uuid::new_v4().to_string();
        let created_at = utc_now_iso();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO circles (id, name, created_at, allow_photos, allow_notes, allow_nsfw, show_members, hidden_wording)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![id, clean, created_at, o.allow_photos, o.allow_notes, o.allow_nsfw, o.show_members, o.hidden_wording],
        )
        .map_err(|e| e.to_string())?;
        Ok(CircleRow { id, name: clean, created_at, member_count: 0, options: o })
    }

    pub fn update_circle(&self, circle_id: &str, name: &str, o: CircleOptions) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let n = conn
            .execute(
                "UPDATE circles SET name = ?2, allow_photos = ?3, allow_notes = ?4, allow_nsfw = ?5,
                        show_members = ?6, hidden_wording = ?7 WHERE id = ?1",
                params![circle_id, name, o.allow_photos, o.allow_notes, o.allow_nsfw, o.show_members, o.hidden_wording],
            )
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn delete_circle(&self, circle_id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let n = conn
            .execute("DELETE FROM circles WHERE id = ?1", params![circle_id])
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn set_user_circles(&self, user_id: &str, circle_ids: &[String]) -> Result<Vec<CircleBrief>, String> {
        let now = utc_now_iso();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut valid = HashSet::new();
        {
            let mut stmt = conn.prepare("SELECT id FROM circles").map_err(|e| e.to_string())?;
            for id in stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .flatten()
            {
                valid.insert(id);
            }
        }
        conn.execute("DELETE FROM user_circles WHERE user_id = ?1", params![user_id])
            .map_err(|e| e.to_string())?;
        let mut seen = HashSet::new();
        for cid in circle_ids {
            if valid.contains(cid) && seen.insert(cid.clone()) {
                conn.execute(
                    "INSERT INTO user_circles (user_id, circle_id, created_at) VALUES (?1, ?2, ?3)",
                    params![user_id, cid, now],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        let mut stmt = conn
            .prepare(
                "SELECT c.id, c.name FROM user_circles uc
                 INNER JOIN circles c ON c.id = uc.circle_id
                 WHERE uc.user_id = ?1 ORDER BY c.name ASC",
            )
            .map_err(|e| e.to_string())?;
        let out = stmt
            .query_map(params![user_id], |r| {
                Ok(CircleBrief {
                    id: r.get(0)?,
                    name: r.get(1)?,
                })
            })
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        Ok(out)
    }

    fn users_share_circle_conn(conn: &Connection, user_a: &str, user_b: &str) -> bool {
        if user_a == user_b {
            return true;
        }
        if user_a == "local-admin" || user_b == "local-admin" {
            return true;
        }
        let ua: Option<(String, i64, i64)> = conn
            .query_row(
                "SELECT role, is_active, social_enabled FROM users WHERE id = ?1",
                params![user_a],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()
            .flatten();
        let ub: Option<(String, i64, i64)> = conn
            .query_row(
                "SELECT role, is_active, social_enabled FROM users WHERE id = ?1",
                params![user_b],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()
            .flatten();
        let (Some(a), Some(b)) = (ua, ub) else {
            return false;
        };
        if a.1 == 0 || b.1 == 0 || a.2 == 0 || b.2 == 0 {
            return false;
        }
        if a.0 == "admin" || b.0 == "admin" {
            return true;
        }
        conn.query_row(
            "SELECT 1 FROM user_circles a INNER JOIN user_circles b ON a.circle_id = b.circle_id WHERE a.user_id = ?1 AND b.user_id = ?2 LIMIT 1",
            params![user_a, user_b],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .ok()
        .flatten()
        .is_some()
    }

    /// Do these two people's shared circles allow this feature? An admin and someone they share
    /// no circle with keep the basics (photos and notes), never NSFW.
    fn pair_allows_conn(conn: &Connection, user_a: &str, user_b: &str, feature: CircleFeature) -> bool {
        if !Self::users_share_circle_conn(conn, user_a, user_b) {
            return false;
        }
        let col = match feature {
            CircleFeature::Photos => "allow_photos",
            CircleFeature::Notes => "allow_notes",
            CircleFeature::Nsfw => "allow_nsfw",
        };
        let (shared, allowed): (i64, i64) = conn
            .query_row(
                &format!(
                    "SELECT COUNT(*), COALESCE(SUM(c.{col}), 0) FROM user_circles a
                     INNER JOIN user_circles b ON b.circle_id = a.circle_id
                     INNER JOIN circles c ON c.id = a.circle_id
                     WHERE a.user_id = ?1 AND b.user_id = ?2"
                ),
                params![user_a, user_b],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((1, 0));
        if shared == 0 {
            feature != CircleFeature::Nsfw
        } else {
            allowed > 0
        }
    }

    pub fn create_friend_request(&self, requester_id: &str, target_email: &str) -> Result<bool, String> {
        let Some(target) = self.get_user_by_email(target_email)? else {
            return Ok(false);
        };
        if target.id == requester_id {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if !Self::users_share_circle_conn(&conn, requester_id, &target.id) {
            return Ok(false);
        }
        Self::request_friend_conn(&conn, requester_id, &target.id)?;
        Ok(true)
    }

    /// One-tap request from the circle directory. Only people actually listed in the
    /// requester's directory can be reached this way. Returns the new relation.
    pub fn request_friend_in_circle(&self, requester_id: &str, target_id: &str) -> Result<Option<String>, String> {
        if requester_id == target_id {
            return Ok(None);
        }
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if !Self::in_circle_directory_conn(&conn, requester_id, target_id) {
            return Ok(None);
        }
        Self::request_friend_conn(&conn, requester_id, target_id).map(Some)
    }

    /// Shared request logic:
    /// - they already asked me -> accept (we're friends);
    /// - I asked before and they declined -> leave it (no re-nagging; I see "requested");
    /// - I declined them earlier and now ask -> reopen as my request;
    /// - otherwise create a pending request.
    fn request_friend_conn(conn: &Connection, requester_id: &str, target_id: &str) -> Result<String, String> {
        let now = utc_now_iso();
        let existing: Option<(String, String, String)> = conn
            .query_row(
                "SELECT id, status, requester_id FROM friendships
                 WHERE (requester_id = ?1 AND addressee_id = ?2) OR (requester_id = ?2 AND addressee_id = ?1)",
                params![requester_id, target_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        if let Some((fid, status, prev_requester)) = existing {
            let i_asked = prev_requester == requester_id;
            return match (status.as_str(), i_asked) {
                ("accepted", _) => Ok("friends".to_string()),
                ("pending", false) => {
                    conn.execute(
                        "UPDATE friendships SET status = 'accepted', updated_at = ?1 WHERE id = ?2",
                        params![now, fid],
                    )
                    .map_err(|e| e.to_string())?;
                    Ok("friends".to_string())
                }
                ("declined", false) => {
                    conn.execute(
                        "UPDATE friendships SET requester_id = ?1, addressee_id = ?2, status = 'pending', updated_at = ?3 WHERE id = ?4",
                        params![requester_id, target_id, now, fid],
                    )
                    .map_err(|e| e.to_string())?;
                    Ok("requested".to_string())
                }
                _ => Ok("requested".to_string()),
            };
        }

        conn.execute(
            "INSERT INTO friendships (id, requester_id, addressee_id, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'pending', ?4, ?5)",
            params![Uuid::new_v4().to_string(), requester_id, target_id, now, now],
        )
        .map_err(|e| e.to_string())?;
        Ok("requested".to_string())
    }

    /// True when `target` is listed in `viewer`'s circle directory: both active and
    /// social, sharing at least one circle, and `target` hasn't hidden themselves.
    fn in_circle_directory_conn(conn: &Connection, viewer_id: &str, target_id: &str) -> bool {
        conn.query_row(
            "SELECT 1 FROM user_circles me
             INNER JOIN user_circles them ON them.circle_id = me.circle_id
             INNER JOIN circles c ON c.id = me.circle_id AND c.show_members = 1
             INNER JOIN users u ON u.id = them.user_id
             INNER JOIN users v ON v.id = me.user_id
             WHERE me.user_id = ?1 AND them.user_id = ?2
               AND u.is_active = 1 AND u.social_enabled = 1 AND COALESCE(u.circle_hidden, 0) = 0
               AND v.is_active = 1 AND v.social_enabled = 1
             LIMIT 1",
            params![viewer_id, target_id],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .ok()
        .flatten()
        .is_some()
    }

    /// Everyone in the viewer's circles (minus hidden/inactive/non-social people),
    /// with the viewer's friendship state toward each. Names and avatars only.
    pub fn list_circle_directory(&self, viewer_id: &str) -> Result<Vec<CircleMember>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT u.id, COALESCE(u.name, ''), COALESCE(u.avatar_url, ''), c.name,
                        EXISTS (SELECT 1 FROM frame_memberships fm WHERE fm.user_id = u.id AND fm.role = 'owner')
                 FROM user_circles me
                 INNER JOIN user_circles them ON them.circle_id = me.circle_id AND them.user_id != me.user_id
                 INNER JOIN users u ON u.id = them.user_id
                 INNER JOIN circles c ON c.id = me.circle_id AND c.show_members = 1
                 WHERE me.user_id = ?1
                   AND u.is_active = 1 AND u.social_enabled = 1 AND COALESCE(u.circle_hidden, 0) = 0
                 ORDER BY LOWER(COALESCE(NULLIF(u.name, ''), u.id)) ASC, c.name ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows: Vec<(String, String, String, String, bool)> = stmt
            .query_map(params![viewer_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get::<_, i64>(4)? != 0))
            })
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();

        let mut members: Vec<CircleMember> = Vec::new();
        for (uid, name, avatar, circle, has_frame) in rows {
            if let Some(m) = members.iter_mut().find(|m| m.user_id == uid) {
                if !m.circles.contains(&circle) {
                    m.circles.push(circle);
                }
                continue;
            }
            members.push(CircleMember {
                user_id: uid,
                name,
                avatar_url: avatar,
                has_frame,
                circles: vec![circle],
                relation: "none".to_string(),
                friendship_id: None,
            });
        }

        let mut fstmt = conn
            .prepare(
                "SELECT id, requester_id, addressee_id, status FROM friendships
                 WHERE requester_id = ?1 OR addressee_id = ?1",
            )
            .map_err(|e| e.to_string())?;
        let links: Vec<(String, String, String, String)> = fstmt
            .query_map(params![viewer_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        for (fid, req, add, status) in links {
            let i_asked = req == viewer_id;
            let other = if i_asked { &add } else { &req };
            if let Some(m) = members.iter_mut().find(|m| &m.user_id == other) {
                let relation = match (status.as_str(), i_asked) {
                    ("accepted", _) => "friends",
                    ("pending", true) | ("declined", true) => "requested",
                    ("pending", false) => "incoming",
                    _ => "none",
                };
                m.relation = relation.to_string();
                if relation != "none" {
                    m.friendship_id = Some(fid);
                }
            }
        }
        Ok(members)
    }

    pub fn list_user_circle_names(&self, user_id: &str) -> Result<Vec<String>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT c.name FROM user_circles uc INNER JOIN circles c ON c.id = uc.circle_id
                 WHERE uc.user_id = ?1 ORDER BY c.name ASC",
            )
            .map_err(|e| e.to_string())?;
        let names = stmt
            .query_map(params![user_id], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        Ok(names)
    }

    pub fn set_user_circle_hidden(&self, user_id: &str, hidden: bool) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "UPDATE users SET circle_hidden = ?1 WHERE id = ?2",
            params![if hidden { 1 } else { 0 }, user_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn respond_friend_request(
        &self,
        friendship_id: &str,
        user_id: &str,
        action: &str,
    ) -> Result<Option<String>, String> {
        let now = utc_now_iso();
        let new_status = if action == "accept" { "accepted" } else { "declined" };
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT requester_id, addressee_id FROM friendships WHERE id = ?1 AND addressee_id = ?2",
                params![friendship_id, user_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((req_id, add_id)) = row else {
            return Ok(None);
        };
        if new_status == "accepted" && !Self::users_share_circle_conn(&conn, &req_id, &add_id) {
            return Ok(None);
        }
        conn.execute(
            "UPDATE friendships SET status = ?1, updated_at = ?2 WHERE id = ?3",
            params![new_status, now, friendship_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(Some(new_status.to_string()))
    }

    pub fn delete_friendship(&self, friendship_id: &str, user_id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let n = conn
            .execute(
                "DELETE FROM friendships WHERE id = ?1 AND (requester_id = ?2 OR addressee_id = ?2)",
                params![friendship_id, user_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn list_friendships_for_user(&self, user_id: &str) -> Result<FriendshipsList, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT f.id, f.requester_id, f.addressee_id, f.status, f.created_at,
                        u_req.name, u_req.email, u_req.avatar_url,
                        u_add.name, u_add.email, u_add.avatar_url
                 FROM friendships f
                 INNER JOIN users u_req ON u_req.id = f.requester_id
                 INNER JOIN users u_add ON u_add.id = f.addressee_id
                 WHERE (f.requester_id = ?1 OR f.addressee_id = ?1) AND f.status != 'declined'
                 ORDER BY f.updated_at DESC",
            )
            .map_err(|e| e.to_string())?;

        let raw_rows: Vec<(String, String, String, String, String, String, String, String, String, String, String)> = stmt
            .query_map(params![user_id], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                    r.get(6)?,
                    r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                    r.get::<_, Option<String>>(8)?.unwrap_or_default(),
                    r.get(9)?,
                    r.get::<_, Option<String>>(10)?.unwrap_or_default(),
                ))
            })
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();

        let mut accepted = Vec::new();
        let mut incoming = Vec::new();
        let mut outgoing = Vec::new();

        for (fid, req_id, add_id, status, created_at, rn, re, ra, an, ae, aa) in raw_rows {
            let is_req = req_id == user_id;
            let other_id = if is_req { add_id } else { req_id };
            if !Self::users_share_circle_conn(&conn, user_id, &other_id) {
                continue;
            }
            let mut peer = FriendPeer {
                friendship_id: fid,
                user_id: other_id.clone(),
                name: if is_req { an } else { rn },
                email: if is_req { ae } else { re },
                avatar_url: if is_req { aa } else { ra },
                created_at,
                frames: None,
            };
            if status == "accepted" {
                let mut fstmt = conn
                    .prepare(
                        "SELECT fr.id, fr.name, fr.slug,
                                0 AS note_count,
                                NULL AS latest_note_body,
                                NULL AS latest_note_author,
                                COALESCE(fr.orientation, 'landscape'),
                                COALESCE(fr.display_profile, 'spectra6_73')
                         FROM frame_memberships fm
                         INNER JOIN frames fr ON fr.id = fm.frame_id
                         WHERE fm.user_id = ?1 AND fm.role IN ('owner', 'editor')
                           AND fr.is_nsfw = 0
                         ORDER BY fr.name ASC",
                    )
                    .map_err(|e| e.to_string())?;
                let mut frames: Vec<FriendFrameBrief> = fstmt
                    .query_map(params![other_id], |r| {
                        Ok(FriendFrameBrief {
                            id: r.get(0)?,
                            name: r.get(1)?,
                            slug: r.get(2)?,
                            note_count: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                            latest_note_body: r.get(4)?,
                            latest_note_author: r.get(5)?,
                            friend_photo_mode: "off".to_string(),
                            orientation: r.get(6)?,
                            display_profile: r.get(7)?,
                            notes_allowed: false,
                            allow_nsfw: false,
                        })
                    })
                    .map_err(|e| e.to_string())?
                    .flatten()
                    .collect();
                // The same checks that guard sending decide what this viewer is offered.
                for fb in &mut frames {
                    fb.notes_allowed = Self::is_friend_of_frame_editor_conn(&conn, &fb.id, user_id)?;
                    if let Some(mode) = Self::can_friend_drop_photo_conn(&conn, &fb.id, user_id)? {
                        fb.friend_photo_mode = mode;
                        fb.allow_nsfw = !Self::nsfw_reviewer_ids_conn(&conn, &fb.id, user_id)?.is_empty();
                    }
                }
                frames.retain(|fb| fb.notes_allowed || fb.friend_photo_mode != "off");
                // Only notes this viewer may see count toward the preview and the badge.
                let mut nstmt = conn
                    .prepare(
                        "SELECT author_user_id, author_name, body FROM frame_notes
                         WHERE frame_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 40",
                    )
                    .map_err(|e| e.to_string())?;
                for fb in frames.iter_mut().filter(|fb| fb.notes_allowed) {
                    let rows: Vec<(String, String, String)> = nstmt
                        .query_map(params![fb.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                        .map_err(|e| e.to_string())?
                        .flatten()
                        .collect();
                    let visible: Vec<&(String, String, String)> = rows
                        .iter()
                        .filter(|(a, _, _)| Self::note_author_visible_conn(&conn, &fb.id, a, user_id))
                        .collect();
                    fb.note_count = visible.len() as i64;
                    fb.latest_note_author = visible.first().map(|(_, n, _)| n.clone());
                    fb.latest_note_body = visible.first().map(|(_, _, b)| b.clone());
                }
                peer.frames = Some(frames);
                accepted.push(peer);
            } else if !is_req {
                incoming.push(peer);
            } else {
                // They haven't said yes: the circle list doesn't show emails, so neither does this.
                if !peer.name.trim().is_empty() {
                    peer.email.clear();
                }
                outgoing.push(peer);
            }
        }

        Ok(FriendshipsList {
            accepted,
            incoming,
            outgoing,
        })
    }

    pub fn is_friend_of_frame_editor(&self, frame_id: &str, user_id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Self::is_friend_of_frame_editor_conn(&conn, frame_id, user_id)
    }

    fn is_friend_of_frame_editor_conn(conn: &Connection, frame_id: &str, user_id: &str) -> Result<bool, String> {
        let allow: Option<i64> = conn
            .query_row(
                "SELECT CASE WHEN COALESCE(is_nsfw, 0) = 1 THEN 0 ELSE allow_friend_notes END FROM frames WHERE id = ?1",
                params![frame_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if allow.unwrap_or(0) == 0 {
            return Ok(false);
        }
        let mut stmt = conn
            .prepare("SELECT user_id FROM frame_memberships WHERE frame_id = ?1 AND role IN ('owner', 'editor')")
            .map_err(|e| e.to_string())?;
        let editors: Vec<String> = stmt
            .query_map(params![frame_id], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();

        for ed in editors {
            if !Self::pair_allows_conn(conn, user_id, &ed, CircleFeature::Notes) {
                continue;
            }
            let accepted: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM friendships
                     WHERE status = 'accepted'
                       AND ((requester_id = ?1 AND addressee_id = ?2) OR (requester_id = ?2 AND addressee_id = ?1))
                     LIMIT 1",
                    params![user_id, ed],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if accepted.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn friend_rule_conn(conn: &Connection, frame_id: &str, user_id: &str) -> Option<String> {
        conn.query_row(
            "SELECT rule FROM frame_friend_rules WHERE frame_id = ?1 AND user_id = ?2",
            params![frame_id, user_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    /// Friends who could send photos to this frame (accepted friends of an owner/editor who share
    /// a circle with them), each with this frame's rule for them: "ask" | "auto" | "block".
    pub fn list_frame_friend_senders(&self, frame_id: &str) -> Result<Vec<FrameFriendSender>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let owners: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT user_id FROM frame_memberships WHERE frame_id = ?1 AND role IN ('owner', 'editor')")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![frame_id], |r| r.get(0))
                .map_err(|e| e.to_string())?
                .flatten()
                .collect();
            rows
        };
        let members: HashSet<String> = {
            let mut stmt = conn
                .prepare("SELECT user_id FROM frame_memberships WHERE frame_id = ?1")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![frame_id], |r| r.get(0))
                .map_err(|e| e.to_string())?
                .flatten()
                .collect();
            rows
        };
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for owner in &owners {
            let mut stmt = conn
                .prepare(
                    "SELECT u.id, COALESCE(u.name, ''), u.email, COALESCE(u.avatar_url, '')
                     FROM friendships f
                     INNER JOIN users u ON u.id = CASE WHEN f.requester_id = ?1 THEN f.addressee_id ELSE f.requester_id END
                     WHERE f.status = 'accepted' AND (f.requester_id = ?1 OR f.addressee_id = ?1)
                       AND u.is_active = 1 AND u.social_enabled = 1",
                )
                .map_err(|e| e.to_string())?;
            let peers: Vec<(String, String, String, String)> = stmt
                .query_map(params![owner], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .map_err(|e| e.to_string())?
                .flatten()
                .collect();
            for (id, name, email, avatar_url) in peers {
                if members.contains(&id) || !seen.insert(id.clone()) {
                    continue;
                }
                if !Self::pair_allows_conn(&conn, &id, owner, CircleFeature::Photos) {
                    continue;
                }
                let rule = Self::friend_rule_conn(&conn, frame_id, &id).unwrap_or_else(|| "ask".to_string());
                let name = if name.trim().is_empty() {
                    email.split('@').next().unwrap_or("Friend").to_string()
                } else {
                    name
                };
                out.push(FrameFriendSender { user_id: id, name, avatar_url, rule });
            }
        }
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(out)
    }

    /// Sets this frame's rule for one friend. "ask" clears the override.
    pub fn set_frame_friend_rule(&self, frame_id: &str, user_id: &str, rule: &str) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        match rule {
            "auto" | "block" => {
                conn.execute(
                    "INSERT INTO frame_friend_rules (frame_id, user_id, rule, updated_at) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(frame_id, user_id) DO UPDATE SET rule = excluded.rule, updated_at = excluded.updated_at",
                    params![frame_id, user_id, rule, utc_now_iso()],
                )
                .map_err(|e| e.to_string())?;
            }
            _ => {
                conn.execute(
                    "DELETE FROM frame_friend_rules WHERE frame_id = ?1 AND user_id = ?2",
                    params![frame_id, user_id],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    /// Returns `Some("approve")` or `Some("auto")` if `user_id` is an accepted friend (in a shared Circle)
    /// of an owner/editor of `frame_id` and that frame accepts friend photo drops (and is not NSFW).
    pub fn can_friend_drop_photo(&self, frame_id: &str, user_id: &str) -> Result<Option<String>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Self::can_friend_drop_photo_conn(&conn, frame_id, user_id)
    }

    fn can_friend_drop_photo_conn(conn: &Connection, frame_id: &str, user_id: &str) -> Result<Option<String>, String> {
        let row: Option<(String, i64)> = conn
            .query_row(
                "SELECT COALESCE(friend_photo_mode, 'off'), COALESCE(is_nsfw, 0) FROM frames WHERE id = ?1",
                params![frame_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((mode, is_nsfw)) = row else {
            return Ok(None);
        };
        if is_nsfw != 0 || (mode != "approve" && mode != "auto") {
            return Ok(None);
        }
        // Per-friend override: "block" shuts this person out, "auto" skips approval for them.
        let mode = match Self::friend_rule_conn(conn, frame_id, user_id).as_deref() {
            Some("block") => return Ok(None),
            Some("auto") => "auto".to_string(),
            _ => mode,
        };
        let mut stmt = conn
            .prepare("SELECT user_id FROM frame_memberships WHERE frame_id = ?1 AND role IN ('owner', 'editor')")
            .map_err(|e| e.to_string())?;
        let owners: Vec<String> = stmt
            .query_map(params![frame_id], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        for owner_id in owners {
            if !Self::pair_allows_conn(conn, user_id, &owner_id, CircleFeature::Photos) {
                continue;
            }
            let accepted: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM friendships
                     WHERE status = 'accepted'
                       AND ((requester_id = ?1 AND addressee_id = ?2) OR (requester_id = ?2 AND addressee_id = ?1))
                     LIMIT 1",
                    params![user_id, owner_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if accepted.is_some() {
                return Ok(Some(mode));
            }
        }
        Ok(None)
    }

    /// A new on-screen note replaces the old one: clear the flag on every other note.
    pub fn clear_other_onscreen_notes(&self, frame_id: &str, keep_note_id: &str) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "UPDATE frame_notes SET show_on_screen = 0 WHERE frame_id = ?1 AND id != ?2 AND show_on_screen = 1",
            params![frame_id, keep_note_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn create_frame_note(
        &self,
        frame_id: &str,
        photo_id: Option<&str>,
        author_user_id: &str,
        author_name: &str,
        body: &str,
        show_on_screen: bool,
    ) -> Result<FrameNoteRow, String> {
        let nid = Uuid::new_v4().to_string();
        let now = utc_now_iso();
        let clean: String = body
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(180)
            .collect();
        let auth_name = if author_name.trim().is_empty() {
            "Friend"
        } else {
            author_name.trim()
        };
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            if show_on_screen {
                conn.execute(
                    "UPDATE frame_notes SET show_on_screen = 0 WHERE frame_id = ?1",
                    params![frame_id],
                )
                .map_err(|e| e.to_string())?;
            }
            conn.execute(
                "INSERT INTO frame_notes (id, frame_id, photo_id, author_user_id, author_name, body, show_on_screen, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    nid,
                    frame_id,
                    photo_id,
                    author_user_id,
                    auth_name,
                    clean,
                    if show_on_screen { 1 } else { 0 },
                    now
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        self.get_frame_note(&nid)?
            .ok_or_else(|| "Created note missing".to_string())
    }

    pub fn get_frame_note(&self, note_id: &str) -> Result<Option<FrameNoteRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let note: Option<FrameNoteRow> = conn
            .query_row(
                "SELECT id, frame_id, photo_id, author_user_id, author_name, body, show_on_screen, created_at
                 FROM frame_notes WHERE id = ?1",
                params![note_id],
                |r| {
                    Ok(FrameNoteRow {
                        id: r.get(0)?,
                        frame_id: r.get(1)?,
                        photo_id: r.get(2)?,
                        author_user_id: r.get(3)?,
                        author_name: r.get(4)?,
                        body: r.get(5)?,
                        show_on_screen: r.get::<_, i64>(6)? != 0,
                        created_at: r.get(7)?,
                        comments: Vec::new(),
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let Some(mut n) = note else {
            return Ok(None);
        };
        let mut stmt = conn
            .prepare(
                "SELECT id, note_id, author_user_id, author_name, body, created_at
                 FROM note_comments WHERE note_id = ?1 ORDER BY created_at ASC",
            )
            .map_err(|e| e.to_string())?;
        n.comments = stmt
            .query_map(params![note_id], |r| {
                Ok(NoteCommentRow {
                    id: r.get(0)?,
                    note_id: r.get(1)?,
                    author_user_id: r.get(2)?,
                    author_name: r.get(3)?,
                    body: r.get(4)?,
                    created_at: r.get(5)?,
                })
            })
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        Ok(Some(n))
    }

    /// Circles stay apart: someone looking at a frame that isn't theirs sees words written by
    /// the frame's own people, by themselves, and by people they share a circle with, never
    /// by a friend from one of the owner's other circles.
    fn note_author_visible_conn(conn: &Connection, frame_id: &str, author_id: &str, viewer_id: &str) -> bool {
        if author_id.is_empty() || author_id == viewer_id || author_id == "local-admin" {
            return true;
        }
        let author_is_member: bool = conn
            .query_row(
                "SELECT 1 FROM frame_memberships WHERE frame_id = ?1 AND user_id = ?2",
                params![frame_id, author_id],
                |_| Ok(()),
            )
            .optional()
            .ok()
            .flatten()
            .is_some();
        author_is_member || Self::users_share_circle_conn(conn, viewer_id, author_id)
    }

    /// Notes (and their comments) as a friend of the frame's owner may see them.
    /// Frame members see everything; use `list_frame_notes` for them.
    pub fn list_frame_notes_for_friend(&self, frame_id: &str, viewer_id: &str) -> Result<Vec<FrameNoteRow>, String> {
        let mut notes = self.list_frame_notes(frame_id)?;
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        notes.retain(|n| Self::note_author_visible_conn(&conn, frame_id, &n.author_user_id, viewer_id));
        for n in &mut notes {
            n.comments
                .retain(|c| Self::note_author_visible_conn(&conn, frame_id, &c.author_user_id, viewer_id));
        }
        Ok(notes)
    }

    /// May this person be told about `actor_id`'s reply on this note? Same rule as the app:
    /// frame members see everything; a friend must still have access to the frame and be
    /// allowed to see both the note and the person replying.
    pub fn can_hear_note_reply(&self, note: &FrameNoteRow, actor_id: &str, user_id: &str) -> bool {
        let Ok(Some(user)) = self.get_user(user_id) else { return false };
        if !user.is_active {
            return false;
        }
        if matches!(self.get_membership_role(&note.frame_id, user_id), Ok(Some(_))) {
            return true;
        }
        if !user.social_enabled || !self.is_friend_of_frame_editor(&note.frame_id, user_id).unwrap_or(false) {
            return false;
        }
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Self::note_author_visible_conn(&conn, &note.frame_id, &note.author_user_id, user_id)
            && Self::note_author_visible_conn(&conn, &note.frame_id, actor_id, user_id)
    }

    pub fn note_visible_to_friend(&self, note: &FrameNoteRow, viewer_id: &str) -> bool {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Self::note_author_visible_conn(&conn, &note.frame_id, &note.author_user_id, viewer_id)
    }

    pub fn list_frame_notes(&self, frame_id: &str) -> Result<Vec<FrameNoteRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT id, frame_id, photo_id, author_user_id, author_name, body, show_on_screen, created_at
                 FROM frame_notes WHERE frame_id = ?1 ORDER BY created_at DESC LIMIT 40",
            )
            .map_err(|e| e.to_string())?;
        let mut notes: Vec<FrameNoteRow> = stmt
            .query_map(params![frame_id], |r| {
                Ok(FrameNoteRow {
                    id: r.get(0)?,
                    frame_id: r.get(1)?,
                    photo_id: r.get(2)?,
                    author_user_id: r.get(3)?,
                    author_name: r.get(4)?,
                    body: r.get(5)?,
                    show_on_screen: r.get::<_, i64>(6)? != 0,
                    created_at: r.get(7)?,
                    comments: Vec::new(),
                })
            })
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();

        for n in &mut notes {
            let mut cstmt = conn
                .prepare(
                    "SELECT id, note_id, author_user_id, author_name, body, created_at
                     FROM note_comments WHERE note_id = ?1 ORDER BY created_at ASC",
                )
                .map_err(|e| e.to_string())?;
            n.comments = cstmt
                .query_map(params![n.id], |r| {
                    Ok(NoteCommentRow {
                        id: r.get(0)?,
                        note_id: r.get(1)?,
                        author_user_id: r.get(2)?,
                        author_name: r.get(3)?,
                        body: r.get(4)?,
                        created_at: r.get(5)?,
                    })
                })
                .map_err(|e| e.to_string())?
                .flatten()
                .collect();
        }
        Ok(notes)
    }

    pub fn delete_frame_note(&self, note_id: &str) -> Result<Option<FrameNoteRow>, String> {
        let existing = self.get_frame_note(note_id)?;
        if existing.is_none() {
            return Ok(None);
        }
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute("DELETE FROM frame_notes WHERE id = ?1", params![note_id])
            .map_err(|e| e.to_string())?;
        Ok(existing)
    }

    pub fn add_note_comment(
        &self,
        note_id: &str,
        author_user_id: &str,
        author_name: &str,
        body: &str,
    ) -> Result<NoteCommentRow, String> {
        let cid = Uuid::new_v4().to_string();
        let now = utc_now_iso();
        let clean: String = body
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(280)
            .collect();
        let auth_name = if author_name.trim().is_empty() {
            "Member"
        } else {
            author_name.trim()
        };
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO note_comments (id, note_id, author_user_id, author_name, body, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![cid, note_id, author_user_id, auth_name, clean, now],
        )
        .map_err(|e| e.to_string())?;
        Ok(NoteCommentRow {
            id: cid,
            note_id: note_id.to_string(),
            author_user_id: author_user_id.to_string(),
            author_name: auth_name.to_string(),
            body: clean,
            created_at: now,
        })
    }

    // ---------- Admin Invite Links (Closed-Door Invite-Only Signup) ----------

    #[allow(clippy::too_many_arguments)]
    pub fn create_invite_link(
        &self,
        label: &str,
        circle_id: Option<&str>,
        frame_id: Option<&str>,
        frame_role: &str,
        social_enabled: bool,
        max_uses: i64,
        expires_days: Option<i64>,
        created_by: &str,
    ) -> Result<InviteLinkRow, String> {
        let id = Uuid::new_v4().to_string();
        let token = crypto::random_token_urlsafe(18);
        let now = utc_now_iso();
        let clean_label: String = label.trim().chars().take(60).collect();
        let clean_role = if frame_role == "viewer" { "viewer" } else { "editor" };
        let clean_uses = max_uses.clamp(1, 100);
        let expires_at = expires_days.and_then(|d| {
            if d <= 0 {
                None
            } else {
                Some(
                    (Utc::now() + chrono::Duration::days(d.min(365)))
                        .format("%Y-%m-%dT%H:%M:%SZ")
                        .to_string(),
                )
            }
        });
        let cid = circle_id.filter(|s| !s.trim().is_empty());
        let fid = frame_id.filter(|s| !s.trim().is_empty());

        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            conn.execute(
                "INSERT INTO invite_links (id, token, label, circle_id, frame_id, frame_role, social_enabled, max_uses, use_count, expires_at, created_by, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?10, ?11)",
                params![
                    id,
                    token,
                    clean_label,
                    cid,
                    fid,
                    clean_role,
                    if social_enabled { 1 } else { 0 },
                    clean_uses,
                    expires_at,
                    created_by,
                    now
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        self.list_invite_links()?
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| "Created invite missing".to_string())
    }

    pub fn list_invite_links(&self) -> Result<Vec<InviteLinkRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT i.id, i.token, i.label, i.circle_id, c.name AS circle_name,
                        i.frame_id, f.name AS frame_name, i.frame_role, i.social_enabled,
                        i.max_uses, i.use_count, i.expires_at, i.created_by, i.created_at
                 FROM invite_links i
                 LEFT JOIN circles c ON c.id = i.circle_id
                 LEFT JOIN frames f ON f.id = i.frame_id
                 ORDER BY i.created_at DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(InviteLinkRow {
                    id: r.get(0)?,
                    token: r.get(1)?,
                    label: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    circle_id: r.get(3)?,
                    circle_name: r.get(4)?,
                    frame_id: r.get(5)?,
                    frame_name: r.get(6)?,
                    frame_role: r.get::<_, Option<String>>(7)?.unwrap_or_else(|| "editor".to_string()),
                    social_enabled: r.get::<_, i64>(8)? != 0,
                    max_uses: r.get(9)?,
                    use_count: r.get(10)?,
                    expires_at: r.get(11)?,
                    created_by: r.get::<_, Option<String>>(12)?.unwrap_or_default(),
                    created_at: r.get(13)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn get_valid_invite_by_token(&self, token: &str) -> Result<Option<InviteLinkRow>, String> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let all = self.list_invite_links()?;
        let now = Utc::now();
        for inv in all {
            if crypto::constant_time_eq(inv.token.as_bytes(), trimmed.as_bytes()) {
                if inv.use_count >= inv.max_uses {
                    return Ok(None);
                }
                if let Some(ref exp) = inv.expires_at {
                    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(exp) {
                        if dt.with_timezone(&Utc) <= now {
                            return Ok(None);
                        }
                    }
                }
                return Ok(Some(inv));
            }
        }
        Ok(None)
    }

    pub fn ensure_user_in_circle(&self, user_id: &str, circle_id: &str) -> Result<(), String> {
        if user_id == "local-admin" || circle_id.trim().is_empty() {
            return Ok(());
        }
        let now = utc_now_iso();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let _ = conn.execute(
            "INSERT OR IGNORE INTO user_circles (user_id, circle_id, created_at) VALUES (?1, ?2, ?3)",
            params![user_id, circle_id, now],
        );
        Ok(())
    }

    /// Seed a pending welcome friend request from an inviting Admin to a newly invited user,
    /// provided both accounts are real, active, social-enabled, and have no existing friendship row.
    pub fn seed_welcome_friend_request(
        &self,
        inviter_id: &str,
        invitee_id: &str,
    ) -> Result<bool, String> {
        if inviter_id == "local-admin" || invitee_id == "local-admin" || inviter_id == invitee_id {
            return Ok(false);
        }
        let now = utc_now_iso();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let inviter_ok: Option<i64> = conn
            .query_row(
                "SELECT social_enabled FROM users WHERE id = ?1 AND is_active = 1",
                params![inviter_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let invitee_ok: Option<i64> = conn
            .query_row(
                "SELECT social_enabled FROM users WHERE id = ?1 AND is_active = 1",
                params![invitee_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if inviter_ok.unwrap_or(0) == 0 || invitee_ok.unwrap_or(0) == 0 {
            return Ok(false);
        }
        let existing: Option<String> = conn
            .query_row(
                "SELECT id FROM friendships
                 WHERE (requester_id = ?1 AND addressee_id = ?2)
                    OR (requester_id = ?2 AND addressee_id = ?1)",
                params![inviter_id, invitee_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if existing.is_some() {
            return Ok(false);
        }
        let fid = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO friendships (id, requester_id, addressee_id, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'pending', ?4, ?5)",
            params![fid, inviter_id, invitee_id, now, now],
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Atomically consume 1 use of an invite link and apply its Circle, Frame, and Social policy to the user.
    pub fn consume_invite_for_user(&self, invite_id: &str, user_id: &str, is_new_user: bool) -> Result<bool, String> {
        let now = utc_now_iso();
        let (circle_id_out, social_on, inviter_id_opt): (Option<String>, bool, Option<String>) = {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let row: Option<(Option<String>, Option<String>, String, i64, Option<String>, String)> = conn
                .query_row(
                    "SELECT circle_id, frame_id, frame_role, social_enabled, expires_at, COALESCE(created_by, '')
                     FROM invite_links WHERE id = ?1 AND use_count < max_uses",
                    params![invite_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            let Some((circle_id, frame_id, frame_role, social_enabled, expires_at, created_by)) = row else {
                return Ok(false);
            };
            if let Some(ref exp) = expires_at {
                if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(exp) {
                    if dt.with_timezone(&Utc) <= Utc::now() {
                        return Ok(false);
                    }
                }
            }
            let updated = conn
                .execute(
                    "UPDATE invite_links SET use_count = use_count + 1 WHERE id = ?1 AND use_count < max_uses",
                    params![invite_id],
                )
                .map_err(|e| e.to_string())?;
            if updated == 0 {
                return Ok(false);
            }

            // An existing account keeps the social setting an admin may have chosen for it.
            if is_new_user {
                conn.execute(
                    "UPDATE users SET social_enabled = ?1 WHERE id = ?2",
                    params![social_enabled, user_id],
                )
                .map_err(|e| e.to_string())?;
            }

            if let Some(ref cid) = circle_id {
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO user_circles (user_id, circle_id, created_at) VALUES (?1, ?2, ?3)",
                    params![user_id, cid, now],
                );
            }
            if let Some(fid) = frame_id {
                let r = if frame_role == "viewer" { "viewer" } else { "editor" };
                let _ = conn.execute(
                    "INSERT INTO frame_memberships (frame_id, user_id, role, granted_by, created_at)
                     VALUES (?1, ?2, ?3, 'invite-link', ?4)
                     ON CONFLICT(frame_id, user_id) DO UPDATE SET role = CASE
                         WHEN frame_memberships.role IN ('owner', 'editor') THEN frame_memberships.role
                         ELSE excluded.role END",
                    params![fid, user_id, r, now],
                );
            }

            let inviter_id: Option<String> = if !created_by.trim().is_empty() {
                conn.query_row(
                    "SELECT id FROM users WHERE lower(email) = lower(?1) AND is_active = 1",
                    params![created_by.trim()],
                    |r| r.get(0),
                )
                .optional()
                .ok()
                .flatten()
            } else {
                None
            };
            (circle_id, social_enabled != 0, inviter_id)
        };

        if social_on {
            if let Some(inv_id) = inviter_id_opt {
                if inv_id != user_id {
                    if let Some(ref cid) = circle_id_out {
                        let _ = self.ensure_user_in_circle(&inv_id, cid);
                    }
                    let _ = self.seed_welcome_friend_request(&inv_id, user_id);
                }
            }
        }
        Ok(true)
    }

    pub fn delete_invite_link(&self, invite_id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let n = conn
            .execute("DELETE FROM invite_links WHERE id = ?1", params![invite_id])
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    /// Remember (at most once a day) that this person opened FrameHub from an app's
    /// built-in browser and/or the home-screen app. Only dates are stored.
    pub fn note_client_kind(&self, user_id: &str, inapp: bool, homescreen: bool) -> Result<(), String> {
        if !inapp && !homescreen {
            return Ok(());
        }
        let now = utc_now_iso();
        let day_ago = (Utc::now() - chrono::Duration::hours(20)).format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        for (on, col) in [(inapp, "last_inapp_at"), (homescreen, "last_homescreen_at")] {
            if on {
                conn.execute(
                    &format!("UPDATE users SET {col} = ?1 WHERE id = ?2 AND ({col} IS NULL OR {col} < ?3)"),
                    params![now, user_id, day_ago],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    /// Adoption numbers for the admin Health page: active people, how many have phone
    /// notifications on, and who used an in-app browser / the home-screen app (30 days).
    pub fn engagement_stats(&self) -> Result<serde_json::Value, String> {
        let since = (Utc::now() - chrono::Duration::days(30)).format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let one = |sql: &str, p: &[&dyn rusqlite::ToSql]| -> Result<i64, String> {
            conn.query_row(sql, p, |r| r.get(0)).map_err(|e| e.to_string())
        };
        let people = one("SELECT COUNT(*) FROM users WHERE is_active = 1", &[])?;
        let notify = one(
            "SELECT COUNT(DISTINCT ps.user_id) FROM push_subscriptions ps JOIN users u ON u.id = ps.user_id WHERE u.is_active = 1",
            &[],
        )?;
        let inapp = one("SELECT COUNT(*) FROM users WHERE is_active = 1 AND last_inapp_at >= ?1", &[&since])?;
        let inapp_no_notify = one(
            "SELECT COUNT(*) FROM users u WHERE u.is_active = 1 AND u.last_inapp_at >= ?1
               AND NOT EXISTS (SELECT 1 FROM push_subscriptions ps WHERE ps.user_id = u.id)",
            &[&since],
        )?;
        let homescreen = one("SELECT COUNT(*) FROM users WHERE is_active = 1 AND last_homescreen_at >= ?1", &[&since])?;
        Ok(serde_json::json!({
            "people": people,
            "notifications_on": notify,
            "inapp_30d": inapp,
            "inapp_without_notifications_30d": inapp_no_notify,
            "homescreen_30d": homescreen,
        }))
    }

    pub fn collect_observability_stats(&self) -> Result<ObservabilityDbStats, String> {
        let frames = self.list_frames(None, true)?;
        let now = Utc::now();

        let mut online_frames = 0i64;
        let mut overdue_frames = 0i64;
        let mut unpaired_frames = 0i64;
        let mut low_battery_frames = 0i64;
        let mut adoptable_frames = 0i64;
        let mut nsfw_frames = 0i64;

        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());

        let mut frame_health = Vec::with_capacity(frames.len());
        for f in &frames {
            if f.adoptable {
                adoptable_frames += 1;
            }
            if f.is_nsfw {
                nsfw_frames += 1;
            }
            if let Some(b) = f.battery_pct {
                if b <= self.cfg.low_battery_threshold {
                    low_battery_frames += 1;
                }
            }
            let max_expected_secs = (f.refresh_hours.max(1) * 3600 * 2).max(36 * 3600);
            let status = match f.last_seen_at.as_deref() {
                None => {
                    unpaired_frames += 1;
                    "unpaired".to_string()
                }
                Some(ts) => {
                    let age = chrono::DateTime::parse_from_rfc3339(ts)
                        .map(|d| (now - d.with_timezone(&Utc)).num_seconds())
                        .unwrap_or(i64::MAX);
                    if age <= max_expected_secs {
                        online_frames += 1;
                        "online".to_string()
                    } else {
                        overdue_frames += 1;
                        "overdue".to_string()
                    }
                }
            };

            let mut hist_stmt = conn
                .prepare(
                    "SELECT battery_pct, battery_mv, rssi, recorded_at
                     FROM telemetry_history
                     WHERE frame_id = ?1
                     ORDER BY recorded_at DESC, id DESC
                     LIMIT 24",
                )
                .map_err(|e| e.to_string())?;
            let mut history: Vec<TelemetrySample> = hist_stmt
                .query_map(params![f.id], |r| {
                    Ok(TelemetrySample {
                        battery_pct: r.get(0)?,
                        battery_mv: r.get(1)?,
                        rssi: r.get(2)?,
                        recorded_at: r.get(3)?,
                    })
                })
                .map_err(|e| e.to_string())?
                .flatten()
                .collect();
            history.reverse();

            frame_health.push(FrameHealthRow {
                id: f.id.clone(),
                slug: f.slug.clone(),
                name: f.name.clone(),
                status,
                last_seen_at: f.last_seen_at.clone(),
                battery_pct: f.battery_pct,
                battery_mv: f.battery_mv,
                rssi: f.rssi,
                firmware_version: f.firmware_version.clone(),
                board_id: f.board_id.clone(),
                display_profile: f.display_profile.clone(),
                photo_count: f.photo_count,
                total_gz_bytes: f.total_gz_bytes,
                refresh_hours: f.refresh_hours,
                allow_open_wifi: f.allow_open_wifi,
                history,
                battery: crate::battery::analyze(
                    &Self::battery_samples_conn(&conn, &f.id, BATTERY_RATE_DAYS),
                    self.cfg.low_battery_threshold,
                    Utc::now(),
                ),
                power: Self::power_stats_conn(&conn, &f.id),
                watch_offline: Self::setting_get_conn(&conn, &format!("offline_watch:{}", f.id)).is_some(),
            });
        }

        let scalar_i64 = |sql: &str| -> i64 {
            conn.query_row(sql, [], |r| r.get::<_, Option<i64>>(0))
                .ok()
                .flatten()
                .unwrap_or(0)
        };

        let total_photos = scalar_i64("SELECT COUNT(*) FROM photos");
        let total_eink_gz_bytes = scalar_i64("SELECT COALESCE(SUM(bytes_gz), 0) FROM photos");
        let total_users = scalar_i64("SELECT COUNT(*) FROM users");
        let cutoff_7d = (now - chrono::Duration::days(7)).to_rfc3339();
        let active_users_7d: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM users WHERE last_login_at IS NOT NULL AND last_login_at >= ?1",
                params![cutoff_7d],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let total_circles = scalar_i64("SELECT COUNT(*) FROM circles");
        let total_friendships =
            scalar_i64("SELECT COUNT(*) FROM friendships WHERE status = 'accepted'");
        let total_notes = scalar_i64("SELECT COUNT(*) FROM frame_notes");
        let total_comments = scalar_i64("SELECT COUNT(*) FROM note_comments");
        let active_invites = scalar_i64(
            "SELECT COUNT(*) FROM invite_links WHERE use_count < max_uses",
        );
        let invite_redemptions = scalar_i64("SELECT COALESCE(SUM(use_count), 0) FROM invite_links");
        let telemetry_samples_total = scalar_i64("SELECT COUNT(*) FROM telemetry_history");

        // 7-day daily activity rollup
        let mut daily_activity_7d = Vec::with_capacity(7);
        for days_ago in (0..7).rev() {
            let day = (now - chrono::Duration::days(days_ago))
                .format("%Y-%m-%d")
                .to_string();
            let prefix = format!("{day}%");
            let photos_uploaded: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM photos WHERE created_at LIKE ?1",
                    params![prefix],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let notes_posted: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM frame_notes WHERE created_at LIKE ?1",
                    params![prefix],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let device_pings: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM telemetry_history WHERE recorded_at LIKE ?1",
                    params![prefix],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            daily_activity_7d.push(DailyActivityPoint {
                date: day,
                photos_uploaded,
                notes_posted,
                device_pings,
            });
        }

        // Disk storage metrics (DB + WAL + media directory)
        let mut db_file_bytes = fs::metadata(&self.cfg.db_path).map(|m| m.len()).unwrap_or(0);
        for suffix in ["-wal", "-shm"] {
            let p = format!("{}{suffix}", self.cfg.db_path.display());
            db_file_bytes += fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        }
        let total_media_disk_bytes = dir_size_bytes(&self.cfg.media_dir);

        Ok(ObservabilityDbStats {
            total_frames: frames.len() as i64,
            online_frames,
            overdue_frames,
            unpaired_frames,
            low_battery_frames,
            adoptable_frames,
            nsfw_frames,
            total_photos,
            total_eink_gz_bytes,
            total_media_disk_bytes,
            db_file_bytes,
            total_users,
            active_users_7d,
            total_circles,
            total_friendships,
            total_notes,
            total_comments,
            active_invites,
            invite_redemptions,
            telemetry_samples_total,
            daily_activity_7d,
            frame_health,
        })
    }

    // ---------- Usage Diary (Argus-style admin field diary, off by default) ----------

    pub const DIARY_DEFAULT_DAYS: i64 = 21;
    pub const DIARY_KEEP_DAYS: i64 = 30;
    pub const DIARY_MAX_ROWS: i64 = 100_000;
    pub const DIARY_TOKEN_PREFIX: &'static str = "fhdy_";

    fn setting_get_conn(conn: &Connection, key: &str) -> Option<String> {
        conn.query_row(
            "SELECT value FROM app_settings WHERE key = ?1",
            params![key],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    fn setting_set_conn(conn: &Connection, key: &str, value: Option<&str>) -> Result<(), String> {
        match value {
            Some(v) => {
                conn.execute(
                    "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![key, v],
                )
                .map_err(|e| e.to_string())?;
            }
            None => {
                conn.execute("DELETE FROM app_settings WHERE key = ?1", params![key])
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    fn now_unix_f64() -> f64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    }

    fn diary_expire_conn(conn: &Connection, now: f64) {
        let until = Self::setting_get_conn(conn, "usage.until")
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        if until > 0.0 && now > until + (Self::DIARY_KEEP_DAYS as f64) * 86400.0 {
            let _ = conn.execute("DELETE FROM usage_diary", []);
            let _ = Self::setting_set_conn(conn, "usage.token_hash", None);
            let _ = Self::setting_set_conn(conn, "usage.until", None);
            let _ = Self::setting_set_conn(conn, "usage.started", None);
        }
    }

    pub fn setting_get(&self, key: &str) -> Option<String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Self::setting_get_conn(&conn, key)
    }

    pub fn setting_set(&self, key: &str, value: Option<&str>) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Self::setting_set_conn(&conn, key, value)
    }

    // ---------- Web Push subscriptions (one row per browser/device) ----------

    /// Saves a device's subscription. An endpoint belongs to one browser, so if someone else
    /// signs in on that browser, it moves to them.
    pub fn upsert_push_subscription(&self, user_id: &str, endpoint: &str, p256dh: &str, auth: &str) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        // Keep a sane cap per person (phones re-subscribe now and then; old endpoints die off).
        conn.execute(
            "DELETE FROM push_subscriptions WHERE user_id = ?1 AND endpoint NOT IN (
                 SELECT endpoint FROM push_subscriptions WHERE user_id = ?1 ORDER BY created_at DESC LIMIT 9)",
            params![user_id],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO push_subscriptions (endpoint, user_id, p256dh, auth, created_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(endpoint) DO UPDATE SET user_id = excluded.user_id, p256dh = excluded.p256dh,
               auth = excluded.auth, created_at = excluded.created_at",
            params![endpoint, user_id, p256dh, auth, utc_now_iso()],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_push_subscriptions(&self, user_id: &str) -> Result<Vec<PushSubscriptionRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare("SELECT endpoint, p256dh, auth FROM push_subscriptions WHERE user_id = ?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![user_id], |r| {
                Ok(PushSubscriptionRow { endpoint: r.get(0)?, p256dh: r.get(1)?, auth: r.get(2)? })
            })
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        Ok(rows)
    }

    pub fn delete_push_subscription(&self, endpoint: &str) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute("DELETE FROM push_subscriptions WHERE endpoint = ?1", params![endpoint])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Drops every subscription (they are tied to the server's push key, which was replaced).
    pub fn delete_all_push_subscriptions(&self) -> Result<usize, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute("DELETE FROM push_subscriptions", []).map_err(|e| e.to_string())
    }

    /// Removes a subscription only if it belongs to this user.
    pub fn delete_user_push_subscription(&self, user_id: &str, endpoint: &str) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "DELETE FROM push_subscriptions WHERE endpoint = ?1 AND user_id = ?2",
            params![endpoint, user_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// People who can approve friend photos on a frame (its owners and editors), active only.
    /// Adds this wake's power details to the telemetry row just recorded for the frame.
    #[allow(clippy::too_many_arguments)]
    pub fn record_power_details(
        &self,
        frame_id: &str,
        usb_power: Option<bool>,
        wake_reason: Option<&str>,
        awake_ms: Option<i64>,
        wifi_ms: Option<i64>,
        refresh_ms: Option<i64>,
        reset_reason: Option<&str>,
    ) -> Result<(), String> {
        if usb_power.is_none() && wake_reason.is_none() && awake_ms.is_none() && wifi_ms.is_none() && refresh_ms.is_none() && reset_reason.is_none() {
            return Ok(());
        }
        let ms = |v: Option<i64>| v.map(|x| x.clamp(0, 30 * 60 * 1000));
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "UPDATE telemetry_history SET usb_power = ?2, wake_reason = ?3, awake_ms = ?4, wifi_ms = ?5, refresh_ms = ?6, reset_reason = ?7
             WHERE id = (SELECT MAX(id) FROM telemetry_history WHERE frame_id = ?1)",
            params![frame_id, usb_power.map(|b| b as i64), wake_reason, ms(awake_ms), ms(wifi_ms), ms(refresh_ms), reset_reason],
        )
        .map_err(|e| e.to_string())?;
        if let Some(usb) = usb_power {
            conn.execute("UPDATE frames SET usb_power = ?1 WHERE id = ?2", params![usb as i64, frame_id])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Battery check-in interval (the app's battery slider). Only the offered steps.
    pub fn set_frame_checkin_minutes(&self, frame_id: &str, minutes: i64) -> Result<Option<FrameRow>, String> {
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            conn.execute("UPDATE frames SET checkin_minutes = ?1 WHERE id = ?2", params![minutes, frame_id])
                .map_err(|e| e.to_string())?;
        }
        self.get_frame(frame_id)
    }

    fn battery_samples_conn(conn: &Connection, frame_id: &str, days: i64) -> Vec<crate::battery::BatSample> {
        let since = (Utc::now() - chrono::Duration::days(days)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let Ok(mut stmt) = conn.prepare(
            "SELECT recorded_at, battery_pct, battery_mv, usb_power FROM telemetry_history
             WHERE frame_id = ?1 AND battery_mv IS NOT NULL AND recorded_at >= ?2 ORDER BY id ASC",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![frame_id, since], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, i64>(2)?, r.get::<_, Option<i64>>(3)?))
        })
        .map(|rows| {
            rows.flatten()
                .filter_map(|(at, pct, mv, usb)| {
                    let at = chrono::DateTime::parse_from_rfc3339(&at).ok()?.with_timezone(&Utc);
                    Some(crate::battery::BatSample { at, pct, mv, usb_power: usb.map(|v| v != 0) })
                })
                .collect()
        })
        .unwrap_or_default()
    }

    /// Everything the admin's page about one frame draws: battery for 90 days, Wi-Fi and
    /// time awake for 7 days, and the latest check-ins.
    pub fn frame_insights(&self, frame_id: &str) -> Result<Value, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let ago = |days| (Utc::now() - chrono::Duration::days(days)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let week = ago(7);
        let points = |col: &str, extra: &str, since: &str| -> Result<Vec<Value>, String> {
            let sql = format!(
                "SELECT recorded_at, {col} FROM telemetry_history
                 WHERE frame_id = ?1 AND {col} IS NOT NULL AND recorded_at >= ?2{extra} ORDER BY recorded_at, id"
            );
            let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![frame_id, since], |r| Ok(json!([r.get::<_, String>(0)?, r.get::<_, i64>(1)?])))
                .map_err(|e| e.to_string())?;
            Ok(thin(rows.flatten().collect(), 1000))
        };
        // A frame with no battery connected reports about 0 V and 0%; that isn't an empty battery.
        let battery_points = points("battery_pct", " AND battery_mv > 2500", &ago(90))?;
        let wifi_points = points("rssi", "", &week)?;

        let awake = |redrew: bool| -> Result<Value, String> {
            let cond = if redrew { "> 0" } else { "= 0" };
            conn.query_row(
                &format!(
                    "SELECT COUNT(*), COALESCE(SUM(awake_ms), 0) FROM telemetry_history
                     WHERE frame_id = ?1 AND recorded_at >= ?2 AND awake_ms IS NOT NULL AND COALESCE(refresh_ms, 0) {cond}"
                ),
                params![frame_id, week],
                |r| Ok(json!({ "n": r.get::<_, i64>(0)?, "secs": r.get::<_, i64>(1)? / 1000 })),
            )
            .map_err(|e| e.to_string())
        };

        // Longest silence in the last week, counting the one still going on.
        let mut stmt = conn
            .prepare("SELECT recorded_at FROM telemetry_history WHERE frame_id = ?1 AND recorded_at >= ?2 ORDER BY recorded_at")
            .map_err(|e| e.to_string())?;
        let mut seen: Vec<chrono::DateTime<Utc>> = stmt
            .query_map(params![frame_id, week], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .flatten()
            .filter_map(|t| Some(chrono::DateTime::parse_from_rfc3339(&t).ok()?.with_timezone(&Utc)))
            .collect();
        let longest_gap_hours = (!seen.is_empty()).then(|| {
            seen.push(Utc::now());
            seen.windows(2).map(|w| (w[1] - w[0]).num_minutes()).max().unwrap_or(0) as f64 / 60.0
        });

        let mut stmt = conn
            .prepare(
                "SELECT recorded_at, wake_reason, battery_pct, rssi, awake_ms, usb_power FROM telemetry_history
                 WHERE frame_id = ?1 AND (battery_mv IS NOT NULL OR wake_reason IS NOT NULL)
                 ORDER BY recorded_at DESC, id DESC LIMIT 8",
            )
            .map_err(|e| e.to_string())?;
        let recent: Vec<Value> = stmt
            .query_map(params![frame_id], |r| {
                Ok(json!({
                    "at": r.get::<_, String>(0)?,
                    "why": r.get::<_, Option<String>>(1)?,
                    "battery_pct": r.get::<_, Option<i64>>(2)?,
                    "rssi": r.get::<_, Option<i64>>(3)?,
                    "awake_ms": r.get::<_, Option<i64>>(4)?,
                    "usb": r.get::<_, Option<i64>>(5)?.map(|v| v != 0),
                }))
            })
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();

        Ok(json!({
            "battery": crate::battery::analyze(
                &Self::battery_samples_conn(&conn, frame_id, 90),
                self.cfg.low_battery_threshold,
                Utc::now(),
            ),
            "power": Self::power_stats_conn(&conn, frame_id),
            "battery_points": battery_points,
            "wifi_points": wifi_points,
            "awake_redraw": awake(true)?,
            "awake_quick": awake(false)?,
            "longest_gap_hours": longest_gap_hours,
            "recent": recent,
        }))
    }

    pub fn battery_health(&self, frame_id: &str) -> crate::battery::BatteryHealth {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        crate::battery::analyze(&Self::battery_samples_conn(&conn, frame_id, BATTERY_RATE_DAYS), self.cfg.low_battery_threshold, Utc::now())
    }

    fn power_stats_conn(conn: &Connection, frame_id: &str) -> PowerStats {
        let since = (Utc::now() - chrono::Duration::days(7)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let mut out = PowerStats::default();
        if let Ok((n, a, w, r)) = conn.query_row(
            "SELECT COUNT(*), AVG(awake_ms), AVG(wifi_ms), AVG(refresh_ms) FROM telemetry_history
             WHERE frame_id = ?1 AND recorded_at >= ?2 AND (awake_ms IS NOT NULL OR wake_reason IS NOT NULL)",
            params![frame_id, since],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<f64>>(1)?, r.get::<_, Option<f64>>(2)?, r.get::<_, Option<f64>>(3)?)),
        ) {
            let s = |v: Option<f64>| v.map(|ms| (ms / 100.0).round() / 10.0);
            out.samples = n;
            out.avg_awake_s = s(a);
            out.avg_wifi_s = s(w);
            out.avg_refresh_s = s(r);
        }
        if let Ok(mut stmt) = conn.prepare(
            "SELECT wake_reason, COUNT(*) FROM telemetry_history
             WHERE frame_id = ?1 AND recorded_at >= ?2 AND wake_reason IS NOT NULL GROUP BY wake_reason",
        ) {
            if let Ok(rows) = stmt.query_map(params![frame_id, since], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) {
                out.wake_reasons = rows.flatten().collect();
            }
        }
        if let Ok(mut stmt) = conn.prepare(
            "SELECT reset_reason, COUNT(*) FROM telemetry_history
             WHERE frame_id = ?1 AND recorded_at >= ?2 AND reset_reason IN ('crash', 'brownout', 'watchdog')
             GROUP BY reset_reason",
        ) {
            if let Ok(rows) = stmt.query_map(params![frame_id, since], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) {
                out.bad_resets = rows.flatten().collect();
            }
        }
        out
    }

    // ---------- Errors from people's browsers (admin-only view) ----------

    /// Keeps the newest 500 / last 30 days. Returns false when this person already sent
    /// plenty in the last hour (a looping error shouldn't flood the table).
    #[allow(clippy::too_many_arguments)]
    pub fn record_client_error(
        &self,
        user_id: &str,
        message: &str,
        source: &str,
        line: Option<i64>,
        col: Option<i64>,
        page: &str,
        agent: &str,
    ) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let hour_ago = (Utc::now() - chrono::Duration::hours(1)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let recent: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM client_errors WHERE user_id = ?1 AND at >= ?2",
                params![user_id, hour_ago],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if recent >= 20 {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO client_errors (at, user_id, message, source, line, col, page, agent) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![utc_now_iso(), user_id, message, source, line, col, page, agent],
        )
        .map_err(|e| e.to_string())?;
        let cutoff = (Utc::now() - chrono::Duration::days(30)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        conn.execute(
            "DELETE FROM client_errors WHERE at < ?1 OR id <= (SELECT id FROM client_errors ORDER BY id DESC LIMIT 1 OFFSET 500)",
            params![cutoff],
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Recent app errors grouped by message, newest first, with who hit them.
    pub fn client_error_summary(&self) -> Result<serde_json::Value, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let week_ago = (Utc::now() - chrono::Duration::days(7)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let total_7d: i64 = conn
            .query_row("SELECT COUNT(*) FROM client_errors WHERE at >= ?1", params![week_ago], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT e.message, e.source, e.line, e.page, e.agent, COUNT(*) AS n, MAX(e.at) AS last_at,
                        COUNT(DISTINCT e.user_id) AS people,
                        COALESCE(NULLIF(MAX(u.name), ''), MAX(u.email), MAX(e.user_id)) AS someone
                 FROM client_errors e LEFT JOIN users u ON u.id = e.user_id WHERE e.at >= ?1
                 GROUP BY e.message, e.source, e.line ORDER BY last_at DESC LIMIT 25",
            )
            .map_err(|e| e.to_string())?;
        let groups: Vec<serde_json::Value> = stmt
            .query_map(params![week_ago], |r| {
                Ok(serde_json::json!({
                    "message": r.get::<_, String>(0)?,
                    "source": r.get::<_, String>(1)?,
                    "line": r.get::<_, Option<i64>>(2)?,
                    "page": r.get::<_, String>(3)?,
                    "agent": r.get::<_, String>(4)?,
                    "count": r.get::<_, i64>(5)?,
                    "last_at": r.get::<_, String>(6)?,
                    "people": r.get::<_, i64>(7)?,
                    "someone": r.get::<_, Option<String>>(8)?,
                }))
            })
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        Ok(serde_json::json!({ "total_7d": total_7d, "groups": groups }))
    }

    /// Watched frames (admin opted in) that have gone quiet: (frame, hours since last seen).
    pub fn silent_watched_frames(&self) -> Result<Vec<(FrameRow, i64)>, String> {
        let ids: Vec<String> = {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let mut stmt = conn
                .prepare("SELECT substr(key, 15) FROM app_settings WHERE key LIKE 'offline_watch:%'")
                .map_err(|e| e.to_string())?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
            rows.flatten().collect()
        };
        let mut out = Vec::new();
        for id in ids {
            let Some(f) = self.get_frame(&id)? else { continue };
            let Some(seen) = f.last_seen_at.as_deref().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()) else {
                continue;
            };
            let since = Utc::now() - seen.with_timezone(&Utc);
            // Same line the admin table uses for "not heard from": two missed check-ins + an hour.
            let allowed = chrono::Duration::hours(f.refresh_hours.max(1) * 2 + 1);
            if since > allowed {
                out.push((f, since.num_hours()));
            }
        }
        Ok(out)
    }

    pub fn admin_user_ids(&self) -> Result<Vec<String>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare("SELECT id FROM users WHERE role = 'admin' AND is_active = 1")
            .map_err(|e| e.to_string())?;
        let ids = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        Ok(ids)
    }

    pub fn frame_approver_ids(&self, frame_id: &str) -> Result<Vec<String>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT DISTINCT m.user_id FROM frame_memberships m INNER JOIN users u ON u.id = m.user_id
                 WHERE m.frame_id = ?1 AND m.role IN ('owner', 'editor') AND u.is_active = 1",
            )
            .map_err(|e| e.to_string())?;
        let ids = stmt
            .query_map(params![frame_id], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        Ok(ids)
    }

    /// Friend photos waiting on this frame that `user_id` may see.
    pub fn count_pending_friend_photos(&self, frame_id: &str, user_id: &str) -> Result<i64, String> {
        let ids: Vec<String> = {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let mut stmt = conn
                .prepare("SELECT id FROM photos WHERE frame_id = ?1 AND approval_status = 'pending'")
                .map_err(|e| e.to_string())?;
            let rows = stmt.query_map(params![frame_id], |r| r.get(0)).map_err(|e| e.to_string())?.flatten().collect();
            rows
        };
        let mut n = 0;
        for id in ids {
            n += i64::from(self.can_user_see_photo(frame_id, &id, user_id)?);
        }
        Ok(n)
    }

    pub fn diary_until_secs(&self) -> i64 {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Self::setting_get_conn(&conn, "usage.until")
            .and_then(|s| s.parse::<f64>().ok())
            .map(|v| v as i64)
            .unwrap_or(0)
    }

    pub fn diary_status(&self) -> Result<DiaryStatus, String> {
        let now = Self::now_unix_f64();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Self::diary_expire_conn(&conn, now);

        let started = Self::setting_get_conn(&conn, "usage.started").and_then(|s| s.parse::<f64>().ok());
        let until = Self::setting_get_conn(&conn, "usage.until").and_then(|s| s.parse::<f64>().ok());
        let on = until.map(|u| now < u).unwrap_or(false);
        let forget_at = until.map(|u| u + (Self::DIARY_KEEP_DAYS as f64) * 86400.0);
        let token = Self::setting_get_conn(&conn, "usage.token_hash").is_some();

        let entries: i64 = conn
            .query_row("SELECT COUNT(*) FROM usage_diary", [], |r| r.get(0))
            .unwrap_or(0);
        let notes: i64 = conn
            .query_row("SELECT COUNT(*) FROM usage_diary WHERE kind = 'note'", [], |r| r.get(0))
            .unwrap_or(0);
        let errors: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM usage_diary WHERE kind = 'error' OR (kind = 'action' AND CAST(outcome AS INTEGER) >= 400)",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);

        Ok(DiaryStatus {
            on,
            started,
            until,
            forget_at,
            entries,
            notes,
            errors,
            token,
            days: Self::DIARY_DEFAULT_DAYS,
        })
    }

    pub fn diary_start(&self, days: i64) -> Result<DiaryStatus, String> {
        let now = Self::now_unix_f64();
        let clamped_days = days.clamp(1, 90);
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let prev_until = Self::setting_get_conn(&conn, "usage.until")
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
            if now >= prev_until {
                Self::setting_set_conn(&conn, "usage.started", Some(&format!("{now:.3}")))?;
            }
            let new_until = now + (clamped_days as f64) * 86400.0;
            Self::setting_set_conn(&conn, "usage.until", Some(&format!("{new_until:.3}")))?;
        }
        self.diary_status()
    }

    pub fn diary_stop(&self) -> Result<DiaryStatus, String> {
        let now = Self::now_unix_f64();
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let prev_until = Self::setting_get_conn(&conn, "usage.until")
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
            if now < prev_until {
                Self::setting_set_conn(&conn, "usage.until", Some(&format!("{now:.3}")))?;
            }
        }
        self.diary_status()
    }

    pub fn diary_forget(&self) -> Result<DiaryStatus, String> {
        {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            conn.execute("DELETE FROM usage_diary", [])
                .map_err(|e| e.to_string())?;
            Self::setting_set_conn(&conn, "usage.token_hash", None)?;
        }
        self.diary_status()
    }

    pub fn diary_new_token(&self) -> Result<String, String> {
        use base64::Engine;
        use sha2::{Digest, Sha256};
        let mut raw = [0u8; 32];
        crate::crypto::fill_random(&mut raw);
        let tok = format!(
            "{}{}",
            Self::DIARY_TOKEN_PREFIX,
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
        );
        let hash = hex::encode(Sha256::digest(tok.as_bytes()));
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Self::setting_set_conn(&conn, "usage.token_hash", Some(&hash))?;
        Ok(tok)
    }

    pub fn diary_token_ok(&self, auth_header: &str) -> bool {
        use sha2::{Digest, Sha256};
        let Some(tok) = auth_header.strip_prefix("Bearer ").map(|s| s.trim()) else {
            return false;
        };
        if !tok.starts_with(Self::DIARY_TOKEN_PREFIX) {
            return false;
        }
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let Some(stored) = Self::setting_get_conn(&conn, "usage.token_hash") else {
            return false;
        };
        let cand = hex::encode(Sha256::digest(tok.as_bytes()));
        crypto::constant_time_eq(cand.as_bytes(), stored.as_bytes())
    }

    pub fn diary_record(
        &self,
        kind: &str,
        page: &str,
        name: &str,
        outcome: &str,
        ms: Option<i64>,
        detail: &str,
    ) -> Result<bool, String> {
        if !matches!(kind, "page" | "action" | "error" | "note" | "alert") {
            return Ok(false);
        }
        let now = Self::now_unix_f64();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let until = Self::setting_get_conn(&conn, "usage.until")
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        if now >= until {
            return Ok(false);
        }
        let p: String = page.chars().take(200).collect();
        let n: String = name.chars().take(200).collect();
        let o: String = outcome.chars().take(40).collect();
        let d: String = detail.chars().take(2000).collect();
        let clamped_ms = ms.map(|v| v.clamp(0, 86_400_000));
        conn.execute(
            "INSERT INTO usage_diary (at, kind, page, name, outcome, ms, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![now, kind, p, n, o, clamped_ms, d],
        )
        .map_err(|e| e.to_string())?;
        let _ = conn.execute(
            "DELETE FROM usage_diary WHERE id <= (SELECT MAX(id) FROM usage_diary) - ?1",
            params![Self::DIARY_MAX_ROWS],
        );
        Ok(true)
    }

    pub fn diary_entries(
        &self,
        since: f64,
        limit: i64,
        kind: Option<&str>,
    ) -> Result<Vec<DiaryEntry>, String> {
        let now = Self::now_unix_f64();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Self::diary_expire_conn(&conn, now);
        let lim = limit.clamp(1, 20_000);
        let mut out = Vec::new();
        if let Some(k) = kind.filter(|s| matches!(*s, "page" | "action" | "error" | "note" | "alert")) {
            let mut stmt = conn
                .prepare(
                    "SELECT id, at, kind, page, name, outcome, ms, detail
                     FROM usage_diary
                     WHERE at > ?1 AND kind = ?2
                     ORDER BY at DESC, id DESC
                     LIMIT ?3",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![since, k, lim], |r| {
                    Ok(DiaryEntry {
                        id: r.get(0)?,
                        at: r.get(1)?,
                        kind: r.get(2)?,
                        page: r.get(3)?,
                        name: r.get(4)?,
                        outcome: r.get(5)?,
                        ms: r.get(6)?,
                        detail: r.get(7)?,
                    })
                })
                .map_err(|e| e.to_string())?;
            for r in rows.flatten() {
                out.push(r);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT id, at, kind, page, name, outcome, ms, detail
                     FROM usage_diary
                     WHERE at > ?1
                     ORDER BY at DESC, id DESC
                     LIMIT ?2",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![since, lim], |r| {
                    Ok(DiaryEntry {
                        id: r.get(0)?,
                        at: r.get(1)?,
                        kind: r.get(2)?,
                        page: r.get(3)?,
                        name: r.get(4)?,
                        outcome: r.get(5)?,
                        ms: r.get(6)?,
                        detail: r.get(7)?,
                    })
                })
                .map_err(|e| e.to_string())?;
            for r in rows.flatten() {
                out.push(r);
            }
        }
        Ok(out)
    }
}

fn dir_size_bytes(path: &std::path::Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                total += dir_size_bytes(&p);
            } else if let Ok(meta) = entry.metadata() {
                total += meta.len();
            }
        }
    }
    total
}

#[derive(Debug, Clone)]
pub struct PushSubscriptionRow {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
}
