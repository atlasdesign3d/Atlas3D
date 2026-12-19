//! Video and audio: timeline sounds, video planes, GIF/MP4 export.
//!
//! Lightweight on purpose: sound playback uses rodio with only the
//! WAV/MP3/Vorbis decoders, GIFs are written by our own dependency-free
//! encoder (`atlas_core::io::gif`), and MP4 muxing shells out to an
//! external `ffmpeg` only when one is found on PATH.

use crate::app::{App, RenderJob, RenderKind};
use crate::render::{RenderMesh, TexturedQuad};
use crate::tr;
use atlas_core::audio::{is_audio_file, AudioClip};
use atlas_core::io::gif::GifWriter;
use atlas_core::mesh::{Mesh, MeshRef};
use atlas_core::scene::{ObjId, Object, ObjKind};
use atlas_core::video::{split_sequence_name, VideoKind, VideoSource};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

// ------------------------------------------------------------------ paths

/// Media paths saved in the scene resolve against the `.atlas` file when
/// relative, so a scene folder stays portable.
pub fn resolve_media(saved: &str, scene_file: Option<&Path>) -> PathBuf {
    let p = PathBuf::from(saved);
    if p.is_absolute() {
        return p;
    }
    match scene_file.and_then(|f| f.parent()) {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join(p),
        _ => p,
    }
}

// ------------------------------------------------------------------ audio

/// Decode the length of a sound file in seconds. Fast path for WAV
/// (header only), full decode otherwise; runs on a background thread.
fn probe_duration(path: &Path) -> Option<f32> {
    use rodio::Source;
    let f = std::fs::File::open(path).ok()?;
    let dec = rodio::Decoder::new(std::io::BufReader::new(f)).ok()?;
    if let Some(d) = dec.total_duration() {
        return Some(d.as_secs_f32());
    }
    let (rate, ch) = (dec.sample_rate().get() as f32, dec.channels().get() as f32);
    let n = dec.count() as f32;
    (n > 0.0).then(|| n / (rate * ch))
}

fn open_source(path: &Path, skip_secs: f32) -> Result<impl rodio::Source + 'static, String> {
    use rodio::Source;
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let dec = rodio::Decoder::new(std::io::BufReader::new(f)).map_err(|e| e.to_string())?;
    Ok(dec.skip_duration(std::time::Duration::from_secs_f32(skip_secs.max(0.0))))
}

/// Timeline sound playback (Unity: `SyncAudio` + `SyncExtraSounds`).
/// Without an audio device (headless/CI) everything resolves but stays
/// silent instead of failing.
pub struct AudioEngine {
    mixer: Option<rodio::mixer::Mixer>,
    _sink: Option<rodio::MixerDeviceSink>,
    /// Live sound per clip index. Sources are rebuilt on every seek, so
    /// a fresh player per seek is simpler and always in sync. Keyed by
    /// index (not file) so the same file can sound twice at once.
    sinks: HashMap<usize, rodio::Player>,
    /// Known clip lengths in seconds (timeline bars); 0.0 = unreadable.
    durations: HashMap<String, f32>,
    probing: HashSet<String>,
    tx: Sender<(String, Option<f32>)>,
    rx: Receiver<(String, Option<f32>)>,
    /// Files that failed to decode (the app toasts each once).
    pub errors: Vec<String>,
}

impl AudioEngine {
    pub fn new() -> Self {
        let mut sink = rodio::DeviceSinkBuilder::open_default_sink().ok();
        if let Some(s) = sink.as_mut() {
            s.log_on_drop(false);
        }
        let mixer = sink.as_ref().map(|s| s.mixer().clone());
        let (tx, rx) = channel();
        Self { mixer, _sink: sink, sinks: HashMap::new(), durations: HashMap::new(), probing: HashSet::new(), tx, rx, errors: Vec::new() }
    }

    pub fn has_device(&self) -> bool {
        self.mixer.is_some()
    }

    pub fn duration(&self, clip: &AudioClip) -> Option<f32> {
        self.durations.get(&clip.file).copied().filter(|d| *d > 0.0)
    }

    /// Forget cached lengths (after loading another scene).
    pub fn clear(&mut self) {
        self.sinks.clear();
        self.durations.clear();
        self.errors.clear();
    }

    fn poll(&mut self) {
        while let Ok((key, dur)) = self.rx.try_recv() {
            self.probing.remove(&key);
            match dur {
                Some(d) if d > 0.0 => {
                    self.durations.insert(key, d);
                }
                _ => {
                    self.durations.insert(key.clone(), 0.0);
                    self.errors.push(key);
                }
            }
        }
    }

    fn want_duration(&mut self, clip: &AudioClip, scene_file: Option<&Path>) {
        if clip.file.is_empty() || self.durations.contains_key(&clip.file) || self.probing.contains(&clip.file) {
            return;
        }
        self.probing.insert(clip.file.clone());
        let (tx, key, path) = (self.tx.clone(), clip.file.clone(), resolve_media(&clip.file, scene_file));
        std::thread::spawn(move || {
            let _ = tx.send((key, probe_duration(&path)));
        });
    }

    /// Keep the sounds in sync with the timeline. Call every frame: while
    /// playing, each clip in range sounds from its offset (re-synced past
    /// 0.15 s of drift, like Unity); paused, scrubbed or rendering means
    /// silence until play resumes.
    pub fn sync(&mut self, sounds: &[AudioClip], scene_file: Option<&Path>, playing: bool, rendering: bool, frame: f32, fps: u32) {
        self.poll();
        for c in sounds {
            self.want_duration(c, scene_file);
        }
        self.sinks.retain(|k, _| *k < sounds.len());
        let active = playing && !rendering;
        for (i, clip) in sounds.iter().enumerate() {
            if clip.file.is_empty() {
                self.sinks.remove(&i);
                continue;
            }
            let t = self.duration(clip).and_then(|d| clip.time_at(frame, fps, d));
            let sink = self.sinks.get(&i);
            match (active, t, sink) {
                (true, Some(t), _) if self.mixer.is_some() => {
                    let drift = sink.map(|s| (s.get_pos().as_secs_f32() - t).abs()).unwrap_or(f32::MAX);
                    let dropped = sink.is_some_and(|s| s.empty());
                    if drift > 0.15 || dropped {
                        let path = resolve_media(&clip.file, scene_file);
                        match open_source(&path, t) {
                            Ok(src) => {
                                let s = rodio::Player::connect_new(&self.mixer.clone().unwrap());
                                s.set_volume(clip.volume.clamp(0.0, 1.0));
                                s.append(src);
                                s.play();
                                self.sinks.insert(i, s);
                            }
                            Err(_) => {
                                self.sinks.remove(&i);
                            }
                        }
                    } else if let Some(s) = self.sinks.get(&i) {
                        s.set_volume(clip.volume.clamp(0.0, 1.0));
                        if s.is_paused() {
                            s.play();
                        }
                    }
                }
                _ => {
                    self.sinks.remove(&i);
                }
            }
        }
    }
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

// ------------------------------------------------------------ video cache

/// One decoded video frame (RGBA, rows from the top).
#[derive(Clone)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Decoded frames of every video plane, loaded on demand and shared by
/// the viewport and the final render.
pub struct VideoCache {
    entries: HashMap<String, Result<Vec<Arc<VideoFrame>>, String>>,
    warned: HashSet<String>,
}

/// Biggest texture side we upload (larger frames are scaled down once).
const MAX_SIDE: u32 = 2048;
/// Most frames decoded per source (a sequence can be thousands long).
const MAX_FRAMES: usize = 512;

fn to_frame(img: image::RgbaImage) -> VideoFrame {
    let (mut w, mut h) = img.dimensions();
    let mut img = img;
    if w > MAX_SIDE || h > MAX_SIDE {
        let k = MAX_SIDE as f32 / w.max(h) as f32;
        w = ((w as f32 * k) as u32).max(1);
        h = ((h as f32 * k) as u32).max(1);
        img = image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle);
    }
    VideoFrame { width: w, height: h, rgba: img.into_raw() }
}

fn decode_image(path: &Path) -> Result<Vec<Arc<VideoFrame>>, String> {
    let img = image::open(path).map_err(|e| e.to_string())?.to_rgba8();
    Ok(vec![Arc::new(to_frame(img))])
}

fn decode_gif(path: &Path) -> Result<Vec<Arc<VideoFrame>>, String> {
    use image::AnimationDecoder;
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let dec = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(f)).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for fr in dec.into_frames().take(MAX_FRAMES) {
        let fr = fr.map_err(|e| e.to_string())?;
        out.push(Arc::new(to_frame(fr.into_buffer())));
    }
    if out.is_empty() { Err("the GIF has no frames".into()) } else { Ok(out) }
}

fn decode_sequence(dir: &Path, prefix: &str, ext: &str) -> Result<Vec<Arc<VideoFrame>>, String> {
    let mut files: Vec<(u32, PathBuf)> = Vec::new();
    let rd = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some((p, n, x)) = split_sequence_name(&name) {
            if (prefix.is_empty() || p == prefix) && (ext.is_empty() || x.eq_ignore_ascii_case(ext)) {
                files.push((n, e.path()));
            }
        }
    }
    if files.is_empty() {
        return Err("the folder has no numbered images".into());
    }
    files.sort();
    files.truncate(MAX_FRAMES);
    let mut out = Vec::new();
    for (_, p) in &files {
        match image::open(p) {
            Ok(img) => out.push(Arc::new(to_frame(img.to_rgba8()))),
            Err(e) => return Err(format!("{}: {e}", p.display())),
        }
    }
    Ok(out)
}

impl VideoCache {
    pub fn new() -> Self {
        Self { entries: HashMap::new(), warned: HashSet::new() }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.warned.clear();
    }

    fn key(src: &VideoSource, scene_file: Option<&Path>) -> String {
        format!("{:?}:{}:{}:{}", src.kind, resolve_media(&src.path, scene_file).display(), src.prefix, src.ext)
    }

    /// Decoded frames, loading them on the first call. Failures are cached
    /// too (see [`VideoCache::error`]) so a missing file warns only once.
    pub fn frames(&mut self, src: &VideoSource, scene_file: Option<&Path>) -> &[Arc<VideoFrame>] {
        let key = Self::key(src, scene_file);
        if !self.entries.contains_key(&key) {
            let path = resolve_media(&src.path, scene_file);
            let r = match src.kind {
                VideoKind::Image => decode_image(&path),
                VideoKind::Gif => decode_gif(&path),
                VideoKind::Sequence => decode_sequence(&path, &src.prefix, &src.ext),
            };
            self.entries.insert(key.clone(), r);
        }
        self.entries.get(&key).and_then(|r| r.as_ref().ok()).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn error(&self, src: &VideoSource, scene_file: Option<&Path>) -> Option<&str> {
        self.entries.get(&Self::key(src, scene_file)).and_then(|r| r.as_ref().err().map(String::as_str))
    }

    /// The cached load failure, once per source (for a single toast).
    pub fn take_warning(&mut self, src: &VideoSource, scene_file: Option<&Path>) -> Option<String> {
        let key = Self::key(src, scene_file);
        if self.warned.contains(&key) {
            return None;
        }
        let e = self.error(src, scene_file).map(str::to_string);
        if e.is_some() {
            self.warned.insert(key);
        }
        e
    }
}

impl Default for VideoCache {
    fn default() -> Self {
        Self::new()
    }
}

// ----------------------------------------------------------------- ffmpeg

/// External `ffmpeg` for MP4 export and video files: next to the program
/// first (where a shipped build would carry it), then anywhere on PATH.
pub fn find_ffmpeg() -> Option<PathBuf> {
    let name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for c in [dir.join(name), dir.join("ffmpeg").join(name)] {
                if c.is_file() {
                    return Some(c);
                }
            }
        }
    }
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(name)).find(|c| c.is_file()))
}

pub struct FfmpegAudio {
    pub path: PathBuf,
    pub delay_ms: i64,
    pub volume: f32,
}

/// One MP4 mux: rendered frames + the timeline sounds.
pub struct MuxJob<'a> {
    pub frames_pattern: &'a Path,
    pub audios: &'a [FfmpegAudio],
    pub fps: u32,
    pub w: u32,
    pub h: u32,
    pub out: &'a Path,
    pub range_start: i32,
    pub frame_count: i32,
}

/// WebM output keeps transparency (MP4 cannot).
pub fn is_webm(out: &Path) -> bool {
    out.extension().is_some_and(|e| e.eq_ignore_ascii_case("webm"))
}

/// Command line that joins rendered PNGs and the timeline sounds into an
/// MP4 (port of Unity's `FfmpegArgs`): every sound delayed to its frame,
/// mixed, and cut to the rendered stretch.
pub fn ffmpeg_args(job: &MuxJob, codec: &str) -> Vec<String> {
    let fps = job.fps.max(1);
    let webm = is_webm(job.out);
    let mut a = vec!["-y".into(), "-hide_banner".into(), "-loglevel".into(), "error".into()];
    a.extend(["-framerate".into(), fps.to_string(), "-i".into(), job.frames_pattern.display().to_string()]);
    for au in job.audios {
        a.extend(["-i".into(), au.path.display().to_string()]);
    }
    if !job.audios.is_empty() {
        let mut f = String::new();
        for (i, au) in job.audios.iter().enumerate() {
            use std::fmt::Write;
            let _ = write!(f, "[{}:a]adelay={}:all=1,volume={:.3}[a{i}];", i + 1, au.delay_ms.max(0), au.volume.clamp(0.0, 1.0));
        }
        for i in 0..job.audios.len() {
            use std::fmt::Write;
            let _ = write!(f, "[a{i}]");
        }
        use std::fmt::Write;
        let _ = write!(
            f,
            "amix=inputs={}:normalize=0,atrim=start={:.3}:duration={:.3},asetpts=PTS-STARTPTS[aout]",
            job.audios.len(),
            job.range_start.max(0) as f32 / fps as f32,
            job.frame_count.max(1) as f32 / fps as f32
        );
        let audio_codec = if webm { "libopus" } else { "aac" };
        a.extend(["-filter_complex".into(), f, "-map".into(), "0:v".into(), "-map".into(), "[aout]".into(), "-c:a".into(), audio_codec.into(), "-b:a".into(), "192k".into()]);
    }
    if webm {
        // VP9 with an alpha channel: the see-through background survives.
        a.extend(["-vf".into(), "scale=trunc(iw/2)*2:trunc(ih/2)*2".into()]);
        a.extend(["-c:v".into(), "libvpx-vp9".into(), "-pix_fmt".into(), "yuva420p".into(), "-b:v".into(), "0".into(), "-crf".into(), "28".into(), "-auto-alt-ref".into(), "0".into()]);
        a.push(job.out.display().to_string());
        return a;
    }
    let bitrate = ((job.w as u64 * job.h as u64 * fps as u64) as f64 * 0.2).round() as u64;
    let bitrate = bitrate.clamp(3_000_000, 40_000_000);
    a.extend(["-c:v".into(), codec.into(), "-b:v".into(), bitrate.to_string(), "-pix_fmt".into(), "yuv420p".into()]);
    if codec == "mpeg4" {
        a.extend(["-q:v".into(), "2".into()]);
    }
    a.extend(["-movflags".into(), "+faststart".into(), job.out.display().to_string()]);
    a
}

/// Run the mux, trying encoders until one works (like Unity). Blocking:
/// call it on a background thread.
pub fn ffmpeg_mux(ffmpeg: &Path, job: &MuxJob) -> Result<(), String> {
    let mut err = String::from("ffmpeg failed");
    let codecs: &[&str] = if is_webm(job.out) { &["libvpx-vp9"] } else { &["libx264", "mpeg4"] };
    for codec in codecs.iter().copied() {
        let args = ffmpeg_args(job, codec);
        let log = std::process::Command::new(ffmpeg)
            .args(&args)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stderr).into_owned())
            .unwrap_or_else(|e| e.to_string());
        if job.out.is_file() && job.out.metadata().is_ok_and(|m| m.len() > 0) {
            return Ok(());
        }
        err = log.trim().rsplit('\n').next().unwrap_or("ffmpeg failed").trim().to_string();
        let _ = std::fs::remove_file(job.out);
    }
    Err(err)
}

/// Pull the frames of a video file into `dir` as `f_00001.png`, … (for
/// video planes from MP4/WebM). Returns the frame count.
pub fn ffmpeg_extract_frames(ffmpeg: &Path, video: &Path, dir: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let pattern = dir.join("f_%05d.png");
    let st = std::process::Command::new(ffmpeg)
        .args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(video)
        .arg(&pattern)
        .status()
        .map_err(|e| e.to_string())?;
    if !st.success() {
        return Err("ffmpeg could not read that video".into());
    }
    let n = std::fs::read_dir(dir).map(|rd| rd.filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with("f_")).count()).unwrap_or(0);
    if n == 0 { Err("the video has no frames".into()) } else { Ok(n) }
}

// ------------------------------------------------------------- test data

/// 16-bit mono WAV with a sine tone: self-check scenes and unit tests.
pub fn write_test_wav(path: &Path, secs: f32, freq: f32) -> std::io::Result<()> {
    let rate = 22050u32;
    let n = (secs * rate as f32) as usize;
    let mut data = Vec::with_capacity(44 + n * 2);
    let w32 = |v: u32| v.to_le_bytes();
    let w16 = |v: u16| v.to_le_bytes();
    data.extend_from_slice(b"RIFF");
    data.extend_from_slice(&w32(36 + n as u32 * 2));
    data.extend_from_slice(b"WAVEfmt ");
    data.extend_from_slice(&w32(16));
    data.extend_from_slice(&w16(1));
    data.extend_from_slice(&w16(1));
    data.extend_from_slice(&w32(rate));
    data.extend_from_slice(&w32(rate * 2));
    data.extend_from_slice(&w16(2));
    data.extend_from_slice(&w16(16));
    data.extend_from_slice(b"data");
    data.extend_from_slice(&w32(n as u32 * 2));
    for i in 0..n {
        let s = (i as f32 / rate as f32 * freq * std::f32::consts::TAU).sin();
        data.extend_from_slice(&((s * 20000.0) as i16).to_le_bytes());
    }
    std::fs::write(path, data)
}

// ------------------------------------------------------- app commands

/// Only the header is read: instant, safe on the UI thread.
fn probe_duration_fast(path: &Path) -> Option<f32> {
    use rodio::Source;
    let f = std::fs::File::open(path).ok()?;
    rodio::Decoder::new(std::io::BufReader::new(f)).ok()?.total_duration().map(|d| d.as_secs_f32())
}

/// Store `p` relative to the scene when it sits next to it.
pub(crate) fn store_path(p: &Path, scene_file: Option<&Path>) -> String {
    if let Some(dir) = scene_file.and_then(|f| f.parent()) {
        if let Ok(rel) = p.strip_prefix(dir) {
            return rel.display().to_string();
        }
    }
    p.display().to_string()
}

#[cfg(not(target_os = "android"))]
fn render_stem(app: &App) -> String {
    app.file.as_ref().and_then(|f| f.file_stem()).and_then(|s| s.to_str()).unwrap_or("scene").to_string()
}

impl App {
    // ---- sounds ----

    #[cfg(not(target_os = "android"))]
    pub fn add_sound_dialog(&mut self) {
        let Some(p) = rfd::FileDialog::new().add_filter(tr("Audio"), &atlas_core::audio::AUDIO_EXTS).pick_file() else { return };
        self.add_sound_from_path(p);
    }

    #[cfg(target_os = "android")]
    pub fn add_sound_dialog(&mut self) {
        crate::file_dialog::request_media(self, crate::file_dialog::MediaFile::Sound);
    }

    pub(crate) fn add_sound_from_path(&mut self, p: PathBuf) {
        if !is_audio_file(&p) {
            self.toast(tr("Use an MP3, OGG or WAV audio"));
            return;
        }
        let start = self.frame.round() as i32;
        let clip = AudioClip::new(store_path(&p, self.file.as_deref()), start);
        self.push_sound(clip, probe_duration_fast(&p), "Add Sound");
        self.toast(format!("{} {start}", tr("Sound added at frame")));
    }

    /// Put a clip on the timeline (undoable as `label`). Like Unity, make
    /// room for it when its length in seconds is known.
    pub(crate) fn push_sound(&mut self, clip: AudioClip, duration: Option<f32>, label: &str) {
        if let Some(d) = duration {
            let end = clip.end_frame(self.scene.fps, d);
            if end > self.scene.frame_end {
                self.scene.frame_end = end;
                self.toast(format!("{} ({:.1} s)", tr("The animation was lengthened to fit the sound"), end as f32 / self.scene.fps.max(1) as f32));
            }
        }
        self.scene.sounds.push(clip);
        self.label(label);
    }

    pub fn remove_sound(&mut self, i: usize) {
        if i < self.scene.sounds.len() {
            self.scene.sounds.remove(i);
            self.label("Remove Sound");
            self.toast(tr("Sound removed (Undo brings it back)"));
        }
    }

    // ---- video planes ----

    #[cfg(not(target_os = "android"))]
    pub fn add_video_plane_dialog(&mut self) {
        let Some(p) = rfd::FileDialog::new().add_filter(tr("Videos and images"), &["png", "jpg", "jpeg", "gif", "mp4", "mov", "webm", "mkv", "avi"]).pick_file() else {
            return;
        };
        self.add_video_from_path(p);
    }

    #[cfg(target_os = "android")]
    pub fn add_video_plane_dialog(&mut self) {
        crate::file_dialog::request_media(self, crate::file_dialog::MediaFile::Video);
    }

    pub(crate) fn add_video_from_path(&mut self, p: PathBuf) {
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        match ext.as_str() {
            "mp4" | "mov" | "webm" | "mkv" | "avi" => self.add_video_file(&p),
            "gif" => {
                let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("Video").to_string();
                let src = VideoSource { path: store_path(&p, self.file.as_deref()), kind: VideoKind::Gif, fps: self.scene.fps, ..Default::default() };
                self.add_video_plane(name, src);
            }
            "png" | "jpg" | "jpeg" => self.add_image_or_sequence(&p),
            _ => self.toast(tr("Use a PNG, JPEG or GIF image, or a video")),
        }
    }

    fn add_image_or_sequence(&mut self, p: &Path) {
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
        // A numbered still with numbered siblings is an image sequence.
        if let (Some(dir), Some((prefix, _, ext))) = (p.parent(), split_sequence_name(&name)) {
            let siblings = std::fs::read_dir(dir)
                .map(|rd| {
                    rd.flatten()
                        .filter(|e| {
                            split_sequence_name(&e.file_name().to_string_lossy()).is_some_and(|(q, _, x)| q == prefix && x.eq_ignore_ascii_case(&ext))
                        })
                        .count()
                })
                .unwrap_or(0);
            if siblings >= 2 {
                let src = VideoSource { path: store_path(dir, self.file.as_deref()), kind: VideoKind::Sequence, fps: self.scene.fps, prefix, ext, ..Default::default() };
                self.add_video_plane(format!("{}…", name), src);
                return;
            }
        }
        let src = VideoSource { path: store_path(p, self.file.as_deref()), kind: VideoKind::Image, ..Default::default() };
        self.add_video_plane(name, src);
    }

    fn add_video_file(&mut self, p: &Path) {
        let Some(ffmpeg) = find_ffmpeg() else {
            self.toast(tr("Install ffmpeg to use videos (ffmpeg.org)"));
            return;
        };
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
        let dir = match &self.file {
            Some(f) => f.parent().unwrap_or(Path::new(".")).join(format!("{stem}_frames")),
            None => std::env::temp_dir().join(format!("atlas3d-frames-{stem}")),
        };
        let cached = std::fs::read_dir(&dir).map(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().starts_with("f_"))).unwrap_or(false);
        if !cached {
            self.toast(tr("Reading the video…"));
            if let Err(e) = ffmpeg_extract_frames(&ffmpeg, p, &dir) {
                self.toast(format!("{}: {e}", tr("Could not read that video")));
                return;
            }
        }
        let src = VideoSource { path: store_path(&dir, self.file.as_deref()), kind: VideoKind::Sequence, fps: self.scene.fps, prefix: "f_".into(), ext: ".png".into(), ..Default::default() };
        self.add_video_plane(stem.to_string(), src);
    }

    fn add_video_plane(&mut self, name: String, src: VideoSource) {
        let mut o = Object::new(0, name, ObjKind::Mesh(MeshRef::new(atlas_core::primitives::plane(2.0))));
        o.video = Some(src);
        self.add_object(o, "Add");
        self.toast(tr("Video plane added"));
    }

    /// Textured quad for a video plane at the current frame (viewport +
    /// final renders share it).
    pub fn video_quad(&mut self, id: ObjId, rm: Arc<RenderMesh>, mesh: &Mesh) -> Option<TexturedQuad> {
        let src = self.scene.get(id)?.video.clone()?;
        if self.video_cache.frames(&src, self.file.as_deref()).is_empty() {
            if self.video_cache.take_warning(&src, self.file.as_deref()).is_some() {
                self.toast(format!("{}: {}", tr("Could not read that video"), src.short_name()));
            }
            return None;
        }
        let frames = self.video_cache.frames(&src, self.file.as_deref());
        let idx = src.frame_index(self.frame, self.scene.fps, frames.len())?;
        let pixels = frames[idx].clone();
        let (lo, hi) = mesh.bounds()?;
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        src.path.hash(&mut h);
        src.prefix.hash(&mut h);
        src.ext.hash(&mut h);
        idx.hash(&mut h);
        Some(TexturedQuad { mesh: rm, model: self.scene.world_matrix(id), bounds: [lo.x, lo.y, hi.x, hi.y], tex_id: h.finish(), opacity: self.scene.get(id)?.opacity, pixels })
    }

    // ---- animation export ----

    fn begin_anim_render(&mut self) -> Option<(i32, f32)> {
        if self.render_job.is_some() {
            return None;
        }
        if self.scene.active_camera.is_none() {
            self.toast(tr("No camera in the scene: rendering from the current view"));
        }
        self.commit();
        let restore = self.frame;
        self.set_frame(self.scene.frame_start as f32);
        Some((self.frame as i32, restore))
    }

    #[cfg(not(target_os = "android"))]
    pub fn start_render_gif(&mut self) {
        let stem = render_stem(self);
        let Some(path) = rfd::FileDialog::new().add_filter("GIF", &["gif"]).set_file_name(format!("{stem}.gif")).save_file() else { return };
        self.render_gif_to(path);
    }

    /// On the phone the animation goes straight to the Gallery (as in the
    /// earlier ATLAS), not to a folder picked by hand.
    #[cfg(target_os = "android")]
    pub fn start_render_gif(&mut self) {
        let path = crate::platform::renders_dir().join(format!("{}.gif", render_stem(self)));
        self.render_gif_to(path);
    }

    pub(crate) fn render_gif_to(&mut self, mut path: PathBuf) {
        if path.extension().is_none() {
            path.set_extension("gif");
        }
        let (w, h) = self.scene.render_size();
        let fps = self.scene.fps;
        let file = match std::fs::File::create(&path) {
            Ok(f) => f,
            Err(e) => {
                self.toast(format!("{}: {e}", tr("Could not save")));
                return;
            }
        };
        let gif = match GifWriter::new(std::io::BufWriter::new(file), w, h, fps) {
            Ok(g) => g.with_alpha(self.scene.render.transparent),
            Err(e) => {
                self.toast(format!("{}: {e}", tr("Could not save")));
                return;
            }
        };
        let Some((frame, restore)) = self.begin_anim_render() else { return };
        self.render_job = Some(RenderJob { anim: true, frame, dir: None, waiting: false, restore_frame: restore, kind: RenderKind::Gif, out: Some(path), gif: Some(gif), encoding: None, turntable: None });
    }

    #[cfg(not(target_os = "android"))]
    pub fn start_render_mp4(&mut self) {
        if find_ffmpeg().is_none() {
            self.toast(tr("Install ffmpeg to export MP4 (ffmpeg.org)"));
            return;
        }
        let stem = render_stem(self);
        let Some(path) = rfd::FileDialog::new().add_filter("MP4", &["mp4"]).set_file_name(format!("{stem}.mp4")).save_file() else { return };
        self.render_mp4_to(path);
    }

    #[cfg(target_os = "android")]
    pub fn start_render_mp4(&mut self) {
        if find_ffmpeg().is_none() {
            self.toast(tr("Install ffmpeg to export MP4 (ffmpeg.org)"));
            return;
        }
        let path = crate::platform::renders_dir().join(format!("{}.mp4", render_stem(self)));
        self.render_mp4_to(path);
    }

    /// Animation with a see-through background: WebM (VP9 with alpha).
    #[cfg(not(target_os = "android"))]
    pub fn start_render_webm(&mut self) {
        if find_ffmpeg().is_none() {
            self.toast(tr("Install ffmpeg to export WebM (ffmpeg.org)"));
            return;
        }
        let stem = render_stem(self);
        let Some(path) = rfd::FileDialog::new().add_filter("WebM", &["webm"]).set_file_name(format!("{stem}.webm")).save_file() else { return };
        if !self.scene.render.transparent {
            self.toast(tr("Tip: turn on “Transparent background” in Render properties to make the video see-through."));
        }
        self.render_mp4_to(path);
    }

    /// Android has no save dialog here: WebM goes through the Render Queue.
    #[cfg(target_os = "android")]
    pub fn start_render_webm(&mut self) {
        self.toast(tr("Use the Render Queue to export WebM"));
        self.rq.open = true;
    }

    pub(crate) fn render_mp4_to(&mut self, mut path: PathBuf) {
        if path.extension().is_none() {
            path.set_extension("mp4");
        }
        if self.scene.render.transparent && !is_webm(&path) {
            self.toast(tr("MP4 cannot be transparent: the background becomes black. Use WebM or PNG images to keep it."));
        }
        let tmp = std::env::temp_dir().join(format!("atlas3d-mp4-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)));
        if let Err(e) = std::fs::create_dir_all(&tmp) {
            self.toast(format!("{}: {e}", tr("Could not save")));
            return;
        }
        let Some((frame, restore)) = self.begin_anim_render() else { return };
        self.render_job = Some(RenderJob { anim: true, frame, dir: Some(tmp), waiting: false, restore_frame: restore, kind: RenderKind::Mp4, out: Some(path), gif: None, encoding: None, turntable: None });
    }

    /// Last animation frame rendered: close the GIF, mux the MP4, or toast
    /// Tells where a finished render went. On Android it is also copied to
    /// the Gallery (folder «ATLAS 3D»), where people look for it.
    pub(crate) fn announce_saved(&mut self, path: &Path, what: &str) {
        #[cfg(target_os = "android")]
        {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            let (mime, folder) = match ext.as_str() {
                "mp4" => ("video/mp4", "Movies/ATLAS 3D"),
                "webm" => ("video/webm", "Movies/ATLAS 3D"),
                "gif" => ("image/gif", "Pictures/ATLAS 3D"),
                "jpg" | "jpeg" => ("image/jpeg", "Pictures/ATLAS 3D"),
                _ => ("image/png", "Pictures/ATLAS 3D"),
            };
            match crate::android::add_to_gallery(path, mime, folder) {
                Ok(true) => {
                    self.toast(tr("Saved to the Gallery (ATLAS 3D folder)"));
                    return;
                }
                Ok(false) => {}
                Err(e) => log::warn!("gallery: {e}"),
            }
        }
        self.toast(format!("{} {}", tr(what), path.display()));
    }

    /// the folder (called from `poll_render`).
    pub fn finish_anim_render(&mut self) {
        let kind = self.render_job.as_ref().map(|j| j.kind).unwrap_or_default();
        match kind {
            RenderKind::PngSeq => {
                let job = self.render_job.take().unwrap();
                let dir = job.dir.clone().unwrap();
                self.set_frame(job.restore_frame);
                self.toast(format!("{} {}", tr("Animation saved to"), dir.display()));
            }
            RenderKind::Gif => {
                let job = self.render_job.take().unwrap();
                let out = job.out.clone().unwrap();
                let saved = job.gif.map(|g| g.finish().map(|_| ())).unwrap_or(Ok(()));
                self.set_frame(job.restore_frame);
                match saved {
                    Ok(()) => self.announce_saved(&out, "Animation saved to"),
                    Err(e) => self.toast(format!("{}: {e}", tr("Could not save"))),
                }
            }
            RenderKind::Mp4 => {
                let fps = self.scene.fps;
                let (w, h) = { let (w, h) = self.scene.render_size(); (w & !1, h & !1) };
                let (r_a, count) = (self.scene.frame_start, self.scene.frame_end - self.scene.frame_start + 1);
                let audios: Vec<FfmpegAudio> = self
                    .scene
                    .sounds
                    .iter()
                    .map(|c| FfmpegAudio { path: resolve_media(&c.file, self.file.as_deref()), delay_ms: c.delay_ms(fps), volume: c.volume })
                    .filter(|a| a.path.is_file())
                    .collect();
                let job = self.render_job.as_mut().unwrap();
                let (tmp, out) = (job.dir.clone().unwrap(), job.out.clone().unwrap());
                let (tx, rx) = channel();
                std::thread::spawn(move || {
                    let pattern = tmp.join("f_%05d.png");
                    let job = MuxJob { frames_pattern: &pattern, audios: &audios, fps, w, h, out: &out, range_start: r_a, frame_count: count };
                    let r = match find_ffmpeg() {
                        Some(ff) => ffmpeg_mux(&ff, &job),
                        None => Err(tr("Install ffmpeg to export MP4 (ffmpeg.org)").to_string()),
                    };
                    let _ = std::fs::remove_dir_all(&tmp);
                    let _ = tx.send(r.map(|()| out));
                });
                let job = self.render_job.as_mut().unwrap();
                job.encoding = Some(rx);
                job.waiting = true; // no more frames; the viewport stays idle
                self.toast(tr("Joining the video and the sound…"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("atlas3d-media-test-{}-{name}", std::process::id()));
        let _ = std::fs::create_dir_all(&p);
        p
    }

    #[test]
    fn media_paths_resolve() {
        assert_eq!(resolve_media("/abs/a.wav", None), PathBuf::from("/abs/a.wav"));
        let scene = PathBuf::from("/proj/scene.atlas");
        assert_eq!(resolve_media("audio/a.wav", Some(&scene)), PathBuf::from("/proj/audio/a.wav"));
        assert_eq!(resolve_media("a.wav", None), PathBuf::from("a.wav"));
    }

    #[test]
    fn wav_probe_matches_written_length() {
        let dir = tmp("wav");
        let p = dir.join("tone.wav");
        write_test_wav(&p, 1.5, 440.0).unwrap();
        let d = probe_duration(&p).unwrap();
        assert!((d - 1.5).abs() < 0.01, "{d}");
        assert!(probe_duration(&dir.join("missing.wav")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn engine_without_clips_is_quiet() {
        // Must not panic or play without a device or clips (CI is headless).
        let mut e = AudioEngine::new();
        e.sync(&[], None, true, false, 1.0, 24);
        assert!(e.sinks.is_empty());
    }

    #[test]
    fn engine_resolves_durations_headless() {
        let dir = tmp("eng");
        let p = dir.join("tone.wav");
        write_test_wav(&p, 1.0, 440.0).unwrap();
        let mut e = AudioEngine::new();
        let clips = vec![AudioClip::new(p.display().to_string(), 1)];
        for _ in 0..200 {
            e.sync(&clips, None, false, false, 1.0, 24);
            if e.duration(&clips[0]).is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let d = e.duration(&clips[0]).unwrap();
        assert!((d - 1.0).abs() < 0.05, "{d}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sequence_cache_loads_in_order() {
        let dir = tmp("seq");
        for (i, px) in [(1u8, [255u8, 0, 0, 255]), (2, [0, 255, 0, 255]), (10, [0, 0, 255, 255])] {
            let img = image::RgbaImage::from_pixel(4, 4, image::Rgba(px));
            img.save(dir.join(format!("shot_{i:04}.png"))).unwrap();
        }
        image::RgbaImage::from_pixel(4, 4, image::Rgba([9, 9, 9, 255])).save(dir.join("notes.png")).unwrap();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([9, 9, 9, 255])).save(dir.join("other_0001.png")).unwrap();
        let mut c = VideoCache::new();
        let src = VideoSource { path: dir.display().to_string(), kind: VideoKind::Sequence, prefix: "shot_".into(), ext: ".png".into(), ..Default::default() };
        let fr = c.frames(&src, None);
        assert_eq!(fr.len(), 3);
        assert_eq!(&fr[0].rgba[0..4], &[255, 0, 0, 255]);
        assert_eq!(&fr[2].rgba[0..4], &[0, 0, 255, 255]);
        // Failure is cached and reported, not re-decoded.
        let bad = VideoSource { path: dir.join("nope").display().to_string(), kind: VideoKind::Sequence, ..Default::default() };
        assert!(c.frames(&bad, None).is_empty());
        assert!(c.error(&bad, None).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mux_args_mix_sounds_like_unity() {
        let aud = vec![
            FfmpegAudio { path: PathBuf::from("/m/a.mp3"), delay_ms: 1042, volume: 0.5 },
            FfmpegAudio { path: PathBuf::from("/m/b.wav"), delay_ms: 0, volume: 1.0 },
        ];
        let job = MuxJob { frames_pattern: Path::new("/t/f_%05d.png"), audios: &aud, fps: 24, w: 1920, h: 1080, out: Path::new("/o/v.mp4"), range_start: 1, frame_count: 48 };
        let s = ffmpeg_args(&job, "libx264").join(" ");
        assert!(s.contains("-framerate 24 -i /t/f_%05d.png"), "{s}");
        assert!(s.contains("-i /m/a.mp3 -i /m/b.wav"), "{s}");
        assert!(s.contains("[1:a]adelay=1042:all=1,volume=0.500[a0];[2:a]adelay=0:all=1,volume=1.000[a1];"), "{s}");
        assert!(s.contains("[a0][a1]amix=inputs=2:normalize=0,atrim=start=0.042:duration=2.000"), "{s}");
        assert!(s.contains("-map 0:v -map [aout] -c:a aac"), "{s}");
        assert!(s.contains("-c:v libx264 -b:v 9953280 -pix_fmt yuv420p -movflags +faststart /o/v.mp4"), "{s}");
        // Silent animation: no audio inputs at all.
        let job = MuxJob { frames_pattern: Path::new("/t/f_%05d.png"), audios: &[], fps: 30, w: 640, h: 480, out: Path::new("/o/v.mp4"), range_start: 0, frame_count: 30 };
        let s = ffmpeg_args(&job, "mpeg4").join(" ");
        assert!(!s.contains("amix"), "{s}");
        assert!(s.contains("-q:v 2"), "{s}");
    }

    #[test]
    fn webm_keeps_alpha_and_mp4_does_not() {
        let job = |out: &'static str| MuxJob { frames_pattern: Path::new("/t/f_%05d.png"), audios: &[], fps: 24, w: 64, h: 48, out: Path::new(out), range_start: 1, frame_count: 5 };
        let w = ffmpeg_args(&job("/o/v.webm"), "libvpx-vp9").join(" ");
        assert!(w.contains("-c:v libvpx-vp9 -pix_fmt yuva420p"), "{w}");
        assert!(w.ends_with("/o/v.webm") && !w.contains("faststart"), "{w}");
        let m = ffmpeg_args(&job("/o/v.mp4"), "libx264").join(" ");
        assert!(m.contains("-pix_fmt yuv420p ") && !m.contains("yuva"), "{m}");
        assert!(is_webm(Path::new("A.WEBM")) && !is_webm(Path::new("a.mp4")));
    }

    /// Real ffmpeg run (skipped without ffmpeg or its VP9 encoder): the
    /// muxed WebM must carry the alpha flag.
    #[test]
    fn webm_export_with_real_ffmpeg_has_alpha() {
        let Some(ff) = find_ffmpeg() else {
            eprintln!("SKIPPED: no ffmpeg");
            return;
        };
        let dir = tmp("webm");
        for i in 1..=3 {
            let mut px = vec![0u8; 32 * 32 * 4];
            for y in 8..24 {
                for x in 8..24 {
                    px[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4].copy_from_slice(&[220, 40, 40, 255]);
                }
            }
            image::save_buffer(dir.join(format!("f_{i:05}.png")), &px, 32, 32, image::ExtendedColorType::Rgba8).unwrap();
        }
        let out = dir.join("v.webm");
        let pattern = dir.join("f_%05d.png");
        let job = MuxJob { frames_pattern: &pattern, audios: &[], fps: 24, w: 32, h: 32, out: &out, range_start: 1, frame_count: 3 };
        if let Err(e) = ffmpeg_mux(&ff, &job) {
            eprintln!("SKIPPED: this ffmpeg cannot encode VP9 ({e})");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let info = std::process::Command::new(&ff).args(["-hide_banner", "-i"]).arg(&out).output().unwrap();
        let text = String::from_utf8_lossy(&info.stderr);
        assert!(text.contains("alpha_mode") && text.contains("Video: vp9"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ffmpeg_lookup_does_not_panic() {
        let _ = find_ffmpeg();
    }

    #[test]
    fn our_gif_decodes_in_image_crate() {
        use image::AnimationDecoder;
        // Gradient + dithered solid: exercises table growth past 9 bits.
        let mut px = vec![0u8; 64 * 64 * 4];
        for y in 0..64 {
            for x in 0..64 {
                let i = (y * 64 + x) * 4;
                px[i] = (x * 4) as u8;
                px[i + 1] = (y * 4) as u8;
                px[i + 2] = 200;
                px[i + 3] = 255;
            }
        }
        let mut w = atlas_core::io::gif::GifWriter::new(Vec::new(), 64, 64, 10).unwrap();
        w.add_frame(&px).unwrap();
        w.add_frame(&vec![128u8; 64 * 64 * 4]).unwrap();
        let gif = w.finish().unwrap();
        let dec = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(&gif)).unwrap();
        let frames: Vec<image::RgbaImage> = dec.into_frames().map(|f| f.map(|f| f.into_buffer())).collect::<Result<_, _>>().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].dimensions(), (64, 64));
        // Top-left pixel (0,0,200) quantizes to palette (0,0,153).
        assert_eq!(frames[0].get_pixel(0, 0).0, [0, 0, 153, 255]);
        // Dithered solid decodes to its two palette neighbours only.
        assert!(frames[1].pixels().all(|p| p.0 == [102, 127, 102, 255] || p.0 == [153, 127, 153, 255]), "solid frame mismatch");
    }
}
