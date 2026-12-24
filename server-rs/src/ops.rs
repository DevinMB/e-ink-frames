//! What an admin needs to know after the fact, kept in the database so it survives restarts:
//! who changed what, server errors and restarts, and whether notifications are arriving.

use crate::auth::SessionUser;
use crate::db::{utc_now_iso, Database, FrameRow};
use crate::AppState;
use chrono::{Duration, Utc};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS ops_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at TEXT NOT NULL,
    kind TEXT NOT NULL,             -- 'admin' | 'error' | 'start' | 'push'
    actor TEXT NOT NULL DEFAULT '',
    what TEXT NOT NULL,
    n INTEGER NOT NULL DEFAULT 1    -- repeats of the same thing within the hour
);
CREATE INDEX IF NOT EXISTS idx_ops_log_kind_at ON ops_log(kind, at DESC);
CREATE TABLE IF NOT EXISTS daily_counters (
    day TEXT NOT NULL,
    key TEXT NOT NULL,
    n INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, key)
);";

const ADMIN_KEEP_DAYS: i64 = 180;
const OTHER_KEEP_DAYS: i64 = 30;

fn ago(d: Duration) -> String {
    (Utc::now() - d).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[derive(Clone, Debug, Serialize)]
pub struct OpsRow {
    pub at: String,
    pub kind: String,
    pub actor: String,
    pub what: String,
    pub n: i64,
}

impl Database {
    /// Adds a line. Errors and failed notifications that repeat within an hour share one line.
    pub fn ops_add(&self, kind: &str, actor: &str, what: &str) {
        let what: String = what.chars().filter(|c| !c.is_control()).take(240).collect();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(kind, "error" | "push") {
            let bumped = conn
                .execute(
                    "UPDATE ops_log SET n = n + 1, at = ?3 WHERE id =
                       (SELECT id FROM ops_log WHERE kind = ?1 AND what = ?2 AND at >= ?4 ORDER BY id DESC LIMIT 1)",
                    params![kind, what, utc_now_iso(), ago(Duration::hours(1))],
                )
                .unwrap_or(0);
            if bumped > 0 {
                return;
            }
        }
        if let Err(e) = conn.execute(
            "INSERT INTO ops_log (at, kind, actor, what) VALUES (?1, ?2, ?3, ?4)",
            params![utc_now_iso(), kind, actor, what],
        ) {
            tracing::warn!("ops log write failed: {e}");
        }
    }

    pub fn ops_prune(&self) {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let _ = conn.execute(
            "DELETE FROM ops_log WHERE (kind = 'admin' AND at < ?1) OR (kind != 'admin' AND at < ?2)",
            params![ago(Duration::days(ADMIN_KEEP_DAYS)), ago(Duration::days(OTHER_KEEP_DAYS))],
        );
        let _ = conn.execute("DELETE FROM daily_counters WHERE day < ?1", params![ago(Duration::days(OTHER_KEEP_DAYS))]);
    }

    pub fn ops_recent(&self, kinds: &[&str], limit: usize) -> Vec<OpsRow> {
        let list = kinds.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(",");
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(mut stmt) = conn.prepare(&format!(
            "SELECT at, kind, actor, what, n FROM ops_log WHERE kind IN ({list}) ORDER BY at DESC, id DESC LIMIT {limit}"
        )) else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |r| {
            Ok(OpsRow { at: r.get(0)?, kind: r.get(1)?, actor: r.get(2)?, what: r.get(3)?, n: r.get(4)? })
        });
        rows.map(|r| r.flatten().collect()).unwrap_or_default()
    }

    fn ops_count_24h(&self, kind: &str) -> i64 {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            "SELECT COALESCE(SUM(n), 0) FROM ops_log WHERE kind = ?1 AND at >= ?2",
            params![kind, ago(Duration::hours(24))],
            |r| r.get(0),
        )
        .unwrap_or(0)
    }

    pub fn count_today(&self, key: &str) {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let _ = conn.execute(
            "INSERT INTO daily_counters (day, key, n) VALUES (?1, ?2, 1)
             ON CONFLICT(day, key) DO UPDATE SET n = n + 1",
            params![Utc::now().format("%Y-%m-%d").to_string(), key],
        );
    }

    /// Totals per key for today and the `days - 1` days before it.
    fn counters(&self, days: i64) -> HashMap<String, i64> {
        let since = (Utc::now() - Duration::days(days - 1)).format("%Y-%m-%d").to_string();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(mut stmt) = conn.prepare("SELECT key, SUM(n) FROM daily_counters WHERE day >= ?1 GROUP BY key") else {
            return HashMap::new();
        };
        let rows = stmt.query_map(params![since], |r| Ok((r.get(0)?, r.get(1)?)));
        rows.map(|r| r.flatten().collect()).unwrap_or_default()
    }

    /// Friend photos waiting for an OK across all frames: how many, and since when.
    fn approvals_waiting(&self) -> (i64, Option<String>) {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            "SELECT COUNT(*), MIN(created_at) FROM photos WHERE approval_status = 'pending'
               AND (expires_at IS NULL OR expires_at > ?1)",
            params![utc_now_iso()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or((0, None))
    }
}

/// Records something an admin (or a frame's owner) did.
pub fn audit(state: &AppState, who: &SessionUser, what: impl AsRef<str>) {
    let actor = if who.id == "local-admin" {
        "Admin password"
    } else if who.name.trim().is_empty() {
        &who.email
    } else {
        who.name.trim()
    };
    state.db.ops_add("admin", actor, what.as_ref());
}

/// Logs what an admin really changed on a frame: one line per setting, nothing for a save
/// that left it alone. Owners who aren't admins keep their frame's settings to themselves.
pub fn audit_frame(state: &AppState, who: &SessionUser, before: &FrameRow, after: &FrameRow) {
    if who.is_admin() {
        for line in frame_changes(before, after) {
            audit(state, who, line);
        }
    }
}

/// The settings that differ, in the words the settings form uses. What someone typed as the
/// location, and Wi-Fi names, are left out: only that they changed.
pub fn frame_changes(before: &FrameRow, after: &FrameRow) -> Vec<String> {
    let name = &after.name;
    let mut out = Vec::new();
    if before.name != *name {
        out.push(format!("Renamed the frame {} to {name}", before.name));
    }
    if before.subtitle != after.subtitle {
        out.push(format!("Changed the location text for {name}"));
    }
    let mut set = |label: &str, old: String, new: String| {
        if old != new {
            out.push(format!("Set {label} for {name} to {new} (was {old})"));
        }
    };
    let board = |f: &FrameRow| crate::config::resolve_board_spec(f.board_id.as_deref()).short_name.to_string();
    let display = |f: &FrameRow| crate::displays::get_profile(Some(&f.display_profile)).short_name.to_string();
    set("the display", display(before), display(after));
    set("the controller board", board(before), board(after));
    set("the orientation", before.orientation.clone(), after.orientation.clone());
    set("photo changes", photo_every(before.refresh_hours), photo_every(after.refresh_hours));
    set("checking for new photos", check_every(before.checkin_minutes), check_every(after.checkin_minutes));
    set("photos from friends", friend_mode(before), friend_mode(after));
    set("the firmware channel", before.firmware_channel.clone(), after.firmware_channel.clone());
    for (label, old, new) in [
        ("shuffle", before.shuffle, after.shuffle),
        ("Guest Mode", before.guest_mode, after.guest_mode),
        ("notes from friends", before.allow_friend_notes, after.allow_friend_notes),
        ("open Wi-Fi", before.allow_open_wifi, after.allow_open_wifi),
    ] {
        if old != new {
            out.push(format!("Turned {} {label} for {name}", if new { "on" } else { "off" }));
        }
    }
    if before.is_nsfw != after.is_nsfw {
        out.push(format!("{} the whole frame {name}", if after.is_nsfw { "Hid" } else { "Stopped hiding" }));
    }
    out
}

fn photo_every(hours: i64) -> String {
    match hours {
        24 => "daily".into(),
        168 => "weekly".into(),
        h => format!("every {h} hours"),
    }
}

fn check_every(mins: i64) -> String {
    match mins {
        0 => "only when the photo changes".into(),
        60 => "every hour".into(),
        m if m < 60 => format!("every {m} minutes"),
        m => format!("every {} hours", m / 60),
    }
}

fn friend_mode(f: &FrameRow) -> String {
    match f.friend_photo_mode.as_str() {
        "approve" => "ask first",
        "auto" => "always allow",
        _ => "off",
    }
    .into()
}

/// (free, total) bytes on the disk holding `path`.
pub fn disk_space(path: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid C string and `s` is a properly sized, writable statvfs.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let unit = s.f_frsize as u64;
    Some((s.f_bavail as u64 * unit, s.f_blocks as u64 * unit))
}

const GB: u64 = 1024 * 1024 * 1024;

/// "bad" when nearly full, "warn" when getting there.
fn disk_level(free: u64, total: u64) -> Option<&'static str> {
    if total == 0 {
        None
    } else if free < GB || free * 100 < total * 3 {
        Some("bad")
    } else if free < 3 * GB || free * 100 < total * 10 {
        Some("warn")
    } else {
        None
    }
}

fn plural(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn names(list: &[String]) -> String {
    if list.len() <= 3 {
        list.join(", ")
    } else {
        format!("{}, and {} more", list[..3].join(", "), list.len() - 3)
    }
}

/// Everything the Health page shows that isn't a live counter. `checks` is only what needs a
/// look: empty means all is well.
pub fn overview(state: &AppState, stats: &crate::db::ObservabilityDbStats, client_errors: &Value) -> Value {
    let today = state.db.counters(1);
    let week = state.db.counters(7);
    let get = |m: &HashMap<String, i64>, k: &str| m.get(k).copied().unwrap_or(0);
    let mut checks: Vec<Value> = Vec::new();
    let mut flag = |level: &str, title: String, detail: &str, tab: &str| {
        checks.push(json!({ "level": level, "title": title, "detail": detail, "tab": tab }));
    };

    let disk = disk_space(&state.cfg.media_dir);
    if let Some((free, total)) = disk {
        if let Some(level) = disk_level(free, total) {
            flag(
                level,
                format!("The server's disk is {}% full", 100 - (free * 100 / total)),
                "Uploads and check-ins stop working when it runs out.",
                "",
            );
        }
    }
    let errors = state.db.ops_count_24h("error");
    if errors > 0 {
        flag("bad", format!("{} in the last day", plural(errors, "server error", "server errors")), "See Server history below for which part failed.", "");
    }
    let starts = state.db.ops_count_24h("start");
    if starts >= 6 {
        flag("warn", format!("The server restarted {starts} times in the last day"), "An update restarts it once. More than a few may mean it's crashing.", "");
    }
    let (sent, failed) = (get(&today, "push_sent"), get(&today, "push_failed"));
    if failed > 0 && failed * 4 >= sent + failed {
        flag("warn", format!("{} couldn't be delivered today", plural(failed, "notification", "notifications")), "See Server history below for which service refused them.", "");
    }
    let bad_photos = get(&today, "photo_failed");
    if bad_photos >= 3 {
        flag("warn", format!("{bad_photos} photos couldn't be processed today"), "Usually an unsupported or damaged file.", "");
    }
    let frames = |test: &dyn Fn(&crate::db::FrameHealthRow) -> bool| -> Vec<String> {
        stats.frame_health.iter().filter(|f| test(f)).map(|f| f.name.clone()).collect()
    };
    let quiet = frames(&|f| f.status == "overdue");
    if !quiet.is_empty() {
        flag("warn", format!("{} gone quiet", plural(quiet.len() as i64, "frame has", "frames have")), &names(&quiet), "fleet");
    }
    let low = frames(&|f| f.status == "online" && f.battery_pct.is_some_and(|b| b <= state.cfg.low_battery_threshold));
    if !low.is_empty() {
        flag("warn", format!("{} low on battery", plural(low.len() as i64, "frame is", "frames are")), &names(&low), "fleet");
    }
    let day_ago = ago(Duration::hours(24));
    let app_errors: i64 = client_errors["groups"]
        .as_array()
        .map(|g| g.iter().filter(|e| e["last_at"].as_str().is_some_and(|t| t >= day_ago.as_str())).count() as i64)
        .unwrap_or(0);
    if app_errors > 0 {
        flag("warn", format!("{} on people's devices in the last day", plural(app_errors, "app error", "app errors")), "Listed at the bottom of this page.", "");
    }

    let (waiting, oldest) = state.db.approvals_waiting();
    json!({
        "checks": checks,
        "disk": disk.map(|(free, total)| json!({ "free_bytes": free, "total_bytes": total })),
        "notifications_7d": { "sent": get(&week, "push_sent"), "failed": get(&week, "push_failed"), "gone": get(&week, "push_gone") },
        "approvals": { "waiting": waiting, "oldest_at": oldest, "expired_unanswered_7d": get(&week, "approval_expired") },
        "admin_log": state.db.ops_recent(&["admin"], 40),
        "server_log": state.db.ops_recent(&["error", "start", "push"], 40),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_warnings() {
        assert_eq!(disk_level(100 * GB, 500 * GB), None);
        assert_eq!(disk_level(40 * GB, 500 * GB), Some("warn"));
        assert_eq!(disk_level(2 * GB, 8 * GB), Some("warn"));
        assert_eq!(disk_level(GB / 2, 8 * GB), Some("bad"));
        assert_eq!(disk_level(10 * GB, 500 * GB), Some("bad"));
        let (free, total) = disk_space(std::path::Path::new("/")).unwrap();
        assert!(free <= total && total > 0);
        assert!(disk_space(std::path::Path::new("/no/such/place")).is_none());
    }
}
