//! Stability: a small error log file, panic capture and low-memory checks.
//!
//! * Errors go to one small text file in the app's data folder. The same
//!   error repeated every frame is written once; the number of repeats is
//!   added when the log is flushed (on exit, or before a bug report).
//! * The newest errors are kept in memory so «Report a bug» can include
//!   them without reading the file.
//! * Memory readings come from `/proc` (Linux and Android). On systems
//!   where they cannot be read the functions return `None`: the app says
//!   "not available" instead of inventing a number.
//!
//! Nothing here uploads anything: the log never leaves the device unless
//! the user copies it into a report themselves.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// An old, big log is cut down to its newest half when the app starts.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
/// Distinct errors kept in memory for the bug report.
pub const KEEP_IN_MEMORY: usize = 30;
/// Distinct errors written to the file in one session (disk-flood guard).
pub const MAX_WRITES_PER_SESSION: usize = 300;

struct Entry {
    stamp: String,
    kind: String,
    message: String,
    place: String,
    count: u32,
    /// How many repeats are already written to the file.
    reported: u32,
}

impl Entry {
    fn text(&self) -> String {
        let mut s = format!("{} [{}] {}", self.stamp, self.kind, self.message);
        if self.count > 1 {
            s.push_str(&format!(" (x{})", self.count));
        }
        if !self.place.is_empty() {
            s.push('\n');
            s.push_str(&self.place);
        }
        s
    }
}

/// The error log. Use [`init`] / [`error`] for the process-wide one.
pub struct ErrorLog {
    path: Option<PathBuf>,
    entries: Vec<Entry>,
    index: HashMap<String, usize>,
    written: usize,
    /// Distinct errors that were not written because of the session limit.
    pub dropped: usize,
}

impl ErrorLog {
    /// Opens (and trims, if it grew too big) the log file at `path`.
    /// With `None` the log lives in memory only.
    pub fn open(path: Option<PathBuf>) -> Self {
        let mut path = path;
        if let Some(p) = &path {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if trim_file(p, MAX_FILE_BYTES).is_err() {
                path = None;
            }
        }
        Self { path, entries: Vec::new(), index: HashMap::new(), written: 0, dropped: 0 }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Number of distinct errors of this session.
    pub fn count(&self) -> usize {
        self.entries.len()
    }

    /// Adds an error. `now` is seconds since the Unix epoch; `place` is
    /// where it happened (a source location, a few short lines).
    pub fn record(&mut self, now: u64, kind: &str, message: &str, place: &str) {
        let key: String = message.chars().take(300).collect();
        if let Some(&i) = self.index.get(&key) {
            self.entries[i].count += 1;
            return;
        }
        let message: String = message.chars().take(2000).collect();
        let entry = Entry {
            stamp: utc_stamp(now),
            kind: kind.to_string(),
            message,
            place: place.lines().filter(|l| !l.trim().is_empty()).take(4).map(|l| format!("    {}", l.trim())).collect::<Vec<_>>().join("\n"),
            count: 1,
            reported: 1,
        };
        if self.entries.len() >= KEEP_IN_MEMORY {
            self.entries.remove(0);
            self.index.clear();
            for (i, e) in self.entries.iter().enumerate() {
                self.index.insert(e.message.chars().take(300).collect(), i);
            }
        }
        if self.written < MAX_WRITES_PER_SESSION {
            self.written += 1;
            let text = entry.text();
            self.append(&format!("{text}\n"));
        } else {
            self.dropped += 1;
        }
        self.index.insert(key, self.entries.len());
        self.entries.push(entry);
    }

    /// Writes the repeat counts that are not in the file yet.
    pub fn flush_counts(&mut self) {
        let mut out = String::new();
        for e in &mut self.entries {
            if e.count > e.reported {
                let short: String = e.message.chars().take(80).collect();
                out.push_str(&format!("   (repeated {} more times: {short})\n", e.count - e.reported));
                e.reported = e.count;
            }
        }
        if self.dropped > 0 {
            out.push_str(&format!("   ({} more errors not written: too many in one session)\n", self.dropped));
            self.dropped = 0;
        }
        if !out.is_empty() {
            self.append(&out);
        }
    }

    fn append(&mut self, text: &str) {
        let Some(p) = &self.path else { return };
        let ok = std::fs::OpenOptions::new().create(true).append(true).open(p).and_then(|mut f| f.write_all(text.as_bytes())).is_ok();
        if !ok {
            self.path = None; // never loop on a failing disk
        }
    }

    /// The newest `n` errors of this session, each cut to `max_chars`.
    pub fn latest(&self, n: usize, max_chars: usize) -> String {
        let start = self.entries.len().saturating_sub(n);
        let mut out = String::new();
        for e in &self.entries[start..] {
            let t = e.text();
            if t.chars().count() > max_chars {
                out.extend(t.chars().take(max_chars));
                out.push('…');
            } else {
                out.push_str(&t);
            }
            out.push('\n');
        }
        out
    }
}

/// Keeps only the newest half of `p` when it is bigger than `max` bytes,
/// starting at a line boundary.
fn trim_file(p: &Path, max: u64) -> std::io::Result<()> {
    let Ok(meta) = std::fs::metadata(p) else { return Ok(()) };
    if meta.len() <= max {
        return Ok(());
    }
    let bytes = std::fs::read(p)?;
    let keep = (max / 2) as usize;
    let mut from = bytes.len().saturating_sub(keep);
    while from < bytes.len() && bytes[from] != b'\n' {
        from += 1;
    }
    from = (from + 1).min(bytes.len());
    std::fs::write(p, &bytes[from..])
}

/// `YYYY-MM-DD HH:MM:SS UTC` for a Unix time.
pub fn utc_stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", rem / 3600, rem % 3600 / 60, rem % 60)
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ------------------------------------------------------------ process-wide log

static LOG: Mutex<Option<ErrorLog>> = Mutex::new(None);

/// Opens the process-wide log (once).
pub fn init(path: Option<PathBuf>) {
    if let Ok(mut g) = LOG.lock() {
        if g.is_none() {
            *g = Some(ErrorLog::open(path));
        }
    }
}

/// Records an error in the process-wide log. Never blocks or panics: if
/// the log is busy the error is dropped.
pub fn error(kind: &str, message: &str, place: &str) {
    if let Ok(mut g) = LOG.try_lock() {
        if let Some(l) = g.as_mut() {
            l.record(unix_now(), kind, message, place);
        }
    }
}

/// Runs `f` on the process-wide log, if it is open.
pub fn with_log<R>(f: impl FnOnce(&mut ErrorLog) -> R) -> Option<R> {
    LOG.lock().ok().and_then(|mut g| g.as_mut().map(f))
}

pub fn flush() {
    if let Ok(mut g) = LOG.try_lock() {
        if let Some(l) = g.as_mut() {
            l.flush_counts();
        }
    }
}

/// Records panics (message and place) before the previous hook runs. In
/// release builds a panic aborts the app, so this is the last chance to
/// leave a trace of what happened.
pub fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "panic".to_string()
        };
        let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        error("panic", &msg, &place);
        flush();
        prev(info);
    }));
}

// ---------------------------------------------------------------- memory

/// What the system says about its memory, in kilobytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemInfo {
    pub total_kb: u64,
    pub available_kb: u64,
}

fn field_kb(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|l| {
        let rest = l.strip_prefix(name)?.strip_prefix(':')?;
        rest.split_whitespace().next()?.parse().ok()
    })
}

/// Parses the text of `/proc/meminfo`.
pub fn parse_meminfo(text: &str) -> Option<MemInfo> {
    let total_kb = field_kb(text, "MemTotal")?;
    let available_kb = field_kb(text, "MemAvailable").or_else(|| field_kb(text, "MemFree"))?;
    (total_kb > 0).then_some(MemInfo { total_kb, available_kb })
}

/// Parses `VmRSS` (memory used by this process) from `/proc/self/status`.
pub fn parse_rss_kb(text: &str) -> Option<u64> {
    field_kb(text, "VmRSS")
}

/// System memory, or `None` where it cannot be measured.
pub fn system_memory() -> Option<MemInfo> {
    parse_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

/// Memory used by this process in kilobytes, or `None` if unknown.
pub fn process_memory_kb() -> Option<u64> {
    parse_rss_kb(&std::fs::read_to_string("/proc/self/status").ok()?)
}

/// Free memory is "low" under 5% of the total, but never above 400 MB or
/// below 150 MB.
pub fn is_low_memory(m: &MemInfo) -> bool {
    let limit = (m.total_kb / 20).clamp(150 * 1024, 400 * 1024);
    m.available_kb < limit
}

/// Decides when to react to low memory: it looks every few seconds and
/// reacts at most once in a while (the system can stay low for minutes).
pub struct LowMemoryWatch {
    last_check: f64,
    last_trigger: f64,
}

impl LowMemoryWatch {
    pub const CHECK_EVERY: f64 = 5.0;
    pub const REACT_EVERY: f64 = 60.0;

    pub fn new() -> Self {
        Self { last_check: f64::NEG_INFINITY, last_trigger: f64::NEG_INFINITY }
    }

    /// True when it is time to look at the memory.
    pub fn due(&mut self, now: f64) -> bool {
        if now - self.last_check < Self::CHECK_EVERY {
            return false;
        }
        self.last_check = now;
        true
    }

    /// True when the app should free memory now.
    pub fn should_react(&mut self, now: f64, m: &MemInfo) -> bool {
        if !is_low_memory(m) || now - self.last_trigger < Self::REACT_EVERY {
            return false;
        }
        self.last_trigger = now;
        true
    }
}

impl Default for LowMemoryWatch {
    fn default() -> Self {
        Self::new()
    }
}

// ------------------------------------------------------------ safe-mode boot guard (B_T9)

/// Persisted startup crash counter. Incremented on launch and reset to 0 after
/// 10 stable seconds (or on clean exit). When `boot_strikes >= 2`, the app
/// enters safe mode (skips auto-reopen and drops viewport lighting quality).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BootGuardState {
    pub boot_strikes: u8,
}

const BOOT_GUARD_FILE: &str = "boot_guard.json";

/// Returns `true` when consecutive incomplete launches warrant safe mode.
#[inline]
pub fn is_safe_mode_needed(boot_strikes: u8) -> bool {
    boot_strikes >= 2
}

/// Increments and atomically persists `boot_strikes` inside `dir`, returning
/// the new strike count (saturating at `u8::MAX`).
pub fn record_boot_start(dir: &Path) -> u8 {
    let path = dir.join(BOOT_GUARD_FILE);
    let mut state: BootGuardState = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    state.boot_strikes = state.boot_strikes.saturating_add(1);
    let _ = write_boot_guard(&path, &state);
    state.boot_strikes
}

/// Resets `boot_strikes` back to `0` once the app has run stably (or on clean exit).
pub fn clear_boot_strikes(dir: &Path) {
    let path = dir.join(BOOT_GUARD_FILE);
    let state = BootGuardState { boot_strikes: 0 };
    let _ = write_boot_guard(&path, &state);
}

fn write_boot_guard(path: &Path, state: &BootGuardState) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string(state).unwrap_or_else(|_| "{\"boot_strikes\":0}".into());
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("atlas3d-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("errors.txt")
    }

    #[test]
    fn stamp_matches_known_dates() {
        assert_eq!(utc_stamp(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(utc_stamp(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(utc_stamp(1_700_000_000), "2023-11-14 22:13:20 UTC");
    }

    #[test]
    fn repeated_error_is_written_once_with_a_count() {
        let p = temp("repeat");
        let mut l = ErrorLog::open(Some(p.clone()));
        for _ in 0..1000 {
            l.record(1_700_000_000, "error", "texture failed", "app.rs:10");
        }
        l.record(1_700_000_001, "error", "other", "");
        assert_eq!(l.count(), 2);
        let before = std::fs::read_to_string(&p).unwrap();
        assert_eq!(before.matches("texture failed").count(), 1);
        l.flush_counts();
        let after = std::fs::read_to_string(&p).unwrap();
        assert!(after.contains("repeated 999 more times"), "{after}");
        l.flush_counts();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), after, "counts are written once");
        assert!(l.latest(5, 500).contains("(x1000)"));
    }

    #[test]
    fn alternating_errors_do_not_flood_the_file() {
        let p = temp("alternate");
        let mut l = ErrorLog::open(Some(p.clone()));
        for i in 0..500 {
            l.record(0, "error", if i % 2 == 0 { "a" } else { "b" }, "");
        }
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 2);
    }

    #[test]
    fn session_limit_stops_writing_but_keeps_counting() {
        let p = temp("limit");
        let mut l = ErrorLog::open(Some(p.clone()));
        for i in 0..(MAX_WRITES_PER_SESSION + 50) {
            l.record(0, "error", &format!("unique {i}"), "");
        }
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), MAX_WRITES_PER_SESSION);
        assert_eq!(l.dropped, 50);
        assert_eq!(l.count(), KEEP_IN_MEMORY);
    }

    #[test]
    fn big_old_log_is_trimmed_at_a_line() {
        let p = temp("trim");
        let line = "2020-01-01 00:00:00 UTC [error] something went wrong here\n";
        let n = (MAX_FILE_BYTES as usize / line.len()) + 100;
        std::fs::write(&p, line.repeat(n)).unwrap();
        let _l = ErrorLog::open(Some(p.clone()));
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.len() as u64 <= MAX_FILE_BYTES / 2);
        assert!(t.starts_with("2020-01-01"), "starts on a whole line");
    }

    #[test]
    fn memory_log_works_without_a_file() {
        let mut l = ErrorLog::open(None);
        l.record(0, "panic", "boom", "a.rs:1\nb.rs:2");
        let t = l.latest(3, 100);
        assert!(t.contains("[panic] boom") && t.contains("    a.rs:1"));
        assert!(l.path().is_none());
    }

    #[test]
    fn meminfo_and_rss_parse() {
        let m = "MemTotal:        7970076 kB\nMemFree:          300000 kB\nMemAvailable:    4000000 kB\n";
        assert_eq!(parse_meminfo(m), Some(MemInfo { total_kb: 7_970_076, available_kb: 4_000_000 }));
        assert_eq!(parse_meminfo("nothing"), None);
        assert_eq!(parse_rss_kb("Name:\tx\nVmRSS:\t  123456 kB\n"), Some(123_456));
        assert_eq!(parse_rss_kb("Name:\tx\n"), None);
    }

    #[test]
    fn low_memory_threshold_scales_but_is_bounded() {
        let gb = 1024 * 1024;
        assert!(is_low_memory(&MemInfo { total_kb: 4 * gb, available_kb: 100 * 1024 }));
        assert!(!is_low_memory(&MemInfo { total_kb: 4 * gb, available_kb: 500 * 1024 }));
        // A big desktop is only low under the 400 MB cap.
        assert!(!is_low_memory(&MemInfo { total_kb: 32 * gb, available_kb: 1024 * 1024 }));
        assert!(is_low_memory(&MemInfo { total_kb: 32 * gb, available_kb: 300 * 1024 }));
    }

    #[test]
    fn watch_checks_and_reacts_rarely() {
        let mut w = LowMemoryWatch::new();
        let low = MemInfo { total_kb: 4 * 1024 * 1024, available_kb: 50 * 1024 };
        assert!(w.due(0.0));
        assert!(!w.due(2.0));
        assert!(w.due(6.0));
        assert!(w.should_react(6.0, &low));
        assert!(!w.should_react(20.0, &low), "not again right away");
        assert!(w.should_react(70.0, &low));
        let fine = MemInfo { total_kb: 4 * 1024 * 1024, available_kb: 2 * 1024 * 1024 };
        assert!(!w.should_react(500.0, &fine));
    }

    #[test]
    fn boot_guard_triggers_safe_mode_after_two_strikes_and_clears() {
        let dir = std::env::temp_dir().join(format!("atlas3d-boot-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let s1 = record_boot_start(&dir);
        assert_eq!(s1, 1);
        assert!(!is_safe_mode_needed(s1));

        let s2 = record_boot_start(&dir);
        assert_eq!(s2, 2);
        assert!(is_safe_mode_needed(s2));

        clear_boot_strikes(&dir);
        let s3 = record_boot_start(&dir);
        assert_eq!(s3, 1);
        assert!(!is_safe_mode_needed(s3));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
