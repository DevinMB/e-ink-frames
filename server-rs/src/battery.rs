//! Battery health from a frame's telemetry history: how fast it drains on battery,
//! when it was last charged, how often it wakes, and whether anything looks off.
//!
//! Charging is taken from the frame's own "on USB power" flag when it reports one
//! (firmware 2.4.6+), and otherwise inferred from the voltage jumping up between samples.

use serde::Serialize;

/// One battery reading (only samples that carried a voltage).
#[derive(Clone, Debug)]
pub struct BatSample {
    pub at: chrono::DateTime<chrono::Utc>,
    pub pct: Option<i64>,
    pub mv: i64,
    pub usb_power: Option<bool>,
}

/// Rise between two readings that can only mean the battery was being charged.
const CHARGE_JUMP_MV: i64 = 40;
/// A drop this large between two nearby readings, on battery, is worth a look.
const SUDDEN_DROP_MV: i64 = 150;
const SUDDEN_DROP_WINDOW_H: f64 = 6.0;
/// A battery reads too high for a while after charging and then settles; readings this soon
/// after a charge would look like real drain, so the rate leaves them out.
const SETTLE_HOURS: i64 = 12;
/// The rate looks at this much recent history, so it follows changed settings.
const RATE_WINDOW_DAYS: i64 = 14;
/// Need at least this much time on battery before quoting a drain rate.
const MIN_BATTERY_HOURS: f64 = 12.0;
/// Draining this fast (about two weeks per charge, or worse) is never normal.
pub const FAST_DRAIN_PCT_PER_DAY: f64 = 7.0;

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct BatteryHealth {
    /// "charging" | "learning" | "ok" | "fast_drain" | "sudden_drop" | "low" | "unknown"
    pub status: String,
    /// Plain-English one-liner for the admin table.
    pub summary: String,
    pub pct_per_day: Option<f64>,
    pub mv_per_day: Option<f64>,
    /// Days until the battery reaches `low_pct`, when it should be charged.
    pub days_left: Option<f64>,
    pub low_pct: i64,
    pub wakes_per_day: Option<f64>,
    pub hours_on_battery: f64,
    pub last_charged_at: Option<String>,
    pub on_usb: bool,
    /// When the most recent sudden drop happened, if any.
    pub sudden_drop_at: Option<String>,
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// How much a line fitted through (day, value) points falls per day. One odd reading at
/// either end moves this far less than comparing just the first and last would.
fn fall_per_day(pts: &[(f64, f64)]) -> Option<f64> {
    let n = pts.len() as f64;
    let (mx, my) = (pts.iter().map(|p| p.0).sum::<f64>() / n, pts.iter().map(|p| p.1).sum::<f64>() / n);
    let var: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
    (var > 0.0).then(|| -pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>() / var)
}

/// `samples` in any order; `low_threshold` is the low-battery percentage.
pub fn analyze(samples: &[BatSample], low_threshold: i64, now: chrono::DateTime<chrono::Utc>) -> BatteryHealth {
    let mut s: Vec<&BatSample> = samples.iter().collect();
    s.sort_by_key(|x| x.at);
    let mut h = BatteryHealth { status: "unknown".into(), low_pct: low_threshold, ..Default::default() };
    let Some(last) = s.last() else {
        h.summary = "No battery readings yet".into();
        return h;
    };

    // Walk the history; a charge restarts the count so the rate reflects how the frame
    // behaves now, not before its last top-up.
    let recent = last.at - chrono::Duration::days(RATE_WINDOW_DAYS);
    let mut hours = 0.0f64;
    let mut last_charge: Option<chrono::DateTime<chrono::Utc>> = None;
    for w in s.windows(2) {
        let (a, b) = (w[0], w[1]);
        let dt_h = (b.at - a.at).num_seconds() as f64 / 3600.0;
        let charging = a.usb_power == Some(true) || b.usb_power == Some(true) || b.mv - a.mv > CHARGE_JUMP_MV;
        if charging {
            last_charge = Some(b.at);
            hours = 0.0;
            h.sudden_drop_at = None;
            continue;
        }
        hours += dt_h.max(0.0);
        if b.at >= recent && a.mv - b.mv >= SUDDEN_DROP_MV && dt_h <= SUDDEN_DROP_WINDOW_H {
            h.sudden_drop_at = Some(b.at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        }
    }

    h.on_usb = last.usb_power == Some(true);
    h.last_charged_at = last_charge.map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    h.hours_on_battery = round1(hours);
    let from = last_charge.map_or(recent, |t| recent.max(t + chrono::Duration::hours(SETTLE_HOURS)));
    let settled: Vec<&BatSample> = s.iter().copied().filter(|x| x.at >= from).collect();
    let days = settled.first().map_or(0.0, |x| (last.at - x.at).num_seconds() as f64 / 86400.0);
    if days * 24.0 >= MIN_BATTERY_HOURS {
        let since = |x: &BatSample| (x.at - settled[0].at).num_seconds() as f64 / 86400.0;
        let mv: Vec<_> = settled.iter().map(|x| (since(x), x.mv as f64)).collect();
        h.mv_per_day = fall_per_day(&mv).map(|r| round1(r.max(0.0)));
        h.wakes_per_day = Some(round1((settled.len() - 1) as f64 / days));
        let pct: Vec<_> = settled.iter().filter_map(|x| x.pct.map(|p| (since(x), p as f64))).collect();
        let (lo, hi) = pct.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.1), hi.max(p.1)));
        // Percent readings are coarse near full; only quote a rate once they've moved.
        if hi - lo >= 2.0 {
            if let Some(rate) = fall_per_day(&pct).filter(|r| *r > 0.05) {
                h.pct_per_day = Some(round1(rate));
                h.days_left = last.pct.map(|p| round1((p - low_threshold).max(0) as f64 / rate));
            }
        }
    }
    let recently_charged = last_charge.is_some_and(|t| (now - t).num_hours() < 3) && hours < 3.0;

    let pct = last.pct;
    let (status, summary) = if h.on_usb || recently_charged {
        ("charging", "Plugged in".to_string())
    } else if pct.is_some_and(|p| p <= low_threshold) {
        ("low", format!("Low: {}% left — time to charge", pct.unwrap_or(0)))
    } else if h.sudden_drop_at.is_some() {
        ("sudden_drop", "Sudden drop while on battery — worth a look".to_string())
    } else if h.pct_per_day.is_some_and(|r| r >= FAST_DRAIN_PCT_PER_DAY) {
        (
            "fast_drain",
            format!("Draining fast: {}%/day", h.pct_per_day.unwrap_or_default()),
        )
    } else if let Some(r) = h.pct_per_day {
        let left = h.days_left.map(fmt_days).unwrap_or_default();
        ("ok", if left.is_empty() { format!("{r}%/day") } else { format!("~{left} left · {r}%/day") })
    } else {
        ("learning", "Learning — needs a day or two on battery".to_string())
    };
    h.status = status.into();
    h.summary = summary;
    h
}

fn fmt_days(d: f64) -> String {
    if d >= 90.0 {
        format!("{} months", (d / 30.0).round() as i64)
    } else if d >= 14.0 {
        format!("{} weeks", (d / 7.0).round() as i64)
    } else {
        format!("{} days", d.round().max(1.0) as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone, Utc};

    fn t0() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap()
    }
    fn smp(h: i64, pct: i64, mv: i64) -> BatSample {
        BatSample { at: t0() + Duration::hours(h), pct: Some(pct), mv, usb_power: None }
    }

    #[test]
    fn steady_drain_gives_rate_and_days_left() {
        // Two wakes a day, 1%/day for 10 days.
        let s: Vec<_> = (0..=20).map(|i| smp(i * 12, 100 - i / 2, 4180 - i * 5)).collect();
        let h = analyze(&s, 20, t0() + Duration::hours(241));
        assert_eq!(h.status, "ok", "{h:?}");
        assert_eq!(h.pct_per_day, Some(1.0));
        assert_eq!(h.wakes_per_day, Some(2.0));
        assert_eq!(h.days_left, Some(70.0), "counts down to 20%, not to empty");
        assert!(h.summary.contains("10 weeks"), "{}", h.summary);
    }

    #[test]
    fn charge_jump_resets_and_is_detected_without_usb_flag() {
        let s = vec![smp(0, 60, 3900), smp(12, 58, 3880), smp(13, 90, 4100), smp(14, 100, 4200)];
        let h = analyze(&s, 20, t0() + Duration::hours(14) + Duration::minutes(10));
        assert_eq!(h.status, "charging");
        assert!(h.last_charged_at.is_some());
    }

    #[test]
    fn usb_flag_counts_as_charging() {
        let mut s = vec![smp(0, 80, 4000), smp(12, 79, 3995)];
        s[1].usb_power = Some(true);
        assert_eq!(analyze(&s, 20, t0() + Duration::hours(12)).status, "charging");
    }

    #[test]
    fn fast_drain_and_sudden_drop_and_low() {
        let fast: Vec<_> = (0..=8).map(|i| smp(i * 6, 100 - i * 3, 4180 - i * 30)).collect();
        assert_eq!(analyze(&fast, 20, t0() + Duration::hours(49)).status, "fast_drain");

        let sudden = vec![smp(0, 90, 4100), smp(12, 90, 4095), smp(14, 80, 3900), smp(26, 80, 3895)];
        let h = analyze(&sudden, 20, t0() + Duration::hours(27));
        assert_eq!(h.status, "sudden_drop", "{h:?}");

        let low = vec![smp(0, 25, 3600), smp(12, 19, 3550)];
        assert_eq!(analyze(&low, 20, t0() + Duration::hours(13)).status, "low");
    }

    #[test]
    fn high_readings_just_after_charging_are_not_drain() {
        // Off the charger at 100%, settles to 91% within hours, then loses 1% a day.
        let mut s = vec![smp(0, 86, 4019), smp(1, 93, 4170), smp(4, 100, 4180), smp(7, 91, 4052), smp(10, 90, 4046)];
        s[1].usb_power = Some(true);
        s[2].usb_power = Some(false);
        s.extend((0..=8).map(|i| smp(16 + i * 12, 88 - i / 2, 4035 - i * 3)));
        let h = analyze(&s, 20, t0() + Duration::hours(113));
        assert_eq!(h.status, "ok", "{h:?}");
        assert!(h.pct_per_day.is_some_and(|r| (0.8..=1.2).contains(&r)), "{h:?}");
        assert!(h.last_charged_at.is_some());
    }

    #[test]
    fn too_little_data_is_learning() {
        let s = vec![smp(0, 100, 4200), smp(3, 100, 4195)];
        assert_eq!(analyze(&s, 20, t0() + Duration::hours(4)).status, "learning");
        assert_eq!(analyze(&[], 20, t0()).status, "unknown");
    }
}
