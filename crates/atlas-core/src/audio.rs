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

// ------------------------------------------------------------ voice recording

/// Longest take we record in one go (Unity: `RecMaxSeconds`).
pub const VOICE_MAX_SECS: u32 = 600;
/// Anything shorter than this is thrown away as an accidental tap.
pub const VOICE_MIN_SECS: f32 = 0.1;

/// Seconds of audio held in `samples` (interleaved).
pub fn voice_secs(samples: usize, channels: u16, sample_rate: u32) -> f32 {
    let per_sec = channels.max(1) as f32 * sample_rate.max(1) as f32;
    samples as f32 / per_sec
}

/// Hard cap on the samples of one take (interleaved), so a forgotten
/// recording cannot eat all the memory.
pub fn voice_max_samples(channels: u16, sample_rate: u32) -> usize {
    VOICE_MAX_SECS as usize * channels.max(1) as usize * sample_rate as usize
}

/// A take with less than `VOICE_MIN_SECS` of audio is not worth a clip.
pub fn voice_too_short(samples: usize, channels: u16, sample_rate: u32) -> bool {
    voice_secs(samples, channels, sample_rate) < VOICE_MIN_SECS
}

/// File name of a recorded take: `voz_ab12cd.wav`. `short_name()` of the
/// resulting clip is `voz`, so the timeline shows a tidy label.
pub fn voice_file_name(unique: &str) -> String {
    let tag: String = unique.chars().filter(|c| c.is_ascii_alphanumeric()).take(6).collect();
    format!("voz_{tag}.wav")
}

/// Encode float audio samples (-1.0..=1.0) into a 16-bit PCM WAV byte buffer.
pub fn encode_wav_i16(samples: &[f32], channels: u16, sample_rate: u32) -> Vec<u8> {
    let n_samples = samples.len();
    let bytes = (n_samples * 2) as u32;
    let mut data = Vec::with_capacity(44 + bytes as usize);
    let w32 = |v: u32| v.to_le_bytes();
    let w16 = |v: u16| v.to_le_bytes();
    data.extend_from_slice(b"RIFF");
    data.extend_from_slice(&w32(36 + bytes));
    data.extend_from_slice(b"WAVEfmt ");
    data.extend_from_slice(&w32(16)); // Subchunk1Size for PCM
    data.extend_from_slice(&w16(1)); // AudioFormat: 1 = PCM
    data.extend_from_slice(&w16(channels));
    data.extend_from_slice(&w32(sample_rate));
    data.extend_from_slice(&w32(sample_rate * channels as u32 * 2)); // ByteRate
    data.extend_from_slice(&w16(channels * 2)); // BlockAlign
    data.extend_from_slice(&w16(16)); // BitsPerSample
    data.extend_from_slice(b"data");
    data.extend_from_slice(&w32(bytes));
    for &s in samples {
        let clamped = (s * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
        data.extend_from_slice(&clamped.to_le_bytes());
    }
    data
}

/// Write float audio samples as a 16-bit PCM WAV file.
pub fn write_wav_file(path: &std::path::Path, samples: &[f32], channels: u16, sample_rate: u32) -> std::io::Result<()> {
    std::fs::write(path, encode_wav_i16(samples, channels, sample_rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_wav_header_and_data() {
        let samples = [-1.0f32, -0.5, 0.0, 0.5, 1.0];
        let bytes = encode_wav_i16(&samples, 1, 44100);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(&bytes[36..40], b"data");
        // 5 samples * 2 bytes = 10 bytes data, total 44 + 10 = 54 bytes
        assert_eq!(bytes.len(), 54);
        let data_len = u32::from_le_bytes(bytes[40..44].try_into().unwrap());
        assert_eq!(data_len, 10);
        let s0 = i16::from_le_bytes(bytes[44..46].try_into().unwrap());
        let s2 = i16::from_le_bytes(bytes[48..50].try_into().unwrap());
        let s4 = i16::from_le_bytes(bytes[52..54].try_into().unwrap());
        assert_eq!(s0, -32767); // -1.0 maps to -32767, like Unity
        assert_eq!(s2, 0);
        assert_eq!(s4, 32767);
    }

    #[test]
    fn write_wav_file_roundtrip() {
        let dir = std::env::temp_dir().join(format!("atlas3d-audio-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("test.wav");
        let samples = [0.0f32; 100];
        write_wav_file(&path, &samples, 2, 48000).unwrap();
        assert!(path.is_file());
        let read = std::fs::read(&path).unwrap();
        assert_eq!(read.len(), 44 + 100 * 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn voice_take_limits() {
        // 0.05 s of mono 44.1 kHz is too short; 0.5 s is fine.
        assert!(voice_too_short(2205, 1, 44100));
        assert!(!voice_too_short(22050, 1, 44100));
        // Stereo doubles the samples per second.
        assert!((voice_secs(88200, 2, 44100) - 1.0).abs() < 1e-6);
        assert_eq!(voice_max_samples(2, 48000), 600 * 2 * 48000);
    }

    #[test]
    fn voice_file_name_keeps_short_name_clean() {
        let name = voice_file_name("ab12cd9999");
        assert_eq!(name, "voz_ab12cd.wav");
        assert_eq!(AudioClip::new(name, 1).short_name(), "voz");
        // Odd characters never reach the file system.
        assert_eq!(voice_file_name("a/../b"), "voz_ab.wav");
        assert!(is_audio_file(std::path::Path::new(&voice_file_name("x"))));
    }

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
