//! Hybrid binary `.atlas` v2 container & incremental `Arc`-deduped serialization.
//!
//! # Container Layout (little-endian)
//! ```text
//! [0..32]   Header (32 bytes):
//!             0..8   magic: b"ATLS\x02\0\0\0"
//!             8..12  flags: u32 (bit 0 = lossless IEEE-754 float codecs)
//!             12..16 chunk_count: u32
//!             16..24 toc_offset: u64
//!             24..28 toc_crc32: u32 (IEEE CRC-32 of raw TOC bytes)
//!             28..32 header_crc32: u32 (IEEE CRC-32 of bytes 0..28)
//! [32..toc] Chunks (each padded to 8-byte alignment):
//!             SCEN: thin JSON scene manifest (deflated) with integer chunk handles
//!             MESH: deduplicated n-gon geometry (byte-shuffled delta f32 + RLE valence + Dual-FIFO indices)
//!             BLOB: deduplicated raw binary texture/media store (no Base64 overhead)
//!             SKIN: sparse per-vertex bone weights + byte-shuffled inverse_bind matrices
//!             SHAP: adaptive sparse/dense morph target deltas + basis
//!             SIMC: baked simulation vertex/particle frame caches (temporal byte-shuffled f32)
//! [toc..]   Table of Contents (48 bytes per entry):
//!             0..4   tag: [u8; 4]
//!             4..8   flags: u32 (bits 0..7 codec, 8..15 subcodec, 16..31 chunk_flags)
//!             8..16  offset: u64
//!             16..24 raw_len: u64
//!             24..32 comp_len: u64
//!             32..40 chunk_hash: u64 (deterministic FNV-1a 64-bit hash of raw payload)
//!             40..44 crc32: u32 (IEEE CRC-32 of stored on-disk payload bytes)
//!             44..48 chunk_id: u32 (logical handle within its FourCC namespace)
//! ```

use crate::mesh::{Mesh, MeshRef};
use crate::mesh_ops::VertexGroup;
use crate::rig::{ShapeKey, ShapeKeyData};
use crate::scene::{Material, ObjKind, Scene};
use crate::shared::Shared;
use crate::texture::{base64_decode, base64_encode, Embedded, TextureSlot};
use glam::{Mat4, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Weak};

// ---------------------------------------------------------------------------
// Format constants & safety limits
// ---------------------------------------------------------------------------

/// 8-byte magic header identifying an `.atlas` v2 binary container.
pub const MAGIC_V2: [u8; 8] = *b"ATLS\x02\0\0\0";

/// 5-byte prefix used for format sniffing in [`Scene::from_bytes`].
pub const MAGIC_PREFIX_V2: [u8; 5] = *b"ATLS\x02";

const HEADER_SIZE: usize = 32;
const TOC_ENTRY_SIZE: usize = 48;
const CHUNK_ALIGN: usize = 8;

/// Header flag bit 0: geometry/rig float arrays are stored bit-exact lossless IEEE-754.
pub const FLAG_LOSSLESS_FLOATS: u32 = 1 << 0;

const TAG_SCEN: [u8; 4] = *b"SCEN";
const TAG_MESH: [u8; 4] = *b"MESH";
const TAG_BLOB: [u8; 4] = *b"BLOB";
const TAG_SKIN: [u8; 4] = *b"SKIN";
const TAG_SHAP: [u8; 4] = *b"SHAP";
const TAG_SIMC: [u8; 4] = *b"SIMC";

const CODEC_RAW: u8 = 0;
const CODEC_DEFLATE: u8 = 1;

const SUBCODEC_NONE: u8 = 0;
const SUBCODEC_MESH_V1: u8 = 1;
const SUBCODEC_SKIN_V1: u8 = 2;
const SUBCODEC_SHAP_V1: u8 = 3;
const SUBCODEC_SIMC_V1: u8 = 4;

const DEFLATE_LEVEL: u8 = 3;

const SCEN_MANIFEST_FORMAT: u32 = 1;

const MESH_FLAG_SMOOTH: u16 = 1 << 0;
const MESH_FLAG_UVS: u16 = 1 << 1;
const MESH_FLAG_SCULPT_MASK: u16 = 1 << 2;
const MESH_FLAG_SEAMS: u16 = 1 << 3;
const MESH_FLAG_SHARP_EDGES: u16 = 1 << 4;
const MESH_FLAG_VERTEX_GROUPS: u16 = 1 << 5;
const MESH_FLAG_VCOLORS: u16 = 1 << 6;
const MESH_FLAG_FACE_MATERIALS: u16 = 1 << 7;

const BLOB_MODE_RAW_BINARY: u8 = 0;
const BLOB_MODE_VERBATIM_B64: u8 = 1;

const SHAP_MODE_SPARSE: u8 = 0;
const SHAP_MODE_DENSE: u8 = 1;

const SIMC_MODE_FLAT: u8 = 0;
const SIMC_MODE_TEMPORAL_XYZ: u8 = 1;

// Conservative decompression & allocation caps to defeat malformed/crafted inputs.
const MAX_CHUNKS: usize = 512_000;
const MAX_CHUNK_RAW_BYTES: u64 = 256 * 1024 * 1024; // 256 MiB per chunk
const MAX_TOTAL_RAW_BYTES: u64 = 1024 * 1024 * 1024; // 1 GiB total container payload
const MAX_MESH_VERTS: usize = 16_000_000;
const MAX_MESH_FACES: usize = 16_000_000;
const MAX_MESH_CORNERS: usize = 64_000_000;
const MAX_SKIN_BONES: usize = 65_536;
const MAX_SKIN_CELLS: usize = 64_000_000;
const MAX_SHAPE_KEYS: usize = 16_384;
const MAX_PREALLOC: usize = 65_536;

type WeightMap = BTreeMap<String, Vec<f32>>;
type DecodedSkin = (Vec<Mat4>, Shared<WeightMap>);
type EmbeddedDedupMap = HashMap<(u64, usize, u64), Vec<(Shared<Embedded>, u32)>>;

/// Returns `true` when `bytes` begins with the `.atlas` v2 binary magic prefix.
#[inline]
pub fn is_v2_bytes(bytes: &[u8]) -> bool {
    bytes.starts_with(&MAGIC_PREFIX_V2)
}

// ---------------------------------------------------------------------------
// Checksums & deterministic hashing (zero external dependencies)
// ---------------------------------------------------------------------------

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

/// Standard IEEE 802.3 CRC-32 checksum.
#[inline]
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = (crc >> 8) ^ CRC32_TABLE[((crc ^ b as u32) & 0xFF) as usize];
    }
    !crc
}

/// Deterministic 64-bit FNV-1a hash (stable across Rust versions and platforms).
#[inline]
pub fn fnv1a_64(data: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut h = OFFSET;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(PRIME);
    }
    h
}

#[inline]
fn hash_mat4_slice(mats: &[Mat4]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut h = OFFSET ^ (mats.len() as u64);
    h = h.wrapping_mul(PRIME);
    for m in mats {
        for f in m.to_cols_array() {
            for b in f.to_bits().to_le_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(PRIME);
            }
        }
    }
    h
}

// ---------------------------------------------------------------------------
// Public container inspection & SaveCache types
// ---------------------------------------------------------------------------

/// Metadata of a single chunk in an `.atlas` v2 container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkInfo {
    pub tag: [u8; 4],
    pub chunk_id: u32,
    pub codec: u8,
    pub subcodec: u8,
    pub chunk_flags: u16,
    pub offset: u64,
    pub raw_len: u64,
    pub comp_len: u64,
    pub chunk_hash: u64,
    pub crc32: u32,
}

/// High-level summary returned by [`inspect_v2`] after validating header and TOC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerSummary {
    pub flags: u32,
    pub chunks: Vec<ChunkInfo>,
}

/// Statistics from the most recent [`encode_scene_v2_cached`] invocation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SaveCacheStats {
    /// Total binary payload chunks (`MESH`/`BLOB`/`SKIN`/`SHAP`/`SIMC`) reused
    /// verbatim from cached compressed bytes without re-encoding.
    pub reused_chunks: usize,
    /// Total binary payload chunks freshly encoded and compressed during this save.
    pub encoded_chunks: usize,
    /// Duplicate references within the scene that collapsed onto an already-emitted
    /// chunk handle during this save.
    pub deduped_refs: usize,
    pub reused_meshes: usize,
    pub encoded_meshes: usize,
    pub reused_blobs: usize,
    pub encoded_blobs: usize,
    pub reused_skins: usize,
    pub encoded_skins: usize,
    pub reused_shapes: usize,
    pub encoded_shapes: usize,
    pub reused_sim_caches: usize,
    pub encoded_sim_caches: usize,
}

#[derive(Clone)]
struct CachedPayload {
    codec: u8,
    subcodec: u8,
    chunk_flags: u16,
    raw_len: u64,
    chunk_hash: u64,
    crc32: u32,
    comp_bytes: Arc<[u8]>,
}

struct MeshCacheEntry {
    weak: Weak<Mesh>,
    rev: u64,
    verts_len: usize,
    faces_len: usize,
    payload: CachedPayload,
}

struct BlobCacheEntry {
    guard: Shared<Embedded>,
    content_hash: u64,
    b64_len: usize,
    mime_hash: u64,
    generation: u64,
    payload: CachedPayload,
}

struct SkinCacheEntry {
    weights_guard: Shared<BTreeMap<String, Vec<f32>>>,
    inverse_bind_hash: u64,
    inverse_bind_len: usize,
    generation: u64,
    payload: CachedPayload,
}

struct ShapeCacheEntry {
    basis_guard: Shared<Vec<Vec3>>,
    keys_guard: Shared<Vec<ShapeKey>>,
    generation: u64,
    payload: CachedPayload,
}

struct SimCacheEntry {
    weak: Weak<Vec<f32>>,
    n: u32,
    data_len: usize,
    payload: CachedPayload,
}

/// Incremental dirty-chunk cache for fast `.atlas` v2 saves & autosaves.
///
/// Tracks compressed `MESH`, `BLOB`, `SKIN`, `SHAP`, and `SIMC` payloads keyed
/// by `Arc` pointer identity. Because `MeshRef` and `SimCache::data` are tracked
/// via `Weak` (preventing in-place mutation through `Arc::make_mut` and
/// preventing allocator ABA reuse) and `Shared<T>` payloads are tracked via
/// generation-pruned `Shared<T>` guards, unmodified chunks are copied verbatim
/// with zero re-encoding, zero compression, and zero CRC recomputation.
#[derive(Default)]
pub struct SaveCache {
    meshes: HashMap<usize, MeshCacheEntry>,
    blobs: HashMap<usize, BlobCacheEntry>,
    skins: HashMap<(usize, u64, usize), SkinCacheEntry>,
    shapes: HashMap<(usize, usize), ShapeCacheEntry>,
    sim_caches: HashMap<(usize, u32), SimCacheEntry>,
    generation: u64,
    last_stats: SaveCacheStats,
}

impl std::fmt::Debug for SaveCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SaveCache")
            .field("meshes", &self.meshes.len())
            .field("blobs", &self.blobs.len())
            .field("skins", &self.skins.len())
            .field("shapes", &self.shapes.len())
            .field("sim_caches", &self.sim_caches.len())
            .field("generation", &self.generation)
            .field("last_stats", &self.last_stats)
            .finish()
    }
}

impl SaveCache {
    /// Creates an empty incremental save cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns statistics recorded by the most recent [`encode_scene_v2_cached`] call.
    pub fn last_stats(&self) -> SaveCacheStats {
        self.last_stats
    }

    /// Total number of compressed chunks currently held in the cache.
    pub fn cached_chunk_count(&self) -> usize {
        self.meshes.len()
            + self.blobs.len()
            + self.skins.len()
            + self.shapes.len()
            + self.sim_caches.len()
    }

    /// Clears all cached chunks and resets statistics.
    pub fn clear(&mut self) {
        self.meshes.clear();
        self.blobs.clear();
        self.skins.clear();
        self.shapes.clear();
        self.sim_caches.clear();
        self.last_stats = SaveCacheStats::default();
    }

    fn prune(&mut self, current_gen: u64) {
        self.meshes.retain(|_, e| e.weak.strong_count() > 0);
        self.sim_caches.retain(|_, e| e.weak.strong_count() > 0);
        self.blobs.retain(|_, e| e.generation == current_gen);
        self.skins.retain(|_, e| e.generation == current_gen);
        self.shapes.retain(|_, e| e.generation == current_gen);
    }
}

// ---------------------------------------------------------------------------
// Thin JSON manifest (`SCEN` chunk)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct ScenManifest {
    format: u32,
    scene: Scene,
    #[serde(default)]
    attachments: ManifestAttachments,
}

#[derive(Default, Serialize, Deserialize)]
struct ManifestAttachments {
    /// `(object_index, mesh_chunk_id)` for `ObjKind::Mesh`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    object_meshes: Vec<(usize, u32)>,
    /// `(object_index, level_index, mesh_chunk_id)` for `Object::multires.levels`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    multires_meshes: Vec<(usize, usize, u32)>,
    /// `blob_id` for `Scene::look.panorama.embedded`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    panorama_blob: Option<u32>,
    /// `(object_index, material_slot, tex_slot_kind, blob_id)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    material_blobs: Vec<(usize, usize, u8, u32)>,
    /// `(object_index, skin_chunk_id)` for `Object::skin`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    skins: Vec<(usize, u32)>,
    /// `(object_index, shape_chunk_id)` for `Object::shape_keys`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shapes: Vec<(usize, u32)>,
    /// `(object_index, simc_chunk_id)` for `Object::sim.cache.data`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sim_caches: Vec<(usize, u32)>,
}

// ---------------------------------------------------------------------------
// Low-level binary writer / bounds-checked reader + LEB128 varints
// ---------------------------------------------------------------------------

struct BinWriter {
    buf: Vec<u8>,
}

impl BinWriter {
    fn with_capacity(cap: usize) -> Self {
        Self { buf: Vec::with_capacity(cap) }
    }

    #[inline]
    fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    #[inline]
    fn write_u16_le(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    fn write_u32_le(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    fn write_bytes(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    #[inline]
    fn write_varint_u32(&mut self, mut v: u32) {
        while v >= 0x80 {
            self.buf.push((v as u8 & 0x7F) | 0x80);
            v >>= 7;
        }
        self.buf.push(v as u8);
    }

    #[inline]
    fn write_varint_u64(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.buf.push((v as u8 & 0x7F) | 0x80);
            v >>= 7;
        }
        self.buf.push(v as u8);
    }

    #[inline]
    fn write_str(&mut self, s: &str) {
        self.write_varint_u32(s.len() as u32);
        self.buf.extend_from_slice(s.as_bytes());
    }

    fn into_vec(self) -> Vec<u8> {
        self.buf
    }
}

struct BinReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BinReader<'a> {
    #[inline]
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    #[inline]
    fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    #[inline]
    fn read_u8(&mut self) -> Result<u8, String> {
        let &b = self.data.get(self.pos).ok_or_else(|| "atlas v2: unexpected EOF reading u8".to_string())?;
        self.pos += 1;
        Ok(b)
    }

    #[inline]
    fn read_u16_le(&mut self) -> Result<u16, String> {
        let s = self.read_slice(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    #[inline]
    fn read_u32_le(&mut self) -> Result<u32, String> {
        let s = self.read_slice(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    #[inline]
    fn read_slice(&mut self, len: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| "atlas v2: integer overflow reading slice".to_string())?;
        if end > self.data.len() {
            return Err("atlas v2: unexpected EOF reading slice".to_string());
        }
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    #[inline]
    fn read_varint_u32(&mut self) -> Result<u32, String> {
        let mut out = 0u32;
        let mut shift = 0u32;
        for i in 0..5 {
            let b = self.read_u8()?;
            if i == 4 && (b & 0xF0) != 0 {
                return Err("atlas v2: varint u32 overflow".to_string());
            }
            out |= ((b & 0x7F) as u32) << shift;
            if (b & 0x80) == 0 {
                return Ok(out);
            }
            shift += 7;
        }
        Err("atlas v2: unterminated varint u32".to_string())
    }

    #[inline]
    fn read_varint_u64(&mut self) -> Result<u64, String> {
        let mut out = 0u64;
        let mut shift = 0u32;
        for i in 0..10 {
            let b = self.read_u8()?;
            if i == 9 && (b & 0xFE) != 0 {
                return Err("atlas v2: varint u64 overflow".to_string());
            }
            out |= ((b & 0x7F) as u64) << shift;
            if (b & 0x80) == 0 {
                return Ok(out);
            }
            shift += 7;
        }
        Err("atlas v2: unterminated varint u64".to_string())
    }

    fn read_string(&mut self) -> Result<String, String> {
        let len = self.read_varint_u32()? as usize;
        let bytes = self.read_slice(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| "atlas v2: invalid UTF-8 string in binary chunk".to_string())
    }
}

#[inline]
fn zigzag_encode_i64(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

#[inline]
fn zigzag_decode_i64(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

#[inline]
fn push_varint_u64(buf: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        buf.push((v as u8 & 0x7F) | 0x80);
        v >>= 7;
    }
    buf.push(v as u8);
}

// ---------------------------------------------------------------------------
// Lossless IEEE-754 float32 bit-plane byte-shuffle + byte-delta codec
// ---------------------------------------------------------------------------

/// Encodes `count` items of `STRIDE` IEEE-754 `f32` components into `count * STRIDE * 4` bytes.
///
/// For each component lane `0..STRIDE`, writes 4 byte planes (MSB byte 3 down to LSB byte 0)
/// with wrapping byte-wise delta (`cur.wrapping_sub(prev)`). This is a bijection on every
/// 32-bit float pattern (`f32::to_bits()`), achieving high DEFLATE compression while
/// remaining 100% bit-exact.
fn encode_floats_shuffled<const STRIDE: usize>(
    out: &mut Vec<u8>,
    count: usize,
    mut get: impl FnMut(usize, usize) -> f32,
) {
    if count == 0 {
        return;
    }
    let total_bytes = count * STRIDE * 4;
    let start = out.len();
    out.resize(start + total_bytes, 0);
    let dst = &mut out[start..start + total_bytes];

    for lane in 0..STRIDE {
        let lane_base = lane * count * 4;
        let (p3, rest) = dst[lane_base..lane_base + count * 4].split_at_mut(count);
        let (p2, rest) = rest.split_at_mut(count);
        let (p1, p0) = rest.split_at_mut(count);
        let (mut prev3, mut prev2, mut prev1, mut prev0) = (0u8, 0u8, 0u8, 0u8);
        for i in 0..count {
            let [b0, b1, b2, b3] = get(i, lane).to_bits().to_le_bytes();
            p3[i] = b3.wrapping_sub(prev3);
            p2[i] = b2.wrapping_sub(prev2);
            p1[i] = b1.wrapping_sub(prev1);
            p0[i] = b0.wrapping_sub(prev0);
            prev3 = b3;
            prev2 = b2;
            prev1 = b1;
            prev0 = b0;
        }
    }
}

/// Verifies `r` has at least `count * stride * 4` remaining bytes before allocating
/// an untrusted output vector, defeating OOM attacks from tiny crafted chunks.
#[inline]
fn check_float_bytes(r: &BinReader<'_>, count: usize, stride: usize) -> Result<(), String> {
    let need = count
        .checked_mul(stride)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "atlas v2: float buffer size overflow".to_string())?;
    if need > r.remaining() {
        return Err("atlas v2: unexpected EOF before float payload".to_string());
    }
    Ok(())
}

/// Decodes `count * STRIDE * 4` bytes produced by [`encode_floats_shuffled`] back into `f32`s.
fn decode_floats_shuffled<const STRIDE: usize>(
    r: &mut BinReader<'_>,
    count: usize,
    mut set: impl FnMut(usize, usize, f32),
) -> Result<(), String> {
    if count == 0 {
        return Ok(());
    }
    let total_bytes = count
        .checked_mul(STRIDE)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "atlas v2: float buffer size overflow".to_string())?;
    let src = r.read_slice(total_bytes)?;

    for lane in 0..STRIDE {
        let lane_base = lane * count * 4;
        let p3 = &src[lane_base..lane_base + count];
        let p2 = &src[lane_base + count..lane_base + count * 2];
        let p1 = &src[lane_base + count * 2..lane_base + count * 3];
        let p0 = &src[lane_base + count * 3..lane_base + count * 4];
        let (mut acc3, mut acc2, mut acc1, mut acc0) = (0u8, 0u8, 0u8, 0u8);
        for i in 0..count {
            acc3 = acc3.wrapping_add(p3[i]);
            acc2 = acc2.wrapping_add(p2[i]);
            acc1 = acc1.wrapping_add(p1[i]);
            acc0 = acc0.wrapping_add(p0[i]);
            let bits = u32::from_le_bytes([acc0, acc1, acc2, acc3]);
            set(i, lane, f32::from_bits(bits));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Run-length encoding for face valences, UV lengths, and face materials
// ---------------------------------------------------------------------------

fn encode_rle_u32(w: &mut BinWriter, mut iter: impl Iterator<Item = u32>) {
    let Some(mut cur) = iter.next() else { return };
    let mut run = 1u32;
    for v in iter {
        if v == cur && run < u32::MAX {
            run += 1;
        } else {
            w.write_varint_u32(cur);
            w.write_varint_u32(run);
            cur = v;
            run = 1;
        }
    }
    w.write_varint_u32(cur);
    w.write_varint_u32(run);
}

fn decode_rle_u32(
    r: &mut BinReader<'_>,
    expected_len: usize,
    max_total_sum: Option<usize>,
) -> Result<(Vec<u32>, usize), String> {
    let mut out = Vec::with_capacity(expected_len.min(MAX_PREALLOC));
    let mut sum = 0usize;
    while out.len() < expected_len {
        let val = r.read_varint_u32()?;
        let run = r.read_varint_u32()? as usize;
        if run == 0 {
            return Err("atlas v2: zero-length RLE run".to_string());
        }
        let next_len = out
            .len()
            .checked_add(run)
            .ok_or_else(|| "atlas v2: RLE length overflow".to_string())?;
        if next_len > expected_len {
            return Err("atlas v2: RLE run exceeds expected count".to_string());
        }
        if let Some(limit) = max_total_sum {
            let add = (val as usize)
                .checked_mul(run)
                .ok_or_else(|| "atlas v2: RLE sum overflow".to_string())?;
            sum = sum
                .checked_add(add)
                .ok_or_else(|| "atlas v2: RLE sum overflow".to_string())?;
            if sum > limit {
                return Err("atlas v2: RLE total corner count exceeds limit".to_string());
            }
        }
        out.resize(next_len, val);
    }
    Ok((out, sum))
}

// ---------------------------------------------------------------------------
// Polygon face index codec: Kapoulkine Dual-FIFO + delta-zigzag varints
// ---------------------------------------------------------------------------

struct DualFifoState {
    edge_fifo: [(u32, u32); 16],
    edge_pos: usize,
    vert_fifo: [u32; 16],
    vert_pos: usize,
    next_vert: u32,
    last_v: u32,
}

impl DualFifoState {
    fn new() -> Self {
        Self {
            edge_fifo: [(0, 0); 16],
            edge_pos: 0,
            vert_fifo: [0; 16],
            vert_pos: 0,
            next_vert: 0,
            last_v: 0,
        }
    }

    #[inline]
    fn find_edge(&self, a: u32, b: u32) -> Option<u8> {
        let filled = self.edge_pos.min(16);
        for slot in 0..filled {
            let idx = self.edge_pos.wrapping_sub(1 + slot) & 15;
            if self.edge_fifo[idx] == (a, b) {
                return Some(slot as u8);
            }
        }
        None
    }

    #[inline]
    fn get_edge(&self, slot: u8) -> Result<(u32, u32), String> {
        let s = slot as usize;
        if s >= self.edge_pos.min(16) {
            return Err("atlas v2: edge FIFO slot out of bounds".to_string());
        }
        let idx = self.edge_pos.wrapping_sub(1 + s) & 15;
        Ok(self.edge_fifo[idx])
    }

    #[inline]
    fn find_vert(&self, v: u32) -> Option<u8> {
        let filled = self.vert_pos.min(16);
        for slot in 0..filled {
            let idx = self.vert_pos.wrapping_sub(1 + slot) & 15;
            if self.vert_fifo[idx] == v {
                return Some(slot as u8);
            }
        }
        None
    }

    #[inline]
    fn get_vert(&self, slot: u8) -> Result<u32, String> {
        let s = slot as usize;
        if s >= self.vert_pos.min(16) {
            return Err("atlas v2: vertex FIFO slot out of bounds".to_string());
        }
        let idx = self.vert_pos.wrapping_sub(1 + s) & 15;
        Ok(self.vert_fifo[idx])
    }

    #[inline]
    fn push_vert(&mut self, v: u32) {
        self.last_v = v;
        if v == self.next_vert {
            self.next_vert = self.next_vert.wrapping_add(1);
        }
        self.vert_fifo[self.vert_pos & 15] = v;
        self.vert_pos = self.vert_pos.wrapping_add(1);
    }

    #[inline]
    fn push_face_edges(&mut self, face: &[u32]) {
        let k = face.len();
        if k < 2 {
            return;
        }
        for i in 0..k {
            let a = face[i];
            let b = face[if i + 1 < k { i + 1 } else { 0 }];
            // Adjacent manifold faces traverse shared edges in opposite winding.
            self.edge_fifo[self.edge_pos & 15] = (b, a);
            self.edge_pos = self.edge_pos.wrapping_add(1);
        }
    }
}

fn encode_faces_dual_fifo(faces: &[Vec<u32>]) -> (Vec<u8>, Vec<u8>) {
    let total_corners: usize = faces.iter().map(Vec::len).sum();
    let mut ops = Vec::with_capacity(total_corners);
    let mut esc = Vec::with_capacity(total_corners / 8 + 16);
    let mut state = DualFifoState::new();

    for face in faces {
        let k = face.len();
        let mut j = 0usize;
        while j < k {
            // 1. Edge-FIFO hit (encodes 2 corners in 1 byte).
            if j + 1 < k {
                if let Some(slot) = state.find_edge(face[j], face[j + 1]) {
                    ops.push(slot);
                    state.push_vert(face[j]);
                    state.push_vert(face[j + 1]);
                    j += 2;
                    continue;
                }
            }
            // 2. Sequential high-water-mark run (1..=32 consecutive new vertices in 1 byte).
            if face[j] == state.next_vert {
                let max_run = (k - j).min(32);
                let mut run = 1usize;
                while run < max_run && face[j + run] == state.next_vert.wrapping_add(run as u32) {
                    run += 1;
                }
                if run >= 2 {
                    ops.push(0xE0 + (run - 2) as u8);
                    for m in 0..run {
                        state.push_vert(face[j + m]);
                    }
                    j += run;
                } else {
                    ops.push(0x20);
                    state.push_vert(face[j]);
                    j += 1;
                }
                continue;
            }
            let v = face[j];
            // 3. Vertex-FIFO hit (16 most recently referenced vertices).
            if let Some(slot) = state.find_vert(v) {
                ops.push(0x10 + slot);
                state.push_vert(v);
                j += 1;
                continue;
            }
            // 4. Small signed delta from `last_v` in [-63, +63] -> 0x21..=0x9F.
            let d_last = (v as i64) - (state.last_v as i64);
            if (-63..=63).contains(&d_last) {
                ops.push((0x60i64 + d_last) as u8);
                state.push_vert(v);
                j += 1;
                continue;
            }
            // 5. Small signed delta from `next_vert` in [-32, +31] -> 0xA0..=0xDF.
            let d_next = (v as i64) - (state.next_vert as i64);
            if (-32..=31).contains(&d_next) {
                ops.push((0xC0i64 + d_next) as u8);
                state.push_vert(v);
                j += 1;
                continue;
            }
            // 6. Escape: ZigZag-LEB128 delta from `last_v`.
            ops.push(0xFF);
            push_varint_u64(&mut esc, zigzag_encode_i64(d_last));
            state.push_vert(v);
            j += 1;
        }
        state.push_face_edges(face);
    }
    (ops, esc)
}

fn decode_faces_dual_fifo(
    valences: &[u32],
    ops: &[u8],
    esc: &[u8],
) -> Result<Vec<Vec<u32>>, String> {
    let mut faces = Vec::with_capacity(valences.len().min(MAX_PREALLOC));
    let mut ops_r = BinReader::new(ops);
    let mut esc_r = BinReader::new(esc);
    let mut state = DualFifoState::new();

    for &val in valences {
        let k = val as usize;
        let mut face = Vec::with_capacity(k);
        while face.len() < k {
            let op = ops_r.read_u8()?;
            match op {
                0x00..=0x0F => {
                    if face.len() + 2 > k {
                        return Err("atlas v2: edge FIFO opcode overflows face".to_string());
                    }
                    let (a, b) = state.get_edge(op)?;
                    face.push(a);
                    face.push(b);
                    state.push_vert(a);
                    state.push_vert(b);
                }
                0x10..=0x1F => {
                    let v = state.get_vert(op - 0x10)?;
                    face.push(v);
                    state.push_vert(v);
                }
                0x20 => {
                    let v = state.next_vert;
                    face.push(v);
                    state.push_vert(v);
                }
                0x21..=0x9F => {
                    let d = (op as i64) - 0x60;
                    let v_i64 = (state.last_v as i64) + d;
                    if !(0..=u32::MAX as i64).contains(&v_i64) {
                        return Err("atlas v2: face delta_last out of u32 range".to_string());
                    }
                    let v = v_i64 as u32;
                    face.push(v);
                    state.push_vert(v);
                }
                0xA0..=0xDF => {
                    let d = (op as i64) - 0xC0;
                    let v_i64 = (state.next_vert as i64) + d;
                    if !(0..=u32::MAX as i64).contains(&v_i64) {
                        return Err("atlas v2: face delta_next out of u32 range".to_string());
                    }
                    let v = v_i64 as u32;
                    face.push(v);
                    state.push_vert(v);
                }
                0xE0..=0xFE => {
                    let run = (op - 0xE0) as usize + 2;
                    if face.len() + run > k {
                        return Err("atlas v2: sequential vertex run overflows face".to_string());
                    }
                    for _ in 0..run {
                        let v = state.next_vert;
                        face.push(v);
                        state.push_vert(v);
                    }
                }
                0xFF => {
                    let z = esc_r.read_varint_u64()?;
                    let d = zigzag_decode_i64(z);
                    let v_i64 = (state.last_v as i64)
                        .checked_add(d)
                        .ok_or_else(|| "atlas v2: escape index delta overflow".to_string())?;
                    if !(0..=u32::MAX as i64).contains(&v_i64) {
                        return Err("atlas v2: escape index out of u32 range".to_string());
                    }
                    let v = v_i64 as u32;
                    face.push(v);
                    state.push_vert(v);
                }
            }
        }
        state.push_face_edges(&face);
        faces.push(face);
    }

    if ops_r.remaining() != 0 || esc_r.remaining() != 0 {
        return Err("atlas v2: trailing bytes in MESH index stream".to_string());
    }
    Ok(faces)
}

// ---------------------------------------------------------------------------
// Sorted edge set codec (`seams`, `sharp_edges`)
// ---------------------------------------------------------------------------

fn encode_edge_set(w: &mut BinWriter, set: &BTreeSet<(u32, u32)>) {
    w.write_varint_u32(set.len() as u32);
    let mut prev_a = 0u32;
    for &(a, b) in set {
        w.write_varint_u32(a - prev_a);
        w.write_varint_u64(zigzag_encode_i64((b as i64) - (a as i64)));
        prev_a = a;
    }
}

fn decode_edge_set(r: &mut BinReader<'_>) -> Result<BTreeSet<(u32, u32)>, String> {
    let count = r.read_varint_u32()? as usize;
    if count > MAX_MESH_CORNERS {
        return Err("atlas v2: edge set exceeds limit".to_string());
    }
    let mut out = BTreeSet::new();
    let mut prev_a = 0u32;
    for _ in 0..count {
        let da = r.read_varint_u32()?;
        let a = prev_a
            .checked_add(da)
            .ok_or_else(|| "atlas v2: edge set vertex index overflow".to_string())?;
        let db = zigzag_decode_i64(r.read_varint_u64()?);
        let b_i64 = (a as i64)
            .checked_add(db)
            .ok_or_else(|| "atlas v2: edge set delta overflow".to_string())?;
        if !(0..=u32::MAX as i64).contains(&b_i64) {
            return Err("atlas v2: edge set index out of range".to_string());
        }
        out.insert((a, b_i64 as u32));
        prev_a = a;
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// MESH chunk codec
// ---------------------------------------------------------------------------

fn encode_mesh_raw(mesh: &Mesh) -> Vec<u8> {
    let mut flags = 0u16;
    if mesh.smooth {
        flags |= MESH_FLAG_SMOOTH;
    }
    if !mesh.uvs.is_empty() {
        flags |= MESH_FLAG_UVS;
    }
    if !mesh.sculpt_mask.is_empty() {
        flags |= MESH_FLAG_SCULPT_MASK;
    }
    if !mesh.seams.is_empty() {
        flags |= MESH_FLAG_SEAMS;
    }
    if !mesh.sharp_edges.is_empty() {
        flags |= MESH_FLAG_SHARP_EDGES;
    }
    if !mesh.vertex_groups.is_empty() {
        flags |= MESH_FLAG_VERTEX_GROUPS;
    }
    if !mesh.vcolors.is_empty() {
        flags |= MESH_FLAG_VCOLORS;
    }
    if !mesh.face_materials.is_empty() {
        flags |= MESH_FLAG_FACE_MATERIALS;
    }

    let est = 32 + mesh.verts.len() * 12 + mesh.faces.len() * 4;
    let mut w = BinWriter::with_capacity(est);
    w.write_u8(1); // MESH sub-format version
    w.write_u16_le(flags);
    w.write_varint_u32(mesh.verts.len() as u32);
    w.write_varint_u32(mesh.faces.len() as u32);

    // 1. Vertices (bit-exact IEEE-754 byte-shuffled delta XYZ).
    encode_floats_shuffled::<3>(&mut w.buf, mesh.verts.len(), |i, lane| match lane {
        0 => mesh.verts[i].x,
        1 => mesh.verts[i].y,
        _ => mesh.verts[i].z,
    });

    // 2. Faces (RLE valences + Dual-FIFO index stream).
    encode_rle_u32(&mut w, mesh.faces.iter().map(|f| f.len() as u32));
    let (ops, esc) = encode_faces_dual_fifo(&mesh.faces);
    w.write_varint_u32(ops.len() as u32);
    w.write_bytes(&ops);
    w.write_varint_u32(esc.len() as u32);
    w.write_bytes(&esc);

    // 3. Per-face-corner UVs.
    if (flags & MESH_FLAG_UVS) != 0 {
        w.write_varint_u32(mesh.uvs.len() as u32);
        encode_rle_u32(&mut w, mesh.uvs.iter().map(|u| u.len() as u32));
        let total_uvs: usize = mesh.uvs.iter().map(Vec::len).sum();
        let mut flat: Vec<Vec2> = Vec::with_capacity(total_uvs);
        for fuv in &mesh.uvs {
            flat.extend_from_slice(fuv);
        }
        encode_floats_shuffled::<2>(&mut w.buf, flat.len(), |i, lane| {
            if lane == 0 { flat[i].x } else { flat[i].y }
        });
    }

    // 4. Sculpt mask.
    if (flags & MESH_FLAG_SCULPT_MASK) != 0 {
        w.write_varint_u32(mesh.sculpt_mask.len() as u32);
        encode_floats_shuffled::<1>(&mut w.buf, mesh.sculpt_mask.len(), |i, _| mesh.sculpt_mask[i]);
    }

    // 5. Seams & sharp edges.
    if (flags & MESH_FLAG_SEAMS) != 0 {
        encode_edge_set(&mut w, &mesh.seams);
    }
    if (flags & MESH_FLAG_SHARP_EDGES) != 0 {
        encode_edge_set(&mut w, &mesh.sharp_edges);
    }

    // 6. Named vertex groups.
    if (flags & MESH_FLAG_VERTEX_GROUPS) != 0 {
        w.write_varint_u32(mesh.vertex_groups.len() as u32);
        for g in &mesh.vertex_groups {
            w.write_str(&g.name);
            w.write_varint_u32(g.weights.len() as u32);
            let mut vals = Vec::with_capacity(g.weights.len());
            let mut prev = 0u32;
            let mut first = true;
            for (&vi, &wt) in &g.weights {
                if first {
                    w.write_varint_u32(vi);
                    first = false;
                } else {
                    w.write_varint_u32(vi - prev - 1);
                }
                prev = vi;
                vals.push(wt);
            }
            encode_floats_shuffled::<1>(&mut w.buf, vals.len(), |i, _| vals[i]);
        }
    }

    // 7. Vertex colors (RGBA channels separated for tight constant-alpha compression).
    if (flags & MESH_FLAG_VCOLORS) != 0 {
        w.write_varint_u32(mesh.vcolors.len() as u32);
        encode_floats_shuffled::<4>(&mut w.buf, mesh.vcolors.len(), |i, lane| mesh.vcolors[i][lane]);
    }

    // 8. Per-face material slots (RLE).
    if (flags & MESH_FLAG_FACE_MATERIALS) != 0 {
        w.write_varint_u32(mesh.face_materials.len() as u32);
        encode_rle_u32(&mut w, mesh.face_materials.iter().map(|&s| s as u32));
    }

    w.into_vec()
}

fn decode_mesh_raw(raw: &[u8]) -> Result<Mesh, String> {
    let mut r = BinReader::new(raw);
    let ver = r.read_u8()?;
    if ver != 1 {
        return Err(format!("atlas v2: unsupported MESH chunk version {ver}"));
    }
    let flags = r.read_u16_le()?;
    let vert_count = r.read_varint_u32()? as usize;
    let face_count = r.read_varint_u32()? as usize;
    if vert_count > MAX_MESH_VERTS {
        return Err("atlas v2: MESH vertex count exceeds limit".to_string());
    }
    if face_count > MAX_MESH_FACES {
        return Err("atlas v2: MESH face count exceeds limit".to_string());
    }

    // 1. Vertices.
    check_float_bytes(&r, vert_count, 3)?;
    let mut verts = vec![Vec3::ZERO; vert_count];
    decode_floats_shuffled::<3>(&mut r, vert_count, |i, lane, v| match lane {
        0 => verts[i].x = v,
        1 => verts[i].y = v,
        _ => verts[i].z = v,
    })?;

    // 2. Faces.
    let (valences, _total_corners) = decode_rle_u32(&mut r, face_count, Some(MAX_MESH_CORNERS))?;
    let ops_len = r.read_varint_u32()? as usize;
    let ops = r.read_slice(ops_len)?;
    let esc_len = r.read_varint_u32()? as usize;
    let esc = r.read_slice(esc_len)?;
    let faces = decode_faces_dual_fifo(&valences, ops, esc)?;

    // 3. UVs.
    let uvs = if (flags & MESH_FLAG_UVS) != 0 {
        let uv_face_count = r.read_varint_u32()? as usize;
        if uv_face_count > MAX_MESH_FACES {
            return Err("atlas v2: MESH UV face count exceeds limit".to_string());
        }
        let (uv_lens, total_uvs) = decode_rle_u32(&mut r, uv_face_count, Some(MAX_MESH_CORNERS))?;
        check_float_bytes(&r, total_uvs, 2)?;
        let mut flat = vec![Vec2::ZERO; total_uvs];
        decode_floats_shuffled::<2>(&mut r, total_uvs, |i, lane, v| {
            if lane == 0 {
                flat[i].x = v;
            } else {
                flat[i].y = v;
            }
        })?;
        let mut out = Vec::with_capacity(uv_face_count.min(MAX_PREALLOC));
        let mut cursor = 0usize;
        for len in uv_lens {
            let n = len as usize;
            out.push(flat[cursor..cursor + n].to_vec());
            cursor += n;
        }
        out
    } else {
        Vec::new()
    };

    // 4. Sculpt mask.
    let sculpt_mask = if (flags & MESH_FLAG_SCULPT_MASK) != 0 {
        let len = r.read_varint_u32()? as usize;
        if len > MAX_MESH_VERTS {
            return Err("atlas v2: MESH sculpt_mask exceeds limit".to_string());
        }
        check_float_bytes(&r, len, 1)?;
        let mut mask = vec![0.0f32; len];
        decode_floats_shuffled::<1>(&mut r, len, |i, _, v| mask[i] = v)?;
        mask
    } else {
        Vec::new()
    };

    // 5. Seams & sharp edges.
    let seams = if (flags & MESH_FLAG_SEAMS) != 0 {
        decode_edge_set(&mut r)?
    } else {
        BTreeSet::new()
    };
    let sharp_edges = if (flags & MESH_FLAG_SHARP_EDGES) != 0 {
        decode_edge_set(&mut r)?
    } else {
        BTreeSet::new()
    };

    // 6. Vertex groups.
    let vertex_groups = if (flags & MESH_FLAG_VERTEX_GROUPS) != 0 {
        let group_count = r.read_varint_u32()? as usize;
        if group_count > MAX_SKIN_BONES {
            return Err("atlas v2: MESH vertex_groups exceeds limit".to_string());
        }
        let mut groups = Vec::with_capacity(group_count.min(MAX_PREALLOC));
        for _ in 0..group_count {
            let name = r.read_string()?;
            let entry_count = r.read_varint_u32()? as usize;
            if entry_count > MAX_MESH_VERTS {
                return Err("atlas v2: MESH vertex group entry count exceeds limit".to_string());
            }
            let mut keys = Vec::with_capacity(entry_count.min(MAX_PREALLOC));
            let mut prev = 0u32;
            for idx in 0..entry_count {
                let d = r.read_varint_u32()?;
                let vi = if idx == 0 {
                    d
                } else {
                    prev.checked_add(1)
                        .and_then(|p| p.checked_add(d))
                        .ok_or_else(|| "atlas v2: vertex group key overflow".to_string())?
                };
                prev = vi;
                keys.push(vi);
            }
            check_float_bytes(&r, entry_count, 1)?;
            let mut vals = vec![0.0f32; entry_count];
            decode_floats_shuffled::<1>(&mut r, entry_count, |i, _, v| vals[i] = v)?;
            let mut weights = BTreeMap::new();
            for (k, v) in keys.into_iter().zip(vals) {
                weights.insert(k, v);
            }
            groups.push(VertexGroup { name, weights });
        }
        groups
    } else {
        Vec::new()
    };

    // 7. Vertex colors.
    let vcolors = if (flags & MESH_FLAG_VCOLORS) != 0 {
        let len = r.read_varint_u32()? as usize;
        if len > MAX_MESH_VERTS {
            return Err("atlas v2: MESH vcolors exceeds limit".to_string());
        }
        check_float_bytes(&r, len, 4)?;
        let mut cols = vec![[0.0f32; 4]; len];
        decode_floats_shuffled::<4>(&mut r, len, |i, lane, v| cols[i][lane] = v)?;
        cols
    } else {
        Vec::new()
    };

    // 8. Face materials.
    let face_materials = if (flags & MESH_FLAG_FACE_MATERIALS) != 0 {
        let len = r.read_varint_u32()? as usize;
        if len > MAX_MESH_FACES {
            return Err("atlas v2: MESH face_materials exceeds limit".to_string());
        }
        let (slots, _) = decode_rle_u32(&mut r, len, None)?;
        let mut out = Vec::with_capacity(len.min(MAX_PREALLOC));
        for s in slots {
            let slot = u16::try_from(s)
                .map_err(|_| "atlas v2: MESH face material slot exceeds u16".to_string())?;
            out.push(slot);
        }
        out
    } else {
        Vec::new()
    };

    if r.remaining() != 0 {
        return Err("atlas v2: trailing bytes in MESH chunk".to_string());
    }

    Ok(Mesh {
        verts,
        faces,
        smooth: (flags & MESH_FLAG_SMOOTH) != 0,
        uvs,
        sculpt_mask,
        seams,
        sharp_edges,
        vertex_groups,
        vcolors,
        face_materials,
        rev: crate::mesh::MeshRev::next(),
    })
}

// ---------------------------------------------------------------------------
// BLOB chunk codec (raw binary textures/media without Base64 inflation)
// ---------------------------------------------------------------------------

/// True iff `s` is exact canonical output of [`crate::texture::base64_encode`],
/// guaranteeing `base64_encode(&base64_decode(s).unwrap()) == s` bit-for-bit.
fn is_canonical_standard_base64(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() {
        return true;
    }
    if !b.len().is_multiple_of(4) {
        return false;
    }
    let is_std = |c: u8| c.is_ascii_alphanumeric() || c == b'+' || c == b'/';
    let pad = if b.ends_with(b"==") {
        2
    } else if b.ends_with(b"=") {
        1
    } else {
        0
    };
    let data_end = b.len() - pad;
    if !b[..data_end].iter().all(|&c| is_std(c)) {
        return false;
    }
    // Check unused trailing bits in final non-padding base64 character are zero.
    let val = |c: u8| -> u8 {
        match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            _ => 63,
        }
    };
    if pad == 2 {
        (val(b[data_end - 1]) & 0x0F) == 0
    } else if pad == 1 {
        (val(b[data_end - 1]) & 0x03) == 0
    } else {
        true
    }
}

fn is_precompressed_mime(mime: &str) -> bool {
    let m = mime.trim();
    m.eq_ignore_ascii_case("image/png")
        || m.eq_ignore_ascii_case("image/jpeg")
        || m.eq_ignore_ascii_case("image/jpg")
        || m.eq_ignore_ascii_case("image/webp")
        || m.eq_ignore_ascii_case("image/gif")
        || m.eq_ignore_ascii_case("image/avif")
        || m.eq_ignore_ascii_case("audio/mpeg")
        || m.eq_ignore_ascii_case("audio/mp3")
        || m.eq_ignore_ascii_case("audio/ogg")
        || m.eq_ignore_ascii_case("audio/aac")
        || m.eq_ignore_ascii_case("audio/flac")
        || m.eq_ignore_ascii_case("video/mp4")
        || m.eq_ignore_ascii_case("video/webm")
}

fn encode_blob_payload(emb: &Embedded) -> CachedPayload {
    let mut w = BinWriter::with_capacity(emb.mime.len() + emb.b64.len() * 3 / 4 + 16);
    let try_deflate;
    if is_canonical_standard_base64(&emb.b64) {
        if let Some(raw_bytes) = base64_decode(&emb.b64) {
            w.write_u8(BLOB_MODE_RAW_BINARY);
            w.write_str(&emb.mime);
            w.write_bytes(&raw_bytes);
            try_deflate = !is_precompressed_mime(&emb.mime);
        } else {
            w.write_u8(BLOB_MODE_VERBATIM_B64);
            w.write_str(&emb.mime);
            w.write_bytes(emb.b64.as_bytes());
            try_deflate = true;
        }
    } else {
        w.write_u8(BLOB_MODE_VERBATIM_B64);
        w.write_str(&emb.mime);
        w.write_bytes(emb.b64.as_bytes());
        try_deflate = true;
    }
    let raw = w.into_vec();
    package_payload(raw, SUBCODEC_NONE, 0, try_deflate)
}

fn decode_blob_raw(raw: &[u8]) -> Result<Embedded, String> {
    let mut r = BinReader::new(raw);
    let mode = r.read_u8()?;
    let mime = r.read_string()?;
    let rest = r.read_slice(r.remaining())?;
    match mode {
        BLOB_MODE_RAW_BINARY => Ok(Embedded::new(mime, base64_encode(rest))),
        BLOB_MODE_VERBATIM_B64 => {
            let b64 = std::str::from_utf8(rest)
                .map(str::to_owned)
                .map_err(|_| "atlas v2: invalid UTF-8 in verbatim BLOB".to_string())?;
            Ok(Embedded::new(mime, b64))
        }
        other => Err(format!("atlas v2: unsupported BLOB mode {other}")),
    }
}

// ---------------------------------------------------------------------------
// SKIN chunk codec (sparse per-vertex weights + byte-shuffled inverse_bind)
// ---------------------------------------------------------------------------

fn encode_skin_raw(inverse_bind: &[Mat4], weights: &BTreeMap<String, Vec<f32>>) -> Vec<u8> {
    let bone_count = weights.len();
    let cols: Vec<(&String, &Vec<f32>)> = weights.iter().collect();
    let max_verts = cols.iter().map(|(_, c)| c.len()).max().unwrap_or(0);

    // Collect sparse non-zero weights in vertex-major order.
    let mut counts = Vec::with_capacity(max_verts);
    let mut overflow_counts: Vec<u32> = Vec::new();
    let mut bone_indices: Vec<u32> = Vec::with_capacity(max_verts.saturating_mul(4));
    let mut weight_vals: Vec<f32> = Vec::with_capacity(max_verts.saturating_mul(4));

    for v in 0..max_verts {
        let mut c = 0u32;
        for (bi, (_, col)) in cols.iter().enumerate() {
            if let Some(&wt) = col.get(v) {
                // Only skip exact +0.0 (preserving -0.0 or any non-zero bit pattern).
                if wt.to_bits() != 0 {
                    bone_indices.push(bi as u32);
                    weight_vals.push(wt);
                    c += 1;
                }
            }
        }
        if c < 255 {
            counts.push(c as u8);
        } else {
            counts.push(255u8);
            overflow_counts.push(c);
        }
    }

    let idx_width: u8 = if bone_count <= 256 {
        1
    } else if bone_count <= 65_536 {
        2
    } else {
        4
    };

    let mut w = BinWriter::with_capacity(
        64 + inverse_bind.len() * 64 + max_verts + bone_indices.len() * idx_width as usize + weight_vals.len() * 4,
    );
    w.write_u8(1); // SKIN sub-format version
    w.write_u8(idx_width);

    // 1. Inverse bind matrices (16 floats each, byte-shuffled delta).
    w.write_varint_u32(inverse_bind.len() as u32);
    encode_floats_shuffled::<16>(&mut w.buf, inverse_bind.len(), |i, lane| {
        inverse_bind[i].to_cols_array()[lane]
    });

    // 2. Bone names and exact column lengths.
    w.write_varint_u32(bone_count as u32);
    for (name, col) in &cols {
        w.write_str(name);
        w.write_varint_u32(col.len() as u32);
    }

    // 3. Per-vertex non-zero influence counts.
    w.write_varint_u32(max_verts as u32);
    w.write_bytes(&counts);
    w.write_varint_u32(overflow_counts.len() as u32);
    for oc in overflow_counts {
        w.write_varint_u32(oc);
    }

    // 4. Compact bone index stream.
    w.write_varint_u32(bone_indices.len() as u32);
    match idx_width {
        1 => {
            for bi in bone_indices {
                w.write_u8(bi as u8);
            }
        }
        2 => {
            for bi in bone_indices {
                w.write_u16_le(bi as u16);
            }
        }
        _ => {
            for bi in bone_indices {
                w.write_u32_le(bi);
            }
        }
    }

    // 5. Non-zero weight values (bit-exact byte-shuffled delta f32).
    encode_floats_shuffled::<1>(&mut w.buf, weight_vals.len(), |i, _| weight_vals[i]);

    w.into_vec()
}

fn decode_skin_raw(raw: &[u8]) -> Result<(Vec<Mat4>, WeightMap), String> {
    let mut r = BinReader::new(raw);
    let ver = r.read_u8()?;
    if ver != 1 {
        return Err(format!("atlas v2: unsupported SKIN chunk version {ver}"));
    }
    let idx_width = r.read_u8()?;
    if !matches!(idx_width, 1 | 2 | 4) {
        return Err(format!("atlas v2: invalid SKIN index width {idx_width}"));
    }

    // 1. Inverse bind matrices.
    let inv_count = r.read_varint_u32()? as usize;
    if inv_count > MAX_SKIN_BONES {
        return Err("atlas v2: SKIN inverse_bind count exceeds limit".to_string());
    }
    check_float_bytes(&r, inv_count, 16)?;
    let mut mat_cols = vec![[0.0f32; 16]; inv_count];
    decode_floats_shuffled::<16>(&mut r, inv_count, |i, lane, v| mat_cols[i][lane] = v)?;
    let inverse_bind: Vec<Mat4> = mat_cols.iter().map(Mat4::from_cols_array).collect();

    // 2. Bone headers.
    let bone_count = r.read_varint_u32()? as usize;
    if bone_count > MAX_SKIN_BONES {
        return Err("atlas v2: SKIN bone count exceeds limit".to_string());
    }
    let mut names = Vec::with_capacity(bone_count.min(MAX_PREALLOC));
    let mut col_lens = Vec::with_capacity(bone_count.min(MAX_PREALLOC));
    let mut total_cells = 0usize;
    let mut max_col_len = 0usize;
    for _ in 0..bone_count {
        let name = r.read_string()?;
        let clen = r.read_varint_u32()? as usize;
        if clen > MAX_MESH_VERTS {
            return Err("atlas v2: SKIN column length exceeds limit".to_string());
        }
        total_cells = total_cells
            .checked_add(clen)
            .ok_or_else(|| "atlas v2: SKIN total cells overflow".to_string())?;
        if total_cells > MAX_SKIN_CELLS {
            return Err("atlas v2: SKIN total cells exceeds limit".to_string());
        }
        max_col_len = max_col_len.max(clen);
        names.push(name);
        col_lens.push(clen);
    }

    // 3. Per-vertex counts.
    let max_verts = r.read_varint_u32()? as usize;
    if max_verts != max_col_len {
        return Err("atlas v2: SKIN vertex count mismatch".to_string());
    }
    let counts_bytes = r.read_slice(max_verts)?;
    let overflow_len = r.read_varint_u32()? as usize;
    if overflow_len > max_verts {
        return Err("atlas v2: SKIN overflow counts exceed vertex count".to_string());
    }
    let mut overflow_counts = Vec::with_capacity(overflow_len.min(MAX_PREALLOC));
    for _ in 0..overflow_len {
        overflow_counts.push(r.read_varint_u32()? as usize);
    }

    // 4. Bone indices.
    let nnz = r.read_varint_u32()? as usize;
    if nnz > total_cells {
        return Err("atlas v2: SKIN non-zero count exceeds matrix size".to_string());
    }
    let mut bone_indices = Vec::with_capacity(nnz.min(MAX_PREALLOC));
    match idx_width {
        1 => {
            let bs = r.read_slice(nnz)?;
            for &b in bs {
                bone_indices.push(b as usize);
            }
        }
        2 => {
            let bs = r.read_slice(
                nnz.checked_mul(2)
                    .ok_or_else(|| "atlas v2: SKIN index byte size overflow".to_string())?,
            )?;
            for &c in bs.as_chunks::<2>().0 {
                bone_indices.push(u16::from_le_bytes(c) as usize);
            }
        }
        _ => {
            let bs = r.read_slice(
                nnz.checked_mul(4)
                    .ok_or_else(|| "atlas v2: SKIN index byte size overflow".to_string())?,
            )?;
            for &c in bs.as_chunks::<4>().0 {
                bone_indices.push(u32::from_le_bytes(c) as usize);
            }
        }
    }

    // 5. Weight values.
    check_float_bytes(&r, nnz, 1)?;
    let mut weight_vals = vec![0.0f32; nnz];
    decode_floats_shuffled::<1>(&mut r, nnz, |i, _, v| weight_vals[i] = v)?;

    if r.remaining() != 0 {
        return Err("atlas v2: trailing bytes in SKIN chunk".to_string());
    }

    // Scatter sparse values back into exact dense columns.
    let mut cols: Vec<Vec<f32>> = col_lens.into_iter().map(|len| vec![0.0f32; len]).collect();
    let mut ov_cursor = 0usize;
    let mut entry_cursor = 0usize;
    for (v, &cb) in counts_bytes.iter().enumerate() {
        let k = if cb < 255 {
            cb as usize
        } else {
            let c = *overflow_counts
                .get(ov_cursor)
                .ok_or_else(|| "atlas v2: missing SKIN overflow count".to_string())?;
            ov_cursor += 1;
            c
        };
        let end = entry_cursor
            .checked_add(k)
            .ok_or_else(|| "atlas v2: SKIN entry cursor overflow".to_string())?;
        if end > nnz {
            return Err("atlas v2: SKIN counts exceed non-zero stream".to_string());
        }
        for i in entry_cursor..end {
            let bi = bone_indices[i];
            let col = cols
                .get_mut(bi)
                .ok_or_else(|| "atlas v2: SKIN bone index out of range".to_string())?;
            let slot = col
                .get_mut(v)
                .ok_or_else(|| "atlas v2: SKIN vertex index out of column bounds".to_string())?;
            *slot = weight_vals[i];
        }
        entry_cursor = end;
    }
    if entry_cursor != nnz || ov_cursor != overflow_counts.len() {
        return Err("atlas v2: SKIN sparse entry count mismatch".to_string());
    }

    let mut map = BTreeMap::new();
    for (name, col) in names.into_iter().zip(cols) {
        map.insert(name, col);
    }
    Ok((inverse_bind, map))
}

// ---------------------------------------------------------------------------
// SHAP chunk codec (adaptive sparse/dense morph targets)
// ---------------------------------------------------------------------------

#[inline]
fn vec3_is_exact_zero(v: Vec3) -> bool {
    v.x.to_bits() == 0 && v.y.to_bits() == 0 && v.z.to_bits() == 0
}

fn encode_shape_keys_raw(sk: &ShapeKeyData) -> Vec<u8> {
    let mut w = BinWriter::with_capacity(64 + sk.basis.len() * 12);
    w.write_u8(1); // SHAP sub-format version

    // 1. Basis vertices.
    w.write_varint_u32(sk.basis.len() as u32);
    encode_floats_shuffled::<3>(&mut w.buf, sk.basis.len(), |i, lane| match lane {
        0 => sk.basis[i].x,
        1 => sk.basis[i].y,
        _ => sk.basis[i].z,
    });

    // 2. Shape keys.
    w.write_varint_u32(sk.keys.len() as u32);
    for key in sk.keys.iter() {
        w.write_str(&key.name);
        w.write_u32_le(key.value.to_bits());
        w.write_varint_u32(key.delta.len() as u32);

        let nnz = key.delta.iter().filter(|&&d| !vec3_is_exact_zero(d)).count();
        if nnz.saturating_mul(2) <= key.delta.len() {
            w.write_u8(SHAP_MODE_SPARSE);
            w.write_varint_u32(nnz as u32);
            let mut nonzeros = Vec::with_capacity(nnz);
            let mut prev = 0u32;
            let mut first = true;
            for (idx, &d) in key.delta.iter().enumerate() {
                if !vec3_is_exact_zero(d) {
                    let vi = idx as u32;
                    if first {
                        w.write_varint_u32(vi);
                        first = false;
                    } else {
                        w.write_varint_u32(vi - prev - 1);
                    }
                    prev = vi;
                    nonzeros.push(d);
                }
            }
            encode_floats_shuffled::<3>(&mut w.buf, nonzeros.len(), |i, lane| match lane {
                0 => nonzeros[i].x,
                1 => nonzeros[i].y,
                _ => nonzeros[i].z,
            });
        } else {
            w.write_u8(SHAP_MODE_DENSE);
            encode_floats_shuffled::<3>(&mut w.buf, key.delta.len(), |i, lane| match lane {
                0 => key.delta[i].x,
                1 => key.delta[i].y,
                _ => key.delta[i].z,
            });
        }
    }

    w.into_vec()
}

fn decode_shape_keys_raw(raw: &[u8]) -> Result<ShapeKeyData, String> {
    let mut r = BinReader::new(raw);
    let ver = r.read_u8()?;
    if ver != 1 {
        return Err(format!("atlas v2: unsupported SHAP chunk version {ver}"));
    }

    let basis_len = r.read_varint_u32()? as usize;
    if basis_len > MAX_MESH_VERTS {
        return Err("atlas v2: SHAP basis length exceeds limit".to_string());
    }
    check_float_bytes(&r, basis_len, 3)?;
    let mut basis = vec![Vec3::ZERO; basis_len];
    decode_floats_shuffled::<3>(&mut r, basis_len, |i, lane, v| match lane {
        0 => basis[i].x = v,
        1 => basis[i].y = v,
        _ => basis[i].z = v,
    })?;

    let key_count = r.read_varint_u32()? as usize;
    if key_count > MAX_SHAPE_KEYS {
        return Err("atlas v2: SHAP key count exceeds limit".to_string());
    }
    let mut total_delta_verts = 0usize;
    let mut keys = Vec::with_capacity(key_count.min(MAX_PREALLOC));
    for _ in 0..key_count {
        let name = r.read_string()?;
        let value = f32::from_bits(r.read_u32_le()?);
        let delta_len = r.read_varint_u32()? as usize;
        if delta_len > MAX_MESH_VERTS {
            return Err("atlas v2: SHAP delta length exceeds limit".to_string());
        }
        total_delta_verts = total_delta_verts
            .checked_add(delta_len)
            .ok_or_else(|| "atlas v2: SHAP total delta size overflow".to_string())?;
        if total_delta_verts > MAX_SKIN_CELLS {
            return Err("atlas v2: SHAP total delta vertices exceed limit".to_string());
        }
        let mode = r.read_u8()?;
        let delta = match mode {
            SHAP_MODE_SPARSE => {
                let nnz = r.read_varint_u32()? as usize;
                if nnz > delta_len {
                    return Err("atlas v2: SHAP sparse nnz exceeds delta_len".to_string());
                }
                let mut indices = Vec::with_capacity(nnz.min(MAX_PREALLOC));
                let mut prev = 0u32;
                for idx in 0..nnz {
                    let d = r.read_varint_u32()?;
                    let vi = if idx == 0 {
                        d
                    } else {
                        prev.checked_add(1)
                            .and_then(|p| p.checked_add(d))
                            .ok_or_else(|| "atlas v2: SHAP sparse index overflow".to_string())?
                    };
                    if (vi as usize) >= delta_len {
                        return Err("atlas v2: SHAP sparse index out of bounds".to_string());
                    }
                    prev = vi;
                    indices.push(vi as usize);
                }
                check_float_bytes(&r, nnz, 3)?;
                let mut nonzeros = vec![Vec3::ZERO; nnz];
                decode_floats_shuffled::<3>(&mut r, nnz, |i, lane, v| match lane {
                    0 => nonzeros[i].x = v,
                    1 => nonzeros[i].y = v,
                    _ => nonzeros[i].z = v,
                })?;
                let mut delta = vec![Vec3::ZERO; delta_len];
                for (vi, dv) in indices.into_iter().zip(nonzeros) {
                    delta[vi] = dv;
                }
                delta
            }
            SHAP_MODE_DENSE => {
                check_float_bytes(&r, delta_len, 3)?;
                let mut delta = vec![Vec3::ZERO; delta_len];
                decode_floats_shuffled::<3>(&mut r, delta_len, |i, lane, v| match lane {
                    0 => delta[i].x = v,
                    1 => delta[i].y = v,
                    _ => delta[i].z = v,
                })?;
                delta
            }
            other => return Err(format!("atlas v2: unsupported SHAP mode {other}")),
        };
        keys.push(ShapeKey { name, delta, value });
    }

    if r.remaining() != 0 {
        return Err("atlas v2: trailing bytes in SHAP chunk".to_string());
    }

    Ok(ShapeKeyData { basis: Shared::new(basis), keys: Shared::new(keys) })
}

// ---------------------------------------------------------------------------
// SIMC chunk codec (temporal byte-shuffled simulation caches)
// ---------------------------------------------------------------------------

fn encode_sim_cache_raw(n: u32, data: &[f32]) -> Vec<u8> {
    let mut w = BinWriter::with_capacity(16 + data.len() * 4);
    w.write_u8(1); // SIMC sub-format version
    let n_pts = n as usize;
    let frame_stride = n_pts.saturating_mul(3);
    if n_pts > 0 && frame_stride > 0 && data.len().is_multiple_of(frame_stride) && data.len() / frame_stride >= 2 {
        let frames = data.len() / frame_stride;
        w.write_u8(SIMC_MODE_TEMPORAL_XYZ);
        w.write_varint_u32(n);
        w.write_varint_u32(frames as u32);
        // Order by (point, frame) so smooth trajectories across frames have tiny byte deltas.
        let total_pts = n_pts * frames;
        encode_floats_shuffled::<3>(&mut w.buf, total_pts, |idx, lane| {
            let p = idx / frames;
            let f = idx % frames;
            data[(f * n_pts + p) * 3 + lane]
        });
    } else {
        w.write_u8(SIMC_MODE_FLAT);
        w.write_varint_u32(data.len() as u32);
        encode_floats_shuffled::<1>(&mut w.buf, data.len(), |i, _| data[i]);
    }
    w.into_vec()
}

fn decode_sim_cache_raw(raw: &[u8]) -> Result<Vec<f32>, String> {
    let mut r = BinReader::new(raw);
    let ver = r.read_u8()?;
    if ver != 1 {
        return Err(format!("atlas v2: unsupported SIMC chunk version {ver}"));
    }
    let mode = r.read_u8()?;
    let data = match mode {
        SIMC_MODE_TEMPORAL_XYZ => {
            let n_pts = r.read_varint_u32()? as usize;
            let frames = r.read_varint_u32()? as usize;
            let total_pts = n_pts
                .checked_mul(frames)
                .ok_or_else(|| "atlas v2: SIMC size overflow".to_string())?;
            let total_floats = total_pts
                .checked_mul(3)
                .ok_or_else(|| "atlas v2: SIMC float count overflow".to_string())?;
            if total_floats > MAX_SKIN_CELLS {
                return Err("atlas v2: SIMC float count exceeds limit".to_string());
            }
            check_float_bytes(&r, total_pts, 3)?;
            let mut out = vec![0.0f32; total_floats];
            decode_floats_shuffled::<3>(&mut r, total_pts, |idx, lane, v| {
                let p = idx / frames;
                let f = idx % frames;
                out[(f * n_pts + p) * 3 + lane] = v;
            })?;
            out
        }
        SIMC_MODE_FLAT => {
            let len = r.read_varint_u32()? as usize;
            if len > MAX_SKIN_CELLS {
                return Err("atlas v2: SIMC flat length exceeds limit".to_string());
            }
            check_float_bytes(&r, len, 1)?;
            let mut out = vec![0.0f32; len];
            decode_floats_shuffled::<1>(&mut r, len, |i, _, v| out[i] = v)?;
            out
        }
        other => return Err(format!("atlas v2: unsupported SIMC mode {other}")),
    };
    if r.remaining() != 0 {
        return Err("atlas v2: trailing bytes in SIMC chunk".to_string());
    }
    Ok(data)
}

// ---------------------------------------------------------------------------
// Chunk compression & container framing
// ---------------------------------------------------------------------------

fn package_payload(raw: Vec<u8>, subcodec: u8, chunk_flags: u16, try_deflate: bool) -> CachedPayload {
    let raw_len = raw.len() as u64;
    let chunk_hash = fnv1a_64(&raw);
    let (codec, stored) = if try_deflate && raw.len() >= 32 {
        let comp = miniz_oxide::deflate::compress_to_vec(&raw, DEFLATE_LEVEL);
        if comp.len() < raw.len() {
            (CODEC_DEFLATE, comp)
        } else {
            (CODEC_RAW, raw)
        }
    } else {
        (CODEC_RAW, raw)
    };
    let checksum = crc32(&stored);
    CachedPayload {
        codec,
        subcodec,
        chunk_flags,
        raw_len,
        chunk_hash,
        crc32: checksum,
        comp_bytes: Arc::from(stored.into_boxed_slice()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ContentSig {
    chunk_hash: u64,
    raw_len: u64,
    crc32: u32,
}

impl CachedPayload {
    #[inline]
    fn sig(&self) -> ContentSig {
        ContentSig {
            chunk_hash: self.chunk_hash,
            raw_len: self.raw_len,
            crc32: self.crc32,
        }
    }
}

struct EmittedChunk {
    tag: [u8; 4],
    chunk_id: u32,
    payload: CachedPayload,
}

/// Helper managing per-save chunk deduplication and optional `SaveCache` lookup.
struct EncodeSession<'a> {
    cache: Option<&'a mut SaveCache>,
    generation: u64,
    stats: SaveCacheStats,
    chunks: Vec<EmittedChunk>,

    // Per-save pointer deduplication maps (`ptr -> chunk_id`).
    seen_mesh_ptrs: HashMap<usize, u32>,
    seen_blob_ptrs: HashMap<usize, u32>,
    seen_skin_ptrs: HashMap<(usize, u64, usize), u32>,
    seen_shape_ptrs: HashMap<(usize, usize), u32>,
    seen_simc_ptrs: HashMap<(usize, u32), u32>,

    // Per-save content-level deduplication maps (`ContentSig -> Vec<chunk_index_in_self_chunks>`).
    mesh_by_sig: HashMap<ContentSig, Vec<usize>>,
    blob_by_sig: HashMap<ContentSig, Vec<usize>>,
    blob_by_embedded: EmbeddedDedupMap,
    skin_by_sig: HashMap<ContentSig, Vec<usize>>,
    shape_by_sig: HashMap<ContentSig, Vec<usize>>,
    simc_by_sig: HashMap<ContentSig, Vec<usize>>,

    next_mesh_id: u32,
    next_blob_id: u32,
    next_skin_id: u32,
    next_shape_id: u32,
    next_simc_id: u32,
}

impl<'a> EncodeSession<'a> {
    fn new(cache: Option<&'a mut SaveCache>) -> Self {
        let generation = if let Some(ref c) = cache {
            c.generation.wrapping_add(1)
        } else {
            0
        };
        Self {
            cache,
            generation,
            stats: SaveCacheStats::default(),
            chunks: Vec::new(),
            seen_mesh_ptrs: HashMap::new(),
            seen_blob_ptrs: HashMap::new(),
            seen_skin_ptrs: HashMap::new(),
            seen_shape_ptrs: HashMap::new(),
            seen_simc_ptrs: HashMap::new(),
            mesh_by_sig: HashMap::new(),
            blob_by_sig: HashMap::new(),
            blob_by_embedded: HashMap::new(),
            skin_by_sig: HashMap::new(),
            shape_by_sig: HashMap::new(),
            simc_by_sig: HashMap::new(),
            next_mesh_id: 0,
            next_blob_id: 0,
            next_skin_id: 0,
            next_shape_id: 0,
            next_simc_id: 0,
        }
    }

    fn emit_or_dedup(
        chunks: &mut Vec<EmittedChunk>,
        by_sig: &mut HashMap<ContentSig, Vec<usize>>,
        next_id: &mut u32,
        stats: &mut SaveCacheStats,
        tag: [u8; 4],
        payload: CachedPayload,
    ) -> u32 {
        let sig = payload.sig();
        if let Some(indices) = by_sig.get(&sig) {
            for &ci in indices {
                let existing = &chunks[ci];
                if existing.payload.codec == payload.codec
                    && existing.payload.subcodec == payload.subcodec
                    && existing.payload.chunk_flags == payload.chunk_flags
                    && existing.payload.comp_bytes.as_ref() == payload.comp_bytes.as_ref()
                {
                    stats.deduped_refs += 1;
                    return existing.chunk_id;
                }
            }
        }
        let id = *next_id;
        *next_id += 1;
        let ci = chunks.len();
        chunks.push(EmittedChunk { tag, chunk_id: id, payload });
        by_sig.entry(sig).or_default().push(ci);
        id
    }

    fn register_mesh(&mut self, mesh_ref: &MeshRef) -> u32 {
        let ptr = Arc::as_ptr(&mesh_ref.0) as usize;
        if let Some(&id) = self.seen_mesh_ptrs.get(&ptr) {
            self.stats.deduped_refs += 1;
            return id;
        }

        let mesh = mesh_ref.get();
        let rev = mesh_ref.rev();
        let cached = self.cache.as_deref().and_then(|c| {
            let entry = c.meshes.get(&ptr)?;
            if entry.weak.strong_count() > 0
                && Weak::as_ptr(&entry.weak) as usize == ptr
                && entry.rev == rev
                && entry.verts_len == mesh.verts.len()
                && entry.faces_len == mesh.faces.len()
            {
                Some(entry.payload.clone())
            } else {
                None
            }
        });

        let payload = if let Some(p) = cached {
            self.stats.reused_chunks += 1;
            self.stats.reused_meshes += 1;
            p
        } else {
            let raw = encode_mesh_raw(mesh);
            let p = package_payload(raw, SUBCODEC_MESH_V1, 0, true);
            self.stats.encoded_chunks += 1;
            self.stats.encoded_meshes += 1;
            if let Some(c) = self.cache.as_deref_mut() {
                c.meshes.insert(
                    ptr,
                    MeshCacheEntry {
                        weak: Arc::downgrade(&mesh_ref.0),
                        rev,
                        verts_len: mesh.verts.len(),
                        faces_len: mesh.faces.len(),
                        payload: p.clone(),
                    },
                );
            }
            p
        };

        let id = Self::emit_or_dedup(
            &mut self.chunks,
            &mut self.mesh_by_sig,
            &mut self.next_mesh_id,
            &mut self.stats,
            TAG_MESH,
            payload,
        );
        self.seen_mesh_ptrs.insert(ptr, id);
        id
    }

    fn register_blob(&mut self, emb: &Shared<Embedded>) -> u32 {
        let ptr = (&**emb as *const Embedded) as usize;
        if let Some(&id) = self.seen_blob_ptrs.get(&ptr) {
            self.stats.deduped_refs += 1;
            return id;
        }

        let chash = emb.content_hash();
        let b64_len = emb.b64.len();
        let mhash = fnv1a_64(emb.mime.as_bytes());

        // Fast content-level dedup within this save before decoding Base64 again.
        if let Some(list) = self.blob_by_embedded.get(&(chash, b64_len, mhash)) {
            for (existing_emb, existing_id) in list {
                if **existing_emb == **emb {
                    self.stats.deduped_refs += 1;
                    self.seen_blob_ptrs.insert(ptr, *existing_id);
                    return *existing_id;
                }
            }
        }

        let gen = self.generation;
        let cached = self.cache.as_deref_mut().and_then(|c| {
            let entry = c.blobs.get_mut(&ptr)?;
            if Shared::ptr_eq(&entry.guard, emb)
                && entry.content_hash == chash
                && entry.b64_len == b64_len
                && entry.mime_hash == mhash
            {
                entry.generation = gen;
                Some(entry.payload.clone())
            } else {
                None
            }
        });

        let payload = if let Some(p) = cached {
            self.stats.reused_chunks += 1;
            self.stats.reused_blobs += 1;
            p
        } else {
            let p = encode_blob_payload(emb);
            self.stats.encoded_chunks += 1;
            self.stats.encoded_blobs += 1;
            if let Some(c) = self.cache.as_deref_mut() {
                c.blobs.insert(
                    ptr,
                    BlobCacheEntry {
                        guard: emb.clone(),
                        content_hash: chash,
                        b64_len,
                        mime_hash: mhash,
                        generation: gen,
                        payload: p.clone(),
                    },
                );
            }
            p
        };

        let id = Self::emit_or_dedup(
            &mut self.chunks,
            &mut self.blob_by_sig,
            &mut self.next_blob_id,
            &mut self.stats,
            TAG_BLOB,
            payload,
        );
        self.seen_blob_ptrs.insert(ptr, id);
        self.blob_by_embedded
            .entry((chash, b64_len, mhash))
            .or_default()
            .push((emb.clone(), id));
        id
    }

    fn register_skin(
        &mut self,
        inverse_bind: &[Mat4],
        weights: &Shared<BTreeMap<String, Vec<f32>>>,
    ) -> u32 {
        let ptr = (&**weights as *const BTreeMap<String, Vec<f32>>) as usize;
        let inv_hash = hash_mat4_slice(inverse_bind);
        let inv_len = inverse_bind.len();
        let key = (ptr, inv_hash, inv_len);
        if let Some(&id) = self.seen_skin_ptrs.get(&key) {
            self.stats.deduped_refs += 1;
            return id;
        }

        let gen = self.generation;
        let cached = self.cache.as_deref_mut().and_then(|c| {
            let entry = c.skins.get_mut(&key)?;
            if Shared::ptr_eq(&entry.weights_guard, weights)
                && entry.inverse_bind_len == inv_len
                && entry.inverse_bind_hash == inv_hash
            {
                entry.generation = gen;
                Some(entry.payload.clone())
            } else {
                None
            }
        });

        let payload = if let Some(p) = cached {
            self.stats.reused_chunks += 1;
            self.stats.reused_skins += 1;
            p
        } else {
            let raw = encode_skin_raw(inverse_bind, weights);
            let p = package_payload(raw, SUBCODEC_SKIN_V1, 0, true);
            self.stats.encoded_chunks += 1;
            self.stats.encoded_skins += 1;
            if let Some(c) = self.cache.as_deref_mut() {
                c.skins.insert(
                    key,
                    SkinCacheEntry {
                        weights_guard: weights.clone(),
                        inverse_bind_hash: inv_hash,
                        inverse_bind_len: inv_len,
                        generation: gen,
                        payload: p.clone(),
                    },
                );
            }
            p
        };

        let id = Self::emit_or_dedup(
            &mut self.chunks,
            &mut self.skin_by_sig,
            &mut self.next_skin_id,
            &mut self.stats,
            TAG_SKIN,
            payload,
        );
        self.seen_skin_ptrs.insert(key, id);
        id
    }

    fn register_shape_keys(&mut self, sk: &ShapeKeyData) -> u32 {
        let b_ptr = (&*sk.basis as *const Vec<Vec3>) as usize;
        let k_ptr = (&*sk.keys as *const Vec<ShapeKey>) as usize;
        let key = (b_ptr, k_ptr);
        if let Some(&id) = self.seen_shape_ptrs.get(&key) {
            self.stats.deduped_refs += 1;
            return id;
        }

        let gen = self.generation;
        let cached = self.cache.as_deref_mut().and_then(|c| {
            let entry = c.shapes.get_mut(&key)?;
            if Shared::ptr_eq(&entry.basis_guard, &sk.basis)
                && Shared::ptr_eq(&entry.keys_guard, &sk.keys)
            {
                entry.generation = gen;
                Some(entry.payload.clone())
            } else {
                None
            }
        });

        let payload = if let Some(p) = cached {
            self.stats.reused_chunks += 1;
            self.stats.reused_shapes += 1;
            p
        } else {
            let raw = encode_shape_keys_raw(sk);
            let p = package_payload(raw, SUBCODEC_SHAP_V1, 0, true);
            self.stats.encoded_chunks += 1;
            self.stats.encoded_shapes += 1;
            if let Some(c) = self.cache.as_deref_mut() {
                c.shapes.insert(
                    key,
                    ShapeCacheEntry {
                        basis_guard: sk.basis.clone(),
                        keys_guard: sk.keys.clone(),
                        generation: gen,
                        payload: p.clone(),
                    },
                );
            }
            p
        };

        let id = Self::emit_or_dedup(
            &mut self.chunks,
            &mut self.shape_by_sig,
            &mut self.next_shape_id,
            &mut self.stats,
            TAG_SHAP,
            payload,
        );
        self.seen_shape_ptrs.insert(key, id);
        id
    }

    fn register_sim_cache(&mut self, n: u32, data: &Arc<Vec<f32>>) -> u32 {
        let ptr = Arc::as_ptr(data) as usize;
        let key = (ptr, n);
        if let Some(&id) = self.seen_simc_ptrs.get(&key) {
            self.stats.deduped_refs += 1;
            return id;
        }

        let cached = self.cache.as_deref().and_then(|c| {
            let entry = c.sim_caches.get(&key)?;
            if entry.weak.strong_count() > 0
                && Weak::as_ptr(&entry.weak) as usize == ptr
                && entry.n == n
                && entry.data_len == data.len()
            {
                Some(entry.payload.clone())
            } else {
                None
            }
        });

        let payload = if let Some(p) = cached {
            self.stats.reused_chunks += 1;
            self.stats.reused_sim_caches += 1;
            p
        } else {
            let raw = encode_sim_cache_raw(n, data);
            let p = package_payload(raw, SUBCODEC_SIMC_V1, 0, true);
            self.stats.encoded_chunks += 1;
            self.stats.encoded_sim_caches += 1;
            if let Some(c) = self.cache.as_deref_mut() {
                c.sim_caches.insert(
                    key,
                    SimCacheEntry {
                        weak: Arc::downgrade(data),
                        n,
                        data_len: data.len(),
                        payload: p.clone(),
                    },
                );
            }
            p
        };

        let id = Self::emit_or_dedup(
            &mut self.chunks,
            &mut self.simc_by_sig,
            &mut self.next_simc_id,
            &mut self.stats,
            TAG_SIMC,
            payload,
        );
        self.seen_simc_ptrs.insert(key, id);
        id
    }
}

fn material_slots_mut(mat: &mut Material) -> [&mut TextureSlot; 7] {
    [
        &mut mat.base_tex,
        &mut mat.normal_tex,
        &mut mat.emit_tex,
        &mut mat.rough_tex,
        &mut mat.metal_tex,
        &mut mat.ao_tex,
        &mut mat.height_tex,
    ]
}

fn strip_material_blobs(
    session: &mut EncodeSession<'_>,
    attachments: &mut ManifestAttachments,
    obj_idx: usize,
    mat_slot: usize,
    mat: &mut Material,
) {
    for (tex_kind, slot) in material_slots_mut(mat).into_iter().enumerate() {
        if let Some(emb) = slot.embedded.take() {
            let blob_id = session.register_blob(&emb);
            attachments.material_blobs.push((obj_idx, mat_slot, tex_kind as u8, blob_id));
        }
    }
}

fn encode_scene_inner(scene: &Scene, cache: Option<&mut SaveCache>) -> Result<Vec<u8>, String> {
    // Cheap shallow clone: MeshRef, Shared<T>, and SimCache::data only bump Arc refcounts.
    let mut thin = scene.clone();
    let mut attachments = ManifestAttachments::default();
    let mut session = EncodeSession::new(cache);

    // 1. Panorama texture on `Scene::look`.
    if let Some(emb) = thin.look.panorama.embedded.take() {
        let blob_id = session.register_blob(&emb);
        attachments.panorama_blob = Some(blob_id);
    }

    // 2. Per-object heavy payloads.
    for (obj_idx, obj) in thin.objects.iter_mut().enumerate() {
        // 2a. Primary mesh.
        if let ObjKind::Mesh(mesh_ref) = &mut obj.kind {
            let mesh_id = session.register_mesh(mesh_ref);
            *mesh_ref = MeshRef::default();
            attachments.object_meshes.push((obj_idx, mesh_id));
        }

        // 2b. Multires subdivision levels.
        for (lvl_idx, lvl_mesh) in obj.multires.levels.iter_mut().enumerate() {
            let mesh_id = session.register_mesh(lvl_mesh);
            *lvl_mesh = MeshRef::default();
            attachments.multires_meshes.push((obj_idx, lvl_idx, mesh_id));
        }

        // 2c. Material & extra_materials embedded textures.
        strip_material_blobs(&mut session, &mut attachments, obj_idx, 0, &mut obj.material);
        for (extra_i, mat) in obj.extra_materials.iter_mut().enumerate() {
            strip_material_blobs(&mut session, &mut attachments, obj_idx, extra_i + 1, mat);
        }

        // 2d. Skin weights + inverse_bind matrices.
        if let Some(skin) = &mut obj.skin {
            if !skin.weights.is_empty() || !skin.inverse_bind.is_empty() {
                let skin_id = session.register_skin(&skin.inverse_bind, &skin.weights);
                skin.inverse_bind.clear();
                skin.weights = Shared::default();
                attachments.skins.push((obj_idx, skin_id));
            }
        }

        // 2e. Shape keys.
        if !obj.shape_keys.basis.is_empty() || !obj.shape_keys.keys.is_empty() {
            let shape_id = session.register_shape_keys(&obj.shape_keys);
            obj.shape_keys = ShapeKeyData::default();
            attachments.shapes.push((obj_idx, shape_id));
        }

        // 2f. Baked simulation cache.
        if let Some(sim_cache) = &mut obj.sim.cache {
            if !sim_cache.data.is_empty() {
                let simc_id = session.register_sim_cache(sim_cache.n, &sim_cache.data);
                sim_cache.data = Arc::new(Vec::new());
                attachments.sim_caches.push((obj_idx, simc_id));
            }
        }
    }

    // 3. Serialize & compress the thin `SCEN` JSON manifest.
    let manifest = ScenManifest {
        format: SCEN_MANIFEST_FORMAT,
        scene: thin,
        attachments,
    };
    let scen_json = serde_json::to_vec(&manifest)
        .map_err(|e| format!("atlas v2: failed to serialize SCEN manifest: {e}"))?;
    let scen_payload = package_payload(scen_json, SUBCODEC_NONE, 0, true);

    // Put `SCEN` first so readers/streamers can locate it immediately if desired.
    let mut all_chunks = Vec::with_capacity(1 + session.chunks.len());
    all_chunks.push(EmittedChunk {
        tag: TAG_SCEN,
        chunk_id: 0,
        payload: scen_payload,
    });
    all_chunks.extend(session.chunks);

    // Finalize cache bookkeeping & prune dead/stale entries.
    let stats = session.stats;
    let gen = session.generation;
    if let Some(c) = session.cache {
        c.generation = gen;
        c.last_stats = stats;
        c.prune(gen);
    }

    // 4. Write binary container: 32-byte header + aligned chunk payloads + TOC.
    let est_payload_bytes: usize = all_chunks
        .iter()
        .map(|c| c.payload.comp_bytes.len() + CHUNK_ALIGN)
        .sum();
    let mut out = Vec::with_capacity(
        HEADER_SIZE + est_payload_bytes + all_chunks.len() * TOC_ENTRY_SIZE + CHUNK_ALIGN,
    );
    out.resize(HEADER_SIZE, 0);

    let mut toc = Vec::with_capacity(all_chunks.len() * TOC_ENTRY_SIZE);
    for chunk in &all_chunks {
        pad_to_align(&mut out, CHUNK_ALIGN);
        let offset = out.len() as u64;
        let p = &chunk.payload;
        out.extend_from_slice(&p.comp_bytes);

        let flags_u32 = (p.codec as u32)
            | ((p.subcodec as u32) << 8)
            | ((p.chunk_flags as u32) << 16);
        toc.extend_from_slice(&chunk.tag);
        toc.extend_from_slice(&flags_u32.to_le_bytes());
        toc.extend_from_slice(&offset.to_le_bytes());
        toc.extend_from_slice(&p.raw_len.to_le_bytes());
        toc.extend_from_slice(&(p.comp_bytes.len() as u64).to_le_bytes());
        toc.extend_from_slice(&p.chunk_hash.to_le_bytes());
        toc.extend_from_slice(&p.crc32.to_le_bytes());
        toc.extend_from_slice(&chunk.chunk_id.to_le_bytes());
    }

    pad_to_align(&mut out, CHUNK_ALIGN);
    let toc_offset = out.len() as u64;
    let toc_crc = crc32(&toc);
    out.extend_from_slice(&toc);

    // Fill header + header CRC-32.
    out[0..8].copy_from_slice(&MAGIC_V2);
    out[8..12].copy_from_slice(&FLAG_LOSSLESS_FLOATS.to_le_bytes());
    out[12..16].copy_from_slice(&(all_chunks.len() as u32).to_le_bytes());
    out[16..24].copy_from_slice(&toc_offset.to_le_bytes());
    out[24..28].copy_from_slice(&toc_crc.to_le_bytes());
    let header_crc = crc32(&out[0..28]);
    out[28..32].copy_from_slice(&header_crc.to_le_bytes());

    Ok(out)
}

#[inline]
fn pad_to_align(buf: &mut Vec<u8>, align: usize) {
    let rem = buf.len() % align;
    if rem != 0 {
        buf.resize(buf.len() + (align - rem), 0);
    }
}

/// Encodes `scene` into the hybrid binary `.atlas` v2 format (cold encode without cache).
pub fn encode_scene_v2(scene: &Scene) -> Result<Vec<u8>, String> {
    encode_scene_inner(scene, None)
}

/// Encodes `scene` into the hybrid binary `.atlas` v2 format, reusing pre-compressed
/// binary chunks from `cache` for any unmodified `Arc`-shared payloads.
pub fn encode_scene_v2_cached(scene: &Scene, cache: &mut SaveCache) -> Result<Vec<u8>, String> {
    encode_scene_inner(scene, Some(cache))
}

// ---------------------------------------------------------------------------
// Container parsing, integrity validation & scene reconstruction
// ---------------------------------------------------------------------------

/// Validates header & Table of Contents checksums/bounds and returns chunk metadata
/// without decompressing chunk payloads.
pub fn inspect_v2(bytes: &[u8]) -> Result<ContainerSummary, String> {
    if bytes.len() < HEADER_SIZE {
        return Err("atlas v2: file too short for header".to_string());
    }
    if bytes[0..8] != MAGIC_V2 {
        return Err("atlas v2: invalid magic header".to_string());
    }
    let stored_hdr_crc = u32::from_le_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]);
    let calc_hdr_crc = crc32(&bytes[0..28]);
    if stored_hdr_crc != calc_hdr_crc {
        return Err("atlas v2: corrupt header CRC-32".to_string());
    }

    let flags = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let chunk_count = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    let toc_offset = u64::from_le_bytes(bytes[16..24].try_into().unwrap());
    let stored_toc_crc = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);

    if chunk_count > MAX_CHUNKS {
        return Err(format!("atlas v2: chunk count {chunk_count} exceeds limit"));
    }
    let toc_byte_len = (chunk_count as u64)
        .checked_mul(TOC_ENTRY_SIZE as u64)
        .ok_or_else(|| "atlas v2: TOC size overflow".to_string())?;
    if toc_offset < HEADER_SIZE as u64 {
        return Err("atlas v2: TOC offset overlaps header".to_string());
    }
    let toc_end = toc_offset
        .checked_add(toc_byte_len)
        .ok_or_else(|| "atlas v2: TOC end offset overflow".to_string())?;
    if toc_end > bytes.len() as u64 {
        return Err("atlas v2: TOC extends past end of file".to_string());
    }

    let toc_slice = &bytes[toc_offset as usize..toc_end as usize];
    if crc32(toc_slice) != stored_toc_crc {
        return Err("atlas v2: corrupt TOC CRC-32".to_string());
    }

    let mut chunks = Vec::with_capacity(chunk_count.min(MAX_PREALLOC));
    let mut total_raw = 0u64;
    for entry in toc_slice.as_chunks::<TOC_ENTRY_SIZE>().0 {
        let tag: [u8; 4] = entry[0..4].try_into().unwrap();
        let flags_u32 = u32::from_le_bytes(entry[4..8].try_into().unwrap());
        let codec = (flags_u32 & 0xFF) as u8;
        let subcodec = ((flags_u32 >> 8) & 0xFF) as u8;
        let chunk_flags = ((flags_u32 >> 16) & 0xFFFF) as u16;
        let offset = u64::from_le_bytes(entry[8..16].try_into().unwrap());
        let raw_len = u64::from_le_bytes(entry[16..24].try_into().unwrap());
        let comp_len = u64::from_le_bytes(entry[24..32].try_into().unwrap());
        let chunk_hash = u64::from_le_bytes(entry[32..40].try_into().unwrap());
        let chunk_crc = u32::from_le_bytes(entry[40..44].try_into().unwrap());
        let chunk_id = u32::from_le_bytes(entry[44..48].try_into().unwrap());

        if !matches!(codec, CODEC_RAW | CODEC_DEFLATE) {
            return Err(format!("atlas v2: unsupported chunk codec {codec}"));
        }
        if raw_len > MAX_CHUNK_RAW_BYTES {
            return Err(format!("atlas v2: chunk raw_len {raw_len} exceeds limit"));
        }
        total_raw = total_raw
            .checked_add(raw_len)
            .ok_or_else(|| "atlas v2: total uncompressed size overflow".to_string())?;
        if total_raw > MAX_TOTAL_RAW_BYTES {
            return Err("atlas v2: total uncompressed payload exceeds limit".to_string());
        }
        if offset < HEADER_SIZE as u64 {
            return Err("atlas v2: chunk offset overlaps header".to_string());
        }
        let end = offset
            .checked_add(comp_len)
            .ok_or_else(|| "atlas v2: chunk end offset overflow".to_string())?;
        if end > bytes.len() as u64 {
            return Err("atlas v2: chunk payload extends past end of file".to_string());
        }
        if codec == CODEC_RAW && comp_len != raw_len {
            return Err("atlas v2: raw chunk comp_len != raw_len".to_string());
        }

        chunks.push(ChunkInfo {
            tag,
            chunk_id,
            codec,
            subcodec,
            chunk_flags,
            offset,
            raw_len,
            comp_len,
            chunk_hash,
            crc32: chunk_crc,
        });
    }

    Ok(ContainerSummary { flags, chunks })
}

fn read_chunk_raw(bytes: &[u8], info: &ChunkInfo) -> Result<Vec<u8>, String> {
    let start = info.offset as usize;
    let end = start
        .checked_add(info.comp_len as usize)
        .ok_or_else(|| "atlas v2: chunk slice overflow".to_string())?;
    let stored = bytes
        .get(start..end)
        .ok_or_else(|| "atlas v2: chunk slice out of bounds".to_string())?;

    if crc32(stored) != info.crc32 {
        return Err(format!(
            "atlas v2: corrupt CRC-32 on chunk {:?}#{}",
            std::str::from_utf8(&info.tag).unwrap_or("????"),
            info.chunk_id
        ));
    }

    let raw = match info.codec {
        CODEC_RAW => stored.to_vec(),
        CODEC_DEFLATE => {
            let limit = usize::try_from(info.raw_len)
                .map_err(|_| "atlas v2: chunk raw_len exceeds addressable memory".to_string())?;
            miniz_oxide::inflate::decompress_to_vec_with_limit(stored, limit).map_err(|e| {
                format!(
                    "atlas v2: inflate failed on chunk {:?}#{}: {:?}",
                    std::str::from_utf8(&info.tag).unwrap_or("????"),
                    info.chunk_id,
                    e.status
                )
            })?
        }
        c => return Err(format!("atlas v2: unsupported chunk codec {c}")),
    };

    if raw.len() as u64 != info.raw_len {
        return Err(format!(
            "atlas v2: decompressed length {} != declared {}",
            raw.len(),
            info.raw_len
        ));
    }
    if fnv1a_64(&raw) != info.chunk_hash {
        return Err(format!(
            "atlas v2: content hash mismatch on chunk {:?}#{}",
            std::str::from_utf8(&info.tag).unwrap_or("????"),
            info.chunk_id
        ));
    }
    Ok(raw)
}

/// Decodes an `.atlas` v2 binary container back into a [`Scene`].
pub fn decode_scene_v2(bytes: &[u8]) -> Result<Scene, String> {
    let summary = inspect_v2(bytes)?;

    let mut scen_info: Option<ChunkInfo> = None;
    let mut mesh_chunks: HashMap<u32, MeshRef> = HashMap::new();
    let mut blob_chunks: HashMap<u32, Shared<Embedded>> = HashMap::new();
    let mut skin_chunks: HashMap<u32, DecodedSkin> = HashMap::new();
    let mut shape_chunks: HashMap<u32, ShapeKeyData> = HashMap::new();
    let mut simc_chunks: HashMap<u32, Arc<Vec<f32>>> = HashMap::new();

    for info in &summary.chunks {
        match info.tag {
            TAG_SCEN => {
                if scen_info.is_some() {
                    return Err("atlas v2: duplicate SCEN chunk".to_string());
                }
                scen_info = Some(*info);
            }
            TAG_MESH => {
                if mesh_chunks.contains_key(&info.chunk_id) {
                    return Err(format!("atlas v2: duplicate MESH chunk id {}", info.chunk_id));
                }
                let raw = read_chunk_raw(bytes, info)?;
                let mut mesh = decode_mesh_raw(&raw)?;
                mesh.fix_layers();
                if !mesh.face_materials.is_empty() && mesh.face_materials.len() != mesh.faces.len() {
                    mesh.face_materials.resize(mesh.faces.len(), 0);
                    mesh.compact_face_materials();
                }
                mesh_chunks.insert(info.chunk_id, MeshRef::new(mesh));
            }
            TAG_BLOB => {
                if blob_chunks.contains_key(&info.chunk_id) {
                    return Err(format!("atlas v2: duplicate BLOB chunk id {}", info.chunk_id));
                }
                let raw = read_chunk_raw(bytes, info)?;
                let emb = decode_blob_raw(&raw)?;
                blob_chunks.insert(info.chunk_id, Shared::new(emb));
            }
            TAG_SKIN => {
                if skin_chunks.contains_key(&info.chunk_id) {
                    return Err(format!("atlas v2: duplicate SKIN chunk id {}", info.chunk_id));
                }
                let raw = read_chunk_raw(bytes, info)?;
                let (inv_bind, weights) = decode_skin_raw(&raw)?;
                skin_chunks.insert(info.chunk_id, (inv_bind, Shared::new(weights)));
            }
            TAG_SHAP => {
                if shape_chunks.contains_key(&info.chunk_id) {
                    return Err(format!("atlas v2: duplicate SHAP chunk id {}", info.chunk_id));
                }
                let raw = read_chunk_raw(bytes, info)?;
                let sk = decode_shape_keys_raw(&raw)?;
                shape_chunks.insert(info.chunk_id, sk);
            }
            TAG_SIMC => {
                if simc_chunks.contains_key(&info.chunk_id) {
                    return Err(format!("atlas v2: duplicate SIMC chunk id {}", info.chunk_id));
                }
                let raw = read_chunk_raw(bytes, info)?;
                let data = decode_sim_cache_raw(&raw)?;
                simc_chunks.insert(info.chunk_id, Arc::new(data));
            }
            _ => {
                // Unknown future auxiliary chunks are verified for integrity and ignored gracefully.
                let _ = read_chunk_raw(bytes, info)?;
            }
        }
    }

    let scen_info = scen_info.ok_or_else(|| "atlas v2: missing SCEN manifest chunk".to_string())?;
    let scen_raw = read_chunk_raw(bytes, &scen_info)?;
    let manifest: ScenManifest = serde_json::from_slice(&scen_raw)
        .map_err(|e| format!("atlas v2: failed to parse SCEN manifest: {e}"))?;
    if manifest.format > SCEN_MANIFEST_FORMAT {
        return Err(format!(
            "atlas v2: SCEN manifest format {} is newer than supported ({SCEN_MANIFEST_FORMAT})",
            manifest.format
        ));
    }

    let mut scene = manifest.scene;
    let att = manifest.attachments;

    // 1. Re-attach panorama blob.
    if let Some(blob_id) = att.panorama_blob {
        let emb = blob_chunks
            .get(&blob_id)
            .ok_or_else(|| format!("atlas v2: missing panorama BLOB chunk {blob_id}"))?;
        scene.look.panorama.embedded = Some(emb.clone());
    }

    // 2. Re-attach primary object meshes.
    for (obj_idx, mesh_id) in att.object_meshes {
        let obj = scene
            .objects
            .get_mut(obj_idx)
            .ok_or_else(|| format!("atlas v2: object_meshes index {obj_idx} out of bounds"))?;
        let mesh_ref = mesh_chunks
            .get(&mesh_id)
            .ok_or_else(|| format!("atlas v2: missing MESH chunk {mesh_id}"))?;
        match &mut obj.kind {
            ObjKind::Mesh(slot) => *slot = mesh_ref.clone(),
            _ => {
                return Err(format!(
                    "atlas v2: object {obj_idx} has mesh attachment but is not ObjKind::Mesh"
                ))
            }
        }
    }

    // 3. Re-attach multires subdivision levels.
    for (obj_idx, lvl_idx, mesh_id) in att.multires_meshes {
        let obj = scene
            .objects
            .get_mut(obj_idx)
            .ok_or_else(|| format!("atlas v2: multires_meshes index {obj_idx} out of bounds"))?;
        let slot = obj
            .multires
            .levels
            .get_mut(lvl_idx)
            .ok_or_else(|| format!("atlas v2: multires level {lvl_idx} out of bounds"))?;
        let mesh_ref = mesh_chunks
            .get(&mesh_id)
            .ok_or_else(|| format!("atlas v2: missing multires MESH chunk {mesh_id}"))?;
        *slot = mesh_ref.clone();
    }

    // 4. Re-attach material embedded texture blobs.
    for (obj_idx, mat_slot, tex_kind, blob_id) in att.material_blobs {
        let obj = scene
            .objects
            .get_mut(obj_idx)
            .ok_or_else(|| format!("atlas v2: material_blobs index {obj_idx} out of bounds"))?;
        let mat = if mat_slot == 0 {
            &mut obj.material
        } else {
            obj.extra_materials
                .get_mut(mat_slot - 1)
                .ok_or_else(|| format!("atlas v2: extra material slot {mat_slot} out of bounds"))?
        };
        let emb = blob_chunks
            .get(&blob_id)
            .ok_or_else(|| format!("atlas v2: missing BLOB chunk {blob_id}"))?;
        let mut slots = material_slots_mut(mat);
        let tex_slot = slots
            .get_mut(tex_kind as usize)
            .ok_or_else(|| format!("atlas v2: invalid texture slot index {tex_kind}"))?;
        tex_slot.embedded = Some(emb.clone());
    }

    // 5. Re-attach skins.
    for (obj_idx, skin_id) in att.skins {
        let obj = scene
            .objects
            .get_mut(obj_idx)
            .ok_or_else(|| format!("atlas v2: skins index {obj_idx} out of bounds"))?;
        let skin = obj
            .skin
            .as_mut()
            .ok_or_else(|| format!("atlas v2: object {obj_idx} missing skin shell"))?;
        let (inv_bind, weights) = skin_chunks
            .get(&skin_id)
            .ok_or_else(|| format!("atlas v2: missing SKIN chunk {skin_id}"))?;
        skin.inverse_bind = inv_bind.clone();
        skin.weights = weights.clone();
    }

    // 6. Re-attach shape keys.
    for (obj_idx, shape_id) in att.shapes {
        let obj = scene
            .objects
            .get_mut(obj_idx)
            .ok_or_else(|| format!("atlas v2: shapes index {obj_idx} out of bounds"))?;
        let sk = shape_chunks
            .get(&shape_id)
            .ok_or_else(|| format!("atlas v2: missing SHAP chunk {shape_id}"))?;
        obj.shape_keys = sk.clone();
    }

    // 7. Re-attach baked simulation caches.
    for (obj_idx, simc_id) in att.sim_caches {
        let obj = scene
            .objects
            .get_mut(obj_idx)
            .ok_or_else(|| format!("atlas v2: sim_caches index {obj_idx} out of bounds"))?;
        let sim_cache = obj
            .sim
            .cache
            .as_mut()
            .ok_or_else(|| format!("atlas v2: object {obj_idx} missing sim.cache shell"))?;
        let data = simc_chunks
            .get(&simc_id)
            .ok_or_else(|| format!("atlas v2: missing SIMC chunk {simc_id}"))?;
        sim_cache.data = data.clone();
    }

    scene.finalize_v2_loaded()?;
    Ok(scene)
}

// ---------------------------------------------------------------------------
// Comprehensive unit tests & v1-vs-v2 benchmark
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::Interp;
    use crate::modifiers::{ModKind, Modifier};
    use crate::primitives;
    use crate::rig::{Armature, Bone, IkChain, Skin};
    use crate::scene::{Camera, Light, LightKind, Object, KEY_LOC, KEY_ROT};
    use crate::sim::{CacheKind, SimCache};
    use std::time::Instant;

    fn make_fake_png_bytes(seed: u8, size: usize) -> Vec<u8> {
        // High-entropy pseudo-PNG bytes (starts with PNG magic so realistic incompressible payload).
        let mut out = Vec::with_capacity(size);
        out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let mut x = 0x1234_5678u32 ^ (seed as u32).wrapping_mul(0x9E37_79B9);
        while out.len() < size {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            out.push((x & 0xFF) as u8);
        }
        out.truncate(size);
        out
    }

    fn build_rich_test_scene() -> Scene {
        let mut s = Scene::startup();
        s.add_collection("Characters", None);
        s.add_collection("Props", Some("Characters".into()));

        // High-res mesh with UVs, vcolors, sculpt_mask, face_materials, seams, sharp_edges, vertex_groups.
        let mut hero_mesh = primitives::uv_sphere(48, 32, 1.5);
        hero_mesh.smooth = true;
        // Add an n-gon face (pentagon) & triangle to exercise mixed valences.
        if hero_mesh.verts.len() >= 10 {
            hero_mesh.faces.push(vec![0, 1, 2, 3, 4]);
            hero_mesh.faces.push(vec![2, 5, 6]);
        }
        // Populate UVs for every face corner.
        hero_mesh.uvs = hero_mesh
            .faces
            .iter()
            .enumerate()
            .map(|(fi, f)| {
                f.iter()
                    .enumerate()
                    .map(|(k, &vi)| Vec2::new((vi % 32) as f32 / 31.0, ((fi + k) % 16) as f32 / 15.0))
                    .collect()
            })
            .collect();
        hero_mesh.vcolors = hero_mesh
            .verts
            .iter()
            .enumerate()
            .map(|(i, v)| [(v.x * 0.5 + 0.5).clamp(0.0, 1.0), (v.y * 0.5 + 0.5).clamp(0.0, 1.0), (i % 7) as f32 / 6.0, 1.0])
            .collect();
        hero_mesh.sculpt_mask = (0..hero_mesh.verts.len())
            .map(|i| if i % 5 == 0 { i as f32 / hero_mesh.verts.len() as f32 } else { 0.0 })
            .collect();
        hero_mesh.face_materials = (0..hero_mesh.faces.len())
            .map(|fi| if fi < hero_mesh.faces.len() / 2 { 0 } else { (fi % 2) as u16 + 1 })
            .collect();
        hero_mesh.seams.insert((0, 1));
        hero_mesh.seams.insert((12, 48));
        hero_mesh.seams.insert((100, 148));
        hero_mesh.sharp_edges.insert((2, 3));
        hero_mesh.sharp_edges.insert((50, 98));
        let mut vg = VertexGroup::new("Torso");
        for vi in (0..hero_mesh.verts.len()).step_by(3) {
            vg.set_weight(vi as u32, ((vi % 10) as f32 + 1.0) / 10.0);
        }
        hero_mesh.vertex_groups.push(vg);

        // Armature with bones and IK chain.
        let mut arm = Armature { bones: Vec::new(), ik: Vec::new() };
        arm.bones.push(Bone::new("Hips", Vec3::ZERO, Vec3::new(0.0, 0.0, 0.5)));
        arm.bones.push(Bone::new("Spine", Vec3::new(0.0, 0.0, 0.5), Vec3::new(0.0, 0.0, 1.2)));
        arm.bones[1].parent = Some(0);
        arm.bones.push(Bone::new("Head", Vec3::new(0.0, 0.0, 1.2), Vec3::new(0.0, 0.0, 1.7)));
        arm.bones[2].parent = Some(1);
        arm.bones.push(Bone::new("Arm_L", Vec3::new(0.2, 0.0, 1.1), Vec3::new(0.9, 0.0, 1.1)));
        arm.bones[3].parent = Some(1);
        arm.ik.push(IkChain { tip: 3, target: Vec3::new(1.0, 0.2, 1.3), chain_len: 2, enabled: true, ..Default::default() });
        let arm_id = s.add(Object::new(0, "HeroRig", ObjKind::Armature(arm.clone())));

        let weights = Skin::automatic(&hero_mesh, &arm, Mat4::IDENTITY);
        let inv_bind: Vec<Mat4> = (0..arm.bones.len())
            .map(|i| Mat4::from_translation(Vec3::new(0.0, 0.0, -(i as f32) * 0.4)))
            .collect();

        let mut hero = Object::new(0, "Hero", ObjKind::Mesh(MeshRef::new(hero_mesh.clone())));
        hero.collection = "Characters".into();
        hero.location = Vec3::new(1.25, -2.5, 0.75);
        hero.rotation = Vec3::new(10.0, -20.0, 35.0);
        hero.material.base_color = [0.9, 0.4, 0.2, 1.0];
        hero.material.metallic = 0.25;
        hero.material.roughness = 0.35;
        let tex_png = make_fake_png_bytes(1, 32 * 1024);
        let norm_png = make_fake_png_bytes(2, 16 * 1024);
        hero.material.base_tex = TextureSlot::from_path("textures/hero_albedo.png");
        hero.material.base_tex.embed_force(&tex_png, "image/png");
        hero.material.normal_tex.embed_force(&norm_png, "image/png");

        let mut extra_mat1 = Material { base_color: [0.1, 0.6, 0.9, 1.0], metallic: 0.8, ..Default::default() };
        // Reuse exact same PNG bytes on extra_mat1 to verify BLOB deduplication.
        extra_mat1.base_tex.embed_force(&tex_png, "image/png");
        let extra_mat2 = Material { base_color: [0.2, 0.8, 0.3, 1.0], emission: 2.5, ..Default::default() };
        hero.extra_materials = vec![extra_mat1, extra_mat2];

        hero.modifiers.push(Modifier {
            enabled: true,
            kind: ModKind::Subdivision { levels: 1, render_levels: Some(2) },
        });
        hero.skin = Some(Skin {
            armature: arm_id,
            inverse_bind: inv_bind,
            weights: weights.into(),
        });
        // Sparse shape keys (only ~10% of verts moved) + dense shape key (>60% moved).
        let basis = hero_mesh.verts.clone();
        hero.shape_keys.basis = basis.clone().into();
        let mut smile = basis.clone();
        for i in (0..smile.len()).step_by(10) {
            smile[i] += Vec3::new(0.02, 0.05, 0.03);
        }
        hero.shape_keys.capture(&smile, "Smile".into());
        let mut inflate = basis;
        for (i, p) in inflate.iter_mut().enumerate() {
            if i % 3 != 0 {
                *p += Vec3::new(0.01, -0.02, 0.015);
            }
        }
        hero.shape_keys.capture(&inflate, "Inflate".into());
        hero.shape_keys.keys[0].value = 0.65;
        hero.shape_keys.keys[1].value = 0.2;

        // Multires levels.
        let mut mr_mesh = primitives::cube(1.0);
        hero.multires.add(&mut mr_mesh);

        // Keyframes.
        hero.key_props(&KEY_LOC, 1.0, Interp::Bezier);
        hero.location.z += 2.0;
        hero.key_props(&KEY_LOC, 24.0, Interp::Linear);
        hero.key_props(&KEY_ROT, 12.0, Interp::Bezier);

        // Baked simulation cache (5 frames × 16 points).
        let n_pts = 16u32;
        let mut sim_data = Vec::with_capacity(5 * n_pts as usize * 3);
        for f in 0..5 {
            for p in 0..n_pts {
                sim_data.push(p as f32 * 0.1 + f as f32 * 0.02);
                sim_data.push((p as f32).sin() * 0.5);
                sim_data.push(1.0 - f as f32 * 0.05);
            }
        }
        hero.sim.cache = Some(SimCache {
            kind: CacheKind::Points,
            start: 1,
            n: n_pts,
            size: 0.08,
            data: Arc::new(sim_data),
        });

        let hero_id = s.add(hero);
        // Add a linked duplicate to verify Arc sharing across save/load.
        let dup_id = s.duplicate_linked(hero_id).unwrap();
        s.get_mut(dup_id).unwrap().location.x = 5.0;

        // Extra light & camera & panorama embedded HDR.
        let mut spot = Object::new(
            0,
            "Spot",
            ObjKind::Light(Light { kind: LightKind::Spot, color: [1.0, 0.85, 0.7], power: 500.0, spot_angle: 35.0 }),
        );
        spot.location = Vec3::new(-3.0, 4.0, 6.0);
        s.add(spot);

        let cam2 = Object::new(
            0,
            "CamClose",
            ObjKind::Camera(Camera { fov_deg: 50.0, near: 0.05, far: 250.0, dof: Default::default(), format: None }),
        );
        s.add(cam2);

        let hdr_bytes = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 2 +X 2\n\x80\x80\x80\x80\x80\x80\x80\x80".to_vec();
        s.look.panorama.embed_force(&hdr_bytes, "image/vnd.radiance");

        s
    }

    #[test]
    fn rich_scene_lossless_roundtrip_and_dedup() {
        let orig = build_rich_test_scene();
        let bytes = encode_scene_v2(&orig).unwrap();
        assert!(is_v2_bytes(&bytes));

        let summary = inspect_v2(&bytes).unwrap();
        let mesh_chunks = summary.chunks.iter().filter(|c| c.tag == TAG_MESH).count();
        let blob_chunks = summary.chunks.iter().filter(|c| c.tag == TAG_BLOB).count();
        let skin_chunks = summary.chunks.iter().filter(|c| c.tag == TAG_SKIN).count();
        let shap_chunks = summary.chunks.iter().filter(|c| c.tag == TAG_SHAP).count();
        let simc_chunks = summary.chunks.iter().filter(|c| c.tag == TAG_SIMC).count();

        // Hero + linked dup share 1 hero MESH chunk; startup cube + multires levels deduplicate cleanly.
        assert!(mesh_chunks <= 4, "expected deduplicated MESH chunks, got {mesh_chunks}");
        // tex_png reused across base_tex & extra_mat1 & dup -> only 3 unique blobs (tex_png, norm_png, hdr).
        assert_eq!(blob_chunks, 3, "expected 3 unique BLOB chunks (deduped tex_png + norm_png + hdr)");
        assert_eq!(skin_chunks, 1, "Hero and linked dup share 1 SKIN chunk");
        assert_eq!(shap_chunks, 1, "Hero and linked dup share 1 SHAP chunk");
        assert_eq!(simc_chunks, 1, "Hero and linked dup share 1 SIMC chunk");

        let back = decode_scene_v2(&bytes).unwrap();
        assert_eq!(back, orig);

        // Verify bit-exact IEEE-754 vertex, UV, vcolor, sculpt_mask, skin weight, and shape delta equality.
        let orig_hero = orig.objects.iter().find(|o| o.name == "Hero").unwrap();
        let back_hero = back.objects.iter().find(|o| o.name == "Hero").unwrap();
        let om = orig_hero.mesh().unwrap();
        let bm = back_hero.mesh().unwrap();
        for (a, b) in om.verts.iter().zip(&bm.verts) {
            assert_eq!(a.x.to_bits(), b.x.to_bits());
            assert_eq!(a.y.to_bits(), b.y.to_bits());
            assert_eq!(a.z.to_bits(), b.z.to_bits());
        }
        assert_eq!(om.faces, bm.faces);
        assert_eq!(om.uvs, bm.uvs);
        assert_eq!(om.vcolors, bm.vcolors);
        assert_eq!(om.sculpt_mask, bm.sculpt_mask);
        assert_eq!(om.face_materials, bm.face_materials);
        assert_eq!(om.seams, bm.seams);
        assert_eq!(om.sharp_edges, bm.sharp_edges);
        assert_eq!(om.vertex_groups, bm.vertex_groups);
        assert_eq!(om.smooth, bm.smooth);

        // Verify linked duplicate kept shared Arc<Mesh> across save/load.
        let back_dup = back.objects.iter().find(|o| o.name == "Hero.001").unwrap();
        assert!(Arc::ptr_eq(
            &back_hero.mesh_ref().unwrap().0,
            &back_dup.mesh_ref().unwrap().0
        ));
    }

    #[test]
    fn transparent_from_bytes_loads_v1_json_and_v2_binary() {
        let orig = build_rich_test_scene();

        // v1 JSON bytes
        let v1_bytes = orig.to_json().into_bytes();
        assert!(!is_v2_bytes(&v1_bytes));
        let from_v1 = Scene::from_bytes(&v1_bytes).unwrap();
        assert_eq!(from_v1, orig);

        // v2 binary bytes
        let v2_bytes = orig.to_bytes_v2().unwrap();
        assert!(is_v2_bytes(&v2_bytes));
        let from_v2 = Scene::from_bytes(&v2_bytes).unwrap();
        assert_eq!(from_v2, orig);
    }

    #[test]
    fn save_cache_incremental_autosave_reuses_9_of_10_meshes() {
        let mut s = Scene::default();
        let mut ids = Vec::new();
        for i in 0..10 {
            let mut m = primitives::uv_sphere(20, 12, 1.0 + i as f32 * 0.1);
            m.smooth = i % 2 == 0;
            let mut obj = Object::new(0, format!("Obj{i}"), ObjKind::Mesh(MeshRef::new(m)));
            obj.location = Vec3::new(i as f32 * 3.0, 0.0, 0.0);
            ids.push(s.add(obj));
        }

        let mut cache = SaveCache::new();

        // Cold save: all 10 meshes encoded, 0 reused.
        let bytes1 = s.to_bytes_v2_cached(&mut cache).unwrap();
        let st1 = cache.last_stats();
        assert_eq!(st1.encoded_meshes, 10);
        assert_eq!(st1.reused_meshes, 0);
        assert_eq!(st1.encoded_chunks, 10);
        assert_eq!(st1.reused_chunks, 0);
        assert_eq!(Scene::from_bytes(&bytes1).unwrap(), s);

        // Modify 1 object out of 10 (single-owner Arc::make_mut must invalidate its Weak!).
        s.get_mut(ids[4]).unwrap().mesh_mut().unwrap().verts[0] += Vec3::new(0.25, -0.5, 1.0);

        // Incremental save: 9/10 meshes reused verbatim from cache, only 1 encoded!
        let bytes2 = s.to_bytes_v2_cached(&mut cache).unwrap();
        let st2 = cache.last_stats();
        assert_eq!(st2.reused_meshes, 9, "expected 9/10 MESH chunks reused: {st2:?}");
        assert_eq!(st2.encoded_meshes, 1, "expected 1/10 MESH chunks encoded: {st2:?}");
        assert_eq!(st2.reused_chunks, 9);
        assert_eq!(st2.encoded_chunks, 1);

        let decoded2 = Scene::from_bytes(&bytes2).unwrap();
        assert_eq!(decoded2, s);

        // Third save with no edits: 10/10 reused, 0 encoded!
        let bytes3 = s.to_bytes_v2_cached(&mut cache).unwrap();
        let st3 = cache.last_stats();
        assert_eq!(st3.reused_meshes, 10);
        assert_eq!(st3.encoded_meshes, 0);
        assert_eq!(Scene::from_bytes(&bytes3).unwrap(), s);
    }

    #[test]
    fn save_cache_invalidates_mutated_shared_skin_and_shapes() {
        let mut s = build_rich_test_scene();
        let mut cache = SaveCache::new();
        let _ = s.to_bytes_v2_cached(&mut cache).unwrap();
        assert!(cache.last_stats().encoded_skins >= 1);
        assert!(cache.last_stats().encoded_shapes >= 1);
        assert!(cache.last_stats().encoded_blobs >= 1);

        // Unchanged save -> all reused.
        let _ = s.to_bytes_v2_cached(&mut cache).unwrap();
        assert_eq!(cache.last_stats().encoded_chunks, 0);
        assert!(cache.last_stats().reused_chunks >= 5);

        // Mutate a shape key slider and a skin weight in-place via Shared::deref_mut.
        let hero = s.objects.iter_mut().find(|o| o.name == "Hero").unwrap();
        hero.shape_keys.keys[0].value = 0.99;
        hero.skin.as_mut().unwrap().weights.get_mut("Hips").unwrap()[0] = 0.42;

        let bytes = s.to_bytes_v2_cached(&mut cache).unwrap();
        let st = cache.last_stats();
        assert_eq!(st.encoded_skins, 1, "mutated skin must miss cache");
        assert_eq!(st.encoded_shapes, 1, "mutated shape keys must miss cache");
        assert_eq!(st.encoded_blobs, 0, "unmodified blobs must stay cached");
        assert_eq!(st.encoded_meshes, 0, "unmodified meshes must stay cached");
        let back = Scene::from_bytes(&bytes).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn corrupt_and_malformed_inputs_return_err_without_panicking() {
        let orig = Scene::startup();
        let valid = orig.to_bytes_v2().unwrap();

        // 1. Empty and truncated headers.
        assert!(decode_scene_v2(&[]).is_err());
        assert!(decode_scene_v2(&valid[..5]).is_err());
        assert!(decode_scene_v2(&valid[..HEADER_SIZE - 1]).is_err());

        // 2. Wrong magic.
        let mut bad_magic = valid.clone();
        bad_magic[0] = b'X';
        assert!(decode_scene_v2(&bad_magic).is_err());

        // 3. Future binary version sniffed by Scene::from_bytes.
        let mut future_ver = valid.clone();
        future_ver[4] = 9;
        assert!(Scene::from_bytes(&future_ver).is_err());

        // 4. Truncated at various offsets throughout the file.
        for cut in [HEADER_SIZE, valid.len() / 2, valid.len() - 1] {
            assert!(decode_scene_v2(&valid[..cut]).is_err(), "cut at {cut} must fail");
        }

        // 5. Bit flip inside header (fails header CRC-32).
        let mut flip_hdr = valid.clone();
        flip_hdr[10] ^= 0x01;
        assert!(decode_scene_v2(&flip_hdr).is_err());

        // 6. Bit flip inside chunk payload (fails per-chunk CRC-32).
        let mut flip_body = valid.clone();
        flip_body[HEADER_SIZE + 4] ^= 0x80;
        assert!(decode_scene_v2(&flip_body).is_err());

        // 7. Bit flip inside TOC (fails TOC CRC-32).
        let mut flip_toc = valid.clone();
        let last = flip_toc.len() - 3;
        flip_toc[last] ^= 0x04;
        assert!(decode_scene_v2(&flip_toc).is_err());

        // 8. Crafted oversized chunk_count with valid header CRC.
        let mut big_count = vec![0u8; 64];
        big_count[0..8].copy_from_slice(&MAGIC_V2);
        big_count[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        big_count[16..24].copy_from_slice(&32u64.to_le_bytes());
        let hcrc = crc32(&big_count[0..28]);
        big_count[28..32].copy_from_slice(&hcrc.to_le_bytes());
        assert!(decode_scene_v2(&big_count).is_err());

        // 9. Crafted valid header + valid TOC pointing out of bounds.
        let mut oob = vec![0u8; HEADER_SIZE + TOC_ENTRY_SIZE];
        let mut fake_toc = vec![0u8; TOC_ENTRY_SIZE];
        fake_toc[0..4].copy_from_slice(&TAG_SCEN);
        fake_toc[4..8].copy_from_slice(&(CODEC_RAW as u32).to_le_bytes());
        fake_toc[8..16].copy_from_slice(&999_999u64.to_le_bytes()); // offset OOB
        fake_toc[16..24].copy_from_slice(&16u64.to_le_bytes());
        fake_toc[24..32].copy_from_slice(&16u64.to_le_bytes());
        oob[HEADER_SIZE..].copy_from_slice(&fake_toc);
        oob[0..8].copy_from_slice(&MAGIC_V2);
        oob[12..16].copy_from_slice(&1u32.to_le_bytes());
        oob[16..24].copy_from_slice(&(HEADER_SIZE as u64).to_le_bytes());
        oob[24..28].copy_from_slice(&crc32(&fake_toc).to_le_bytes());
        let hcrc = crc32(&oob[0..28]);
        oob[28..32].copy_from_slice(&hcrc.to_le_bytes());
        assert!(decode_scene_v2(&oob).is_err());

        // 10. Crafted decompression bomb (raw_len > MAX_CHUNK_RAW_BYTES) with valid CRCs.
        let mut bomb = vec![0u8; HEADER_SIZE + 8 + TOC_ENTRY_SIZE];
        let payload = [0u8; 8];
        bomb[HEADER_SIZE..HEADER_SIZE + 8].copy_from_slice(&payload);
        let mut bomb_toc = vec![0u8; TOC_ENTRY_SIZE];
        bomb_toc[0..4].copy_from_slice(&TAG_MESH);
        bomb_toc[4..8].copy_from_slice(&(CODEC_DEFLATE as u32).to_le_bytes());
        bomb_toc[8..16].copy_from_slice(&(HEADER_SIZE as u64).to_le_bytes());
        bomb_toc[16..24].copy_from_slice(&(MAX_CHUNK_RAW_BYTES + 1).to_le_bytes());
        bomb_toc[24..32].copy_from_slice(&8u64.to_le_bytes());
        bomb_toc[40..44].copy_from_slice(&crc32(&payload).to_le_bytes());
        bomb[HEADER_SIZE + 8..].copy_from_slice(&bomb_toc);
        bomb[0..8].copy_from_slice(&MAGIC_V2);
        bomb[12..16].copy_from_slice(&1u32.to_le_bytes());
        bomb[16..24].copy_from_slice(&((HEADER_SIZE + 8) as u64).to_le_bytes());
        bomb[24..28].copy_from_slice(&crc32(&bomb_toc).to_le_bytes());
        let hcrc = crc32(&bomb[0..28]);
        bomb[28..32].copy_from_slice(&hcrc.to_le_bytes());
        assert!(decode_scene_v2(&bomb).is_err());

        // 11. Invalid UTF-8 non-v2 input into Scene::from_bytes.
        assert!(Scene::from_bytes(&[0xFF, 0xFE, 0xFD]).is_err());
    }

    #[test]
    fn edge_case_meshes_and_noncanonical_base64_roundtrip() {
        // Exercise arbitrary indices (large jumps, duplicate verts, 0/1/2/300-gon, -0.0f32).
        let mut m = Mesh {
            verts: vec![
                Vec3::new(-0.0, 0.0, f32::MIN_POSITIVE),
                Vec3::new(1e20, -1e-20, std::f32::consts::PI),
                Vec3::new(-42.5, 0.125, -9999.75),
            ],
            faces: vec![
                vec![],
                vec![0],
                vec![2, 0],
                vec![0, 1, 2],
                (0..300u32).map(|i| i % 3).collect(),
                vec![u32::MAX, 0, u32::MAX - 1, 500_000],
            ],
            smooth: true,
            uvs: Vec::new(),
            sculpt_mask: vec![0.0, -0.0, 1.0],
            seams: BTreeSet::from([(0, 1), (10, 2)]),
            sharp_edges: BTreeSet::from([(0, u32::MAX)]),
            vertex_groups: vec![VertexGroup {
                name: "Test🔥".into(),
                weights: BTreeMap::from([(0, 0.5), (1000, 1.0)]),
            }],
            vcolors: vec![[0.0, -0.0, 0.5, 1.0]; 3],
            face_materials: vec![0, 0, 5, 5, 5, 2],
            rev: crate::mesh::MeshRev::next(),
        };
        let raw = encode_mesh_raw(&m);
        let back = decode_mesh_raw(&raw).unwrap();
        assert_eq!(back, m);
        assert_eq!(back.verts[0].x.to_bits(), (-0.0f32).to_bits());
        assert_eq!(back.sculpt_mask[1].to_bits(), (-0.0f32).to_bits());

        // Non-canonical Base64 (whitespace + URL-safe) must still survive bit-for-bit.
        m.faces.truncate(4);
        m.face_materials.truncate(4);
        let mut s = Scene::default();
        let mut obj = Object::new(0, "Weird", ObjKind::Mesh(MeshRef::new(m)));
        obj.material.base_tex.embedded = Some(Shared::new(Embedded::new("image/png", "SGVs\n bG8".into())));
        s.add(obj);
        let bytes = s.to_bytes_v2().unwrap();
        let decoded = Scene::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, s);
        assert_eq!(
            decoded.objects[0].material.base_tex.embedded.as_ref().unwrap().b64,
            "SGVs\n bG8"
        );
    }

    #[test]
    fn benchmark_v2_vs_v1_size_and_latency() {
        // Realistic multi-mesh + linked duplicates + rig + shape keys + embedded textures scene.
        let mut s = Scene::startup();

        // 1. Detailed character mesh (~16k verts, 16k quads, UVs, skin weights, 5 sparse shape keys).
        let mut char_mesh = primitives::uv_sphere(128, 128, 1.0);
        char_mesh.smooth = true;
        char_mesh.uvs = char_mesh
            .faces
            .iter()
            .map(|f| f.iter().map(|&vi| Vec2::new((vi % 128) as f32 / 127.0, (vi / 128) as f32 / 127.0)).collect())
            .collect();

        let mut arm = Armature { bones: Vec::new(), ik: Vec::new() };
        for i in 0..24 {
            let z = -1.0 + i as f32 * (2.0 / 24.0);
            let mut b = Bone::new(format!("Bone_{i:02}"), Vec3::new(0.0, 0.0, z), Vec3::new(0.0, 0.0, z + 0.08));
            if i > 0 {
                b.parent = Some(i - 1);
            }
            arm.bones.push(b);
        }
        let arm_id = s.add(Object::new(0, "Armature", ObjKind::Armature(arm.clone())));
        let weights = Skin::automatic(&char_mesh, &arm, Mat4::IDENTITY);

        let mut character = Object::new(0, "Character", ObjKind::Mesh(MeshRef::new(char_mesh.clone())));
        character.skin = Some(Skin {
            armature: arm_id,
            inverse_bind: vec![Mat4::IDENTITY; arm.bones.len()],
            weights: weights.into(),
        });
        let basis = char_mesh.verts.clone();
        character.shape_keys.basis = basis.clone().into();
        for k in 0..5 {
            let mut target = basis.clone();
            for i in (k..target.len()).step_by(12) {
                target[i] += Vec3::new(0.01 * (k + 1) as f32, 0.02, -0.01);
            }
            character.shape_keys.capture(&target, format!("Morph_{k}"));
        }

        // Embed 2 × 128 KB PNG textures shared across multiple objects.
        let albedo_png = make_fake_png_bytes(11, 128 * 1024);
        let normal_png = make_fake_png_bytes(22, 128 * 1024);
        character.material.base_tex.embed_force(&albedo_png, "image/png");
        character.material.normal_tex.embed_force(&normal_png, "image/png");
        s.add(character);

        // 2. One detailed prop mesh (4k verts) + 7 linked duplicates sharing the same MeshRef + texture.
        let prop_mesh = primitives::uv_sphere(64, 64, 0.5);
        let mut prop = Object::new(0, "Prop", ObjKind::Mesh(MeshRef::new(prop_mesh)));
        prop.material.base_tex.embed_force(&albedo_png, "image/png");
        let prop_id = s.add(prop);
        for i in 1..8 {
            let dup = s.duplicate_linked(prop_id).unwrap();
            s.get_mut(dup).unwrap().location = Vec3::new(i as f32 * 2.0, 3.0, 0.0);
        }

        // Measure v1 JSON save & load.
        let t0 = Instant::now();
        let v1_json = s.to_json();
        let v1_save_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let v1_size = v1_json.len();

        let t1 = Instant::now();
        let v1_back = Scene::from_json(&v1_json).unwrap();
        let v1_load_ms = t1.elapsed().as_secs_f64() * 1000.0;

        // Measure v2 cold save & load.
        let t2 = Instant::now();
        let mut cache = SaveCache::new();
        let v2_bytes = s.to_bytes_v2_cached(&mut cache).unwrap();
        let v2_save_ms = t2.elapsed().as_secs_f64() * 1000.0;
        let v2_size = v2_bytes.len();

        let t3 = Instant::now();
        let v2_back = Scene::from_bytes(&v2_bytes).unwrap();
        let v2_load_ms = t3.elapsed().as_secs_f64() * 1000.0;

        // Measure incremental dirty-chunk autosave (modify only Prop's location, 0 dirty binary chunks).
        s.get_mut(prop_id).unwrap().location.z += 0.5;
        let t4 = Instant::now();
        let v2_inc = s.to_bytes_v2_cached(&mut cache).unwrap();
        let v2_inc_ms = t4.elapsed().as_secs_f64() * 1000.0;

        assert_eq!(v1_back.objects.len(), v2_back.objects.len());
        assert_eq!(Scene::from_bytes(&v2_inc).unwrap(), s);
        assert_eq!(cache.last_stats().encoded_chunks, 0);
        assert!(cache.last_stats().reused_chunks >= 5);

        let ratio = v1_size as f64 / v2_size as f64;
        eprintln!(
            "[bench .atlas v2 vs v1] v1_size={:.2} MB, v2_size={:.2} MB ({:.1}x smaller) | \
             v1_save={:.1}ms, v2_cold_save={:.1}ms, v2_inc_save={:.1}ms | \
             v1_load={:.1}ms, v2_load={:.1}ms",
            v1_size as f64 / (1024.0 * 1024.0),
            v2_size as f64 / (1024.0 * 1024.0),
            ratio,
            v1_save_ms,
            v2_save_ms,
            v2_inc_ms,
            v1_load_ms,
            v2_load_ms,
        );
        // v2 must be substantially smaller than v1 JSON on a realistic multi-mesh + texture scene.
        assert!(
            ratio >= 5.0,
            "expected v2 to be at least 5x smaller than v1 JSON, got {ratio:.2}x ({v1_size} vs {v2_size})"
        );
    }

    #[test]
    fn fuzz_corrupt_streams_and_cache_lifecycle() {
        let rich = build_rich_test_scene();
        let mut cache = SaveCache::new();
        let valid = rich.to_bytes_v2_cached(&mut cache).unwrap();
        assert!(cache.cached_chunk_count() >= 5);
        cache.clear();
        assert_eq!(cache.cached_chunk_count(), 0);
        assert_eq!(cache.last_stats(), SaveCacheStats::default());

        // Deterministic byte-flip sweep across header, payloads, and TOC: must never panic.
        let step = (valid.len() / 64).max(1);
        for pos in (0..valid.len()).step_by(step) {
            let mut mutated = valid.clone();
            mutated[pos] ^= 0x5A;
            // Every bit flip inside header/payload/TOC must be caught cleanly (only 8-byte align padding could be harmless).
            let res = decode_scene_v2(&mutated);
            if let Ok(decoded) = res {
                assert_eq!(decoded, rich);
            }
        }

        // Feed pseudo-random junk prefixed with MAGIC_V2 directly into sub-decoders & container decoder.
        let mut rng = 0xDEAD_BEEFu64;
        for case in 0..100usize {
            let len = (case * 17) % 256;
            let mut buf = Vec::with_capacity(8 + len);
            buf.extend_from_slice(&MAGIC_V2);
            for _ in 0..len {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                buf.push((rng & 0xFF) as u8);
            }
            assert!(decode_scene_v2(&buf).is_err());
            assert!(Scene::from_bytes(&buf).is_err());
            let _ = decode_mesh_raw(&buf[8..]);
            let _ = decode_skin_raw(&buf[8..]);
            let _ = decode_shape_keys_raw(&buf[8..]);
            let _ = decode_sim_cache_raw(&buf[8..]);
            let _ = decode_blob_raw(&buf[8..]);
        }
    }
}
