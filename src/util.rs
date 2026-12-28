use chrono::{Local, TimeZone};
use std::path::Path;

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// `1.4 GB`, `812 MB`, `96 KB`.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let (mut v, mut u) = (n as f64, 0);
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u >= 3 && v < 99.95 { format!("{v:.1} {}", UNITS[u]) } else { format!("{v:.0} {}", UNITS[u]) }
}

pub fn rate(n: u64) -> String {
    format!("{}/s", bytes(n))
}

pub fn duration(s: u64) -> String {
    let (d, h, m) = (s / 86400, s % 86400 / 3600, s % 3600 / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{s}s")
    }
}

pub fn clock(ts_ms: i64, fmt: &str) -> String {
    Local.timestamp_millis_opt(ts_ms).single().map(|t| t.format(fmt).to_string()).unwrap_or_default()
}

/// Shortens from the middle, because both ends of a path or command carry the meaning.
pub fn shorten(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    if max < 2 {
        return s.chars().take(max).collect();
    }
    let head = (max - 1) / 3;
    let tail = max - 1 - head;
    s.chars().take(head).chain(std::iter::once('…')).chain(s.chars().skip(n - tail)).collect()
}

pub fn base_name(p: &str) -> &str {
    p.rsplit(['/', '\\']).next().unwrap_or(p)
}

pub fn read_trim(p: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

pub fn read_num<T: std::str::FromStr>(p: impl AsRef<Path>) -> Option<T> {
    read_trim(p)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1 KB");
        assert_eq!(bytes(2_361 << 20), "2.3 GB");
        assert_eq!(bytes(857 << 30), "857 GB");
        assert_eq!(duration(90061), "1d 1h");
    }

    #[test]
    fn shortens_in_the_middle() {
        assert_eq!(shorten("abc", 5), "abc");
        let s = shorten("/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/WebKitWebProcess", 24);
        assert_eq!(s.chars().count(), 24);
        assert!(s.starts_with("/usr") && s.ends_with("WebKitWebProcess"));
    }
}
