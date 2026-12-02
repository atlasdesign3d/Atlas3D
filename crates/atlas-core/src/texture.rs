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
    let bytes = name.as_bytes();
    let ends = |sfx: &[u8]| bytes.len() >= sfx.len() && bytes[bytes.len() - sfx.len()..].eq_ignore_ascii_case(sfx);
    if ends(b".jpg") || ends(b".jpeg") {
        "image/jpeg"
    } else if ends(b".hdr") {
        "image/vnd.radiance"
    } else {
        "image/png"
    }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

const B64_SKIP: u8 = 254;
const B64_INVALID: u8 = 255;

const B64_DEC: [u8; 256] = {
    let mut t = [B64_INVALID; 256];
    let mut i = 0usize;
    while i < 26 {
        t[b'A' as usize + i] = i as u8;
        t[b'a' as usize + i] = (i + 26) as u8;
        i += 1;
    }
    let mut d = 0usize;
    while d < 10 {
        t[b'0' as usize + d] = (d + 52) as u8;
        d += 1;
    }
    t[b'+' as usize] = 62;
    t[b'-' as usize] = 62;
    t[b'/' as usize] = 63;
    t[b'_' as usize] = 63;
    t[b'=' as usize] = B64_SKIP;
    t[b' ' as usize] = B64_SKIP;
    t[b'\t' as usize] = B64_SKIP;
    t[b'\n' as usize] = B64_SKIP;
    t[b'\r' as usize] = B64_SKIP;
    t[0x0c] = B64_SKIP;
    t
};

pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
    let (chunks, rem) = bytes.as_chunks::<3>();
    for c in chunks {
        let n = ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32);
        out.push(B64[(n >> 18) as usize & 63]);
        out.push(B64[(n >> 12) as usize & 63]);
        out.push(B64[(n >> 6) as usize & 63]);
        out.push(B64[n as usize & 63]);
    }
    if !rem.is_empty() {
        let n = ((rem[0] as u32) << 16) | ((rem.get(1).copied().unwrap_or(0) as u32) << 8);
        out.push(B64[(n >> 18) as usize & 63]);
        out.push(B64[(n >> 12) as usize & 63]);
        out.push(if rem.len() > 1 { B64[(n >> 6) as usize & 63] } else { b'=' });
        out.push(b'=');
    }
    String::from_utf8(out).expect("base64 output is ASCII")
}

/// Base64 decode (standard and URL-safe alphabets, whitespace tolerated).
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3 + 3);
    let mut i = 0usize;
    let len = bytes.len();
    // Fast path: 4 valid base64 bytes at a time without whitespace/padding.
    while i + 4 <= len {
        let v0 = B64_DEC[bytes[i] as usize];
        let v1 = B64_DEC[bytes[i + 1] as usize];
        let v2 = B64_DEC[bytes[i + 2] as usize];
        let v3 = B64_DEC[bytes[i + 3] as usize];
        if (v0 | v1 | v2 | v3) < 64 {
            let n = ((v0 as u32) << 18) | ((v1 as u32) << 12) | ((v2 as u32) << 6) | (v3 as u32);
            out.push((n >> 16) as u8);
            out.push((n >> 8) as u8);
            out.push(n as u8);
            i += 4;
        } else {
            break;
        }
    }
    // Streaming tail / whitespace-tolerant path (zero intermediate allocation).
    let mut acc = 0u32;
    let mut count = 0u32;
    while i < len {
        let v = B64_DEC[bytes[i] as usize];
        i += 1;
        if v < 64 {
            acc = (acc << 6) | (v as u32);
            count += 1;
            if count == 4 {
                out.push((acc >> 16) as u8);
                out.push((acc >> 8) as u8);
                out.push(acc as u8);
                acc = 0;
                count = 0;
            }
        } else if v == B64_SKIP {
            continue;
        } else {
            return None;
        }
    }
    if count > 0 {
        let n = acc << ((4 - count) * 6);
        out.push((n >> 16) as u8);
        if count > 2 {
            out.push((n >> 8) as u8);
        }
        if count > 3 {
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
        assert_eq!(base64_decode("SGVs\n bG8="), Some(b"Hello".to_vec()));
        assert_eq!(base64_decode("SGVsbG8"), Some(b"Hello".to_vec()));
        assert_eq!(base64_decode("-_8="), Some(vec![0xfb, 0xff]));
        assert_eq!(base64_decode("SGVs!G8="), None);
        assert_eq!(mime_for_path("Photo.JPG"), "image/jpeg");
        assert_eq!(mime_for_path("sky.HDR"), "image/vnd.radiance");
        assert_eq!(mime_for_path("tex.png"), "image/png");
    }
}
