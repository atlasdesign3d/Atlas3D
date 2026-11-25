//! Performance helpers: quality profiles and automatic viewport resolution.
//!
//! These only affect what the editing view costs. Renders (images, GIF,
//! MP4) never use them: they always come out at full quality.

use serde::{Deserialize, Serialize};

/// Below this frame rate the view is drawn smaller.
pub const LOW_FPS: f32 = 24.0;
/// Above this frame rate the view grows back.
pub const HIGH_FPS: f32 = 45.0;
/// The smallest automatic scale.
pub const MIN_AUTO_SCALE: f32 = 0.55;
/// The view is never drawn below this fraction, whatever the settings.
pub const MIN_VIEW_SCALE: f32 = 0.4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    Toaster,
    Light,
    Balanced,
    Advanced,
}

/// The performance options a profile sets together.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfileSettings {
    /// Fraction of the view's pixels drawn (0.5–1).
    pub view_res: f32,
    /// Particles and effects are shown in the view (renders always show them).
    pub view_effects: bool,
    /// The view gets smaller by itself when it runs slowly.
    pub auto_res: bool,
    /// Redraw only as often as the animation needs.
    pub save_battery: bool,
}

impl Profile {
    pub const ALL: [Profile; 4] = [Profile::Toaster, Profile::Light, Profile::Balanced, Profile::Advanced];

    /// English name (translated with `tr` when shown).
    pub fn name(self) -> &'static str {
        match self {
            Profile::Toaster => "Toaster",
            Profile::Light => "Lightweight",
            Profile::Balanced => "Balanced",
            Profile::Advanced => "Advanced",
        }
    }

    pub fn settings(self) -> ProfileSettings {
        match self {
            Profile::Toaster => ProfileSettings { view_res: 0.55, view_effects: false, auto_res: true, save_battery: true },
            Profile::Light => ProfileSettings { view_res: 0.75, view_effects: true, auto_res: true, save_battery: true },
            Profile::Balanced => ProfileSettings { view_res: 1.0, view_effects: true, auto_res: true, save_battery: true },
            Profile::Advanced => ProfileSettings { view_res: 1.0, view_effects: true, auto_res: false, save_battery: false },
        }
    }

    /// A profile that suits the device the first time the app runs: phones
    /// with little memory start lighter instead of freezing.
    pub fn detect(mobile: bool, total_ram_mb: Option<u64>) -> Profile {
        if !mobile {
            return Profile::Balanced;
        }
        match total_ram_mb {
            Some(m) if m < 3200 => Profile::Toaster,
            Some(m) if m < 5500 => Profile::Light,
            _ => Profile::Balanced,
        }
    }
}

/// Watches the frame rate while the view is in use and picks a scale for
/// the view: smaller when it is slow, back up when there is room.
pub struct AutoRes {
    scale: f32,
    frames: u32,
    elapsed: f32,
}

impl AutoRes {
    /// Seconds of frames measured before each decision.
    pub const WINDOW: f32 = 1.5;
    /// A frame longer than this means the app was resting, not slow.
    pub const MAX_ACTIVE_DT: f32 = 0.25;

    pub fn new() -> Self {
        Self { scale: 1.0, frames: 0, elapsed: 0.0 }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Feeds one frame (`dt` seconds since the previous one) and returns
    /// the automatic scale (1 = full).
    pub fn feed(&mut self, dt: f32) -> f32 {
        if dt > Self::MAX_ACTIVE_DT || dt <= 0.0 {
            // Resting: the next frames start a fresh measurement.
            self.frames = 0;
            self.elapsed = 0.0;
            return self.scale;
        }
        self.frames += 1;
        self.elapsed += dt;
        if self.elapsed >= Self::WINDOW {
            let fps = self.frames as f32 / self.elapsed;
            self.frames = 0;
            self.elapsed = 0.0;
            if fps < LOW_FPS && self.scale > MIN_AUTO_SCALE {
                self.scale = (self.scale - 0.1).max(MIN_AUTO_SCALE);
            } else if fps > HIGH_FPS && self.scale < 1.0 {
                self.scale = (self.scale + 0.05).min(1.0);
            }
        }
        self.scale
    }
}

impl Default for AutoRes {
    fn default() -> Self {
        Self::new()
    }
}

/// The fraction of the view's pixels to draw.
pub fn view_scale(pref: f32, auto: f32) -> f32 {
    (pref * auto).clamp(MIN_VIEW_SCALE, 1.0)
}

/// Seconds until the next animation frame is due, for pacing the redraws
/// of a playing animation (`None` when it is due now).
pub fn next_frame_wait(now: f64, last_step: f64, scene_fps: u32) -> Option<f64> {
    let step = 1.0 / scene_fps.max(1) as f64;
    let wait = last_step + step - now;
    (wait > 0.002).then_some(wait)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(a: &mut AutoRes, fps: f32, seconds: f32) {
        let dt = 1.0 / fps;
        let mut t = 0.0;
        while t < seconds {
            a.feed(dt);
            t += dt;
        }
    }

    #[test]
    fn slow_view_shrinks_and_never_below_the_floor() {
        let mut a = AutoRes::new();
        run(&mut a, 15.0, 3.2);
        assert!(a.scale() < 1.0);
        run(&mut a, 15.0, 60.0);
        assert!((a.scale() - MIN_AUTO_SCALE).abs() < 1e-5);
    }

    #[test]
    fn recovers_slowly_when_there_is_room() {
        let mut a = AutoRes::new();
        run(&mut a, 15.0, 10.0);
        let low = a.scale();
        run(&mut a, 60.0, 3.2);
        assert!(a.scale() > low);
        run(&mut a, 60.0, 60.0);
        assert_eq!(a.scale(), 1.0);
    }

    #[test]
    fn middle_frame_rates_change_nothing() {
        let mut a = AutoRes::new();
        run(&mut a, 15.0, 5.0);
        let s = a.scale();
        run(&mut a, 30.0, 20.0);
        assert_eq!(a.scale(), s);
    }

    #[test]
    fn resting_gaps_are_not_slowness() {
        let mut a = AutoRes::new();
        for _ in 0..100 {
            a.feed(2.0); // one redraw every two seconds: the app is resting
        }
        assert_eq!(a.scale(), 1.0);
    }

    #[test]
    fn scale_is_clamped() {
        assert_eq!(view_scale(0.5, 0.55), MIN_VIEW_SCALE);
        assert_eq!(view_scale(1.0, 1.0), 1.0);
        assert!((view_scale(0.75, 0.8) - 0.6).abs() < 1e-6);
    }

    #[test]
    fn profile_follows_the_device() {
        assert_eq!(Profile::detect(false, Some(1024)), Profile::Balanced);
        assert_eq!(Profile::detect(true, Some(2048)), Profile::Toaster);
        assert_eq!(Profile::detect(true, Some(4096)), Profile::Light);
        assert_eq!(Profile::detect(true, Some(8192)), Profile::Balanced);
        assert_eq!(Profile::detect(true, None), Profile::Balanced);
    }

    #[test]
    fn profiles_get_lighter_down_the_list() {
        let r: Vec<f32> = Profile::ALL.iter().map(|p| p.settings().view_res).collect();
        assert!(r.windows(2).all(|w| w[0] <= w[1]));
        assert!(!Profile::Toaster.settings().view_effects);
    }

    #[test]
    fn playback_waits_for_the_next_frame() {
        assert_eq!(next_frame_wait(10.0, 10.0, 24).map(|w| (w * 1000.0).round()), Some(42.0));
        assert_eq!(next_frame_wait(10.05, 10.0, 24), None);
    }
}
