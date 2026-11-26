//! «Record Voice»: record the microphone while the animation plays from
//! the current frame (to dub in time with it). The take is saved as a WAV
//! and lands on the timeline as one more sound starting at that frame.
//!
//! Capture runs on its own thread (it owns the cpal stream, which is not
//! `Send` everywhere) and fills a shared buffer. The UI only polls it.
//! On Android the microphone permission is asked for the first time the
//! user presses the button, never at startup.

use crate::app::App;
use crate::tr;
use atlas_core::audio::{self, AudioClip};
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

/// Buffer shared with the capture thread.
struct Shared {
    samples: Mutex<Vec<f32>>,
    stop: AtomicBool,
    /// Loudest sample of the last chunk, as `f32` bits (for the level bar).
    peak: AtomicU32,
}

/// What the capture thread tells us once the microphone is (not) open.
type Ready = Result<(u16, u32), String>;

enum State {
    Idle,
    /// Android: the permission dialog is on screen.
    Permission { since: f64, left_app: bool, back_at: Option<f64> },
    /// Thread launched, waiting for the microphone to open.
    Starting { since: f64, rx: Receiver<Ready> },
    Recording,
}

pub struct VoiceRecorder {
    state: State,
    shared: Option<Arc<Shared>>,
    channels: u16,
    rate: u32,
    start_frame: i32,
}

impl Default for VoiceRecorder {
    fn default() -> Self {
        Self { state: State::Idle, shared: None, channels: 1, rate: 44100, start_frame: 1 }
    }
}

impl VoiceRecorder {
    /// A take is running (or about to): the button turns into "stop".
    pub fn busy(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// The microphone is live: playback must not wrap around at the end.
    pub fn is_recording(&self) -> bool {
        matches!(self.state, State::Recording)
    }

    fn len(&self) -> usize {
        self.shared.as_ref().map_or(0, |s| s.samples.lock().map_or(0, |v| v.len()))
    }

    fn secs(&self) -> f32 {
        audio::voice_secs(self.len(), self.channels, self.rate)
    }

    fn level(&self) -> f32 {
        self.shared.as_ref().map_or(0.0, |s| f32::from_bits(s.peak.load(Ordering::Relaxed)))
    }

    /// Fake "recording" state for interface screenshots (no microphone).
    pub fn demo(&mut self, frame: i32) {
        self.state = State::Recording;
        self.start_frame = frame;
        self.shared = Some(Arc::new(Shared { samples: Mutex::new(vec![0.0; 44100 * 7 / 2]), stop: AtomicBool::new(false), peak: AtomicU32::new(0.6f32.to_bits()) }));
    }
}

/// Open the default microphone (mono, 44.1 kHz when the device allows) and
/// keep copying its samples into `shared` until told to stop.
fn capture(shared: Arc<Shared>, ready: std::sync::mpsc::Sender<Ready>) {
    use rodio::microphone::MicrophoneBuilder;
    let opened = MicrophoneBuilder::new()
        .default_device()
        .and_then(|b| b.default_config())
        .map_err(|e| e.to_string())
        .and_then(|b| {
            let one = std::num::NonZero::new(1u16).unwrap();
            let rate = std::num::NonZero::new(44100u32).unwrap();
            b.prefer_channel_counts([one]).prefer_sample_rates([rate]).open_stream().map_err(|e| e.to_string())
        });
    let mut mic = match opened {
        Ok(m) => m,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let cfg = *mic.config();
    let (channels, rate) = (cfg.channel_count.get(), cfg.sample_rate.get());
    let cap = audio::voice_max_samples(channels, rate);
    let _ = ready.send(Ok((channels, rate)));
    let mut chunk: Vec<f32> = Vec::with_capacity(2048);
    while !shared.stop.load(Ordering::Relaxed) {
        // `next` waits for the device (a few ms), so this is not a busy loop.
        let Some(s) = mic.next() else { break };
        chunk.push(s);
        if chunk.len() >= 1024 {
            let peak = chunk.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            shared.peak.store(peak.to_bits(), Ordering::Relaxed);
            if let Ok(mut all) = shared.samples.lock() {
                all.extend_from_slice(&chunk);
                if all.len() >= cap {
                    break;
                }
            }
            chunk.clear();
        }
    }
    shared.stop.store(true, Ordering::Relaxed);
}

// ---------------------------------------------------------- Android permission

#[cfg(target_os = "android")]
mod perm {
    //! `RECORD_AUDIO` is a "dangerous" permission: declared in the manifest
    //! but granted by the user in a system dialog. NativeActivity gets no
    //! result callback, so the app polls `checkSelfPermission` instead.
    use jni::objects::{JObject, JObjectArray, JString};
    use jni::{jni_sig, jni_str, Env, JValue};

    const MIC: &str = "android.permission.RECORD_AUDIO";

    fn with_activity<R>(f: impl for<'j> FnOnce(&mut Env<'j>, &JObject<'j>) -> jni::errors::Result<R>) -> Option<R> {
        let cx = ndk_context::android_context();
        let vm = unsafe { jni::JavaVM::from_raw(cx.vm().cast()) };
        let activity = cx.context() as jni::sys::jobject;
        let r = vm.attach_current_thread(|env: &mut Env<'_>| {
            let obj = unsafe { JObject::from_raw(env, activity) };
            f(env, &obj)
        });
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                log::warn!("microphone permission JNI call failed: {e}");
                None
            }
        }
    }

    pub fn granted() -> bool {
        with_activity(|env, activity| {
            let name = env.new_string(MIC)?;
            let r = env.call_method(activity, jni_str!("checkSelfPermission"), jni_sig!("(Ljava/lang/String;)I"), &[JValue::Object(&name)])?;
            Ok(r.i()? == 0)
        })
        .unwrap_or(false)
    }

    /// Show the system permission dialog. Returns false if it could not.
    pub fn request() -> bool {
        with_activity(|env, activity| {
            let name = env.new_string(MIC)?;
            let list = JObjectArray::<JString>::new(env, 1, &name)?;
            env.call_method(activity, jni_str!("requestPermissions"), jni_sig!("([Ljava/lang/String;I)V"), &[JValue::Object(&list), JValue::Int(7301)])?;
            Ok(())
        })
        .is_some()
    }
}

#[cfg(not(target_os = "android"))]
mod perm {
    pub fn granted() -> bool {
        true
    }
    pub fn request() -> bool {
        true
    }
}

// ------------------------------------------------------------------- App side

/// Where the takes of this scene live: next to the saved scene, or in the
/// app's own folder while it has no file yet.
fn voice_dir(app: &App) -> PathBuf {
    if let Some(f) = &app.file {
        let stem = f.file_stem().and_then(|s| s.to_str()).unwrap_or("scene");
        return f.parent().unwrap_or(std::path::Path::new(".")).join(format!("{stem}_audio"));
    }
    crate::platform::storage_dir().unwrap_or_else(std::env::temp_dir).join("voices")
}

/// Short unique tag for a file name (time based, no extra dependency).
fn unique_tag() -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0) as u64;
    let hex = format!("{:016x}", n.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 8);
    hex[hex.len() - 6..].to_string()
}

impl App {
    /// «Record Voice»: record from the current frame while it plays.
    pub fn start_voice_recording(&mut self) {
        if self.recorder.busy() {
            return;
        }
        if !perm::granted() {
            if perm::request() {
                self.recorder.state = State::Permission { since: self.time, left_app: false, back_at: None };
                self.toast(tr("Allow the microphone to record your voice"));
            } else {
                self.toast(tr("Could not ask for the microphone permission"));
            }
            return;
        }
        self.begin_capture();
    }

    fn begin_capture(&mut self) {
        let shared = Arc::new(Shared { samples: Mutex::new(Vec::new()), stop: AtomicBool::new(false), peak: AtomicU32::new(0) });
        let (tx, rx) = channel();
        let sh = shared.clone();
        if std::thread::Builder::new().name("voice-capture".into()).spawn(move || capture(sh, tx)).is_err() {
            self.toast(tr("Could not open the microphone (is one connected?)"));
            return;
        }
        self.recorder.shared = Some(shared);
        self.recorder.state = State::Starting { since: self.time, rx };
    }

    /// Cancel whatever is going on without keeping anything.
    fn abort_recording(&mut self) {
        if let Some(s) = &self.recorder.shared {
            s.stop.store(true, Ordering::Relaxed);
        }
        self.recorder.shared = None;
        self.recorder.state = State::Idle;
    }

    /// Call once per frame: advances the permission / start-up states and
    /// stops by itself when the take reaches the length limit.
    pub fn poll_voice_recording(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.focused);
        let now = self.time;
        match &mut self.recorder.state {
            State::Idle => {}
            State::Permission { since, left_app, back_at } => {
                let since = *since;
                if perm::granted() {
                    self.recorder.state = State::Idle;
                    self.begin_capture();
                } else {
                    // The dialog takes the focus; when we get it back and the
                    // permission is still missing, the user said no.
                    if !focused {
                        *left_app = true;
                        *back_at = None;
                    } else if *left_app && back_at.is_none() {
                        *back_at = Some(now);
                    }
                    let denied = back_at.is_some_and(|t| now - t > 0.8) || now - since > 120.0;
                    if denied {
                        self.recorder.state = State::Idle;
                        self.toast(tr("No microphone permission: allow it in the phone settings to record your voice"));
                    }
                    ctx.request_repaint_after(std::time::Duration::from_millis(250));
                }
            }
            State::Starting { since, rx } => {
                let since = *since;
                match rx.try_recv() {
                    Ok(Ok((channels, rate))) => {
                        self.recorder.channels = channels;
                        self.recorder.rate = rate;
                        self.recorder.state = State::Recording;
                        self.recorder.start_frame = self.frame.round() as i32;
                        // Play from here, as if the user pressed Play.
                        self.playing = true;
                        self.play_clock = None;
                        self.toast(format!("{} {}: {}", tr("Recording from frame"), self.recorder.start_frame, tr("speak along with the animation, then press Stop")));
                    }
                    Ok(Err(e)) => {
                        self.abort_recording();
                        log_error(&e);
                        self.toast(tr("Could not open the microphone (is one connected?)"));
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.abort_recording();
                        self.toast(tr("Could not open the microphone (is one connected?)"));
                    }
                    Err(TryRecvError::Empty) => {
                        if now - since > 5.0 {
                            self.abort_recording();
                            self.toast(tr("Could not open the microphone (is one connected?)"));
                        }
                        ctx.request_repaint_after(std::time::Duration::from_millis(50));
                    }
                }
            }
            State::Recording => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                if self.recorder.shared.as_ref().is_some_and(|s| s.stop.load(Ordering::Relaxed)) {
                    // Length limit reached (or the device vanished).
                    self.stop_voice_recording();
                }
            }
        }
    }

    /// Stop, save the WAV and put it on the timeline.
    pub fn stop_voice_recording(&mut self) {
        match self.recorder.state {
            State::Idle => return,
            State::Permission { .. } | State::Starting { .. } => {
                self.abort_recording();
                return;
            }
            State::Recording => {}
        }
        let Some(shared) = self.recorder.shared.take() else { return };
        shared.stop.store(true, Ordering::Relaxed);
        let samples = std::mem::take(&mut *shared.samples.lock().unwrap_or_else(|e| e.into_inner()));
        let (channels, rate, start) = (self.recorder.channels, self.recorder.rate, self.recorder.start_frame);
        self.recorder.state = State::Idle;
        self.playing = false;
        if audio::voice_too_short(samples.len(), channels, rate) {
            self.set_frame(start as f32);
            self.toast(tr("Recording too short"));
            return;
        }
        let dir = voice_dir(self);
        let mut path = dir.join(audio::voice_file_name(&unique_tag()));
        while path.exists() {
            path = dir.join(audio::voice_file_name(&unique_tag()));
        }
        let saved = std::fs::create_dir_all(&dir).and_then(|_| audio::write_wav_file(&path, &samples, channels, rate));
        if let Err(e) = saved {
            self.toast(format!("{}: {e}", tr("Could not save the voice")));
            return;
        }
        let secs = audio::voice_secs(samples.len(), channels, rate);
        let clip = AudioClip::new(crate::media::store_path(&path, self.file.as_deref()), start);
        self.push_sound(clip, Some(secs), "Record Voice");
        self.set_frame(start as f32);
        self.toast(format!("{} ({secs:.1} s) {} {start}", tr("Voice saved"), tr("from frame")));
    }
}

fn log_error(e: &str) {
    #[cfg(target_os = "android")]
    log::warn!("microphone: {e}");
    #[cfg(not(target_os = "android"))]
    eprintln!("microphone: {e}");
}

/// Big, hard-to-miss stop button while a take is running (mouse or finger).
pub fn banner(app: &mut App, ctx: &egui::Context) {
    if !app.recorder.busy() {
        return;
    }
    let touch = app.prefs.touch;
    let h = if touch { 52.0 } else { 36.0 };
    let (text, recording) = match app.recorder.state {
        State::Recording => {
            let s = app.recorder.secs();
            (format!("■  {}  {}:{:02}", tr("Recording… tap to stop"), s as u32 / 60, s as u32 % 60), true)
        }
        State::Permission { .. } => (format!("🎙  {}", tr("Waiting for the microphone permission…")), false),
        _ => (format!("🎙  {}", tr("Opening the microphone…")), false),
    };
    let mut stop = false;
    egui::Area::new(egui::Id::unique("voice_banner")).anchor(egui::Align2::CENTER_TOP, [0.0, 56.0]).order(egui::Order::Foreground).show(ctx, |ui| {
        ui.vertical_centered(|ui| {
            let btn = egui::Button::new(RichText::new(text).size(if touch { 18.0 } else { 15.0 }).strong().color(Color32::WHITE))
                .fill(if recording { Color32::from_rgb(200, 45, 45) } else { Color32::from_rgb(90, 90, 100) })
                .min_size(egui::vec2(if touch { 340.0 } else { 280.0 }, h));
            if ui.add(btn).on_hover_text(tr("Stop and put the recording on the timeline")).clicked() {
                stop = true;
            }
            if recording {
                // Input level, so the user sees the microphone is alive.
                let (rect, _) = ui.allocate_exact_size(egui::vec2(if touch { 340.0 } else { 280.0 }, 6.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 3.0, Color32::from_black_alpha(120));
                let w = (app.recorder.level().sqrt().clamp(0.0, 1.0)) * rect.width();
                ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(w, rect.height())), 3.0, Color32::from_rgb(110, 220, 120));
            }
        });
    });
    if stop {
        app.stop_voice_recording();
    }
}
