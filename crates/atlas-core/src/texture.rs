//! Image textures referenced by materials.
//!
//! A slot keeps the image file path (absolute, or relative to the `.atlas`
//! file) and can also carry the image bytes embedded (base64 PNG/JPEG) so
//! scenes stay portable when the files move. Decoding to pixels happens in
//! the app (it owns the `image` crate); this module only stores bytes.

use serde::{Deserialize, Serialize};

/// Images up to this size are embedded into `.atlas` files; larger ones are
/// referenced by path only so scenes stay small.
pub const EMBED_LIMIT: usize = 512 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Embedded {
    pub mime: String,
    pub b64: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TextureSlot {
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedded: Option<Embedded>,
}

impl TextureSlot {
    pub fn empty(&self) -> bool {
        self.path.is_empty() && self.embedded.is_none()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn from_path(path: impl Into<String>) -> Self {
        Self { path: path.into(), embedded: None }
    }

    /// The embedded image bytes, if any.
    pub fn embedded_bytes(&self) -> Option<Vec<u8>> {
        self.embedded.as_ref().and_then(|e| base64_decode(&e.b64))
    }

    /// Store `bytes` embedded. Returns false (leaving the slot unchanged)
    /// when they are larger than [`EMBED_LIMIT`].
    pub fn embed(&mut self, bytes: &[u8], mime: &str) -> bool {
        if bytes.len() > EMBED_LIMIT {
            return false;
        }
        self.embed_force(bytes, mime);
        true
    }

    /// Embed without a size check. Importers use this: dropped bytes would
    /// silently lose the texture, and the source file has no other home.
    pub fn embed_force(&mut self, bytes: &[u8], mime: &str) {
        self.embedded = Some(Embedded { mime: mime.to_string(), b64: base64_encode(bytes) });
    }

    /// Short file name for labels (`path` or the embedded image).
    pub fn display_name(&self) -> String {
        if !self.path.is_empty() {
            return std::path::Path::new(&self.path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&self.path)
                .to_string();
        }
        match self.embedded.as_ref().map(|e| e.mime.as_str()) {
            Some("image/jpeg") => "embedded.jpg".to_string(),
            _ => "embedded.png".to_string(),
        }
    }

    /// Key for runtime caches (path + embedded content hash).
    pub fn key(&self) -> String {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut h = DefaultHasher::new();
        self.path.hash(&mut h);
        self.embedded.as_ref().map(|e| &e.b64).hash(&mut h);
        format!("{:016x}", h.finish())
    }
}

/// MIME type guess from a file name (PNG unless it ends in .jpg/.jpeg).
pub fn mime_for_path(name: &str) -> &'static str {
    let l = name.to_lowercase();
    if l.ends_with(".jpg") || l.ends_with(".jpeg") { "image/jpeg" } else if l.ends_with(".hdr") { "image/vnd.radiance" } else { "image/png" }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = ((c[0] as u32) << 16) | ((c.get(1).copied().unwrap_or(0) as u32) << 8) | (c.get(2).copied().unwrap_or(0) as u32);
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Base64 decode (standard and URL-safe alphabets, whitespace tolerated).
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let clean: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embed_roundtrip() {
        let mut s = TextureSlot::from_path("tex/brick.png");
        assert!(s.embed(b"fake-png-bytes", "image/png"));
        assert_eq!(s.embedded_bytes().unwrap(), b"fake-png-bytes");
        assert_eq!(s.display_name(), "brick.png");
    }

    #[test]
    fn embed_refuses_big_images() {
        let mut s = TextureSlot::default();
        assert!(!s.embed(&vec![0u8; EMBED_LIMIT + 1], "image/png"));
        assert!(s.empty());
    }

    #[test]
    fn b64_shapes() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"Hello"), "SGVsbG8=");
        assert_eq!(base64_decode(&base64_encode(b"\x00\xff\x10\x80abc")), Some(b"\x00\xff\x10\x80abc".to_vec()));
    }
}
