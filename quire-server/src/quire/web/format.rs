//! Formatting helpers for the web view.

use jiff::Timestamp;

/// Relative time display (e.g. "3m ago", "2h ago", "4d ago", "3mo ago").
pub fn format_timestamp_relative(ms: i64) -> String {
    let Ok(ts) = Timestamp::from_millisecond(ms) else {
        return format!("{ms}ms");
    };
    let diff_secs = Timestamp::now().duration_since(ts).as_secs().max(0);
    relative_label(diff_secs)
}

/// Format a positive seconds-ago value as a human-friendly relative string.
fn relative_label(secs: i64) -> String {
    let mins = secs / 60;
    let hours = mins / 60;
    let days = hours / 24;
    if days >= 365 {
        let years = days / 365;
        return format!("{years}y ago");
    }
    if days >= 30 {
        let months = days / 30;
        return format!("{months}mo ago");
    }
    if days >= 7 {
        let weeks = days / 7;
        return format!("{weeks}w ago");
    }
    if days >= 1 {
        return format!("{days}d ago");
    }
    if hours >= 1 {
        return format!("{hours}h ago");
    }
    if mins >= 1 {
        return format!("{mins}m ago");
    }
    "just now".to_string()
}

/// ISO timestamp for title attributes.
pub fn format_timestamp_iso(ms: i64) -> String {
    Timestamp::from_millisecond(ms)
        .map(|ts| ts.to_string())
        .unwrap_or_else(|_| format!("{ms}ms"))
}

/// Duration between optional start/end millisecond timestamps.
pub fn format_duration(start: Option<i64>, end: Option<i64>) -> String {
    match (start, end) {
        (Some(s), Some(e)) => format_ms_duration(e - s),
        _ => "—".to_string(),
    }
}

fn format_ms_duration(ms: i64) -> String {
    let total_secs = (ms.max(0)) / 1000;
    if total_secs == 0 {
        return format!("{}ms", ms.max(0));
    }
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        let days = hours / 24;
        let hours = hours % 24;
        if days > 0 {
            return format!("{days}d {hours}h");
        }
        return format!("{hours}h {mins}m");
    }
    if mins > 0 {
        return format!("{mins}m {secs}s");
    }
    format!("{secs}s")
}

/// Derive a display state string from outcome and dispatched_at.
pub fn derive_run_state(outcome: Option<&str>, dispatched_at: Option<i64>) -> &'static str {
    match outcome {
        Some("succeeded") => "succeeded",
        Some("superseded") => "superseded",
        Some(_) => "failed",
        None if dispatched_at.is_some() => "active",
        None => "queued",
    }
}

/// Map a CI run/job state string to a CSS colour class.
pub fn state_class(state: &str) -> &'static str {
    match state {
        "succeeded" => "c-ok",
        "failed" => "c-bad",
        _ => "c-muted",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_duration_shows_ms_for_subsecond() {
        assert_eq!(format_duration(Some(0), Some(500)), "500ms");
    }

    #[test]
    fn format_duration_shows_seconds() {
        assert_eq!(format_duration(Some(0), Some(3500)), "3s");
    }

    #[test]
    fn format_duration_shows_minutes_and_seconds() {
        assert_eq!(format_duration(Some(0), Some(125_000)), "2m 5s");
    }

    #[test]
    fn format_duration_shows_hours_and_minutes() {
        assert_eq!(format_duration(Some(0), Some(3_665_000)), "1h 1m");
    }

    #[test]
    fn format_duration_shows_days_and_hours() {
        assert_eq!(format_duration(Some(0), Some(90_000_000)), "1d 1h");
    }

    #[test]
    fn format_duration_dash_when_missing() {
        assert_eq!(format_duration(None, None), "—");
    }

    #[test]
    fn format_duration_clamps_negative_to_zero() {
        assert_eq!(format_duration(Some(500), Some(0)), "0ms");
    }

    #[test]
    fn relative_label_just_now_under_a_minute() {
        assert_eq!(relative_label(0), "just now");
        assert_eq!(relative_label(59), "just now");
    }

    #[test]
    fn relative_label_minutes() {
        assert_eq!(relative_label(60), "1m ago");
        assert_eq!(relative_label(59 * 60 + 59), "59m ago");
    }

    #[test]
    fn relative_label_hours() {
        assert_eq!(relative_label(60 * 60), "1h ago");
        assert_eq!(relative_label(23 * 60 * 60), "23h ago");
    }

    #[test]
    fn relative_label_days() {
        assert_eq!(relative_label(24 * 60 * 60), "1d ago");
        assert_eq!(relative_label(6 * 24 * 60 * 60), "6d ago");
    }

    #[test]
    fn relative_label_weeks() {
        assert_eq!(relative_label(7 * 24 * 60 * 60), "1w ago");
        assert_eq!(relative_label(29 * 24 * 60 * 60), "4w ago");
    }

    #[test]
    fn relative_label_months() {
        assert_eq!(relative_label(30 * 24 * 60 * 60), "1mo ago");
        assert_eq!(relative_label(364 * 24 * 60 * 60), "12mo ago");
    }

    #[test]
    fn relative_label_years() {
        assert_eq!(relative_label(365 * 24 * 60 * 60), "1y ago");
        assert_eq!(relative_label(3 * 365 * 24 * 60 * 60), "3y ago");
    }

    #[test]
    fn state_class_succeeded() {
        assert_eq!(state_class("succeeded"), "c-ok");
    }

    #[test]
    fn state_class_failed() {
        assert_eq!(state_class("failed"), "c-bad");
    }

    #[test]
    fn state_class_unknown_falls_through() {
        assert_eq!(state_class("queued"), "c-muted");
        assert_eq!(state_class("active"), "c-muted");
        assert_eq!(state_class(""), "c-muted");
    }

    #[test]
    fn derive_run_state_covers_all_outcomes() {
        assert_eq!(derive_run_state(Some("succeeded"), Some(1)), "succeeded");
        assert_eq!(derive_run_state(Some("superseded"), Some(1)), "superseded");
        assert_eq!(derive_run_state(Some("failed-pipeline"), Some(1)), "failed");
        assert_eq!(derive_run_state(Some("failed-orphaned"), Some(1)), "failed");
        assert_eq!(derive_run_state(Some("failed-internal"), Some(1)), "failed");
        assert_eq!(derive_run_state(None, Some(1)), "active");
        assert_eq!(derive_run_state(None, None), "queued");
    }
}
