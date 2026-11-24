//! Timeline audio: sound clips that play in sync with the animation.
//! Each clip is a file (WAV/MP3/OGG), the frame where it starts and its
//! volume. Playback itself lives in the app (`media.rs`); this module only
//! holds the data and the frame <-> second conversions.

use serde::{Deserialize, Serialize};

/// One sound on the timeline (Unity: `SoundData`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioClip {
    /// File name or path. Relative paths resolve against the `.atlas` file.
    #[serde(default)]
    pub file: String,
    /// First frame where the clip sounds.
    #[serde(default = "default_start")]
    pub start: i32,
    /// 0.0 (silent) .. 1.0 (full), like Unity's `AudioSource.volume`.
    #[serde(default = "full_volume")]
    pub volume: f32,
}

fn full_volume() -> f32 {
    1.0
}

fn default_start() -> i32 {
    1
}

impl Default for AudioClip {
    fn default() -> Self {
        Self { file: String::new(), start: 1, volume: 1.0 }
    }
}

impl AudioClip {
    pub fn new(file: impl Into<String>, start: i32) -> Self {
        Self { file: file.into(), start, volume: 1.0 }
    }

    /// Short display name: file stem without the unique suffix we append.
    pub fn short_name(&self) -> String {
        let stem = self.file.rsplit(['/', '\\']).next().unwrap_or(&self.file);
        let stem = stem.rsplit_once('.').map(|(s, _)| s).unwrap_or(stem);
        match stem.rsplit_once('_') {
            Some((base, suf)) if suf.len() == 6 && !base.is_empty() => base.to_string(),
            _ => stem.to_string(),
        }
    }

    /// Seconds into the clip when the playhead is at `frame`, or `None`
    /// when the frame is outside the clip (`duration_secs` from the file).
    pub fn time_at(&self, frame: f32, fps: u32, duration_secs: f32) -> Option<f32> {
        let fps = fps.max(1) as f32;
        let t = (frame - self.start as f32) / fps;
        (t >= 0.0 && t < duration_secs).then_some(t)
    }

    /// Last frame the clip covers (for the timeline bar).
    pub fn end_frame(&self, fps: u32, duration_secs: f32) -> i32 {
        self.start + (duration_secs * fps.max(1) as f32).ceil() as i32
    }

    /// Delay in milliseconds for `ffmpeg -filter_complex adelay=`.
    pub fn delay_ms(&self, fps: u32) -> i64 {
        let ms = self.start.max(0) as i64 * 1000;
        let fps = fps.max(1) as i64;
        (ms + fps - 1) / fps
    }
}

/// Audio formats we accept (same as Unity: MP3, OGG, WAV).
pub const AUDIO_EXTS: [&str; 3] = ["mp3", "ogg", "wav"];

pub fn is_audio_file(path: &std::path::Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| AUDIO_EXTS.contains(&e.to_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_timing() {
        let c = AudioClip::new("song_ab12cd.mp3", 25);
        assert_eq!(c.short_name(), "song");
        // 24 fps, 2 s long: frames 25..73 sound.
        assert_eq!(c.time_at(25.0, 24, 2.0), Some(0.0));
        assert!((c.time_at(49.0, 24, 2.0).unwrap() - 1.0).abs() < 1e-6);
        assert_eq!(c.time_at(24.0, 24, 2.0), None);
        assert_eq!(c.time_at(73.0, 24, 2.0), None);
        assert_eq!(c.end_frame(24, 2.0), 73);
        assert_eq!(c.delay_ms(24), 1042); // ceil(25*1000/24)
    }

    #[test]
    fn clip_timing_zero_fps_is_safe() {
        let c = AudioClip::new("s.wav", 1);
        assert_eq!(c.time_at(1.0, 0, 1.0), Some(0.0));
        assert_eq!(c.end_frame(0, 1.0), 2);
    }

    #[test]
    fn short_names() {
        assert_eq!(AudioClip::new("voz_ab12cd.wav", 1).short_name(), "voz");
        assert_eq!(AudioClip::new("/tmp/my song.mp3", 1).short_name(), "my song");
        assert_eq!(AudioClip::new("plain", 1).short_name(), "plain");
    }

    #[test]
    fn old_files_default() {
        // Clips saved without volume (or empty JSON) still load.
        let c: AudioClip = serde_json::from_str(r#"{"file":"a.wav","start":5}"#).unwrap();
        assert_eq!(c.volume, 1.0);
        let c: AudioClip = serde_json::from_str("{}").unwrap();
        assert_eq!(c, AudioClip::default());
    }
}
