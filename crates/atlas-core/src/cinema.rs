//! Cinema extras that need no GUI: gobos (shapes a spotlight projects),
//! flickering lights, progressive rendering (jitter + accumulation) and the
//! render queue. The app draws the UI and feeds the renderer.

use crate::camera_fx::noise1;
use serde::{Deserialize, Serialize};

// ------------------------------------------------------------------ gobos

/// A cut-out in front of a spotlight: the light throws this shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Gobo {
    #[default]
    None,
    Window,
    Blinds,
    Leaves,
    Disc,
}

impl Gobo {
    pub const ALL: [Gobo; 5] = [Gobo::None, Gobo::Window, Gobo::Blinds, Gobo::Leaves, Gobo::Disc];

    pub fn name(self) -> &'static str {
        match self {
            Gobo::None => "None",
            Gobo::Window => "Window",
            Gobo::Blinds => "Blinds",
            Gobo::Leaves => "Leaves",
            Gobo::Disc => "Disc",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            Gobo::None => "The spotlight is a plain cone",
            Gobo::Window => "Light through a window with four panes",
            Gobo::Blinds => "Stripes of light, like venetian blinds",
            Gobo::Leaves => "Dappled light through leaves",
            Gobo::Disc => "A soft round spot",
        }
    }

    /// Number the shader switches on (0 = no gobo). Keep in sync with `render.rs`.
    pub fn code(self) -> i32 {
        match self {
            Gobo::None => 0,
            Gobo::Window => 1,
            Gobo::Blinds => 2,
            Gobo::Leaves => 3,
            Gobo::Disc => 4,
        }
    }

    /// Light that gets through at `(u, v)` in the cone's cross-section
    /// (both -1..1, the cone edge is at 1). The GLSL in `render.rs` mirrors this.
    pub fn mask(self, u: f32, v: f32) -> f32 {
        let step = |e: f32, x: f32| if x >= e { 1.0 } else { 0.0 };
        match self {
            Gobo::None => 1.0,
            Gobo::Window => {
                let frame = step(-0.8, -u.abs()) * step(-0.8, -v.abs());
                let bars = step(0.07, u.abs()) * step(0.07, v.abs());
                frame * bars
            }
            Gobo::Blinds => {
                let f = (v * 3.0 + 0.5).rem_euclid(1.0);
                step(0.0, 0.55 - f)
            }
            Gobo::Leaves => {
                let a = (u * 3.1 + 1.7).sin() * (v * 3.1 - 0.9).sin();
                let b = (u * 7.3 + v * 2.1).sin() * 0.35;
                let c = (v * 6.1 - u * 3.7 + 0.5).cos() * 0.25;
                ((a + b + c + 0.15) * 4.0).clamp(0.0, 1.0)
            }
            Gobo::Disc => {
                let r = (u * u + v * v).sqrt();
                (1.0 - (r - 0.6) / 0.25).clamp(0.0, 1.0)
            }
        }
    }
}

// ------------------------------------------------------------------ flicker

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FlickerStyle {
    #[default]
    Candle,
    Fire,
    Neon,
    Strobe,
}

impl FlickerStyle {
    pub const ALL: [FlickerStyle; 4] = [FlickerStyle::Candle, FlickerStyle::Fire, FlickerStyle::Neon, FlickerStyle::Strobe];

    pub fn name(self) -> &'static str {
        match self {
            FlickerStyle::Candle => "Candle",
            FlickerStyle::Fire => "Fire",
            FlickerStyle::Neon => "Broken neon",
            FlickerStyle::Strobe => "Strobe",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            FlickerStyle::Candle => "Soft, slow wobble",
            FlickerStyle::Fire => "Fast, uneven flames",
            FlickerStyle::Neon => "Buzzes and cuts out now and then",
            FlickerStyle::Strobe => "Regular on / off flashes",
        }
    }
}

/// A light whose strength wobbles over time (computed from the frame, never stored in keys).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flicker {
    pub on: bool,
    pub style: FlickerStyle,
    /// 0 = steady .. 1 = deepest dips.
    pub amount: f32,
    /// Wobbles per second (about).
    pub speed: f32,
    pub seed: u32,
}

impl Default for Flicker {
    fn default() -> Self {
        Self { on: false, style: FlickerStyle::Candle, amount: 0.4, speed: 6.0, seed: 7 }
    }
}

impl Flicker {
    /// Strength multiplier at `frame` (1 = unchanged). Never negative.
    pub fn factor(&self, frame: f32, fps: f32) -> f32 {
        if !self.on {
            return 1.0;
        }
        let t = frame / fps.max(1.0) * self.speed.max(0.01);
        let amt = self.amount.clamp(0.0, 1.0);
        let n = |ch: u32, x: f32| noise1(self.seed, ch, x) * 0.5 + 0.5; // 0..1
        let dip = match self.style {
            FlickerStyle::Candle => n(0, t * 0.5) * 0.7 + n(1, t * 1.7) * 0.3,
            FlickerStyle::Fire => n(0, t) * 0.5 + n(1, t * 2.3) * 0.3 + n(2, t * 5.1) * 0.2,
            FlickerStyle::Neon => {
                if n(3, t * 0.8) > 0.72 { 1.0 } else { n(4, t * 9.0) * 0.12 }
            }
            FlickerStyle::Strobe => if (t * 2.0).rem_euclid(2.0) < 1.0 { 0.0 } else { 1.0 },
        };
        (1.0 - amt * dip).max(0.0)
    }
}

/// Everything extra a light can do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LightFx {
    pub gobo: Gobo,
    /// Turns the pattern (degrees).
    #[serde(default)]
    pub gobo_rotation: f32,
    /// 1 = the pattern fills the cone; bigger = more, smaller repeats.
    #[serde(default = "one")]
    pub gobo_scale: f32,
    #[serde(default)]
    pub flicker: Flicker,
}

fn one() -> f32 {
    1.0
}

impl LightFx {
    pub fn is_default(&self) -> bool {
        self.gobo == Gobo::None && !self.flicker.on
    }
}

// ------------------------------------------------------------------ progressive render

/// Several jittered passes averaged into one image.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Progressive {
    /// 1 = a single pass (off).
    pub passes: u32,
    /// Real depth of field from the lens (needs the camera's Depth of Field on).
    pub lens: bool,
    /// Blur from motion during the shutter time.
    pub motion: bool,
    /// Shutter open time in frames (0.5 = Blender's 180° shutter).
    pub shutter: f32,
}

impl Default for Progressive {
    fn default() -> Self {
        Self { passes: 1, lens: true, motion: true, shutter: 0.5 }
    }
}

impl Progressive {
    pub const MAX_PASSES: u32 = 256;

    pub fn is_on(&self) -> bool {
        self.passes > 1
    }

    pub fn passes(&self) -> u32 {
        self.passes.clamp(1, Self::MAX_PASSES)
    }
}

/// Radical inverse: the low-discrepancy sequence the jitter comes from.
pub fn halton(mut i: u32, base: u32) -> f32 {
    let (mut f, mut r) = (1.0, 0.0);
    let b = base as f32;
    while i > 0 {
        f /= b;
        r += f * (i % base) as f32;
        i /= base;
    }
    r
}

/// Offsets of one pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PassJitter {
    /// Sub-pixel shift (pixels, -0.5..0.5): smooths edges.
    pub pixel: [f32; 2],
    /// Point on the lens (unit disc): blurs what is out of focus.
    pub lens: [f32; 2],
    /// Time inside the shutter, in frames (centred on 0).
    pub time: f32,
}

impl Progressive {
    /// Jitter of pass `pass` (0-based). The first pass is always the centred, unjittered one.
    pub fn jitter(&self, pass: u32) -> PassJitter {
        if pass == 0 {
            return PassJitter { pixel: [0.0; 2], lens: [0.0; 2], time: 0.0 };
        }
        let i = pass + 1;
        let pixel = [halton(i, 2) - 0.5, halton(i, 3) - 0.5];
        // Concentric-ish disc sampling from two more bases.
        let (r, a) = (halton(i, 5).sqrt(), halton(i, 7) * std::f32::consts::TAU);
        let lens = if self.lens { [r * a.cos(), r * a.sin()] } else { [0.0; 2] };
        let time = if self.motion { (halton(i, 11) - 0.5) * self.shutter.max(0.0) } else { 0.0 };
        PassJitter { pixel, lens, time }
    }
}

/// Running average of RGBA8 passes (kept in f32, alpha-weighted).
pub struct Accum {
    pub width: u32,
    pub height: u32,
    sum: Vec<f32>,
    pub count: u32,
}

impl Accum {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height, sum: vec![0.0; (width * height * 4) as usize], count: 0 }
    }

    /// Add one pass (`width*height*4` bytes). Wrong sizes are ignored.
    pub fn add(&mut self, rgba: &[u8]) {
        if rgba.len() != self.sum.len() {
            return;
        }
        for (s, p) in self.sum.as_chunks_mut::<4>().0.iter_mut().zip(rgba.as_chunks::<4>().0) {
            let a = p[3] as f32 / 255.0;
            s[0] += p[0] as f32 * a;
            s[1] += p[1] as f32 * a;
            s[2] += p[2] as f32 * a;
            s[3] += a;
        }
        self.count += 1;
    }

    /// The average so far as RGBA8 (empty accumulator = transparent black).
    pub fn average(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.sum.len()];
        if self.count == 0 {
            return out;
        }
        let n = self.count as f32;
        for (o, s) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.sum.as_chunks::<4>().0) {
            if s[3] > 1e-6 {
                for c in 0..3 {
                    o[c] = (s[c] / s[3]).round().clamp(0.0, 255.0) as u8;
                }
            }
            o[3] = (s[3] / n * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        out
    }
}

/// Box-filter a `w*s`×`h*s` RGBA8 image (rows bottom-first, as OpenGL reads
/// it) down to `w`×`h` (rows top-first). The color of each pixel is
/// weighted by its alpha, so the edge of a transparent render does not get
/// a dark or colored halo from the see-through background behind it.
pub fn downsample_rgba(px: &[u8], w: u32, h: u32, s: u32) -> Vec<u8> {
    let rw = (w * s) as usize;
    let mut out = vec![0u8; (w * h * 4) as usize];
    let n = (s * s) as f32;
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0f32; 4];
            for sy in 0..s {
                for sx in 0..s {
                    let gy = ((h - 1 - y) * s + sy) as usize;
                    let i = (gy * rw + (x * s + sx) as usize) * 4;
                    let a = px[i + 3] as f32;
                    for c in 0..3 {
                        acc[c] += px[i + c] as f32 * a;
                    }
                    acc[3] += a;
                }
            }
            let o = ((y * w + x) * 4) as usize;
            if acc[3] > 0.0 {
                for c in 0..3 {
                    out[o + c] = (acc[c] / acc[3]).round().clamp(0.0, 255.0) as u8;
                }
            }
            out[o + 3] = (acc[3] / n).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

// ------------------------------------------------------------------ render queue

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobFormat {
    /// One PNG of the current frame.
    #[default]
    Png,
    /// Numbered PNG images in a folder.
    PngSequence,
    Gif,
    Mp4,
    /// VP9 video with an alpha channel (transparent background).
    Webm,
}

impl JobFormat {
    pub const ALL: [JobFormat; 5] = [JobFormat::Png, JobFormat::PngSequence, JobFormat::Gif, JobFormat::Mp4, JobFormat::Webm];

    pub fn name(self) -> &'static str {
        match self {
            JobFormat::Png => "PNG image",
            JobFormat::PngSequence => "PNG images",
            JobFormat::Gif => "GIF",
            JobFormat::Mp4 => "MP4",
            JobFormat::Webm => "WebM",
        }
    }

    pub fn is_animation(self) -> bool {
        self != JobFormat::Png
    }

    /// Can the file keep a see-through background?
    pub fn keeps_alpha(self) -> bool {
        !matches!(self, JobFormat::Mp4)
    }

    /// File extension (empty for a folder of images).
    pub fn extension(self) -> &'static str {
        match self {
            JobFormat::Png => ".png",
            JobFormat::PngSequence => "",
            JobFormat::Gif => ".gif",
            JobFormat::Mp4 => ".mp4",
            JobFormat::Webm => ".webm",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobStatus {
    #[default]
    Waiting,
    Running,
    Done,
    Cancelled,
    Failed,
}

impl JobStatus {
    pub fn name(self) -> &'static str {
        match self {
            JobStatus::Waiting => "Waiting",
            JobStatus::Running => "Rendering",
            JobStatus::Done => "Done",
            JobStatus::Cancelled => "Cancelled",
            JobStatus::Failed => "Failed",
        }
    }
}

/// One entry of the queue: how to render and where to save.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueueJob {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Smooth edges (1-4).
    pub samples: u32,
    /// Progressive passes (1 = single pass).
    #[serde(default = "one_u32")]
    pub passes: u32,
    pub frame_start: i32,
    pub frame_end: i32,
    pub format: JobFormat,
    #[serde(default)]
    pub status: JobStatus,
    /// Transparent background for this job.
    #[serde(default)]
    pub transparent: bool,
    /// Last message (error or where it was saved).
    #[serde(default)]
    pub note: String,
}

fn one_u32() -> u32 {
    1
}

impl QueueJob {
    /// File or folder name without extension (safe for any file system).
    pub fn stem(&self) -> String {
        let s: String = self.name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ') { c } else { '_' }).collect();
        let s = s.trim().to_string();
        if s.is_empty() { "render".into() } else { s }
    }

    pub fn frames(&self) -> i32 {
        if self.format.is_animation() { (self.frame_end - self.frame_start + 1).max(1) } else { 1 }
    }
}

/// The list of jobs, saved with the project.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RenderQueue {
    pub jobs: Vec<QueueJob>,
    /// Folder for the results (empty = next to the project, or the home folder).
    #[serde(default)]
    pub folder: String,
}

impl RenderQueue {
    pub fn add(&mut self, mut job: QueueJob) {
        job.name = {
            let base = job.name.clone();
            let mut n = 1;
            let mut name = base.clone();
            while self.jobs.iter().any(|j| j.name == name) {
                n += 1;
                name = format!("{base} {n}");
            }
            name
        };
        self.jobs.push(job);
    }

    pub fn next_waiting(&self) -> Option<usize> {
        self.jobs.iter().position(|j| j.status == JobStatus::Waiting)
    }

    pub fn waiting(&self) -> usize {
        self.jobs.iter().filter(|j| j.status == JobStatus::Waiting).count()
    }

    /// After opening a file nothing is really running: put those jobs back in line.
    pub fn reset_stale(&mut self) {
        for j in &mut self.jobs {
            if j.status == JobStatus::Running {
                j.status = JobStatus::Waiting;
            }
        }
    }

    /// Remove finished, cancelled and failed jobs.
    pub fn clear_finished(&mut self) {
        self.jobs.retain(|j| matches!(j.status, JobStatus::Waiting | JobStatus::Running));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gobo_none_is_open_and_others_have_light_and_shadow() {
        assert_eq!(Gobo::None.mask(0.3, -0.4), 1.0);
        for g in Gobo::ALL.into_iter().skip(1) {
            let (mut lit, mut dark) = (0, 0);
            for y in -10..=10 {
                for x in -10..=10 {
                    let m = g.mask(x as f32 / 10.0, y as f32 / 10.0);
                    assert!((0.0..=1.0).contains(&m), "{g:?}");
                    if m > 0.5 { lit += 1 } else { dark += 1 }
                }
            }
            assert!(lit > 20 && dark > 20, "{g:?} lit {lit} dark {dark}");
        }
        // The window has a cross of bars in the middle.
        assert_eq!(Gobo::Window.mask(0.0, 0.5), 0.0);
        assert_eq!(Gobo::Window.mask(0.4, 0.4), 1.0);
    }

    #[test]
    fn flicker_off_is_steady_and_on_varies_within_bounds() {
        let off = Flicker::default();
        assert_eq!(off.factor(10.0, 24.0), 1.0);
        for style in FlickerStyle::ALL {
            let f = Flicker { on: true, style, amount: 0.8, ..Flicker::default() };
            let v: Vec<f32> = (0..240).map(|i| f.factor(i as f32, 24.0)).collect();
            assert!(v.iter().all(|x| (0.0..=1.0).contains(x)), "{style:?}");
            let (lo, hi) = v.iter().fold((9.0f32, -9.0f32), |(a, b), x| (a.min(*x), b.max(*x)));
            assert!(hi - lo > 0.2, "{style:?} barely moves: {lo}..{hi}");
            assert_eq!(f.factor(37.0, 24.0), f.factor(37.0, 24.0));
        }
        let steady = Flicker { on: true, amount: 0.0, ..Flicker::default() };
        assert_eq!(steady.factor(5.0, 24.0), 1.0);
    }

    #[test]
    fn jitter_first_pass_is_centred_and_all_stay_in_range() {
        let p = Progressive { passes: 32, ..Progressive::default() };
        let j0 = p.jitter(0);
        assert_eq!((j0.pixel, j0.lens, j0.time), ([0.0; 2], [0.0; 2], 0.0));
        let mut distinct = std::collections::HashSet::new();
        for i in 1..32 {
            let j = p.jitter(i);
            assert!(j.pixel.iter().all(|x| x.abs() <= 0.5));
            assert!(j.lens[0].hypot(j.lens[1]) <= 1.0001);
            assert!(j.time.abs() <= 0.25 + 1e-6);
            distinct.insert((j.pixel[0].to_bits(), j.pixel[1].to_bits()));
        }
        assert_eq!(distinct.len(), 31);
        let no_lens = Progressive { lens: false, motion: false, ..p };
        let j = no_lens.jitter(5);
        assert_eq!((j.lens, j.time), ([0.0; 2], 0.0));
    }

    #[test]
    fn accumulation_averages_and_respects_alpha() {
        let mut a = Accum::new(2, 1);
        a.add(&[0, 0, 0, 255, 200, 100, 50, 0]);
        a.add(&[100, 100, 100, 255, 0, 0, 0, 0]);
        let out = a.average();
        assert_eq!(&out[..4], &[50, 50, 50, 255]);
        assert_eq!(out[7], 0);
        a.add(&[1, 2, 3]); // wrong size: ignored
        assert_eq!(a.count, 2);
        assert_eq!(Accum::new(1, 1).average(), vec![0; 4]);
    }

    #[test]
    fn queue_names_stay_unique_and_stale_jobs_return_to_waiting() {
        let job = |n: &str| QueueJob { name: n.into(), width: 640, height: 360, samples: 1, passes: 1, frame_start: 1, frame_end: 24, format: JobFormat::Gif, status: JobStatus::Waiting, transparent: false, note: String::new() };
        let mut q = RenderQueue::default();
        q.add(job("Shot"));
        q.add(job("Shot"));
        assert_eq!(q.jobs[1].name, "Shot 2");
        q.jobs[0].status = JobStatus::Running;
        q.reset_stale();
        assert_eq!(q.next_waiting(), Some(0));
        q.jobs[0].status = JobStatus::Done;
        q.clear_finished();
        assert_eq!(q.jobs.len(), 1);
        assert_eq!(job("a/b:c").stem(), "a_b_c");
        assert_eq!(job("  ").stem(), "render");
        assert_eq!(job("x").frames(), 24);
        let json = serde_json::to_string(&q).unwrap();
        assert_eq!(serde_json::from_str::<RenderQueue>(&json).unwrap(), q);
    }

    #[test]
    fn downsample_flips_rows_and_keeps_opaque_colors() {
        // 2x2 output from 4x4 input, bottom row first: bottom half red, top half blue.
        let mut px = vec![0u8; 4 * 4 * 4];
        for y in 0..4 {
            for x in 0..4 {
                let i = (y * 4 + x) * 4;
                let c = if y < 2 { [255, 0, 0, 255] } else { [0, 0, 255, 255] };
                px[i..i + 4].copy_from_slice(&c);
            }
        }
        let out = downsample_rgba(&px, 2, 2, 2);
        assert_eq!(&out[0..4], &[0, 0, 255, 255], "top row is blue");
        assert_eq!(&out[8..12], &[255, 0, 0, 255], "bottom row is red");
    }

    #[test]
    fn downsample_edge_has_no_halo_from_the_transparent_background() {
        // One 2x2 block: two opaque white pixels, two transparent BLACK ones
        // (the cleared background color of a transparent render).
        let px = [255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0];
        let out = downsample_rgba(&px, 1, 1, 2);
        assert_eq!(out[3], 128, "half covered");
        // A plain average would give grey 128: the object is white.
        assert_eq!(&out[0..3], &[255, 255, 255]);
        // Fully transparent stays transparent.
        assert_eq!(downsample_rgba(&[0; 16], 1, 1, 2), vec![0; 4]);
    }

    #[test]
    fn only_mp4_loses_the_transparency() {
        for f in JobFormat::ALL {
            assert_eq!(f.keeps_alpha(), f != JobFormat::Mp4, "{f:?}");
        }
        assert_eq!(JobFormat::Webm.extension(), ".webm");
        assert_eq!(JobFormat::PngSequence.extension(), "");
    }

    #[test]
    fn old_queue_jobs_load_as_opaque() {
        let j: QueueJob = serde_json::from_str(r#"{"name":"A","width":64,"height":64,"samples":1,"frame_start":1,"frame_end":2,"format":"Gif"}"#).unwrap();
        assert!(!j.transparent);
        let t = QueueJob { transparent: true, format: JobFormat::Webm, ..j };
        let back: QueueJob = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert_eq!(back, t);
    }
}
