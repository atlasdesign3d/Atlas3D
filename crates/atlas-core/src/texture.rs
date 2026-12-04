//! Image textures referenced by materials.
//!
//! A slot keeps the image file path (absolute, or relative to the `.atlas`
//! file) and can also carry the image bytes embedded (base64 PNG/JPEG) so
//! scenes stay portable when the files move. Decoding to pixels happens in
//! the app (it owns the `image` crate); this module only stores bytes.

use crate::shared::Shared;
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;

/// Images up to this size are embedded into `.atlas` files; larger ones are
/// referenced by path only so scenes stay small.
pub const EMBED_LIMIT: usize = 512 * 1024;

#[inline]
fn hash_b64(b64: &str) -> u64 {
    let mut h = DefaultHasher::new();
    b64.hash(&mut h);
    h.finish()
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Embedded {
    pub mime: String,
    pub b64: String,
    #[serde(skip)]
    b64_hash: OnceLock<u64>,
}

impl Embedded {
    pub fn new(mime: impl Into<String>, b64: String) -> Self {
        let b64_hash = OnceLock::new();
        let _ = b64_hash.set(hash_b64(&b64));
        Self { mime: mime.into(), b64, b64_hash }
    }

    /// Cached hash of `b64` (precomputed on [`Embedded::new`], computed lazily
    /// once after JSON deserialization).
    #[inline]
    pub fn content_hash(&self) -> u64 {
        *self.b64_hash.get_or_init(|| hash_b64(&self.b64))
    }
}

impl Clone for Embedded {
    fn clone(&self) -> Self {
        let b64_hash = OnceLock::new();
        if let Some(&h) = self.b64_hash.get() {
            let _ = b64_hash.set(h);
        }
        Self { mime: self.mime.clone(), b64: self.b64.clone(), b64_hash }
    }
}

impl PartialEq for Embedded {
    fn eq(&self, other: &Self) -> bool {
        if self.mime != other.mime || self.b64.len() != other.b64.len() {
            return false;
        }
        if let (Some(&a), Some(&b)) = (self.b64_hash.get(), other.b64_hash.get()) {
            if a != b {
                return false;
            }
        }
        self.b64 == other.b64
    }
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TextureSlot {
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedded: Option<Shared<Embedded>>,
    /// Deterministic FNV-1a 64-bit hash of the raw image bytes (used for hash-based relinking).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub content_hash: u64,
}

impl PartialEq for TextureSlot {
    fn eq(&self, other: &Self) -> bool {
        if self.path != other.path || self.embedded != other.embedded {
            return false;
        }
        // When both slots carry identical embedded bytes, `embedded == other.embedded`
        // already proves content equality (even if one came from legacy JSON without `content_hash`).
        if self.embedded.is_some() {
            return true;
        }
        self.content_hash == other.content_hash
    }
}

impl TextureSlot {
    pub fn empty(&self) -> bool {
        self.path.is_empty() && self.embedded.is_none()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn from_path(path: impl Into<String>) -> Self {
        Self { path: path.into(), embedded: None, content_hash: 0 }
    }

    /// Populate `content_hash` from raw image file bytes using FNV-1a 64-bit.
    pub fn compute_hash_from_bytes(&mut self, bytes: &[u8]) {
        self.content_hash = crate::atlas_v2::fnv1a_64(bytes);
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
        self.content_hash = crate::atlas_v2::fnv1a_64(bytes);
        self.embedded = Some(Shared::new(Embedded::new(mime, base64_encode(bytes))));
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

    /// Zero-allocation numeric key for runtime caches (path + cached embedded
    /// content hash, computed in O(1) after the first access).
    #[inline]
    pub fn key_hash(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.path.hash(&mut h);
        match self.embedded.as_deref() {
            Some(e) => {
                1u8.hash(&mut h);
                e.content_hash().hash(&mut h);
            }
            None => {
                0u8.hash(&mut h);
            }
        }
        h.finish()
    }

    /// Key for runtime caches (path + embedded content hash).
    pub fn key(&self) -> String {
        format!("{:016x}", self.key_hash())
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

    #[test]
    fn shared_embedded_json_roundtrip_and_ptr_eq_clone() {
        let mut s = TextureSlot::from_path("tex/brick.png");
        s.embed_force(b"fake-png-bytes", "image/png");

        // Cloning shares the exact underlying Arc via Shared::ptr_eq.
        let cloned = s.clone();
        assert!(Shared::ptr_eq(
            s.embedded.as_ref().unwrap(),
            cloned.embedded.as_ref().unwrap()
        ));
        assert_eq!(s, cloned);
        assert_eq!(s.key_hash(), cloned.key_hash());
        assert_eq!(s.key(), cloned.key());

        // JSON format is 100% transparent (no wrapper, no b64_hash field).
        let json = serde_json::to_string(&s).unwrap();
        let val: serde_json::Value = serde_json::from_str(&json).unwrap();
        let emb_obj = val["embedded"].as_object().unwrap();
        assert_eq!(emb_obj.len(), 2);
        assert_eq!(emb_obj["mime"], "image/png");
        assert_eq!(emb_obj["b64"], base64_encode(b"fake-png-bytes"));

        // Deserializing legacy JSON populates the cached hash lazily and matches exactly.
        let legacy = r#"{"path":"tex/brick.png","embedded":{"mime":"image/png","b64":"ZmFrZS1wbmctYnl0ZXM="}}"#;
        let back: TextureSlot = serde_json::from_str(legacy).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.key_hash(), s.key_hash());
        assert_eq!(back.key(), s.key());
        assert_eq!(back.embedded_bytes().unwrap(), b"fake-png-bytes");

        // Empty embedded stays omitted in JSON.
        let plain = TextureSlot::from_path("tex/a.png");
        let plain_json = serde_json::to_string(&plain).unwrap();
        assert!(!plain_json.contains("embedded"));
        let plain_back: TextureSlot = serde_json::from_str(&plain_json).unwrap();
        assert_eq!(plain_back, plain);
        assert_ne!(plain.key_hash(), s.key_hash());
    }

    #[test]
    fn key_and_key_hash_deterministic_and_o1_cached() {
        let payload: Vec<u8> = (0..(512 * 1024)).map(|i| (i * 31 + 7) as u8).collect();
        let mut s = TextureSlot::from_path("tex/large.png");
        s.embed_force(&payload, "image/png");

        let mut s_diff = TextureSlot::from_path("tex/large.png");
        let mut payload2 = payload.clone();
        let mid = payload2.len() / 2;
        payload2[mid] ^= 1;
        s_diff.embed_force(&payload2, "image/png");

        assert_ne!(s, s_diff);
        assert_ne!(s.key_hash(), s_diff.key_hash());
        assert_ne!(s.key(), s_diff.key());

        let expected_hash = s.key_hash();
        let expected_key = s.key();
        assert_eq!(expected_key, format!("{expected_hash:016x}"));

        // 10,000 repeated key_hash() calls over a ~682 KB base64 string must stay O(1).
        let t0 = std::time::Instant::now();
        let mut acc = 0u64;
        for _ in 0..10_000 {
            acc ^= s.key_hash();
        }
        let elapsed = t0.elapsed();
        assert_eq!(acc, 0);
        assert_eq!(s.key_hash(), expected_hash);
        assert_eq!(s.key(), expected_key);
        let raw_b64 = &s.embedded.as_ref().unwrap().b64;
        let t_raw = std::time::Instant::now();
        let mut raw_acc = 0u64;
        for _ in 0..100 {
            raw_acc ^= hash_b64(raw_b64);
        }
        assert_eq!(raw_acc, 0);
        let raw_per_call_ns = t_raw.elapsed().as_nanos() as f64 / 100.0;
        let cached_per_call_ns = elapsed.as_nanos() as f64 / 10_000.0;
        eprintln!(
            "[bench TextureSlot::key_hash (512KB payload, {}B b64)] uncached={:.0}ns/call, cached={:.1}ns/call, speedup={:.0}x",
            raw_b64.len(),
            raw_per_call_ns,
            cached_per_call_ns,
            raw_per_call_ns / cached_per_call_ns.max(0.1)
        );
        assert!(
            elapsed.as_millis() < 250,
            "10k cached key_hash calls took {:?}, expected O(1)",
            elapsed
        );
    }
}
