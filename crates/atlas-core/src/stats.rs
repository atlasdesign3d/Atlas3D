//! Real numbers for the statistics panel: frame rate, frame time and
//! counts. Only what can be measured is reported; the app says "not
//! measured" for the rest (GPU time, draw calls).

/// Frame times collected over a short window.
pub struct FrameMeter {
    frames: u32,
    total: f32,
    worst: f32,
    work_total: f32,
    last: Option<FrameReport>,
    last_at: f64,
}

/// What the last measured window looked like.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameReport {
    pub fps: f32,
    /// Average time between frames, in milliseconds.
    pub frame_ms: f32,
    /// Longest frame of the window, in milliseconds.
    pub worst_ms: f32,
    /// Average time the app itself spent per frame, in milliseconds.
    pub work_ms: f32,
}

impl FrameMeter {
    /// Seconds of frames per report.
    pub const WINDOW: f32 = 0.5;
    /// A gap longer than this is the app resting (it only redraws when
    /// something changes), not a slow frame.
    pub const MAX_ACTIVE_DT: f32 = 0.25;

    pub fn new() -> Self {
        Self { frames: 0, total: 0.0, worst: 0.0, work_total: 0.0, last: None, last_at: f64::NEG_INFINITY }
    }

    /// Adds one frame: `dt` seconds since the previous frame, `work` seconds
    /// the app spent building it, `now` the current time in seconds.
    pub fn push(&mut self, dt: f32, work: f32, now: f64) {
        if dt > Self::MAX_ACTIVE_DT || dt <= 0.0 {
            self.frames = 0;
            self.total = 0.0;
            self.worst = 0.0;
            self.work_total = 0.0;
            return;
        }
        self.frames += 1;
        self.total += dt;
        self.worst = self.worst.max(dt);
        self.work_total += work;
        if self.total >= Self::WINDOW {
            let n = self.frames as f32;
            self.last = Some(FrameReport { fps: n / self.total, frame_ms: self.total / n * 1000.0, worst_ms: self.worst * 1000.0, work_ms: self.work_total / n * 1000.0 });
            self.last_at = now;
            self.frames = 0;
            self.total = 0.0;
            self.worst = 0.0;
            self.work_total = 0.0;
        }
    }

    /// The last report and whether it is recent (the app is being used) or
    /// old (the app is resting and not redrawing).
    pub fn report(&self, now: f64) -> Option<(FrameReport, bool)> {
        self.last.map(|r| (r, now - self.last_at < 1.5))
    }
}

impl Default for FrameMeter {
    fn default() -> Self {
        Self::new()
    }
}

/// `1234567` → `1,234,567` (the same in every language).
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Kilobytes as `312 MB` or `1.4 GB`.
pub fn kb_text(kb: u64) -> String {
    if kb >= 1024 * 1024 {
        format!("{:.1} GB", kb as f64 / (1024.0 * 1024.0))
    } else {
        format!("{} MB", kb / 1024)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steady_60_fps_reads_60() {
        let mut m = FrameMeter::new();
        for i in 0..60 {
            m.push(1.0 / 60.0, 0.004, i as f64 / 60.0);
        }
        let (r, fresh) = m.report(1.0).unwrap();
        assert!(fresh);
        assert!((r.fps - 60.0).abs() < 0.5, "{r:?}");
        assert!((r.frame_ms - 16.67).abs() < 0.1);
        assert!((r.work_ms - 4.0).abs() < 0.01);
    }

    #[test]
    fn worst_frame_is_the_longest_one() {
        let mut m = FrameMeter::new();
        for i in 0..60 {
            m.push(if i == 5 { 0.1 } else { 0.01 }, 0.0, 0.0);
        }
        assert!((m.report(0.0).unwrap().0.worst_ms - 100.0).abs() < 0.01);
    }

    #[test]
    fn resting_makes_the_report_old_not_zero() {
        let mut m = FrameMeter::new();
        for _ in 0..60 {
            m.push(0.01, 0.0, 1.0);
        }
        m.push(5.0, 0.0, 6.0); // a redraw after a long rest
        let (r, fresh) = m.report(6.0).unwrap();
        assert!(!fresh);
        assert!(r.fps > 90.0, "keeps the last real measurement");
    }

    #[test]
    fn no_report_before_the_first_window() {
        let mut m = FrameMeter::new();
        m.push(0.01, 0.0, 0.0);
        assert!(m.report(0.0).is_none());
    }

    #[test]
    fn number_text() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(kb_text(312 * 1024), "312 MB");
        assert_eq!(kb_text(1536 * 1024), "1.5 GB");
    }
}
