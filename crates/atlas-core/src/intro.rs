//! Start-up animation: the logo is traced, filled, the name slides in and the
//! screen fades into the editor. Everything here is a pure function of the
//! time `t` (seconds since the intro started), so it is deterministic and
//! testable; the app only paints the [`Pose`] it returns.

/// How long the animation lasts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Normal intro (~2.2 s).
    Full,
    /// Toaster profile or a slow device: the same animation, played faster.
    Short,
}

/// Duration of the whole intro in seconds.
pub fn duration(mode: Mode) -> f32 {
    match mode {
        Mode::Full => 2.2,
        Mode::Short => 0.9,
    }
}

/// Seconds a skipped intro takes to fade out.
pub const SKIP_FADE: f32 = 0.25;

/// Everything the painter needs for one instant. All values are 0–1 unless noted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// The violet ring of the logo appears.
    pub ring: f32,
    /// The six violet shapes inside pop in one after another.
    pub parts: [f32; PARTS],
    /// The black base and the glow fade in.
    pub fill: f32,
    /// Logo scale (1 = nominal size).
    pub scale: f32,
    /// Logo shift up while the name appears (fraction of the logo size).
    pub lift: f32,
    /// The name «ATLAS 3D» appears (per letter, see [`letter`]).
    pub text: f32,
    /// Opacity of the dark backdrop that hides the editor (1 → 0).
    pub backdrop: f32,
    /// Opacity of the logo and name (1 until the closing fade).
    pub content: f32,
}

/// Number of shapes inside the ring (see `logo_mesh.rs`).
pub const PARTS: usize = 6;

/// Easing curves (input and output clamped to 0–1).
pub mod ease {
    pub fn out_cubic(x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        1.0 - (1.0 - x).powi(3)
    }
    pub fn in_out_cubic(x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        if x < 0.5 {
            4.0 * x * x * x
        } else {
            1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
        }
    }
}

/// Progress of `t` through the window `[start, end]`, 0–1.
fn window(t: f32, start: f32, end: f32) -> f32 {
    ((t - start) / (end - start)).clamp(0.0, 1.0)
}

/// The pose at `t` seconds. Timeline of the full intro (seconds):
/// 0–0.8 ring, 0.3–1.15 inner shapes one by one, 0.5–1.1 violet face and scale,
/// 0.9–1.5 name, 1.6–2.2 fade into the editor. The short mode plays the same
/// timeline compressed to its duration.
pub fn pose(t: f32, mode: Mode) -> Pose {
    let full = duration(Mode::Full);
    let t = t.max(0.0) * full / duration(mode);
    let fill = ease::in_out_cubic(window(t, 0.5, 1.1));
    let close = ease::in_out_cubic(window(t, 1.6, full));
    Pose {
        ring: ease::out_cubic(window(t, 0.0, 0.8)),
        parts: std::array::from_fn(|k| ease::out_cubic(window(t, 0.3 + 0.07 * k as f32, 0.8 + 0.07 * k as f32))),
        fill,
        scale: (0.86 + 0.14 * ease::out_cubic(window(t, 0.0, 1.1))) * (1.0 + 0.05 * close),
        lift: ease::out_cubic(window(t, 0.9, 1.4)),
        text: window(t, 0.9, 1.5),
        backdrop: 1.0 - close,
        content: 1.0 - close,
    }
}

/// Appearance (0–1) of letter `index` of `count` when the name is at progress
/// `text`: letters come in one after another, each over a 40 % window.
pub fn letter(text: f32, index: usize, count: usize) -> f32 {
    let n = count.max(1) as f32;
    let start = 0.6 * index as f32 / n;
    ease::out_cubic(window(text, start, start + 0.4))
}

/// A running intro: when it started, how long it lasts and whether it was skipped.
#[derive(Clone, Copy, Debug)]
pub struct Intro {
    pub start: f64,
    pub mode: Mode,
    skipped_at: Option<f64>,
}

impl Intro {
    pub fn new(start: f64, mode: Mode) -> Self {
        Self { start, mode, skipped_at: None }
    }

    /// Click, tap, key press or a slow device: the intro fades out quickly
    /// from wherever it is. Skipping twice changes nothing.
    pub fn skip(&mut self, now: f64) {
        self.skipped_at.get_or_insert(now);
    }

    pub fn skipped(&self) -> bool {
        self.skipped_at.is_some()
    }

    /// The pose to paint at time `now`, or `None` when the intro is over.
    pub fn frame(&self, now: f64) -> Option<Pose> {
        let t = (now - self.start).max(0.0) as f32;
        if t >= duration(self.mode) {
            return None;
        }
        let mut p = pose(t, self.mode);
        if let Some(at) = self.skipped_at {
            let k = ((now - at) as f32 / SKIP_FADE).clamp(0.0, 1.0);
            if k >= 1.0 {
                return None;
            }
            p.backdrop = p.backdrop.min(1.0 - k);
            p.content = p.content.min(1.0 - k);
        }
        Some(p)
    }
}

/// The intro is shown only if the user wants it; the Toaster profile gets the short one.
pub fn plan(show: bool, toaster: bool) -> Option<Mode> {
    show.then_some(if toaster { Mode::Short } else { Mode::Full })
}

/// A device is slow when frames take longer than this (seconds) three times in a row.
pub const SLOW_FRAME: f32 = 0.1;

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(mode: Mode) -> Vec<(f32, Pose)> {
        let d = duration(mode);
        (0..=200).map(|i| (d * i as f32 / 200.0, pose(d * i as f32 / 200.0, mode))).collect()
    }

    #[test]
    fn starts_hidden_and_ends_in_the_editor() {
        for mode in [Mode::Full, Mode::Short] {
            let a = pose(0.0, mode);
            assert_eq!((a.ring, a.fill, a.text), (0.0, 0.0, 0.0));
            assert_eq!(a.backdrop, 1.0);
            let z = pose(duration(mode), mode);
            assert_eq!((z.backdrop, z.content), (0.0, 0.0));
            assert_eq!((z.ring, z.fill, z.text), (1.0, 1.0, 1.0));
            assert_eq!(z.parts, [1.0; PARTS]);
        }
    }

    #[test]
    fn progress_never_goes_backwards() {
        for mode in [Mode::Full, Mode::Short] {
            let s = samples(mode);
            for w in s.windows(2) {
                let (a, b) = (w[0].1, w[1].1);
                assert!(b.ring >= a.ring && b.parts.iter().zip(a.parts).all(|(x, y)| *x >= y) && b.fill >= a.fill && b.text >= a.text && b.lift >= a.lift);
                assert!(b.backdrop <= a.backdrop && b.content <= a.content, "the fade only fades out");
                assert!(b.scale >= a.scale, "the logo only grows");
            }
        }
    }

    #[test]
    fn values_stay_in_range() {
        for (_, p) in samples(Mode::Full) {
            for v in [p.ring, p.fill, p.text, p.lift, p.backdrop, p.content] {
                assert!((0.0..=1.0).contains(&v));
            }
            assert!((0.8..=1.1).contains(&p.scale));
        }
    }

    #[test]
    fn name_is_readable_before_the_fade() {
        let p = pose(1.55, Mode::Full);
        assert_eq!((p.text, p.fill, p.backdrop), (1.0, 1.0, 1.0));
    }

    #[test]
    fn short_mode_is_the_same_animation_faster() {
        let f = duration(Mode::Full);
        let s = duration(Mode::Short);
        assert!(s < 1.0 && f > 2.0 && f < 2.5);
        assert_eq!(pose(s * 0.5, Mode::Short), pose(f * 0.5, Mode::Full));
    }

    #[test]
    fn inner_shapes_pop_in_one_after_another() {
        let p = pose(0.8, Mode::Full);
        for k in 1..PARTS {
            assert!(p.parts[k] <= p.parts[k - 1], "{:?}", p.parts);
        }
        assert!(p.parts[0] > 0.9 && p.parts[PARTS - 1] < 0.9);
    }

    #[test]
    fn letters_come_in_order() {
        let n = 8;
        for text in [0.0, 0.3, 0.7, 1.0] {
            for i in 1..n {
                assert!(letter(text, i, n) <= letter(text, i - 1, n) + 1e-6);
            }
        }
        assert_eq!(letter(0.0, 0, n), 0.0);
        assert_eq!(letter(1.0, n - 1, n), 1.0);
    }

    #[test]
    fn running_intro_ends_and_can_be_skipped() {
        let mut i = Intro::new(10.0, Mode::Full);
        assert_eq!(i.frame(10.0).unwrap().backdrop, 1.0);
        assert!(i.frame(10.0 + f64::from(duration(Mode::Full))).is_none());
        i.skip(10.5);
        assert!(i.skipped());
        let mid = i.frame(10.5 + f64::from(SKIP_FADE) / 2.0).unwrap();
        assert!(mid.backdrop <= 0.5 + 1e-6 && mid.content <= 0.5 + 1e-6);
        assert!(i.frame(10.5 + f64::from(SKIP_FADE)).is_none());
        i.skip(11.0); // a second skip does not restart the fade
        assert!(i.frame(10.8).is_none());
    }

    #[test]
    fn plan_follows_the_setting_and_the_profile() {
        assert_eq!(plan(false, false), None);
        assert_eq!(plan(true, false), Some(Mode::Full));
        assert_eq!(plan(true, true), Some(Mode::Short));
    }
}
