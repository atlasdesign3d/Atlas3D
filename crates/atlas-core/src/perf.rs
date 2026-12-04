//! Performance helpers: quality profiles and automatic viewport resolution.
//!
//! These only affect what the editing view costs. Renders (images, GIF,
//! MP4) never use them: they always come out at full quality.

use crate::look::{Look, Quality};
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
    /// Samples of the window's own anti-aliasing (0 = off). It is chosen when
    /// the window opens, so a change applies the next time the app starts.
    pub window_msaa: u8,
    /// Highest quality of the view's post-processing, blur and shadow sizes.
    pub fx_quality: Quality,
    /// Fraction of the window the blur effects (bloom…) are computed at.
    pub post_scale: f32,
    /// Shadows, ambient occlusion, light shafts, depth of field, rain, lens
    /// dirt, grain and colour fringes show in the view. Renders always have them.
    pub realistic_fx: bool,
    /// Shadows are never calculated farther than this (scene units).
    pub shadow_distance: f32,
    /// Fraction of the view drawn while the camera moves (back to full when it stops).
    pub moving_scale: f32,
    /// While the camera moves, objects beyond this many triangles are drawn
    /// as boxes, smallest on screen first (0 = no limit).
    pub moving_tris: u32,
    /// Frames per second the view never exceeds (0 = as fast as the screen).
    pub fps_cap: u32,
    /// Faces a Subdivision Surface may reach in the view (renders ignore it).
    pub subdiv_faces: usize,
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
            Profile::Toaster => ProfileSettings {
                view_res: 0.55,
                view_effects: false,
                auto_res: true,
                save_battery: true,
                window_msaa: 0,
                fx_quality: Quality::Low,
                post_scale: 0.5,
                realistic_fx: false,
                shadow_distance: 10.0,
                moving_scale: 0.5,
                moving_tris: 150_000,
                fps_cap: 30,
                subdiv_faces: 25_000,
            },
            Profile::Light => ProfileSettings {
                view_res: 0.75,
                view_effects: true,
                auto_res: true,
                save_battery: true,
                window_msaa: 2,
                fx_quality: Quality::Low,
                post_scale: 0.5,
                realistic_fx: true,
                shadow_distance: 20.0,
                moving_scale: 0.7,
                moving_tris: 400_000,
                fps_cap: 0,
                subdiv_faces: 80_000,
            },
            Profile::Balanced => ProfileSettings {
                view_res: 1.0,
                view_effects: true,
                auto_res: true,
                save_battery: true,
                window_msaa: 4,
                fx_quality: Quality::Medium,
                post_scale: 1.0,
                realistic_fx: true,
                shadow_distance: 60.0,
                moving_scale: 0.85,
                moving_tris: 1_500_000,
                fps_cap: 0,
                subdiv_faces: 250_000,
            },
            Profile::Advanced => ProfileSettings {
                view_res: 1.0,
                view_effects: true,
                auto_res: false,
                save_battery: false,
                window_msaa: 4,
                fx_quality: Quality::High,
                post_scale: 1.0,
                realistic_fx: true,
                shadow_distance: 200.0,
                moving_scale: 1.0,
                moving_tris: 0,
                fps_cap: 0,
                subdiv_faces: 600_000,
            },
        }
    }

    /// The next lighter profile (`None` for the lightest).
    pub fn lighter(self) -> Option<Profile> {
        match self {
            Profile::Toaster => None,
            Profile::Light => Some(Profile::Toaster),
            Profile::Balanced => Some(Profile::Light),
            Profile::Advanced => Some(Profile::Balanced),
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

/// What kind of graphics chip the device has, judged by its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuClass {
    /// Drawn by the processor (no graphics chip, or a driver that falls back).
    Software,
    /// Old or small integrated chips and most phone chips.
    Weak,
    /// Anything else (recent integrated, or a dedicated card).
    Capable,
    /// The name was not given.
    Unknown,
}

impl GpuClass {
    pub fn of(name: &str) -> GpuClass {
        let n = name.to_ascii_lowercase();
        if n.trim().is_empty() {
            return GpuClass::Unknown;
        }
        if ["llvmpipe", "softpipe", "swrast", "software", "swiftshader", "basic render"].iter().any(|k| n.contains(k)) {
            return GpuClass::Software;
        }
        let intel = n.contains("intel");
        let old_intel = intel
            && (n.contains("hd graphics")
                || n.contains("gma")
                || n.contains("uhd graphics 6")
                || n.contains("uhd graphics 60")
                || n.contains("uhd graphics 61")
                || n.contains("celeron"));
        let phone = ["mali-4", "mali-t", "adreno (tm) 3", "adreno (tm) 4", "adreno (tm) 5", "adreno 3", "adreno 4", "adreno 5", "powervr", "videocore", "vivante", "tegra"]
            .iter()
            .any(|k| n.contains(k));
        if old_intel || phone {
            GpuClass::Weak
        } else {
            GpuClass::Capable
        }
    }
}

impl Profile {
    /// Picks the profile for a computer from what can be read from it: memory,
    /// processor cores and the name of the graphics chip.
    pub fn detect_pc(total_ram_mb: Option<u64>, cores: usize, gpu_name: &str) -> Profile {
        let mut p = match GpuClass::of(gpu_name) {
            GpuClass::Software => Profile::Toaster,
            GpuClass::Weak => Profile::Light,
            GpuClass::Capable | GpuClass::Unknown => Profile::Balanced,
        };
        // Little memory is shared with the graphics chip on small computers.
        if let Some(m) = total_ram_mb {
            if m < 4600 || cores <= 2 {
                p = lighter_of(p, Profile::Light);
            }
            if m < 3200 && p == Profile::Light {
                p = Profile::Toaster;
            }
        } else if cores <= 2 {
            p = lighter_of(p, Profile::Light);
        }
        // A weak chip together with little memory or few cores is the real low end.
        if GpuClass::of(gpu_name) == GpuClass::Weak && (cores <= 2 || total_ram_mb.is_some_and(|m| m < 4600)) {
            p = Profile::Toaster;
        }
        p
    }
}

/// The lighter of two profiles.
fn lighter_of(a: Profile, b: Profile) -> Profile {
    let rank = |p: Profile| Profile::ALL.iter().position(|q| *q == p).unwrap_or(0);
    if rank(a) <= rank(b) {
        a
    } else {
        b
    }
}

impl ProfileSettings {
    /// Limits the post-processing of a scene for the view so a modest computer
    /// does not pay for what it cannot show smoothly. Never used for renders.
    pub fn limit_look(&self, look: &mut Look) {
        let cap = rank(self.fx_quality);
        if rank(look.lighting_quality) > cap {
            look.lighting_quality = self.fx_quality;
        }
        look.shadow_distance = look.shadow_distance.min(self.shadow_distance);
        if !self.realistic_fx {
            look.shadows = false;
            look.ao = false;
            look.shafts = false;
            look.rain = false;
            look.lens_dirt = false;
            // Keep cheap single-pass final-blit effects (`grain`, `chroma`,
            // `fog`, `bloom`, `vignette`, `screen`) enabled on mobile so Look
            // recipes like 35mm Grain, VHS Scan, and Fog Rim visibly work.
            // Gate expensive multi-pass realistic effects:
            look.ssr = false;
            look.contact_shadows = false;
            look.ssgi = false;
            look.volumetric = false;
            look.bg_blur.enabled = false;
            look.shadow_softness = 0.0;
            look.lens.motion_blur = false;
            look.lens.bokeh = false;
            look.lens.glare = false;
            look.lens.star = false;
            look.lens.ghosts = false;
            look.lens.haze = false;
            look.lens.cavity = false;
        }
    }

    /// The post-processing quality for the view: the user's choice, never above the profile's.
    pub fn view_quality(&self, wanted: Quality) -> Quality {
        if rank(wanted) > rank(self.fx_quality) {
            self.fx_quality
        } else {
            wanted
        }
    }

    /// The blur resolution for the view: the user's choice, never above the profile's.
    pub fn view_post_scale(&self, wanted: f32) -> f32 {
        wanted.min(self.post_scale)
    }
}

fn rank(q: Quality) -> u8 {
    match q {
        Quality::Low => 0,
        Quality::Medium => 1,
        Quality::High => 2,
    }
}

/// Steps the profile down by itself when the view stays slow, so the
/// automatic mode also reacts to what it cannot know in advance. It never
/// goes up again by itself (the user can pick a heavier profile).
pub struct AutoProfile {
    slow_for: f32,
}

impl AutoProfile {
    /// Seconds of continuous slow frames before one step down.
    pub const PATIENCE: f32 = 4.0;
    /// Under this frame rate the view counts as slow.
    pub const SLOW_FPS: f32 = 14.0;

    pub fn new() -> Self {
        Self { slow_for: 0.0 }
    }

    pub fn reset(&mut self) {
        self.slow_for = 0.0;
    }

    /// Feeds one frame; returns `true` when it is time to use a lighter profile.
    pub fn feed(&mut self, dt: f32, already_smallest_view: bool) -> bool {
        if dt <= 0.0 || dt > AutoRes::MAX_ACTIVE_DT * 4.0 {
            self.slow_for = 0.0;
            return false;
        }
        // Only counts once the automatic resolution has nothing left to give.
        if dt > 1.0 / Self::SLOW_FPS && already_smallest_view {
            self.slow_for += dt;
        } else {
            self.slow_for = (self.slow_for - dt).max(0.0);
        }
        if self.slow_for >= Self::PATIENCE {
            self.slow_for = 0.0;
            return true;
        }
        false
    }
}

impl Default for AutoProfile {
    fn default() -> Self {
        Self::new()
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
    fn computers_are_sorted_by_what_they_can_do() {
        // Celeron N4020 + UHD 600 + 4 GB.
        assert_eq!(Profile::detect_pc(Some(3900), 2, "Mesa Intel(R) UHD Graphics 600 (GLK 2)"), Profile::Toaster);
        // 6th generation i5 with an HD 520 and 8 GB.
        assert_eq!(Profile::detect_pc(Some(7900), 4, "Mesa Intel(R) HD Graphics 520 (SKL GT2)"), Profile::Light);
        assert_eq!(Profile::detect_pc(Some(7900), 8, "NVIDIA GeForce RTX 3060/PCIe/SSE2"), Profile::Balanced);
        assert_eq!(Profile::detect_pc(Some(16000), 8, "llvmpipe (LLVM 17.0.6, 256 bits)"), Profile::Toaster);
        assert_eq!(Profile::detect_pc(None, 8, ""), Profile::Balanced);
        assert_eq!(Profile::detect_pc(Some(3000), 4, "AMD Radeon RX 6600"), Profile::Toaster);
    }

    #[test]
    fn lighter_profiles_cost_less() {
        let s: Vec<_> = Profile::ALL.iter().map(|p| p.settings()).collect();
        assert!(s.windows(2).all(|w| w[0].window_msaa <= w[1].window_msaa));
        assert!(s.windows(2).all(|w| w[0].post_scale <= w[1].post_scale));
        assert!(s.windows(2).all(|w| w[0].shadow_distance <= w[1].shadow_distance));
        assert!(s.windows(2).all(|w| w[0].moving_scale <= w[1].moving_scale));
        assert_eq!(Profile::Advanced.lighter(), Some(Profile::Balanced));
        assert_eq!(Profile::Toaster.lighter(), None);
    }

    #[test]
    fn the_lightest_profile_turns_the_expensive_effects_off() {
        let mut look = Look { shadows: true, ao: true, shafts: true, rain: true, grain: true, chroma: true, bloom: true, fog: true, ssr: true, ssgi: true, volumetric: true, contact_shadows: true, lighting_quality: Quality::High, shadow_distance: 100.0, ..Look::default() };
        look.lens.motion_blur = true;
        look.lens.bokeh = true;
        look.bg_blur.enabled = true;
        look.screen.kind = crate::screen_fx::FilterKind::Sepia;
        Profile::Toaster.settings().limit_look(&mut look);
        assert!(!look.bg_blur.enabled, "background blur is a heavy blur pass");
        assert!(look.screen.is_on(), "a color filter costs nothing and stays");
        assert!(!look.shadows && !look.ao && !look.shafts && !look.rain);
        assert!(!look.ssr && !look.ssgi && !look.volumetric && !look.contact_shadows);
        assert!(!look.lens.motion_blur && !look.lens.bokeh);
        assert!(look.bloom && look.grain && look.chroma && look.fog, "cheap single-pass effects stay");
        assert_eq!(look.lighting_quality, Quality::Low);
        assert_eq!(look.shadow_distance, 10.0);
    }

    #[test]
    fn the_top_profile_changes_nothing_of_the_scene() {
        let original = Look { shadows: true, ao: true, shafts: true, lighting_quality: Quality::High, shadow_distance: 150.0, ..Look::default() };
        let mut look = original.clone();
        Profile::Advanced.settings().limit_look(&mut look);
        assert_eq!(look, original);
    }

    #[test]
    fn the_view_quality_never_beats_the_profile() {
        let s = Profile::Light.settings();
        assert_eq!(s.view_quality(Quality::High), Quality::Low);
        assert_eq!(s.view_quality(Quality::Low), Quality::Low);
        assert_eq!(Profile::Advanced.settings().view_quality(Quality::High), Quality::High);
        assert_eq!(s.view_post_scale(1.0), 0.5);
        assert_eq!(s.view_post_scale(0.25), 0.25);
    }

    #[test]
    fn the_automatic_mode_steps_down_only_after_a_long_slow_spell() {
        let mut a = AutoProfile::new();
        let mut fired = false;
        for _ in 0..30 {
            fired |= a.feed(1.0 / 8.0, true);
        }
        assert!(!fired, "under 4 s of slowness does nothing");
        for _ in 0..40 {
            fired |= a.feed(1.0 / 8.0, true);
        }
        assert!(fired);
        // Fast frames or a view that can still shrink never fire.
        let mut a = AutoProfile::new();
        assert!((0..400).all(|_| !a.feed(1.0 / 60.0, true)));
        assert!((0..400).all(|_| !a.feed(1.0 / 8.0, false)));
        // Resting (long gaps) resets.
        let mut a = AutoProfile::new();
        for _ in 0..20 {
            a.feed(1.0 / 8.0, true);
        }
        a.feed(5.0, true);
        assert!((0..30).all(|_| !a.feed(1.0 / 8.0, true)));
    }

    #[test]
    fn playback_waits_for_the_next_frame() {
        assert_eq!(next_frame_wait(10.0, 10.0, 24).map(|w| (w * 1000.0).round()), Some(42.0));
        assert_eq!(next_frame_wait(10.05, 10.0, 24), None);
    }
}
