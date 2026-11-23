//! Video planes: textured planes that show an image, an animated GIF or
//! an image sequence, advancing with the timeline. Decoding and GL upload
//! live in the app (`media.rs` + `render.rs`); this module only holds the
//! saved data and the frame-picking math.

use serde::{Deserialize, Serialize};

/// What a video plane shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum VideoKind {
    /// One still picture.
    #[default]
    Image,
    /// Animated GIF: its own frames loop with the timeline.
    Gif,
    /// Numbered stills (`frame_0001.png`, …) in one folder.
    Sequence,
}

/// Saved source of a video plane (stored on the `Object`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VideoSource {
    /// Path to the image/GIF, or to the folder for a sequence. Relative
    /// paths resolve against the `.atlas` file.
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub kind: VideoKind,
    /// Playback speed of the source in frames per second.
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// Timeline frame where the source starts (frame 0 of the video).
    #[serde(default = "default_start")]
    pub start_frame: i32,
    /// Sequence filter: only `prefix` + digits + `ext` files load.
    /// Empty prefix matches every numbered image (old files, ffmpeg output).
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub ext: String,
}

fn default_fps() -> u32 {
    24
}

fn default_start() -> i32 {
    1
}

impl Default for VideoSource {
    fn default() -> Self {
        Self { path: String::new(), kind: VideoKind::Image, fps: 24, start_frame: 1, prefix: String::new(), ext: String::new() }
    }
}

impl VideoSource {
    /// Which source frame (0-based) shows at timeline `frame`, looping.
    /// `count` is the number of decoded frames (0 = nothing loaded yet).
    pub fn frame_index(&self, frame: f32, scene_fps: u32, count: usize) -> Option<usize> {
        if count == 0 {
            return None;
        }
        if count == 1 || matches!(self.kind, VideoKind::Image) {
            return Some(0);
        }
        let scene_fps = scene_fps.max(1) as f32;
        let src_fps = self.fps.max(1) as f32;
        let t = (frame - self.start_frame as f32) * src_fps / scene_fps;
        let n = count as f32;
        Some(t.rem_euclid(n).floor() as usize % count)
    }

    /// Display name for the UI.
    pub fn short_name(&self) -> String {
        let stem = self.path.rsplit(['/', '\\']).next().unwrap_or(&self.path);
        match self.kind {
            VideoKind::Sequence => format!("{stem}/…"),
            _ => stem.to_string(),
        }
    }
}

/// Still formats we read for planes (PNG + JPEG; GIF is animated).
pub const IMAGE_EXTS: [&str; 4] = ["png", "jpg", "jpeg", "gif"];

pub fn is_image_file(path: &std::path::Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXTS.contains(&e.to_lowercase().as_str()))
}

/// Split `frame_0007.png` into `("frame_", 7, ".png")` for sequence
/// detection. Returns `None` when the stem does not end in digits.
pub fn split_sequence_name(file_name: &str) -> Option<(String, u32, String)> {
    let (stem, ext) = match file_name.rsplit_once('.') {
        Some((s, e)) => (s, format!(".{e}")),
        None => (file_name, String::new()),
    };
    let digits: String = stem.chars().rev().take_while(|c| c.is_ascii_digit()).collect::<String>().chars().rev().collect();
    if digits.is_empty() {
        return None;
    }
    let prefix = stem[..stem.len() - digits.len()].to_string();
    Some((prefix, digits.parse().ok()?, ext))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_picking_loops() {
        let v = VideoSource { path: "s/".into(), kind: VideoKind::Sequence, ..Default::default() };
        // 10 frames at the same speed as the scene: 1:1, then loops.
        assert_eq!(v.frame_index(1.0, 24, 10), Some(0));
        assert_eq!(v.frame_index(5.0, 24, 10), Some(4));
        assert_eq!(v.frame_index(11.0, 24, 10), Some(0));
        // Before the start it loops backwards instead of clamping.
        assert_eq!(v.frame_index(0.0, 24, 10), Some(9));
        // Half-speed source advances every other scene frame.
        let v = VideoSource { path: "s/".into(), kind: VideoKind::Sequence, fps: 12, ..Default::default() };
        assert_eq!(v.frame_index(1.0, 24, 10), Some(0));
        assert_eq!(v.frame_index(3.0, 24, 10), Some(1));
    }

    #[test]
    fn stills_and_empty() {
        let v = VideoSource { path: "p.png".into(), kind: VideoKind::Image, ..Default::default() };
        assert_eq!(v.frame_index(999.0, 24, 1), Some(0));
        let v = VideoSource { path: "g.gif".into(), kind: VideoKind::Gif, ..Default::default() };
        assert_eq!(v.frame_index(1.0, 24, 0), None);
    }

    #[test]
    fn sequence_split() {
        assert_eq!(split_sequence_name("frame_0007.png"), Some(("frame_".into(), 7, ".png".into())));
        assert_eq!(split_sequence_name("f7.jpg"), Some(("f".into(), 7, ".jpg".into())));
        assert_eq!(split_sequence_name("photo.png"), None);
        assert_eq!(split_sequence_name("a1b2"), Some(("a1b".into(), 2, "".into())));
    }

    #[test]
    fn old_files_default() {
        let v: VideoSource = serde_json::from_str(r#"{"path":"p.png"}"#).unwrap();
        assert_eq!(v.kind, VideoKind::Image);
        assert_eq!(v.fps, 24);
        assert_eq!(v.start_frame, 1);
    }
}
