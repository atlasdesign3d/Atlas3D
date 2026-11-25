//! «Report a bug»: the text of the report and the link that opens a new
//! issue on GitHub with that text already written in.
//!
//! Privacy: the report holds what the user typed, the app version, basic
//! data about the device and the newest error lines (with the user's home
//! folder hidden). It never contains models, scenes or other files: the
//! link only carries text, and a screenshot is saved on the device for the
//! user to attach by hand if they want to.

use crate::i18n::tr;

/// GitHub repository where reports are filed.
pub const REPO: &str = "atlasdesign3d/Atlas3D";
/// Browsers and GitHub reject very long links: stay well under ~8 KB.
pub const MAX_URL_LEN: usize = 7000;

/// Tags the user can tick (English names; shown translated).
pub const TAGS: [&str; 9] = ["Error", "Crash", "Interface", "Modeling", "Animation", "Import / export", "Render", "Slow", "Idea"];

/// Data about the device and the app, filled by the app.
#[derive(Clone, Debug, Default)]
pub struct DeviceInfo {
    pub version: String,
    pub os: String,
    pub arch: String,
    pub mobile: bool,
    pub ram_total_kb: Option<u64>,
    pub gpu: String,
    pub screen: (u32, u32),
    pub objects: usize,
    pub triangles: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub summary: String,
    pub details: String,
    pub tags: Vec<String>,
    pub device: DeviceInfo,
    /// Newest errors of the session (already scrubbed).
    pub errors: String,
}

pub fn title_of(summary: &str) -> String {
    let s = summary.trim();
    if s.is_empty() {
        tr("No summary").to_string()
    } else {
        s.chars().take(120).collect()
    }
}

impl Report {
    fn device_block(&self) -> String {
        let d = &self.device;
        let mut s = String::from("---\n");
        s.push_str(&format!("- ATLAS 3D {} ({})\n", d.version, if d.mobile { tr("mobile") } else { tr("desktop") }));
        s.push_str(&format!("- {}: {} {}\n", tr("System"), d.os, d.arch));
        if let Some(kb) = d.ram_total_kb {
            s.push_str(&format!("- {}: {}\n", tr("Memory"), crate::stats::kb_text(kb)));
        }
        if !d.gpu.is_empty() {
            s.push_str(&format!("- {}: {}\n", tr("Graphics"), d.gpu));
        }
        s.push_str(&format!("- {}: {}×{}\n", tr("Screen"), d.screen.0, d.screen.1));
        s.push_str(&format!("- {}: {} · {}: {}\n", tr("Objects"), d.objects, tr("Triangles"), d.triangles));
        s
    }

    /// The report as Markdown. `details_max` cuts the user's details;
    /// `errors` is the error text to include (may be empty).
    fn text_with(&self, details_max: usize, errors: &str) -> String {
        let mut s = format!("## {}\n\n", title_of(&self.summary));
        let details = self.details.trim();
        if !details.is_empty() {
            let cut: String = details.chars().take(details_max).collect();
            s.push_str(&cut);
            if details.chars().count() > details_max {
                s.push('…');
            }
            s.push_str("\n\n");
        }
        if !self.tags.is_empty() {
            s.push_str(&format!("**{}:** {}\n\n", tr("Tags"), self.tags.join(", ")));
        }
        s.push_str(&self.device_block());
        if !errors.trim().is_empty() {
            s.push_str(&format!("\n**{}:**\n```\n{}```\n", tr("Latest app errors"), ensure_newline(errors)));
        }
        s
    }

    /// The whole report, for saving as a file.
    pub fn text(&self) -> String {
        self.text_with(usize::MAX, &self.errors)
    }

    /// The link that opens a new GitHub issue with the report filled in,
    /// shortened until it fits in [`MAX_URL_LEN`].
    pub fn issue_url(&self) -> String {
        let title = format!("[{}] {}", tr("Bug"), title_of(&self.summary));
        let error_lines: Vec<&str> = self.errors.lines().collect();
        let mut plans: Vec<(usize, String)> = Vec::new();
        for (details, keep_errors) in [(3000, 12), (1500, 6), (800, 3), (400, 0)] {
            let from = error_lines.len().saturating_sub(keep_errors);
            let errors: String = error_lines[from..].iter().map(|l| format!("{}\n", l.chars().take(240).collect::<String>())).collect();
            plans.push((details, errors));
        }
        for (details, errors) in plans {
            let last = format!("https://github.com/{REPO}/issues/new?title={}&body={}", percent_encode(&title), percent_encode(&self.text_with(details, &errors)));
            if last.len() <= MAX_URL_LEN {
                return last;
            }
        }
        // Still too long (huge title or device name): drop the details.
        let body = self.text_with(0, "");
        let mut last = format!("https://github.com/{REPO}/issues/new?title={}&body={}", percent_encode(&title), percent_encode(&body));
        if last.len() > MAX_URL_LEN {
            // The link is plain ASCII: cut it, but not in the middle of a %XX.
            last.truncate(MAX_URL_LEN);
            while last[last.len() - 2..].contains('%') {
                last.pop();
            }
        }
        last
    }
}

fn ensure_newline(s: &str) -> String {
    if s.ends_with('\n') {
        s.to_string()
    } else {
        format!("{s}\n")
    }
}

/// Percent-encodes everything except unreserved URL characters.
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Replaces the user's home folder in `text` with `~`, so a report does
/// not carry their user name.
pub fn scrub_paths(text: &str, home: Option<&str>) -> String {
    let Some(home) = home.map(|h| h.trim_end_matches(['/', '\\'])).filter(|h| h.len() > 1) else { return text.to_string() };
    text.replace(home, "~")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Report {
        Report {
            summary: "Cube disappears".into(),
            details: "I pressed G and the cube vanished.".into(),
            tags: vec!["Error".into(), "Render".into()],
            device: DeviceInfo { version: "0.3.0".into(), os: "android 14".into(), arch: "aarch64".into(), mobile: true, ram_total_kb: Some(4 * 1024 * 1024), gpu: "Adreno 640".into(), screen: (2400, 1080), objects: 3, triangles: 12 },
            errors: "2026-01-01 00:00:00 UTC [error] boom\n".into(),
        }
    }

    #[test]
    fn text_has_what_the_user_wrote_and_the_device() {
        let t = sample().text();
        for needle in ["## Cube disappears", "the cube vanished", "Error, Render", "ATLAS 3D 0.3.0", "aarch64", "Adreno 640", "2400×1080", "boom"] {
            assert!(t.contains(needle), "missing {needle}: {t}");
        }
    }

    #[test]
    fn encoding_is_reversible_for_text_and_unicode() {
        assert_eq!(percent_encode("a b&c=d"), "a%20b%26c%3Dd");
        assert_eq!(percent_encode("ñ"), "%C3%B1");
        assert_eq!(percent_encode("A-z_0.9~"), "A-z_0.9~");
    }

    #[test]
    fn url_opens_a_new_issue_with_the_text() {
        let u = sample().issue_url();
        assert!(u.starts_with("https://github.com/atlasdesign3d/Atlas3D/issues/new?title="));
        assert!(u.contains("&body=") && u.contains("Cube%20disappears"));
        assert!(u.len() <= MAX_URL_LEN);
    }

    #[test]
    fn long_reports_are_shortened_but_keep_the_device_data() {
        let mut r = sample();
        r.details = "ñandú ".repeat(2000);
        r.errors = "x".repeat(100) + "\n";
        r.errors = r.errors.repeat(200);
        let u = r.issue_url();
        assert!(u.len() <= MAX_URL_LEN, "{}", u.len());
        assert!(u.contains("Adreno%20640"), "device data survives");
    }

    #[test]
    fn absurd_titles_still_give_a_valid_short_link() {
        let mut r = sample();
        r.summary = "ñ".repeat(5000);
        let u = r.issue_url();
        assert!(u.len() <= MAX_URL_LEN);
        assert!(!u.ends_with('%') && !u[u.len() - 2..].contains('%'));
    }

    #[test]
    fn home_folder_is_hidden() {
        assert_eq!(scrub_paths("open /home/ana/models/a.glb failed", Some("/home/ana")), "open ~/models/a.glb failed");
        assert_eq!(scrub_paths("open /home/ana/x", Some("/home/ana/")), "open ~/x");
        assert_eq!(scrub_paths("same", None), "same");
        assert_eq!(scrub_paths("a/b", Some("/")), "a/b", "a root folder is not a name");
    }

    #[test]
    fn empty_summary_has_a_title() {
        assert!(!title_of("   ").is_empty());
    }
}
