//! Post-processing pipeline shared by the viewport (Material Preview) and
//! the final renders (PNG / PNG sequence / GIF / MP4).
//!
//! ```text
//!  scene ─► HDR target (RGBA16F, or encoded RGBA8 on GPUs without float
//!  │        render targets) + depth/stencil, MSAA resolved
//!  ├─► HDR stack: SSAO, SSGI, contact shadows, SSR, volumetric light,
//!  │      light shafts, Fog (#16 toon/outline)
//!  ├─► Cavity / edges  (screen-space curvature, #96)
//!  ├─► Motion blur     (velocity image: camera reprojection + moving objects)
//!  ├─► Depth of field  (post resolution, side image + blend mask; bokeh shape)
//!  ├─► Bloom           (post resolution / 2, down + up chain)
//!  ├─► Glare           (quarter resolution: stars, ghosts, haze)
//!  └─► Final: lens rain, chroma, DoF mix, bloom + lens dirt, glare, exposure,
//!      white balance, tonemap (AgX / Filmic), saturation, contrast, vignette,
//!      grain ─► LDR
//!      └─► viewport overlays (grid, outline, gizmos) ─► screen / readback
//! ```
//!
//! To add a pass: add a [`Stage`] variant, its shader + program, build it
//! in [`stack`], and run it in [`PostFx::run`]. Passes read `cur` (the
//! current HDR image) and the depth texture, and write the other ping-pong
//! image (then flip `cur`) or a side texture the final pass reads.

use crate::render::{compile, FrameDesc, Renderer};
use atlas_core::look::{Look, Quality};
use glow::HasContext;

/// Depth-of-field settings resolved for one frame.
#[derive(Clone, Copy, Debug)]
pub struct DofDesc {
    /// Focus distance (metres, along the view direction).
    pub focus: f32,
    /// Blur size factor (fraction of the target width; see `Dof::coc_factor`).
    pub coc: f32,
    /// Background blur only: nothing in front of the focus plane blurs.
    pub bg_only: bool,
}

/// What the post pipeline needs besides the scene itself.
#[derive(Clone, Debug)]
pub struct PostDesc {
    pub look: Look,
    pub quality: Quality,
    /// Multisample anti-aliasing samples for the scene image (1 = off).
    pub msaa: i32,
    /// Resolution of the blur passes relative to the image (0.25–1).
    pub post_scale: f32,
    /// World background color (linear).
    pub world: [f32; 3],
    pub transparent: bool,
    /// Seconds (scene time): animates rain and grain, same in renders.
    pub time: f32,
    pub dof: Option<DofDesc>,
    /// Size of one output pixel in target pixels (supersampling).
    pub px_scale: f32,
    /// Previous-frame motion for motion blur (`None` = nothing moves).
    pub motion: Option<MotionDesc>,
}

/// Where the camera and the objects were one frame earlier: the motion
/// blur streaks follow the difference, scaled by the shutter.
#[derive(Clone, Debug)]
pub struct MotionDesc {
    pub prev_vp: atlas_core::glam::Mat4,
    /// Model matrix of every `FrameDesc::items` entry one frame earlier.
    pub prev_models: Vec<atlas_core::glam::Mat4>,
}

/// The ordered post stack for a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Ao,
    Cavity,
    Ssgi,
    Contact,
    Ssr,
    Volumetric,
    Shafts,
    Fog,
    Motion,
    Dof,
    Bloom,
    Glare,
}

pub fn stack(p: &PostDesc) -> Vec<Stage> {
    let l = &p.look;
    let mut s = Vec::new();
    let b = atlas_core::lens::budget(p.quality);
    if l.ao { s.push(Stage::Ao); }
    if l.ssgi { s.push(Stage::Ssgi); }
    if l.contact_shadows { s.push(Stage::Contact); }
    if l.ssr { s.push(Stage::Ssr); }
    if l.volumetric { s.push(Stage::Volumetric); }
    if l.lens.cavity && b.cavity { s.push(Stage::Cavity); }
    if l.shafts { s.push(Stage::Shafts); }
    if l.fog {
        s.push(Stage::Fog);
    }
    if l.lens.motion_blur && b.motion_blur && p.motion.is_some() {
        s.push(Stage::Motion);
    }
    if p.dof.is_some() {
        s.push(Stage::Dof);
    }
    if l.bloom {
        s.push(Stage::Bloom);
    }
    if l.lens.glare && b.glare {
        s.push(Stage::Glare);
    }
    s
}

/// Penumbra growth per unit of shadow depth for a light of `degrees` size
/// (0 = fixed filter). For a sun's orthographic map the radius cancels:
/// `world width = 2r`, `world depth = 4r`, so `uv = Δz · 2·tan(size)`.
pub fn soft_shadow_k(degrees: f32) -> f32 {
    if degrees < 0.05 { 0.0 } else { 2.0 * degrees.clamp(0.05, 20.0).to_radians().tan() }
}

const FULL_VS: &str = r#"
out vec2 v_uv;
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    v_uv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
"#;

/// Shared by every post fragment shader (after `#define ENC 0|1`).
const COMMON: &str = r#"
#ifdef GL_ES
precision highp sampler2D;
#endif
in vec2 v_uv;
out vec4 o_color;
// HDR images are float, or (ENC 1) squeezed into 0..1 for RGBA8 targets.
vec3 dec(vec3 c) {
#if ENC
    c = pow(c, vec3(2.2));
    return c / max(vec3(1.0) - c, vec3(1e-3));
#else
    return c;
#endif
}
vec3 enc(vec3 c) {
    c = max(c, vec3(0.0));
#if ENC
    return pow(c / (vec3(1.0) + c), vec3(1.0 / 2.2));
#else
    return c;
#endif
}
float hash12(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}
"#;

const AO_FS: &str = r#"
uniform highp sampler2D u_depth;
uniform mat4 u_inv_proj;
uniform mat4 u_proj;
uniform vec2 u_px;
uniform float u_radius;
uniform float u_strength;
uniform int u_n;
vec3 position(vec2 uv) {
    vec4 p = u_inv_proj * vec4(uv*2.0-1.0,texture(u_depth,uv).r*2.0-1.0,1.0);
    return p.xyz / p.w;
}
void main() {
    if (texture(u_depth,v_uv).r >= 0.999999) { o_color=vec4(1.0); return; }
    vec3 p = position(v_uv);
    vec3 dx=position(v_uv+vec2(u_px.x,0.0))-p;
    vec3 dy=position(v_uv+vec2(0.0,u_px.y))-p;
    vec3 n=normalize(cross(dx,dy));
    if(dot(n,-p)<0.0) n=-n;
    float blocked=0.0;
    float divisor = u_proj[3][3] > 0.5 ? 1.0 : max(abs(p.z),0.01);
    vec2 scale = min(vec2(0.2),vec2(abs(u_proj[0][0]),abs(u_proj[1][1]))*u_radius/divisor*0.5);
    for(int i=0;i<16;i++) {
        if(i>=u_n) break;
        float a=float(i)*2.399963;
        float r=sqrt((float(i)+0.5)/float(u_n));
        vec2 uv=v_uv+vec2(cos(a),sin(a))*scale*r;
        if(any(lessThan(uv,vec2(0.0)))||any(greaterThan(uv,vec2(1.0)))) continue;
        vec3 delta=position(uv)-p;
        float dist=length(delta);
        blocked += max(dot(n,delta/max(dist,0.0001))-0.08,0.0)*(1.0-smoothstep(u_radius*0.5,u_radius,dist));
    }
    float ao=clamp(1.0-u_strength*blocked*3.0/float(u_n),0.0,1.0);
    o_color=vec4(ao,ao,ao,1.0);
}
"#;
/// View-space position helper shared by the screen-space effects below.
/// Reflections: march the mirror ray through the depth buffer; misses keep
/// the surface (its sky/panorama reflection is already in the material).
const SSR_FS: &str = r#"
uniform sampler2D u_src;
uniform highp sampler2D u_depth;
uniform mat4 u_proj;
uniform mat4 u_inv_proj;
uniform vec2 u_px;
uniform float u_strength;
uniform float u_maxdist;
uniform int u_steps;
vec3 position(vec2 uv) {
    vec4 p = u_inv_proj * vec4(uv*2.0-1.0,texture(u_depth,uv).r*2.0-1.0,1.0);
    return p.xyz / p.w;
}
vec3 normal_at(vec3 p) {
    vec3 dx = position(v_uv+vec2(u_px.x,0.0)) - p;
    vec3 dx2 = p - position(v_uv-vec2(u_px.x,0.0));
    vec3 dy = position(v_uv+vec2(0.0,u_px.y)) - p;
    vec3 dy2 = p - position(v_uv-vec2(0.0,u_px.y));
    if (dot(dx2,dx2) < dot(dx,dx)) dx = dx2;
    if (dot(dy2,dy2) < dot(dy,dy)) dy = dy2;
    return normalize(cross(dx,dy));
}
void main() {
    vec4 s = texture(u_src, v_uv);
    float d0 = texture(u_depth, v_uv).r;
    if (d0 >= 0.999999 || u_strength <= 0.0) { o_color = s; return; }
    vec3 p = position(v_uv);
    vec3 n = normal_at(p);
    bool ortho = u_proj[3][3] > 0.5;
    vec3 v = ortho ? vec3(0.0,0.0,-1.0) : normalize(p);
    if (dot(n, v) > 0.0) n = -n;
    float cosv = clamp(-dot(n, v), 0.0, 1.0);
    // Schlick-style weight: grazing angles reflect most, like real gloss.
    float fres = 0.05 + 0.95 * pow(1.0 - cosv, 4.0);
    vec3 r = reflect(v, n);
    float away = smoothstep(0.35, -0.05, r.z); // rays back to the camera are unseen
    if (fres * away < 0.004) { o_color = s; return; }
    float len = u_maxdist;
    float stepl = len / float(u_steps);
    float jitter = hash12(gl_FragCoord.xy);
    float thick = max(0.15, stepl * 2.5);
    vec3 hit = vec3(0.0);
    bool found = false;
    float t = stepl * (0.3 + 0.7 * jitter);
    vec3 prev = p;
    float prev_t = 0.0;
    for (int i = 0; i < 64; i++) {
        if (i >= u_steps) break;
        vec3 q = p + r * t;
        vec4 c = u_proj * vec4(q, 1.0);
        if (c.w <= 0.0001) break;
        vec2 uv = c.xy / c.w * 0.5 + 0.5;
        if (any(lessThan(uv, vec2(0.0))) || any(greaterThan(uv, vec2(1.0)))) break;
        float sd = texture(u_depth, uv).r;
        if (sd < 0.999999) {
            vec3 sp = position(uv);
            float diff = sp.z - q.z; // > 0: the ray is behind the surface
            if (diff > 0.0 && diff < thick) {
                // refine between the last two steps
                float lo = prev_t, hi = t;
                for (int k = 0; k < 5; k++) {
                    float mid = 0.5 * (lo + hi);
                    vec3 qm = p + r * mid;
                    vec4 cm = u_proj * vec4(qm, 1.0);
                    vec2 um = cm.xy / cm.w * 0.5 + 0.5;
                    if (position(um).z - qm.z > 0.0) hi = mid; else lo = mid;
                }
                vec3 qh = p + r * hi;
                vec4 ch = u_proj * vec4(qh, 1.0);
                hit = vec3(ch.xy / ch.w * 0.5 + 0.5, hi);
                found = true;
                break;
            }
        }
        prev_t = t;
        t += stepl * (1.0 + 0.04 * float(i));
    }
    if (!found) { o_color = s; return; }
    vec2 edge = min(hit.xy, 1.0 - hit.xy);
    float fade = smoothstep(0.0, 0.1, min(edge.x, edge.y)) * (1.0 - smoothstep(0.6, 1.0, hit.z / len));
    vec3 refl = dec(texture(u_src, hit.xy).rgb);
    float w = clamp(fres * away * fade * u_strength, 0.0, 1.0);
    o_color = vec4(enc(mix(dec(s.rgb), refl, w)), s.a);
}
"#;

/// Short screen-space rays toward the light: contact shadows.
const CONTACT_FS: &str = r#"
uniform sampler2D u_src;
uniform highp sampler2D u_depth;
uniform mat4 u_proj;
uniform mat4 u_inv_proj;
uniform vec2 u_px;
uniform vec4 u_light;   // view space: xyz position or direction toward light, w 1 = position
uniform float u_len;
uniform float u_strength;
uniform int u_steps;
vec3 position(vec2 uv) {
    vec4 p = u_inv_proj * vec4(uv*2.0-1.0,texture(u_depth,uv).r*2.0-1.0,1.0);
    return p.xyz / p.w;
}
void main() {
    vec4 s = texture(u_src, v_uv);
    float d0 = texture(u_depth, v_uv).r;
    if (d0 >= 0.999999 || u_strength <= 0.0) { o_color = s; return; }
    vec3 p = position(v_uv);
    vec3 l = u_light.w > 0.5 ? normalize(u_light.xyz - p) : normalize(u_light.xyz);
    vec3 dx = position(v_uv+vec2(u_px.x,0.0)) - p;
    vec3 dy = position(v_uv+vec2(0.0,u_px.y)) - p;
    vec3 n = normalize(cross(dx,dy));
    if (dot(n, -p) < 0.0 && u_proj[3][3] < 0.5) n = -n;
    float facing = smoothstep(0.0, 0.25, dot(n, l));
    float stepl = u_len / float(u_steps);
    float thick = max(0.04, stepl * 3.0);
    float jitter = hash12(gl_FragCoord.xy);
    float occ = 0.0;
    float t = stepl * (0.4 + jitter);
    for (int i = 0; i < 24; i++) {
        if (i >= u_steps) break;
        vec3 q = p + l * t + n * (0.02 + 0.004 * abs(p.z));
        vec4 c = u_proj * vec4(q, 1.0);
        if (c.w <= 0.0001) break;
        vec2 uv = c.xy / c.w * 0.5 + 0.5;
        if (any(lessThan(uv, vec2(0.0))) || any(greaterThan(uv, vec2(1.0)))) break;
        if (texture(u_depth, uv).r < 0.999999) {
            float diff = position(uv).z - q.z;
            if (diff > 0.02 + 0.35 * t + 0.004 * abs(p.z) && diff < thick + t) { occ = 1.0 - t / u_len * 0.5; break; }
        }
        t += stepl;
    }
    // Only the direct light is shadowed: keep a floor so ambient stays.
    float k = occ * u_strength * facing;
    o_color = vec4(enc(dec(s.rgb) * (1.0 - 0.85 * k)), s.a);
}
"#;

/// Half-resolution one-bounce color bleeding from nearby lit surfaces.
const GI_FS: &str = r#"
uniform sampler2D u_src;
uniform highp sampler2D u_depth;
uniform mat4 u_proj;
uniform mat4 u_inv_proj;
uniform vec2 u_px;
uniform float u_radius;
uniform int u_n;
vec3 position(vec2 uv) {
    vec4 p = u_inv_proj * vec4(uv*2.0-1.0,texture(u_depth,uv).r*2.0-1.0,1.0);
    return p.xyz / p.w;
}
void main() {
    if (texture(u_depth,v_uv).r >= 0.999999) { o_color=vec4(0.0); return; }
    vec3 p = position(v_uv);
    vec3 dx=position(v_uv+vec2(u_px.x,0.0))-p;
    vec3 dy=position(v_uv+vec2(0.0,u_px.y))-p;
    vec3 n=normalize(cross(dx,dy));
    if(dot(n,-p)<0.0) n=-n;
    float divisor = u_proj[3][3] > 0.5 ? 1.0 : max(abs(p.z),0.01);
    vec2 scale = min(vec2(0.25),vec2(abs(u_proj[0][0]),abs(u_proj[1][1]))*u_radius/divisor*0.5);
    float rot = hash12(gl_FragCoord.xy) * 6.2831853;
    vec3 sum = vec3(0.0);
    for (int i=0;i<16;i++) {
        if (i>=u_n) break;
        float a=float(i)*2.399963+rot;
        float r=sqrt((float(i)+0.5)/float(u_n));
        vec2 uv=v_uv+vec2(cos(a),sin(a))*scale*r;
        if(any(lessThan(uv,vec2(0.0)))||any(greaterThan(uv,vec2(1.0)))) continue;
        if (texture(u_depth,uv).r >= 0.999999) continue;
        vec3 delta=position(uv)-p;
        float dist=length(delta);
        vec3 dir=delta/max(dist,1e-4);
        // The neighbor must face us and lie in front of our surface.
        float w = max(dot(n,dir),0.0) * (1.0-smoothstep(u_radius*0.4,u_radius,dist));
        vec3 c = dec(texture(u_src,uv).rgb);
        sum += min(c, vec3(4.0)) * w;
    }
    o_color = vec4(sum / float(u_n), 1.0);
}
"#;
const GI_MIX_FS: &str = r#"
uniform sampler2D u_src;
uniform sampler2D u_gi;
uniform highp sampler2D u_depth;
uniform vec2 u_px;
uniform float u_strength;
void main() {
    vec4 s = texture(u_src, v_uv);
    float d = texture(u_depth, v_uv).r;
    vec3 sum = vec3(0.0); float weights = 0.0;
    for (int y=-1;y<=1;y++) for (int x=-1;x<=1;x++) {
        vec2 uv = v_uv + vec2(x,y)*u_px;
        float w = exp(-abs(texture(u_depth,uv).r-d)*2000.0);
        sum += texture(u_gi,uv).rgb * w; weights += w;
    }
    vec3 gi = sum / max(weights, 1e-4);
    vec3 c = dec(s.rgb);
    // Bounce light is tinted by the receiving surface's own color.
    o_color = vec4(enc(c + c * gi * u_strength * 1.5), s.a);
}
"#;

/// Fog lit by the shadow-casting light: march from the camera to the
/// surface, adding in-scattered light wherever the shadow map sees the sun.
const VOLUME_FS: &str = r#"
uniform sampler2D u_src;
uniform highp sampler2D u_depth;
uniform highp sampler2D u_shadow;
uniform mat4 u_inv_vp;
uniform mat4 u_shadow_vp;
uniform int u_has_shadow;
uniform vec3 u_cam;
uniform vec4 u_light;      // world: xyz direction toward / position of light, w 1 = position
uniform vec3 u_light_color;
uniform vec3 u_ldir;       // spot axis (world), unused for suns
uniform float u_cone;      // cos of half angle; < -1 means none
uniform float u_density;
uniform float u_g;
uniform float u_maxdist;
uniform int u_steps;
float phase(float c) {
    float g2 = u_g * u_g;
    return (1.0 - g2) / (12.566371 * pow(1.0 + g2 - 2.0 * u_g * c, 1.5));
}
void main() {
    vec4 s = texture(u_src, v_uv);
    float d = texture(u_depth, v_uv).r;
    if (d >= 0.999999 && s.a < 0.5) { o_color = s; return; }
    vec4 wp = u_inv_vp * vec4(v_uv * 2.0 - 1.0, d * 2.0 - 1.0, 1.0);
    vec3 end = wp.xyz / wp.w;
    vec3 ray = end - u_cam;
    float dist = length(ray);
    vec3 dir = ray / max(dist, 1e-4);
    if (d >= 0.999999) dist = u_maxdist;
    dist = min(dist, u_maxdist);
    float stepl = dist / float(u_steps);
    float t = stepl * hash12(gl_FragCoord.xy);
    vec3 scatter = vec3(0.0);
    float trans = 1.0;
    for (int i = 0; i < 48; i++) {
        if (i >= u_steps) break;
        vec3 q = u_cam + dir * t;
        vec3 l = u_light.w > 0.5 ? normalize(u_light.xyz - q) : normalize(u_light.xyz);
        float vis = 1.0;
        if (u_has_shadow == 1) {
            vec4 sq = u_shadow_vp * vec4(q, 1.0);
            vec3 sp = sq.xyz / sq.w * 0.5 + 0.5;
            if (sq.w > 0.0 && all(greaterThanEqual(sp, vec3(0.0))) && all(lessThanEqual(sp, vec3(1.0))))
                vis = sp.z - 0.003 <= texture(u_shadow, sp.xy).r ? 1.0 : 0.0;
        }
        float atten = 1.0;
        if (u_light.w > 0.5) {
            float r2 = dot(u_light.xyz - q, u_light.xyz - q);
            atten = 1.0 / (1.0 + r2 * 0.02);
            if (u_cone > -1.0) atten *= smoothstep(u_cone, mix(u_cone, 1.0, 0.25), dot(-l, normalize(u_ldir)));
        }
        scatter += trans * vis * atten * phase(dot(dir, l)) * u_density * stepl * u_light_color * 12.566371;
        trans *= exp(-u_density * stepl);
        t += stepl;
    }
    o_color = vec4(enc(dec(s.rgb) * trans + scatter), s.a);
}
"#;

const AO_MIX_FS: &str = r#"
uniform sampler2D u_src;
uniform sampler2D u_ao;
uniform highp sampler2D u_depth;
uniform vec2 u_px;
void main() {
    vec4 s=texture(u_src,v_uv);
    float d=texture(u_depth,v_uv).r;
    float sum=0.0, weights=0.0;
    for(int y=-1;y<=1;y++) for(int x=-1;x<=1;x++) {
        vec2 uv=v_uv+vec2(x,y)*u_px;
        float w=exp(-abs(texture(u_depth,uv).r-d)*2000.0);
        sum+=texture(u_ao,uv).r*w; weights+=w;
    }
    o_color=vec4(enc(dec(s.rgb)*sum/max(weights,0.0001)),s.a);
}
"#;
const SHAFT_FS: &str = r#"
uniform sampler2D u_src;
uniform highp sampler2D u_depth;
uniform vec2 u_light_uv;
uniform vec3 u_light_color;
uniform float u_amount;
void main() {
    vec4 s=texture(u_src,v_uv);
    vec2 step_uv=(u_light_uv-v_uv)/24.0;
    vec2 uv=v_uv;
    float sum=0.0;
    float decay=1.0;
    for(int i=0;i<24;i++) {
        uv+=step_uv;
        if(all(greaterThanEqual(uv,vec2(0.0)))&&all(lessThanEqual(uv,vec2(1.0))))
            sum+=step(0.999999,texture(u_depth,uv).r)*decay;
        decay*=0.96;
    }
    float radial=exp(-length(v_uv-u_light_uv)*2.0);
    o_color=vec4(enc(dec(s.rgb)+u_light_color*u_amount*sum/24.0*radial*s.a),s.a);
}
"#;

const FOG_FS: &str = r#"
uniform sampler2D u_src;
uniform highp sampler2D u_depth;
uniform mat4 u_inv_vp;
uniform vec3 u_cam;
uniform vec3 u_fog_col;
uniform vec4 u_fog; // density, start, height, falloff
void main() {
    vec4 s = texture(u_src, v_uv);
    float d = texture(u_depth, v_uv).r;
    bool bg = d >= 0.999999;
    if (bg && s.a < 0.5) { o_color = s; return; } // transparent background
    vec4 wp = u_inv_vp * vec4(v_uv * 2.0 - 1.0, d * 2.0 - 1.0, 1.0);
    vec3 ray = wp.xyz / wp.w - u_cam;
    float dist = length(ray);
    if (bg) { ray = ray / max(dist, 1e-4) * 1000.0; dist = 1000.0; }
    float start = min(u_fog.y, dist);
    float de = dist - start;
    float hf = 1.0;
    if (u_fog.w > 0.0) {
        float za = u_cam.z + ray.z * (start / max(dist, 1e-4)) - u_fog.z;
        float zb = u_cam.z + ray.z - u_fog.z;
        float f = u_fog.w;
        float ea = exp(-f * clamp(za, -4.0, 60.0));
        float eb = exp(-f * clamp(zb, -4.0, 60.0));
        hf = abs(zb - za) > 1e-3 ? (ea - eb) / (f * (zb - za)) : ea;
        hf = clamp(hf, 0.0, 1.0);
    }
    float amount = 1.0 - exp(-u_fog.x * de * hf);
    o_color = vec4(enc(mix(dec(s.rgb), u_fog_col, amount)), s.a);
}
"#;

const DOF_FS: &str = r#"
uniform sampler2D u_src;
uniform highp sampler2D u_depth;
uniform mat4 u_inv_proj;
uniform vec3 u_dof; // focus, blur factor, max blur (fractions of the width)
uniform vec2 u_px;  // one texel of this pass
uniform float u_aspect;
uniform int u_n;
// Bokeh: aperture blades (0 = round), rotation, cat-eye, color fringe, bright-point boost.
uniform int u_blades;
uniform float u_rot;
uniform float u_cat;
uniform float u_ab;
uniform float u_hl;
uniform float u_bg; // 1 = background blur: only what is behind the focus plane
vec2 coc_z(vec2 uv) {
    float d = texture(u_depth, uv).r;
    vec4 v = u_inv_proj * vec4(uv * 2.0 - 1.0, d * 2.0 - 1.0, 1.0);
    float z = max(-v.z / v.w, 1e-3);
    float dz = u_bg > 0.5 ? max(z - u_dof.x, 0.0) : abs(z - u_dof.x);
    return vec2(min(u_dof.y * dz / z, u_dof.z), z);
}
// Radius of the aperture polygon at an angle (circumradius 1).
float poly(float a) {
    if (u_blades < 3) return 1.0;
    float n = float(u_blades);
    float sec = 6.2831853 / n;
    float t = mod(a - u_rot, sec) - sec * 0.5;
    return cos(3.14159265 / n) / cos(t);
}
float boost(vec3 c) {
    return 1.0 + u_hl * clamp(dot(c, vec3(0.2126, 0.7152, 0.0722)) - 1.0, 0.0, 3.0);
}
void main() {
    vec2 c0 = coc_z(v_uv);
    vec3 first = dec(texture(u_src, v_uv).rgb);
    float w0 = boost(first);
    vec3 sum = first * w0;
    float wsum = w0;
    float near = 0.0;
    float rmax = u_dof.z * 0.5;
    // Position in the frame (0 centre, 1 corner) for the cat-eye clipping.
    vec2 cc = (v_uv - 0.5) * vec2(u_aspect, 1.0);
    float radial = length(cc) / (0.5 * sqrt(u_aspect * u_aspect + 1.0));
    vec2 cdir = length(cc) > 1e-5 ? normalize(cc) : vec2(1.0, 0.0);
    float shift = clamp(u_cat * radial * 1.1, 0.0, 1.5);
    for (int i = 0; i < 96; i++) {
        if (i >= u_n) break;
        float fi = float(i) + 0.5;
        // A different spin per pixel turns the sample pattern into fine noise instead of visible dots.
        float a = fi * 2.39996 + 6.2831853 * fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
        float pr = sqrt(fi / float(u_n)) * poly(a);
        vec2 q = vec2(cos(a), sin(a)) * pr;
        float open = 1.0;
        if (u_cat > 0.0) {
            vec2 e = q - cdir * shift;
            open = dot(e, e) <= 1.0 ? 1.0 : 0.0;
        }
        float r = pr * rmax;
        vec2 uv = v_uv + vec2(q.x, q.y * u_aspect) * rmax;
        vec2 cs = coc_z(uv);
        // Things behind cannot blur over something sharper in front.
        float c = cs.y > c0.y ? min(cs.x, c0.x) : cs.x;
        float w = clamp((c * 0.5 - r) / u_px.x + 1.0, 0.0, 1.0) * open;
        vec3 col = dec(texture(u_src, uv).rgb);
        if (u_ab > 0.0 && w > 0.0) {
            vec2 off = uv - v_uv;
            col.r = dec(texture(u_src, v_uv + off * (1.0 + u_ab * 0.2)).rgb).r;
            col.b = dec(texture(u_src, v_uv + off * (1.0 - u_ab * 0.2)).rgb).b;
        }
        w *= boost(col);
        sum += col * w;
        wsum += w;
        if (cs.y < c0.y) near += w;
    }
    float mixf = max(smoothstep(1.0, 3.0, c0.x / u_px.x), clamp(near / (float(u_n) * 0.25), 0.0, 1.0));
    o_color = vec4(enc(sum / wsum), mixf);
}
"#;

const CAVITY_FS: &str = r#"
uniform sampler2D u_src;
uniform highp sampler2D u_depth;
uniform mat4 u_inv_proj;
uniform vec2 u_px;
uniform float u_rad; // pixels
uniform vec2 u_k;    // cavity, edge strength
vec3 position(vec2 uv) {
    vec4 p = u_inv_proj * vec4(uv * 2.0 - 1.0, texture(u_depth, uv).r * 2.0 - 1.0, 1.0);
    return p.xyz / p.w;
}
// Sine of the angle between the surface and the neighbour: 0 flat,
// positive when the neighbour sits in front of it (a crease).
float bend(vec3 p, vec3 n, vec2 uv, float step_len) {
    if (any(lessThan(uv, vec2(0.0))) || any(greaterThan(uv, vec2(1.0)))) return 0.0;
    vec3 q = position(uv) - p;
    float d = length(q);
    if (abs(dot(q, vec3(0.0, 0.0, 1.0))) > 3.0 * step_len || d < 1e-5) return 0.0; // silhouette
    return clamp(dot(n, q) / d, -1.0, 1.0);
}
void main() {
    vec4 s = texture(u_src, v_uv);
    if (texture(u_depth, v_uv).r >= 0.999999) { o_color = s; return; }
    vec3 p = position(v_uv);
    vec3 dx = position(v_uv + vec2(u_px.x, 0.0)) - p;
    vec3 dy = position(v_uv + vec2(0.0, u_px.y)) - p;
    vec3 n = normalize(cross(dx, dy));
    if (dot(n, -p) < 0.0) n = -n;
    float step_len = max(length(dx), length(dy)) * u_rad;
    vec2 o = u_px * u_rad;
    float c = bend(p, n, v_uv + vec2(o.x, 0.0), step_len) + bend(p, n, v_uv - vec2(o.x, 0.0), step_len)
            + bend(p, n, v_uv + vec2(0.0, o.y), step_len) + bend(p, n, v_uv - vec2(0.0, o.y), step_len);
    c *= 0.25;
    float cav = clamp(c * 3.0, 0.0, 1.0);
    float edge = clamp(-c * 3.0, 0.0, 1.0);
    float k = clamp(1.0 - u_k.x * cav + u_k.y * 0.7 * edge, 0.0, 2.0);
    o_color = vec4(enc(dec(s.rgb) * k), s.a);
}
"#;

const VEL_CAM_FS: &str = r#"
uniform highp sampler2D u_depth;
uniform mat4 u_inv_vp;
uniform mat4 u_prev_vp;
void main() {
    float d = texture(u_depth, v_uv).r;
    vec4 wp = u_inv_vp * vec4(v_uv * 2.0 - 1.0, d * 2.0 - 1.0, 1.0);
    wp /= wp.w;
    vec4 pc = u_prev_vp * wp;
    vec2 v = vec2(0.0);
    if (pc.w > 1e-5) v = v_uv - (pc.xy / pc.w * 0.5 + 0.5);
    o_color = vec4(v, 0.0, 1.0);
}
"#;

pub const VEL_VS: &str = r#"
layout(location=0) in vec3 a_pos;
uniform mat4 u_mvp;
uniform mat4 u_prev_mvp;
out vec4 v_cur;
out vec4 v_prev;
void main() {
    v_cur = u_mvp * vec4(a_pos, 1.0);
    v_prev = u_prev_mvp * vec4(a_pos, 1.0);
    gl_Position = v_cur;
    gl_Position.z -= 1e-4 * gl_Position.w;
}
"#;
pub const VEL_FS: &str = r#"
in vec4 v_cur;
in vec4 v_prev;
out vec4 o_color;
void main() {
    vec2 v = vec2(0.0);
    if (v_prev.w > 1e-5 && v_cur.w > 1e-5) v = (v_cur.xy / v_cur.w - v_prev.xy / v_prev.w) * 0.5;
    o_color = vec4(v, 0.0, 1.0);
}
"#;

const MOTION_FS: &str = r#"
uniform sampler2D u_src;
uniform sampler2D u_vel;
uniform float u_shutter; // fraction of the frame the shutter is open
uniform float u_maxlen;  // longest streak (fraction of the image)
uniform int u_n;
float ign(vec2 p) { return fract(52.9829189 * fract(dot(p, vec2(0.06711056, 0.00583715)))); }
void main() {
    vec2 v = texture(u_vel, v_uv).xy * u_shutter;
    float len = length(v);
    if (len > u_maxlen) { v *= u_maxlen / len; len = u_maxlen; }
    vec4 s0 = texture(u_src, v_uv);
    if (len < 0.0005) { o_color = s0; return; }
    float j = ign(gl_FragCoord.xy);
    vec4 sum = vec4(dec(s0.rgb), s0.a);
    float wsum = 1.0;
    for (int i = 0; i < 24; i++) {
        if (i >= u_n) break;
        float t = (float(i) + j) / float(u_n) - 0.5;
        vec2 uv = clamp(v_uv + v * t, vec2(0.0), vec2(1.0));
        // Things that hardly move do not smear over the moving surface.
        float sl = length(texture(u_vel, uv).xy * u_shutter);
        float w = clamp(sl / len * 1.5, 0.0, 1.0) + 0.05;
        vec4 c = texture(u_src, uv);
        sum += vec4(dec(c.rgb), c.a) * w;
        wsum += w;
    }
    sum /= wsum;
    o_color = vec4(enc(sum.rgb), sum.a);
}
"#;

const GLARE_PRE_FS: &str = r#"
uniform sampler2D u_src;
uniform vec2 u_step; // spacing of the 4x4 taps (uv)
uniform float u_thr;
void main() {
    vec3 acc = vec3(0.0);
    for (int y = 0; y < 4; y++) for (int x = 0; x < 4; x++) {
        vec3 c = min(dec(texture(u_src, v_uv + (vec2(x, y) - 1.5) * u_step).rgb), vec3(80.0));
        float m = max(c.r, max(c.g, c.b));
        acc += c * (max(m - u_thr, 0.0) / max(m, 1e-4));
    }
    o_color = vec4(enc(acc / 16.0), 1.0);
}
"#;

const GLARE_FS: &str = r#"
uniform sampler2D u_src; // thresholded bright lights, quarter resolution
uniform vec3 u_k;        // star, ghosts, haze strength (already times intensity)
uniform int u_lines;     // star spike lines (each reaches both ways)
uniform int u_taps;
uniform int u_ghosts;
uniform float u_len;     // spike length (fraction of the width)
uniform float u_aspect;
vec3 srcl(vec2 uv, float lod) {
    if (any(lessThan(uv, vec2(0.0))) || any(greaterThan(uv, vec2(1.0)))) return vec3(0.0);
    return dec(textureLod(u_src, uv, lod).rgb);
}
vec3 src(vec2 uv) { return srcl(uv, 0.7); }
void main() {
    vec3 total = vec3(0.0);
    if (u_k.x > 0.0) {
        vec3 star = vec3(0.0);
        for (int l = 0; l < 4; l++) {
            if (l >= u_lines) break;
            float a = (float(l) + 0.5) * 3.14159265 / float(u_lines) + 0.3927;
            vec2 dir = vec2(cos(a), sin(a) * u_aspect);
            for (int i = 1; i <= 18; i++) {
                if (i > u_taps) break;
                float t = float(i) / float(u_taps);
                float w = exp(-3.2 * t) * (1.0 - t);
                vec2 o = dir * t * u_len;
                star += (src(v_uv + o) + src(v_uv - o)) * w;
            }
        }
        total += star * (u_k.x * 2.2 / float(u_taps));
    }
    if (u_k.y > 0.0 && u_ghosts > 0) {
        vec3 gh = vec3(0.0);
        for (int i = 0; i < 4; i++) {
            if (i >= u_ghosts) break;
            float k = 0.5 + 0.55 * float(i);
            vec2 g = vec2(0.5) - (v_uv - vec2(0.5)) * k;
            float win = 1.0 - smoothstep(0.35, 0.75, length((g - vec2(0.5)) * vec2(u_aspect, 1.0)));
            vec3 tint = i == 0 ? vec3(1.0, 0.55, 0.3) : i == 1 ? vec3(0.35, 0.65, 1.0) : i == 2 ? vec3(0.8, 0.35, 1.0) : vec3(0.4, 1.0, 0.6);
            vec3 c = src(g) * 0.5;
            for (int j = 0; j < 4; j++) {
                float aj = 1.5708 * float(j) + 0.7;
                c += src(g + vec2(cos(aj), sin(aj) * u_aspect) * 0.008) * 0.125;
            }
            gh += c * tint * win / float(i + 1);
        }
        total += gh * u_k.y;
    }
    if (u_k.z > 0.0) {
        vec3 hz = vec3(0.0);
        float ws = 0.0;
        float spin = 0.0;
        for (int i = 0; i < 20; i++) {
            float fi = float(i) + 0.5;
            float a = fi * 2.39996 + spin;
            float t = sqrt(fi / 20.0);
            float w = exp(-3.0 * t * t);
            hz += srcl(v_uv + vec2(cos(a), sin(a) * u_aspect) * (t * 0.16), 2.5) * w;
            ws += w;
        }
        total += hz / ws * u_k.z;
    }
    o_color = vec4(enc(total), 1.0);
}
"#;

const BLOOM_PRE_FS: &str = r#"
uniform sampler2D u_src;
uniform vec2 u_px;  // source texel
uniform float u_thr;
vec3 tap(vec2 o) {
    vec3 c = dec(texture(u_src, v_uv + o * u_px).rgb);
    return c / (1.0 + max(c.r, max(c.g, c.b)) * 0.25); // tame single bright pixels
}
void main() {
    vec3 c = (tap(vec2(-1.0, -1.0)) + tap(vec2(1.0, -1.0)) + tap(vec2(-1.0, 1.0)) + tap(vec2(1.0, 1.0))) * 0.25;
    c = c / max(1.0 - max(c.r, max(c.g, c.b)) * 0.25, 0.25);
    float br = max(c.r, max(c.g, c.b));
    float knee = u_thr * 0.5 + 1e-4;
    float soft = clamp(br - u_thr + knee, 0.0, 2.0 * knee);
    soft = soft * soft / (4.0 * knee);
    float k = max(soft, br - u_thr) / max(br, 1e-4);
    o_color = vec4(enc(c * k), 1.0);
}
"#;

const BLOOM_DOWN_FS: &str = r#"
uniform sampler2D u_src;
uniform vec2 u_px;
void main() {
    vec3 c = dec(texture(u_src, v_uv + vec2(-1.0, -1.0) * u_px).rgb)
           + dec(texture(u_src, v_uv + vec2(1.0, -1.0) * u_px).rgb)
           + dec(texture(u_src, v_uv + vec2(-1.0, 1.0) * u_px).rgb)
           + dec(texture(u_src, v_uv + vec2(1.0, 1.0) * u_px).rgb);
    o_color = vec4(enc(c * 0.25), 1.0);
}
"#;

const BLOOM_UP_FS: &str = r#"
uniform sampler2D u_low;  // smaller, already blurred level
uniform sampler2D u_cur;  // this level of the down chain
uniform vec2 u_px;        // texel of u_low
uniform float u_scatter;
void main() {
    vec3 t = dec(texture(u_low, v_uv).rgb) * 4.0;
    t += (dec(texture(u_low, v_uv + vec2(-1.0, 0.0) * u_px).rgb) + dec(texture(u_low, v_uv + vec2(1.0, 0.0) * u_px).rgb)
        + dec(texture(u_low, v_uv + vec2(0.0, -1.0) * u_px).rgb) + dec(texture(u_low, v_uv + vec2(0.0, 1.0) * u_px).rgb)) * 2.0;
    t += dec(texture(u_low, v_uv + vec2(-1.0, -1.0) * u_px).rgb) + dec(texture(u_low, v_uv + vec2(1.0, -1.0) * u_px).rgb)
       + dec(texture(u_low, v_uv + vec2(-1.0, 1.0) * u_px).rgb) + dec(texture(u_low, v_uv + vec2(1.0, 1.0) * u_px).rgb);
    o_color = vec4(enc(mix(dec(texture(u_cur, v_uv).rgb), t / 16.0, u_scatter)), 1.0);
}
"#;

const FINAL_FS: &str = r#"
uniform sampler2D u_src;
uniform sampler2D u_dof;
uniform sampler2D u_bloom;
uniform sampler2D u_dirt;
uniform sampler2D u_glare;
uniform int u_flags; // 1 dof, 2 bloom, 4 dirt, 8 rain, 16 grain, 32 chroma, 64 vignette, 128 glare
uniform float u_glare_k;
uniform vec2 u_look; // contrast look: power, saturation
uniform int u_tm;
uniform float u_expo;
uniform vec3 u_wb;
uniform float u_sat;
uniform float u_con;
uniform float u_bloom_k;
uniform float u_dirt_k;
uniform vec2 u_vig;
uniform float u_grain;
uniform float u_chroma;
uniform float u_rain;
uniform float u_time;
uniform float u_aspect;
uniform float u_px_scale;
// Screen filter: kind (see FilterKind::id), amount, size; duotone colors.
uniform int u_sfx;
uniform vec2 u_sfx_a;
uniform vec3 u_sfx_c0;
uniform vec3 u_sfx_c1;

// AgX (matrices written column by column).
const mat3 AGX_IN = mat3(0.842479062, 0.042328242, 0.042375654,
                         0.0784336, 0.87846864, 0.0784336,
                         0.079223745, 0.079166126, 0.87914297);
const mat3 AGX_OUT = mat3(1.196879, -0.05289685, -0.052971635,
                          -0.09802088, 1.1519031, -0.09804345,
                          -0.09902974, -0.09896118, 1.1510737);
vec3 agx(vec3 c) {
    vec3 v = AGX_IN * max(c, vec3(0.0));
    v = clamp(log2(max(v, vec3(1e-10))), vec3(-12.47393), vec3(4.026069));
    v = clamp((v + 12.47393) / 16.499999, 0.0, 1.0);
    vec3 v2 = v * v;
    vec3 v4 = v2 * v2;
    v = 15.5 * v4 * v2 - 40.14 * v4 * v + 31.96 * v4 - 6.868 * v2 * v + 0.4298 * v2 + 0.1191 * v - 0.00232;
    v = AGX_OUT * v;
    return pow(clamp(max(v, vec3(0.0)), 0.0, 1.0), vec3(2.2));
}
vec3 tonemap(vec3 x) {
    x = max(x, vec3(0.0));
    vec3 y;
    if (u_tm == 3) y = agx(x);
    else if (u_tm == 0) y = clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0);
    else if (u_tm == 1) return x / (vec3(1.0) + x);
    else return min(x, vec3(1.0));
    // Contrast look (AgX and Filmic only).
    y = pow(y, vec3(u_look.x));
    float l = dot(y, vec3(0.2126, 0.7152, 0.0722));
    return clamp(vec3(l) + (y - vec3(l)) * u_look.y, 0.0, 1.0);
}

// Water on the lens: beads that come and go, and drops sliding down with
// a trail. Returns the refraction offset (uv) and how wet the pixel is.
vec3 drop(vec2 d, float r) {
    float l = length(d) / max(r, 1e-4);
    if (l >= 1.0) return vec3(0.0);
    float m = smoothstep(1.0, 0.75, l);
    return vec3(-d * m * 0.9, m);
}
vec3 rain_fx(vec2 uv) {
    vec2 a = vec2(u_aspect, 1.0);
    vec3 acc = vec3(0.0);
    // Static beads.
    for (int layer = 0; layer < 2; layer++) {
        float sc = layer == 0 ? 9.0 : 17.0;
        vec2 p = uv * a * sc;
        vec2 id = floor(p);
        float h = hash12(id + float(layer) * 37.0);
        if (h < u_rain) {
            vec2 c = id + 0.5 + (vec2(hash12(id + 3.1), hash12(id + 7.7)) - 0.5) * 0.6;
            float life = fract(u_time * 0.15 + h * 7.0);
            float r = mix(0.12, 0.32, hash12(id + 1.3)) * smoothstep(0.0, 0.05, life) * smoothstep(1.0, 0.6, life);
            vec3 dr = drop(p - c, r);
            acc += vec3(dr.xy / (a * sc), dr.z);
        }
    }
    // Sliding drops with trails (tall cells, one drop each).
    vec2 q = uv * a * vec2(5.0, 1.6);
    float col = floor(q.x);
    float h = hash12(vec2(col, 11.0));
    if (h < u_rain * 1.2) {
        float sp = 0.25 + h * 0.5;
        q.y += u_time * sp + h * 13.0;
        vec2 id = floor(q);
        vec2 f = fract(q) - 0.5;
        float wig = sin(q.y * 9.0 + h * 20.0) * 0.08;
        float y = fract(h * 3.0 + id.y * 0.37) - 0.5;
        vec3 dr = drop(vec2((f.x - wig) * 1.0, (f.y - y) * 0.6), 0.12);
        acc += vec3(dr.xy / (a * vec2(5.0, 1.6)), dr.z);
        // Trail of tiny beads above the drop.
        if (f.y > y) {
            float ty = fract((f.y - y) * 7.0) - 0.5;
            vec3 tr = drop(vec2(f.x - wig, ty * 0.14), 0.035 * (1.0 - (f.y - y)));
            acc += vec3(tr.xy / (a * vec2(5.0, 1.6)) * 0.6, tr.z * 0.6);
        }
    }
    return acc;
}

void main() {
    vec2 uv = v_uv;
    if (u_sfx == 6 && u_sfx_a.x > 0.0) {
        // Pixelate: sample at the centre of a square cell.
        float nx = max(floor(u_sfx_a.y + 0.5), 1.0);
        float ny = max(floor(nx / u_aspect + 0.5), 1.0);
        vec2 n = vec2(nx, ny);
        vec2 q = (min(floor(uv * n), n - 1.0) + 0.5) / n;
        uv = mix(uv, q, clamp(u_sfx_a.x, 0.0, 1.0));
    }
    float wet = 0.0;
    if ((u_flags & 8) != 0) {
        vec3 r = rain_fx(v_uv);
        uv = clamp(uv + r.xy * 0.6, 0.0, 1.0);
        wet = clamp(r.z, 0.0, 1.0);
    }
    vec4 s = texture(u_src, uv);
    vec3 c = dec(s.rgb);
    if ((u_flags & 32) != 0) {
        vec2 o = (uv - 0.5) * u_chroma * 0.012;
        c.r = dec(texture(u_src, uv + o).rgb).r;
        c.b = dec(texture(u_src, uv - o).rgb).b;
    }
    if ((u_flags & 1) != 0) {
        vec4 d = texture(u_dof, uv);
        c = mix(c, dec(d.rgb), d.a);
    }
    vec3 b = vec3(0.0);
    if ((u_flags & 2) != 0) {
        b = dec(texture(u_bloom, uv).rgb) * u_bloom_k;
        c += b;
        if ((u_flags & 4) != 0) c += b * texture(u_dirt, v_uv).rgb * u_dirt_k * 4.0;
    }
    vec3 glare_add = vec3(0.0);
    if ((u_flags & 128) != 0) {
        glare_add = dec(texture(u_glare, uv).rgb) * u_glare_k;
        c += glare_add;
    }
    c *= 1.0 + wet * 0.12;
    c = tonemap(c * u_expo * u_wb);
    float l = dot(c, vec3(0.2126, 0.7152, 0.0722));
    c = max(mix(vec3(l), c, u_sat), vec3(0.0));
    c = pow(c, vec3(1.0 / 2.2));
    c = clamp((c - 0.5) * u_con + 0.5, 0.0, 1.0);
    if ((u_flags & 64) != 0) {
        vec2 q = (v_uv - 0.5) * 2.0 * vec2(u_aspect, 1.0) / sqrt(u_aspect * u_aspect + 1.0);
        c *= 1.0 - u_vig.x * smoothstep(mix(1.0, 0.1, u_vig.y), 1.2, length(q));
    }
    if ((u_flags & 16) != 0) {
        vec2 cell = floor(gl_FragCoord.xy / u_px_scale);
        float n = hash12(cell + fract(u_time * 7.31) * 913.0) - 0.5;
        float g = dot(c, vec3(0.333));
        c = clamp(c + n * u_grain * (0.4 + 2.4 * g * (1.0 - g)), 0.0, 1.0);
    }
    if (u_sfx > 0 && u_sfx != 6 && u_sfx_a.x > 0.0) {
        float l = dot(c, vec3(0.2126, 0.7152, 0.0722));
        vec3 f = c;
        if (u_sfx == 1) f = vec3(l);
        else if (u_sfx == 2) f = min(vec3(l * 1.07, l * 0.74, l * 0.43), 1.0);
        else if (u_sfx == 3) f = 1.0 - c;
        else if (u_sfx == 4) { float n = max(floor(u_sfx_a.y + 0.5), 2.0) - 1.0; f = floor(c * n + 0.5) / n; }
        else if (u_sfx == 5) f = u_sfx_c0 + (u_sfx_c1 - u_sfx_c0) * l;
        else if (u_sfx == 7) f = c * (0.45 + 0.55 * (0.5 + 0.5 * cos((1.0 - v_uv.y) * u_sfx_a.y * 6.2831853)));
        c = mix(c, f, clamp(u_sfx_a.x, 0.0, 1.0));
    }
    float a = s.a;
    if ((u_flags & 2) != 0) a = max(a, clamp(dot(b, vec3(0.333)), 0.0, 1.0));
    if ((u_flags & 128) != 0) a = max(a, clamp(dot(glare_add, vec3(0.333)), 0.0, 1.0));
    o_color = vec4(c, a);
}
"#;

const BLIT_FS: &str = r#"
uniform sampler2D u_src;
void main() { o_color = texture(u_src, v_uv); }
"#;

/// Every post shader (name, fragment source), for the compile test.
#[cfg(test)]
pub const SHADERS: [(&str, &str); 20] = [
    ("ssr",SSR_FS),
    ("contact",CONTACT_FS),
    ("gi",GI_FS),
    ("gi_mix",GI_MIX_FS),
    ("volume",VOLUME_FS),
    ("ao",AO_FS),
    ("ao_mix",AO_MIX_FS),
    ("shafts",SHAFT_FS),
    ("fog", FOG_FS),
    ("dof", DOF_FS),
    ("bloom_pre", BLOOM_PRE_FS),
    ("bloom_down", BLOOM_DOWN_FS),
    ("bloom_up", BLOOM_UP_FS),
    ("final", FINAL_FS),
    ("blit", BLIT_FS),
    ("cavity", CAVITY_FS),
    ("vel_cam", VEL_CAM_FS),
    ("motion", MOTION_FS),
    ("glare_pre", GLARE_PRE_FS),
    ("glare", GLARE_FS),
];

pub fn fragment_source(fs: &str, encoded: bool) -> String {
    format!("#define ENC {}\n{COMMON}{fs}", encoded as i32)
}

pub fn vertex_source() -> &'static str {
    FULL_VS
}

/// A color texture with its own framebuffer.
struct Tex {
    tex: glow::Texture,
    fb: glow::Framebuffer,
    w: i32,
    h: i32,
}

/// Render targets for one image size.
struct Targets {
    key: (i32, i32, i32, u32, usize),
    w: i32,
    h: i32,
    samples: i32,
    depth: glow::Texture,
    /// Full-res HDR ping-pong (color only).
    hdr: [Tex; 2],
    /// hdr[0] + depth: the scene pass (no MSAA) / MSAA resolve target.
    scene_fb: glow::Framebuffer,
    /// MSAA scene: HDR color + depth/stencil renderbuffers.
    ms: Option<(glow::Framebuffer, glow::Renderbuffer, glow::Renderbuffer)>,
    /// MSAA LDR (final + overlays, shares the MSAA depth).
    ms_ldr: Option<(glow::Framebuffer, glow::Renderbuffer)>,
    ao: Tex,
    dof: Tex,
    down: Vec<Tex>,
    up: Vec<Tex>,
    /// Final 8-bit image, and the same + depth for overlays.
    ldr: Tex,
    ldr_depth_fb: glow::Framebuffer,
    last_used: u64,
    /// Velocity image (motion blur), made on first use: image + the same
    /// with the scene depth attached for the moving objects.
    vel: Option<(Tex, glow::Framebuffer)>,
    /// Glare: thresholded lights and the finished glare (quarter size).
    glare: Option<[Tex; 2]>,
}

#[derive(Clone, Copy)]
struct Fmt {
    internal: u32,
    ty: u32,
    encoded: bool,
}

const FLOAT_FMT: Fmt = Fmt { internal: glow::RGBA16F, ty: glow::HALF_FLOAT, encoded: false };
const BYTE_FMT: Fmt = Fmt { internal: glow::RGBA8, ty: glow::UNSIGNED_BYTE, encoded: true };

unsafe fn color_tex(gl: &glow::Context, w: i32, h: i32, internal: u32, ty: u32) -> Result<Tex, String> {
    let tex = gl.create_texture()?;
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    gl.tex_image_2d(glow::TEXTURE_2D, 0, internal as i32, w, h, 0, glow::RGBA, ty, glow::PixelUnpackData::Slice(None));
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
    let fb = gl.create_framebuffer()?;
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
    gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
    let ok = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
    let t = Tex { tex, fb, w, h };
    if !ok {
        free_tex(gl, &t);
        return Err("post-processing image is not supported".into());
    }
    Ok(t)
}

unsafe fn free_tex(gl: &glow::Context, t: &Tex) {
    gl.delete_framebuffer(t.fb);
    gl.delete_texture(t.tex);
}

impl Targets {
    unsafe fn new(gl: &glow::Context, fmt: Fmt, w: i32, h: i32, samples: i32, scale: f32, levels: usize) -> Result<Targets, String> {
        let key = (w, h, samples, scale.to_bits(), levels);
        let mut made: Vec<Tex> = Vec::new();
        let (depth, scene_fb, ms, ms_ldr, ldr_depth_fb) = match Self::build(gl, fmt, w, h, samples, scale, levels, &mut made) {
            Ok(x) => x,
            Err(e) => {
                for t in made {
                    free_tex(gl, &t);
                }
                return Err(e);
            }
        };
        let mut it = made.into_iter();
        let mut next = || it.next().unwrap();
        let hdr = [next(), next()];
        let dof = next();
        let ldr = next();
        let ao = next();
        let rest: Vec<Tex> = it.collect();
        let (down, up) = {
            let mut down = Vec::new();
            let mut up = Vec::new();
            for (i, t) in rest.into_iter().enumerate() {
                if i % 2 == 0 {
                    down.push(t);
                } else {
                    up.push(t);
                }
            }
            (down, up)
        };
        Ok(Targets { key, w, h, samples, depth, hdr, scene_fb, ms, ms_ldr, ao, dof, down, up, ldr, ldr_depth_fb, last_used: 0, vel: None, glare: None })
    }

    #[allow(clippy::type_complexity, clippy::too_many_arguments)]
    unsafe fn build(
        gl: &glow::Context,
        fmt: Fmt,
        w: i32,
        h: i32,
        samples: i32,
        scale: f32,
        levels: usize,
        made: &mut Vec<Tex>,
    ) -> Result<
        (
            glow::Texture,
            glow::Framebuffer,
            Option<(glow::Framebuffer, glow::Renderbuffer, glow::Renderbuffer)>,
            Option<(glow::Framebuffer, glow::Renderbuffer)>,
            glow::Framebuffer,
        ),
        String,
    > {
        made.push(color_tex(gl, w, h, fmt.internal, fmt.ty)?);
        made.push(color_tex(gl, w, h, fmt.internal, fmt.ty)?);
        let (pw, ph) = (((w as f32 * scale) as i32).max(4), ((h as f32 * scale) as i32).max(4));
        made.push(color_tex(gl, pw, ph, fmt.internal, fmt.ty)?);
        made.push(color_tex(gl, w, h, glow::RGBA8, glow::UNSIGNED_BYTE)?);
        made.push(color_tex(gl, (w/2).max(1), (h/2).max(1), glow::RGBA8, glow::UNSIGNED_BYTE)?);
        let (mut bw, mut bh) = ((pw / 2).max(2), (ph / 2).max(2));
        for _ in 0..levels {
            made.push(color_tex(gl, bw, bh, fmt.internal, fmt.ty)?);
            made.push(color_tex(gl, bw, bh, fmt.internal, fmt.ty)?);
            if bw <= 4 || bh <= 4 {
                break;
            }
            bw = (bw / 2).max(2);
            bh = (bh / 2).max(2);
        }
        let depth = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(depth));
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::DEPTH24_STENCIL8 as i32, w, h, 0, glow::DEPTH_STENCIL, glow::UNSIGNED_INT_24_8, glow::PixelUnpackData::Slice(None));
        for (k, v) in [
            (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
            (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
        }
        let attach = |fb: glow::Framebuffer, color: glow::Texture| -> bool {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(color), 0);
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::DEPTH_STENCIL_ATTACHMENT, glow::TEXTURE_2D, Some(depth), 0);
            gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE
        };
        let scene_fb = gl.create_framebuffer()?;
        let ldr_depth_fb = gl.create_framebuffer()?;
        let ok = attach(scene_fb, made[0].tex) && attach(ldr_depth_fb, made[3].tex);
        let mut ms = None;
        let mut ms_ldr = None;
        let mut ok_ms = true;
        if ok && samples > 1 {
            let fb = gl.create_framebuffer()?;
            let c = gl.create_renderbuffer()?;
            let d = gl.create_renderbuffer()?;
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(c));
            gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, samples, fmt.internal, w, h);
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(d));
            gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, samples, glow::DEPTH24_STENCIL8, w, h);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(c));
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_STENCIL_ATTACHMENT, glow::RENDERBUFFER, Some(d));
            ok_ms &= gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            let lfb = gl.create_framebuffer()?;
            let lc = gl.create_renderbuffer()?;
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(lc));
            gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, samples, glow::RGBA8, w, h);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(lfb));
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(lc));
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_STENCIL_ATTACHMENT, glow::RENDERBUFFER, Some(d));
            ok_ms &= gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            ms = Some((fb, c, d));
            ms_ldr = Some((lfb, lc));
        }
        gl.bind_renderbuffer(glow::RENDERBUFFER, None);
        if !ok || !ok_ms {
            gl.delete_framebuffer(scene_fb);
            gl.delete_framebuffer(ldr_depth_fb);
            gl.delete_texture(depth);
            if let Some((fb, c, d)) = ms {
                gl.delete_framebuffer(fb);
                gl.delete_renderbuffer(c);
                gl.delete_renderbuffer(d);
            }
            if let Some((fb, c)) = ms_ldr {
                gl.delete_framebuffer(fb);
                gl.delete_renderbuffer(c);
            }
            return Err(if ok { "multisampling is not supported here".into() } else { "depth image is not supported".into() });
        }
        Ok((depth, scene_fb, ms, ms_ldr, ldr_depth_fb))
    }

    /// Velocity image (RG, half float). `None` on GPUs without float targets.
    unsafe fn ensure_vel(&mut self, gl: &glow::Context, fmt: Fmt) -> bool {
        if self.vel.is_some() {
            return true;
        }
        if fmt.encoded {
            return false;
        }
        let Ok(t) = color_tex(gl, self.w, self.h, fmt.internal, fmt.ty) else { return false };
        let Ok(fb) = gl.create_framebuffer() else {
            free_tex(gl, &t);
            return false;
        };
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(t.tex), 0);
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::DEPTH_STENCIL_ATTACHMENT, glow::TEXTURE_2D, Some(self.depth), 0);
        if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
            gl.delete_framebuffer(fb);
            free_tex(gl, &t);
            return false;
        }
        self.vel = Some((t, fb));
        true
    }

    unsafe fn ensure_glare(&mut self, gl: &glow::Context, fmt: Fmt, scale: f32) -> bool {
        if self.glare.is_some() {
            return true;
        }
        let (gw, gh) = (((self.w as f32 * scale / 4.0) as i32).max(32), ((self.h as f32 * scale / 4.0) as i32).max(32));
        let Ok(a) = color_tex(gl, gw, gh, fmt.internal, fmt.ty) else { return false };
        let Ok(b) = color_tex(gl, gw, gh, fmt.internal, fmt.ty) else {
            free_tex(gl, &a);
            return false;
        };
        self.glare = Some([a, b]);
        true
    }

    unsafe fn free(self, gl: &glow::Context) {
        if let Some((t, fb)) = &self.vel {
            gl.delete_framebuffer(*fb);
            free_tex(gl, t);
        }
        if let Some(g) = &self.glare {
            for t in g {
                free_tex(gl, t);
            }
        }
        for t in self.hdr.iter().chain([&self.dof, &self.ldr, &self.ao]).chain(self.down.iter()).chain(self.up.iter()) {
            free_tex(gl, t);
        }
        gl.delete_framebuffer(self.scene_fb);
        gl.delete_framebuffer(self.ldr_depth_fb);
        gl.delete_texture(self.depth);
        if let Some((fb, c, d)) = self.ms {
            gl.delete_framebuffer(fb);
            gl.delete_renderbuffer(c);
            gl.delete_renderbuffer(d);
        }
        if let Some((fb, c)) = self.ms_ldr {
            gl.delete_framebuffer(fb);
            gl.delete_renderbuffer(c);
        }
    }
}

struct Progs {
    ssr: glow::Program,
    contact: glow::Program,
    gi: glow::Program,
    gi_mix: glow::Program,
    volume: glow::Program,
    ao: glow::Program,
    ao_mix: glow::Program,
    shafts: glow::Program,
    fog: glow::Program,
    dof: glow::Program,
    pre: glow::Program,
    down: glow::Program,
    up: glow::Program,
    fin: glow::Program,
    blit: glow::Program,
    cavity: glow::Program,
    vel_cam: glow::Program,
    vel_obj: glow::Program,
    motion: glow::Program,
    glare_pre: glow::Program,
    glare: glow::Program,
}

/// Which cached target set: the viewport or the final render.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    View = 0,
    Render = 1,
}

pub struct PostFx {
    fmt: Fmt,
    progs: Progs,
    vao: glow::VertexArray,
    dirt: glow::Texture,
    targets: [Option<Targets>; 2],
    max_samples: i32,
    /// MSAA failed once for this slot: stay without it.
    no_ms: [bool; 2],
}

unsafe fn uloc(gl: &glow::Context, p: glow::Program, n: &str) -> Option<glow::UniformLocation> {
    gl.get_uniform_location(p, n)
}

unsafe fn bind_tex(gl: &glow::Context, p: glow::Program, unit: u32, name: &str, tex: glow::Texture) {
    gl.active_texture(glow::TEXTURE0 + unit);
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    gl.uniform_1_i32(uloc(gl, p, name).as_ref(), unit as i32);
}

impl PostFx {
    pub fn new(gl: &glow::Context, embedded: bool) -> Result<PostFx, String> {
        unsafe {
            // Float render targets: always on desktop GL 3.3, optional on GLES 3.
            let fmt = match color_tex(gl, 4, 4, FLOAT_FMT.internal, FLOAT_FMT.ty) {
                Ok(t) => {
                    free_tex(gl, &t);
                    FLOAT_FMT
                }
                Err(_) => BYTE_FMT,
            };
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            let mk = |fs: &str| compile(gl, embedded, vertex_source(), &fragment_source(fs, fmt.encoded));
            let progs = Progs {
                ssr: mk(SSR_FS)?,
                contact: mk(CONTACT_FS)?,
                gi: mk(GI_FS)?,
                gi_mix: mk(GI_MIX_FS)?,
                volume: mk(VOLUME_FS)?,
                ao: mk(AO_FS)?,
                ao_mix: mk(AO_MIX_FS)?,
                shafts: mk(SHAFT_FS)?,
                fog: mk(FOG_FS)?,
                dof: mk(DOF_FS)?,
                pre: mk(BLOOM_PRE_FS)?,
                down: mk(BLOOM_DOWN_FS)?,
                up: mk(BLOOM_UP_FS)?,
                fin: mk(FINAL_FS)?,
                blit: mk(BLIT_FS)?,
                cavity: mk(CAVITY_FS)?,
                vel_cam: mk(VEL_CAM_FS)?,
                vel_obj: compile(gl, embedded, VEL_VS, VEL_FS)?,
                motion: mk(MOTION_FS)?,
                glare_pre: mk(GLARE_PRE_FS)?,
                glare: mk(GLARE_FS)?,
            };
            let vao = gl.create_vertex_array()?;
            let size = 256;
            let px = atlas_core::look::lens_dirt(size);
            let dirt = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(dirt));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, size as i32, size as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&px)));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.bind_texture(glow::TEXTURE_2D, None);
            let max_samples = gl.get_parameter_i32(glow::MAX_SAMPLES).max(1);
            Ok(PostFx { fmt, progs, vao, dirt, targets: [None, None], max_samples, no_ms: [false; 2] })
        }
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        unsafe {
            for t in self.targets.iter_mut().filter_map(|t| t.take()) {
                t.free(gl);
            }
            let p = &self.progs;
            for prog in [p.ssr, p.contact, p.gi, p.gi_mix, p.volume, p.ao, p.ao_mix, p.shafts, p.fog, p.dof, p.pre, p.down, p.up, p.fin, p.blit, p.cavity, p.vel_cam, p.vel_obj, p.motion, p.glare_pre, p.glare] {
                gl.delete_program(prog);
            }
            gl.delete_vertex_array(self.vao);
            gl.delete_texture(self.dirt);
        }
    }

    /// Free render targets not used for a while (renders are occasional).
    pub fn evict(&mut self, gl: &glow::Context, frame: u64) {
        if let Some(t) = &self.targets[1] {
            if frame.saturating_sub(t.last_used) > 120 {
                if let Some(t) = self.targets[1].take() {
                    unsafe { t.free(gl) };
                }
            }
        }
    }

    unsafe fn targets(&mut self, gl: &glow::Context, slot: Slot, w: i32, h: i32, p: &PostDesc, frame: u64) -> Result<&Targets, String> {
        let s = slot as usize;
        let levels = p.quality.bloom_levels();
        let scale = p.post_scale.clamp(0.25, 1.0);
        let mut samples = p.msaa.min(self.max_samples).max(1);
        if self.no_ms[s] {
            samples = 1;
        }
        let key = (w, h, samples, scale.to_bits(), levels);
        if self.targets[s].as_ref().is_none_or(|t| t.key != key) {
            if let Some(old) = self.targets[s].take() {
                old.free(gl);
            }
            let t = match Targets::new(gl, self.fmt, w, h, samples, scale, levels) {
                Ok(t) => t,
                Err(_) if samples > 1 => {
                    self.no_ms[s] = true;
                    Targets::new(gl, self.fmt, w, h, 1, scale, levels)?
                }
                Err(e) => return Err(e),
            };
            self.targets[s] = Some(t);
        }
        let t = self.targets[s].as_mut().unwrap();
        t.last_used = frame;
        Ok(t)
    }

    unsafe fn draw_to(&self, gl: &glow::Context, fb: glow::Framebuffer, w: i32, h: i32) {
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
        gl.viewport(0, 0, w, h);
        gl.bind_vertex_array(Some(self.vao));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
    }

    /// Draw `d` through the whole pipeline into the slot's 8-bit image
    /// (`w`×`h` pixels). `overlays` adds the viewport helpers on top.
    /// Leaves the 8-bit image's framebuffer bound.
    #[allow(clippy::too_many_arguments)]
    pub fn run(&mut self, r: &mut Renderer, gl: &glow::Context, d: &FrameDesc, p: &PostDesc, slot: Slot, w: i32, h: i32, overlays: bool) -> Result<(), String> {
        let frame = r.frame_count();
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            let t = self.targets(gl, slot, w, h, p, frame)?;
            let (ms, ms_ldr, scene_fb, ldr_depth_fb, depth) = (t.ms, t.ms_ldr, t.scene_fb, t.ldr_depth_fb, t.depth);
            let (tw, th, _samples) = (t.w, t.h, t.samples);
            let hdr = [(t.hdr[0].tex, t.hdr[0].fb), (t.hdr[1].tex, t.hdr[1].fb)];
            let (dof_tex, dof_fb, dw, dh) = (t.dof.tex, t.dof.fb, t.dof.w, t.dof.h);
            let down: Vec<(glow::Texture, glow::Framebuffer, i32, i32)> = t.down.iter().map(|x| (x.tex, x.fb, x.w, x.h)).collect();
            let up: Vec<(glow::Texture, glow::Framebuffer, i32, i32)> = t.up.iter().map(|x| (x.tex, x.fb, x.w, x.h)).collect();
            let (ldr_tex, ldr_fb) = (t.ldr.tex, t.ldr.fb);
            let look = &p.look;

            // ---- 1. scene into the HDR image
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(ms.map(|m| m.0).unwrap_or(scene_fb)));
            gl.viewport(0, 0, tw, th);
            let bg = look.background_hdr(p.world);
            let bg = if self.fmt.encoded { bg.map(|c| (c / (1.0 + c)).powf(1.0 / 2.2)) } else { bg };
            gl.clear_color(bg[0], bg[1], bg[2], if p.transparent { 0.0 } else { 1.0 });
            gl.clear_depth_f32(1.0);
            gl.clear_stencil(0);
            gl.depth_mask(true);
            gl.stencil_mask(0xff);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
            r.set_hdr(if self.fmt.encoded { 2 } else { 1 }, look.tonemap.scene_id(), look.exposure_gain());
            r.draw_scene(gl, d, [tw as f32, th as f32], true, false);
            r.set_hdr(0, 0, 1.0);
            r.restore(gl);
            if let Some((fb, _, _)) = ms {
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fb));
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(scene_fb));
                gl.blit_framebuffer(0, 0, tw, th, 0, 0, tw, th, glow::COLOR_BUFFER_BIT, glow::NEAREST);
                gl.blit_framebuffer(0, 0, tw, th, 0, 0, tw, th, glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT, glow::NEAREST);
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            }
            gl.disable(glow::BLEND);
            gl.disable(glow::DEPTH_TEST);
            gl.depth_mask(false);

            // ---- 2. the post stack
            let mut cur = 0usize;
            let stages = stack(p);
            let inv_vp = (d.proj * d.view).inverse();
            let aspect = tw as f32 / th.max(1) as f32;
            let mut have_dof = false;
            let mut have_bloom = false;
            let mut glare_tex = None;
            let budget = atlas_core::lens::budget(p.quality);
            let lens = &look.lens;
            for st in &stages {
                match st {
                    Stage::Ao => {
                        let t = self.targets[slot as usize].as_ref().unwrap();
                        let (ao_tex, ao_fb, aw, ah) = (t.ao.tex,t.ao.fb,t.ao.w,t.ao.h);
                        let pr=self.progs.ao;
                        gl.use_program(Some(pr));
                        bind_tex(gl,pr,0,"u_depth",depth);
                        gl.uniform_matrix_4_f32_slice(uloc(gl,pr,"u_inv_proj").as_ref(),false,&d.proj.inverse().to_cols_array());
                        gl.uniform_matrix_4_f32_slice(uloc(gl,pr,"u_proj").as_ref(),false,&d.proj.to_cols_array());
                        gl.uniform_2_f32(uloc(gl,pr,"u_px").as_ref(),1.0/tw as f32,1.0/th as f32);
                        gl.uniform_1_f32(uloc(gl,pr,"u_radius").as_ref(),look.ao_radius.clamp(0.01,5.0));
                        gl.uniform_1_f32(uloc(gl,pr,"u_strength").as_ref(),look.ao_strength.clamp(0.0,3.0));
                        gl.uniform_1_i32(uloc(gl,pr,"u_n").as_ref(),d.lighting.lighting_quality.ao_samples());
                        self.draw_to(gl,ao_fb,aw,ah);
                        let pr=self.progs.ao_mix;
                        gl.use_program(Some(pr));
                        bind_tex(gl,pr,0,"u_src",hdr[cur].0);
                        bind_tex(gl,pr,1,"u_ao",ao_tex);
                        bind_tex(gl,pr,2,"u_depth",depth);
                        gl.uniform_2_f32(uloc(gl,pr,"u_px").as_ref(),1.0/aw as f32,1.0/ah as f32);
                        self.draw_to(gl,hdr[1-cur].1,tw,th); cur=1-cur;
                    }
                    Stage::Ssgi => {
                        let t = self.targets[slot as usize].as_ref().unwrap();
                        let (gi_tex, gi_fb, aw, ah) = (t.ao.tex, t.ao.fb, t.ao.w, t.ao.h);
                        let pr = self.progs.gi;
                        gl.use_program(Some(pr));
                        bind_tex(gl, pr, 0, "u_src", hdr[cur].0);
                        bind_tex(gl, pr, 1, "u_depth", depth);
                        gl.uniform_matrix_4_f32_slice(uloc(gl, pr, "u_inv_proj").as_ref(), false, &d.proj.inverse().to_cols_array());
                        gl.uniform_matrix_4_f32_slice(uloc(gl, pr, "u_proj").as_ref(), false, &d.proj.to_cols_array());
                        gl.uniform_2_f32(uloc(gl, pr, "u_px").as_ref(), 1.0 / tw as f32, 1.0 / th as f32);
                        gl.uniform_1_f32(uloc(gl, pr, "u_radius").as_ref(), look.ssgi_radius.clamp(0.1, 10.0));
                        gl.uniform_1_i32(uloc(gl, pr, "u_n").as_ref(), d.lighting.lighting_quality.gi_samples());
                        self.draw_to(gl, gi_fb, aw, ah);
                        let pr = self.progs.gi_mix;
                        gl.use_program(Some(pr));
                        bind_tex(gl, pr, 0, "u_src", hdr[cur].0);
                        bind_tex(gl, pr, 1, "u_gi", gi_tex);
                        bind_tex(gl, pr, 2, "u_depth", depth);
                        gl.uniform_2_f32(uloc(gl, pr, "u_px").as_ref(), 1.0 / aw as f32, 1.0 / ah as f32);
                        gl.uniform_1_f32(uloc(gl, pr, "u_strength").as_ref(), look.ssgi_strength.clamp(0.0, 3.0));
                        self.draw_to(gl, hdr[1 - cur].1, tw, th); cur = 1 - cur;
                    }
                    Stage::Contact => {
                        let Some(l) = d.shadow_light.and_then(|i| d.lights.get(i)) else { continue };
                        let v = d.view * atlas_core::glam::Vec3::new(l.pos[0], l.pos[1], l.pos[2]).extend(if l.pos[3] < 0.5 { 0.0 } else { 1.0 });
                        let pr = self.progs.contact;
                        gl.use_program(Some(pr));
                        bind_tex(gl, pr, 0, "u_src", hdr[cur].0);
                        bind_tex(gl, pr, 1, "u_depth", depth);
                        gl.uniform_matrix_4_f32_slice(uloc(gl, pr, "u_inv_proj").as_ref(), false, &d.proj.inverse().to_cols_array());
                        gl.uniform_matrix_4_f32_slice(uloc(gl, pr, "u_proj").as_ref(), false, &d.proj.to_cols_array());
                        gl.uniform_2_f32(uloc(gl, pr, "u_px").as_ref(), 1.0 / tw as f32, 1.0 / th as f32);
                        gl.uniform_4_f32(uloc(gl, pr, "u_light").as_ref(), v.x, v.y, v.z, if l.pos[3] < 0.5 { 0.0 } else { 1.0 });
                        gl.uniform_1_f32(uloc(gl, pr, "u_len").as_ref(), look.contact_length.clamp(0.02, 3.0));
                        gl.uniform_1_f32(uloc(gl, pr, "u_strength").as_ref(), look.contact_strength.clamp(0.0, 1.0));
                        gl.uniform_1_i32(uloc(gl, pr, "u_steps").as_ref(), d.lighting.lighting_quality.contact_steps());
                        self.draw_to(gl, hdr[1 - cur].1, tw, th); cur = 1 - cur;
                    }
                    Stage::Ssr => {
                        let pr = self.progs.ssr;
                        gl.use_program(Some(pr));
                        bind_tex(gl, pr, 0, "u_src", hdr[cur].0);
                        bind_tex(gl, pr, 1, "u_depth", depth);
                        gl.uniform_matrix_4_f32_slice(uloc(gl, pr, "u_inv_proj").as_ref(), false, &d.proj.inverse().to_cols_array());
                        gl.uniform_matrix_4_f32_slice(uloc(gl, pr, "u_proj").as_ref(), false, &d.proj.to_cols_array());
                        gl.uniform_2_f32(uloc(gl, pr, "u_px").as_ref(), 1.0 / tw as f32, 1.0 / th as f32);
                        gl.uniform_1_f32(uloc(gl, pr, "u_strength").as_ref(), look.ssr_strength.clamp(0.0, 1.0));
                        gl.uniform_1_f32(uloc(gl, pr, "u_maxdist").as_ref(), look.ssr_distance.clamp(0.5, 100.0));
                        gl.uniform_1_i32(uloc(gl, pr, "u_steps").as_ref(), d.lighting.lighting_quality.ssr_steps());
                        self.draw_to(gl, hdr[1 - cur].1, tw, th); cur = 1 - cur;
                    }
                    Stage::Volumetric => {
                        let Some(l) = d.shadow_light.and_then(|i| d.lights.get(i)) else { continue };
                        let pr = self.progs.volume;
                        gl.use_program(Some(pr));
                        bind_tex(gl, pr, 0, "u_src", hdr[cur].0);
                        bind_tex(gl, pr, 1, "u_depth", depth);
                        let shadow = r.shadow_state();
                        if let Some((tex, m)) = shadow {
                            bind_tex(gl, pr, 2, "u_shadow", tex);
                            gl.uniform_matrix_4_f32_slice(uloc(gl, pr, "u_shadow_vp").as_ref(), false, &m.to_cols_array());
                        }
                        gl.uniform_1_i32(uloc(gl, pr, "u_has_shadow").as_ref(), shadow.is_some() as i32);
                        gl.uniform_matrix_4_f32_slice(uloc(gl, pr, "u_inv_vp").as_ref(), false, &inv_vp.to_cols_array());
                        gl.uniform_3_f32_slice(uloc(gl, pr, "u_cam").as_ref(), &d.cam_pos.to_array());
                        gl.uniform_4_f32(uloc(gl, pr, "u_light").as_ref(), l.pos[0], l.pos[1], l.pos[2], if l.pos[3] < 0.5 { 0.0 } else { 1.0 });
                        let k = 0.04;
                        gl.uniform_3_f32(uloc(gl, pr, "u_light_color").as_ref(), l.color[0].min(10.0) * k, l.color[1].min(10.0) * k, l.color[2].min(10.0) * k);
                        gl.uniform_3_f32_slice(uloc(gl, pr, "u_ldir").as_ref(), &l.dir);
                        gl.uniform_1_f32(uloc(gl, pr, "u_cone").as_ref(), if l.pos[3] > 1.5 { l.color[3] } else { -2.0 });
                        gl.uniform_1_f32(uloc(gl, pr, "u_density").as_ref(), look.volumetric_density.clamp(0.0, 1.0));
                        gl.uniform_1_f32(uloc(gl, pr, "u_g").as_ref(), look.volumetric_anisotropy.clamp(-0.9, 0.9));
                        gl.uniform_1_f32(uloc(gl, pr, "u_maxdist").as_ref(), look.volumetric_distance.clamp(1.0, 500.0));
                        gl.uniform_1_i32(uloc(gl, pr, "u_steps").as_ref(), d.lighting.lighting_quality.volumetric_steps());
                        self.draw_to(gl, hdr[1 - cur].1, tw, th); cur = 1 - cur;
                    }
                    Stage::Cavity => {
                        let pr = self.progs.cavity;
                        gl.use_program(Some(pr));
                        bind_tex(gl, pr, 0, "u_src", hdr[cur].0);
                        bind_tex(gl, pr, 1, "u_depth", depth);
                        gl.uniform_matrix_4_f32_slice(uloc(gl, pr, "u_inv_proj").as_ref(), false, &d.proj.inverse().to_cols_array());
                        gl.uniform_2_f32(uloc(gl, pr, "u_px").as_ref(), 1.0 / tw as f32, 1.0 / th as f32);
                        // Same look at any resolution: the radius is relative to a 720p image.
                        gl.uniform_1_f32(uloc(gl, pr, "u_rad").as_ref(), (lens.cavity_radius.clamp(0.5, 8.0) * th as f32 / 720.0).max(1.0));
                        gl.uniform_2_f32(uloc(gl, pr, "u_k").as_ref(), lens.cavity_strength.clamp(0.0, 1.5), lens.edge_strength.clamp(0.0, 1.5));
                        self.draw_to(gl, hdr[1 - cur].1, tw, th);
                        cur = 1 - cur;
                    }
                    Stage::Motion => {
                        let Some(m) = &p.motion else { continue };
                        let t = self.targets[slot as usize].as_mut().unwrap();
                        if !t.ensure_vel(gl, self.fmt) {
                            continue;
                        }
                        let (vel_tex, vel_fb, vel_depth_fb) = {
                            let v = t.vel.as_ref().unwrap();
                            (v.0.tex, v.0.fb, v.1)
                        };
                        // Camera motion for every pixel…
                        let pr = self.progs.vel_cam;
                        gl.use_program(Some(pr));
                        bind_tex(gl, pr, 0, "u_depth", depth);
                        gl.uniform_matrix_4_f32_slice(uloc(gl, pr, "u_inv_vp").as_ref(), false, &inv_vp.to_cols_array());
                        gl.uniform_matrix_4_f32_slice(uloc(gl, pr, "u_prev_vp").as_ref(), false, &m.prev_vp.to_cols_array());
                        self.draw_to(gl, vel_fb, tw, th);
                        // …then the objects that moved, drawn over it where they are visible.
                        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(vel_depth_fb));
                        gl.viewport(0, 0, tw, th);
                        gl.enable(glow::DEPTH_TEST);
                        gl.depth_func(glow::LEQUAL);
                        gl.depth_mask(false);
                        r.draw_velocity(gl, self.progs.vel_obj, &d.items, &m.prev_models, d.proj * d.view, m.prev_vp);
                        gl.disable(glow::DEPTH_TEST);
                        gl.disable(glow::CULL_FACE);
                        let pr = self.progs.motion;
                        gl.use_program(Some(pr));
                        bind_tex(gl, pr, 0, "u_src", hdr[cur].0);
                        bind_tex(gl, pr, 1, "u_vel", vel_tex);
                        gl.uniform_1_f32(uloc(gl, pr, "u_shutter").as_ref(), lens.shutter());
                        gl.uniform_1_f32(uloc(gl, pr, "u_maxlen").as_ref(), 0.12);
                        gl.uniform_1_i32(uloc(gl, pr, "u_n").as_ref(), budget.taps.clamp(4, 24));
                        self.draw_to(gl, hdr[1 - cur].1, tw, th);
                        cur = 1 - cur;
                    }
                    Stage::Glare => {
                        let t = self.targets[slot as usize].as_mut().unwrap();
                        if !t.ensure_glare(gl, self.fmt, p.post_scale.clamp(0.25, 1.0)) {
                            continue;
                        }
                        let g = t.glare.as_ref().unwrap();
                        let (a, b) = ((g[0].tex, g[0].fb), (g[1].tex, g[1].fb));
                        let (gw, gh) = (g[0].w, g[0].h);
                        let pr = self.progs.glare_pre;
                        gl.use_program(Some(pr));
                        bind_tex(gl, pr, 0, "u_src", hdr[cur].0);
                        let f = (tw as f32 / gw as f32) / 4.0;
                        gl.uniform_2_f32(uloc(gl, pr, "u_step").as_ref(), f / tw as f32, f / th as f32);
                        gl.uniform_1_f32(uloc(gl, pr, "u_thr").as_ref(), lens.glare_threshold.max(0.1));
                        self.draw_to(gl, a.1, gw, gh);
                        // Mip levels give the haze and ghosts a soft source.
                        gl.bind_texture(glow::TEXTURE_2D, Some(a.0));
                        gl.generate_mipmap(glow::TEXTURE_2D);
                        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
                        let pr = self.progs.glare;
                        gl.use_program(Some(pr));
                        bind_tex(gl, pr, 0, "u_src", a.0);
                        let k = lens.glare_intensity.clamp(0.0, 4.0);
                        gl.uniform_3_f32(
                            uloc(gl, pr, "u_k").as_ref(),
                            if lens.star { k } else { 0.0 },
                            if lens.ghosts { k * lens.ghost_strength.clamp(0.0, 2.0) } else { 0.0 },
                            if lens.haze { k * lens.haze_strength.clamp(0.0, 2.0) } else { 0.0 },
                        );
                        gl.uniform_1_i32(uloc(gl, pr, "u_lines").as_ref(), lens.star_lines());
                        gl.uniform_1_i32(uloc(gl, pr, "u_taps").as_ref(), budget.taps.clamp(4, 18));
                        gl.uniform_1_i32(uloc(gl, pr, "u_ghosts").as_ref(), budget.ghosts);
                        gl.uniform_1_f32(uloc(gl, pr, "u_len").as_ref(), lens.star_length.clamp(0.01, 0.4));
                        gl.uniform_1_f32(uloc(gl, pr, "u_aspect").as_ref(), aspect);
                        self.draw_to(gl, b.1, gw, gh);
                        glare_tex = Some(b.0);
                    }
                    Stage::Shafts => {
                        let Some(l)=d.shadow_light.and_then(|i| d.lights.get(i)) else {continue};
                        let point=if l.pos[3]<0.5 { d.cam_pos+atlas_core::glam::Vec3::new(l.pos[0],l.pos[1],l.pos[2])*1000.0 }
                            else {atlas_core::glam::Vec3::new(l.pos[0],l.pos[1],l.pos[2])};
                        let clip=d.proj*d.view*point.extend(1.0);
                        if clip.w<=0.0 {continue;}
                        let uv=clip.truncate()/clip.w*0.5+atlas_core::glam::Vec3::splat(0.5);
                        let pr=self.progs.shafts;
                        gl.use_program(Some(pr));
                        bind_tex(gl,pr,0,"u_src",hdr[cur].0);
                        bind_tex(gl,pr,1,"u_depth",depth);
                        gl.uniform_2_f32(uloc(gl,pr,"u_light_uv").as_ref(),uv.x,uv.y);
                        gl.uniform_3_f32(uloc(gl,pr,"u_light_color").as_ref(),l.color[0].min(10.0),l.color[1].min(10.0),l.color[2].min(10.0));
                        gl.uniform_1_f32(uloc(gl,pr,"u_amount").as_ref(),look.shaft_strength.clamp(0.0,2.0));
                        self.draw_to(gl,hdr[1-cur].1,tw,th); cur=1-cur;
                    }
                    Stage::Fog => {
                        let pr = self.progs.fog;
                        gl.use_program(Some(pr));
                        bind_tex(gl, pr, 0, "u_src", hdr[cur].0);
                        bind_tex(gl, pr, 1, "u_depth", depth);
                        gl.uniform_matrix_4_f32_slice(uloc(gl, pr, "u_inv_vp").as_ref(), false, &inv_vp.to_cols_array());
                        gl.uniform_3_f32_slice(uloc(gl, pr, "u_cam").as_ref(), &d.cam_pos.to_array());
                        let fc = look.background_hdr(if look.fog_world_color { p.world } else { look.fog_color });
                        gl.uniform_3_f32_slice(uloc(gl, pr, "u_fog_col").as_ref(), &fc);
                        gl.uniform_4_f32(uloc(gl, pr, "u_fog").as_ref(), look.fog_density.max(0.0), look.fog_start.max(0.0), look.fog_height, look.fog_falloff.max(0.0));
                        self.draw_to(gl, hdr[1 - cur].1, tw, th);
                        cur = 1 - cur;
                    }
                    Stage::Dof => {
                        let Some(dd) = p.dof else { continue };
                        let pr = self.progs.dof;
                        gl.use_program(Some(pr));
                        bind_tex(gl, pr, 0, "u_src", hdr[cur].0);
                        bind_tex(gl, pr, 1, "u_depth", depth);
                        gl.uniform_matrix_4_f32_slice(uloc(gl, pr, "u_inv_proj").as_ref(), false, &d.proj.inverse().to_cols_array());
                        // Cap the blur: wider needs more samples than a frame can afford.
                        let max = dd.coc.clamp(1.0 / dw as f32, 0.04);
                        gl.uniform_3_f32(uloc(gl, pr, "u_dof").as_ref(), dd.focus, dd.coc, max);
                        gl.uniform_2_f32(uloc(gl, pr, "u_px").as_ref(), 1.0 / dw as f32, 1.0 / dh as f32);
                        gl.uniform_1_f32(uloc(gl, pr, "u_aspect").as_ref(), aspect);
                        gl.uniform_1_i32(uloc(gl, pr, "u_n").as_ref(), p.quality.dof_samples());
                        gl.uniform_1_i32(uloc(gl, pr, "u_blades").as_ref(), lens.blade_count());
                        gl.uniform_1_f32(uloc(gl, pr, "u_rot").as_ref(), lens.bokeh_rotation.to_radians());
                        gl.uniform_1_f32(uloc(gl, pr, "u_cat").as_ref(), if lens.bokeh { lens.cat_eye.clamp(0.0, 1.0) } else { 0.0 });
                        gl.uniform_1_f32(uloc(gl, pr, "u_ab").as_ref(), if lens.bokeh && budget.aberration { lens.aberration.clamp(0.0, 1.0) } else { 0.0 });
                        gl.uniform_1_f32(uloc(gl, pr, "u_hl").as_ref(), if lens.bokeh { lens.highlights.clamp(0.0, 4.0) } else { 0.0 });
                        gl.uniform_1_f32(uloc(gl, pr, "u_bg").as_ref(), if dd.bg_only { 1.0 } else { 0.0 });
                        self.draw_to(gl, dof_fb, dw, dh);
                        have_dof = true;
                    }
                    Stage::Bloom => {
                        if down.is_empty() {
                            continue;
                        }
                        let pr = self.progs.pre;
                        gl.use_program(Some(pr));
                        bind_tex(gl, pr, 0, "u_src", hdr[cur].0);
                        gl.uniform_2_f32(uloc(gl, pr, "u_px").as_ref(), 0.5 / down[0].2 as f32, 0.5 / down[0].3 as f32);
                        gl.uniform_1_f32(uloc(gl, pr, "u_thr").as_ref(), look.bloom_threshold.max(0.0));
                        self.draw_to(gl, down[0].1, down[0].2, down[0].3);
                        let pr = self.progs.down;
                        gl.use_program(Some(pr));
                        for i in 1..down.len() {
                            bind_tex(gl, pr, 0, "u_src", down[i - 1].0);
                            gl.uniform_2_f32(uloc(gl, pr, "u_px").as_ref(), 1.0 / down[i - 1].2 as f32, 1.0 / down[i - 1].3 as f32);
                            self.draw_to(gl, down[i].1, down[i].2, down[i].3);
                        }
                        let pr = self.progs.up;
                        gl.use_program(Some(pr));
                        let n = down.len();
                        let scatter = 0.45 + 0.5 * look.bloom_radius.clamp(0.0, 1.0);
                        gl.uniform_1_f32(uloc(gl, pr, "u_scatter").as_ref(), scatter);
                        // The smallest level is its own "up" image.
                        let mut low = down[n - 1];
                        for i in (0..n - 1).rev() {
                            bind_tex(gl, pr, 0, "u_low", low.0);
                            bind_tex(gl, pr, 1, "u_cur", down[i].0);
                            gl.uniform_2_f32(uloc(gl, pr, "u_px").as_ref(), 1.0 / low.2 as f32, 1.0 / low.3 as f32);
                            self.draw_to(gl, up[i].1, up[i].2, up[i].3);
                            low = up[i];
                        }
                        have_bloom = true;
                    }
                }
            }
            let bloom_tex = if down.len() > 1 { up[0].0 } else { down.first().map(|x| x.0).unwrap_or(ldr_tex) };

            // ---- 3. final: lens, tonemap, grade → 8-bit
            let pr = self.progs.fin;
            gl.use_program(Some(pr));
            bind_tex(gl, pr, 0, "u_src", hdr[cur].0);
            bind_tex(gl, pr, 1, "u_dof", dof_tex);
            bind_tex(gl, pr, 2, "u_bloom", bloom_tex);
            bind_tex(gl, pr, 3, "u_dirt", self.dirt);
            bind_tex(gl, pr, 4, "u_glare", glare_tex.unwrap_or(ldr_tex));
            let mut flags = 0;
            for (on, bit) in [
                (have_dof, 1),
                (have_bloom, 2),
                (have_bloom && look.lens_dirt, 4),
                (look.rain, 8),
                (look.grain, 16),
                (look.chroma, 32),
                (look.vignette, 64),
                (glare_tex.is_some(), 128),
            ] {
                if on {
                    flags |= bit;
                }
            }
            gl.uniform_1_i32(uloc(gl, pr, "u_flags").as_ref(), flags);
            gl.uniform_1_i32(uloc(gl, pr, "u_tm").as_ref(), look.tonemap.id());
            let (lp, ls) = look.tone_look.params();
            gl.uniform_2_f32(uloc(gl, pr, "u_look").as_ref(), lp, ls);
            gl.uniform_1_f32(uloc(gl, pr, "u_glare_k").as_ref(), 1.0);
            gl.uniform_1_f32(uloc(gl, pr, "u_expo").as_ref(), look.exposure_gain());
            gl.uniform_3_f32_slice(uloc(gl, pr, "u_wb").as_ref(), &look.warmth_gain());
            gl.uniform_1_f32(uloc(gl, pr, "u_sat").as_ref(), look.saturation.max(0.0));
            gl.uniform_1_f32(uloc(gl, pr, "u_con").as_ref(), look.contrast.max(0.0));
            gl.uniform_1_f32(uloc(gl, pr, "u_bloom_k").as_ref(), look.bloom_intensity.max(0.0));
            gl.uniform_1_f32(uloc(gl, pr, "u_dirt_k").as_ref(), look.lens_dirt_amount.max(0.0));
            gl.uniform_2_f32(uloc(gl, pr, "u_vig").as_ref(), look.vignette_amount.clamp(0.0, 1.0), look.vignette_size.clamp(0.0, 1.0));
            gl.uniform_1_f32(uloc(gl, pr, "u_grain").as_ref(), look.grain_amount.max(0.0));
            gl.uniform_1_f32(uloc(gl, pr, "u_chroma").as_ref(), look.chroma_amount.max(0.0));
            gl.uniform_1_f32(uloc(gl, pr, "u_rain").as_ref(), look.rain_amount.clamp(0.0, 1.0));
            gl.uniform_1_f32(uloc(gl, pr, "u_time").as_ref(), p.time);
            gl.uniform_1_f32(uloc(gl, pr, "u_aspect").as_ref(), aspect);
            gl.uniform_1_f32(uloc(gl, pr, "u_px_scale").as_ref(), p.px_scale.max(1.0));
            let sf = &look.screen;
            gl.uniform_1_i32(uloc(gl, pr, "u_sfx").as_ref(), if sf.is_on() { sf.kind.id() } else { 0 });
            gl.uniform_2_f32(uloc(gl, pr, "u_sfx_a").as_ref(), sf.amount.clamp(0.0, 1.0), sf.size_value());
            gl.uniform_3_f32_slice(uloc(gl, pr, "u_sfx_c0").as_ref(), &sf.shadow);
            gl.uniform_3_f32_slice(uloc(gl, pr, "u_sfx_c1").as_ref(), &sf.highlight);
            let out_fb = match (overlays, ms_ldr) {
                (true, Some((fb, _))) => fb,
                (true, None) => ldr_depth_fb,
                _ => ldr_fb,
            };
            self.draw_to(gl, out_fb, tw, th);
            gl.active_texture(glow::TEXTURE0);

            // ---- 4. viewport overlays on top (depth-tested against the scene)
            if overlays {
                r.draw_scene(gl, d, [tw as f32, th as f32], false, true);
                r.restore(gl);
                if let Some((fb, _)) = ms_ldr {
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fb));
                    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(ldr_fb));
                    gl.blit_framebuffer(0, 0, tw, th, 0, 0, tw, th, glow::COLOR_BUFFER_BIT, glow::NEAREST);
                }
            }
            gl.disable(glow::BLEND);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(ldr_fb));
            r.restore(gl);
        }
        Ok(())
    }

    /// Read the slot's 8-bit image (rows bottom-first).
    pub fn read(&self, gl: &glow::Context, slot: Slot, out: &mut [u8]) {
        let Some(t) = &self.targets[slot as usize] else { return };
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(t.ldr.fb));
            gl.read_pixels(0, 0, t.w, t.h, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(out)));
        }
    }

    /// Draw the slot's 8-bit image into the currently bound framebuffer
    /// and viewport (egui's, for the 3D view).
    pub fn present(&self, gl: &glow::Context, slot: Slot) {
        let Some(t) = &self.targets[slot as usize] else { return };
        unsafe {
            let pr = self.progs.blit;
            gl.use_program(Some(pr));
            gl.disable(glow::BLEND);
            gl.disable(glow::DEPTH_TEST);
            bind_tex(gl, pr, 0, "u_src", t.ldr.tex);
            gl.bind_vertex_array(Some(self.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.use_program(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compile every shader for desktop GL 3.3 and GLES 3.0 with
    /// glslangValidator when it is installed (skipped otherwise).
    #[test]
    fn shaders_compile_for_gl33_and_gles3() {
        if std::process::Command::new("glslangValidator").arg("--version").output().is_err() {
            eprintln!("glslangValidator not found: skipping shader compile check");
            return;
        }
        let dir = std::env::temp_dir().join(format!("atlas3d-shaders-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut list: Vec<(String, String, &str)> = Vec::new();
        for (name, fs) in SHADERS {
            for enc in [false, true] {
                list.push((format!("{name}{}", if enc { "_enc" } else { "" }), fragment_source(fs, enc), "frag"));
            }
        }
        list.push(("full".into(), FULL_VS.to_string(), "vert"));
        list.push(("vel_vs".into(), VEL_VS.to_string(), "vert"));
        list.push(("vel_fs".into(), VEL_FS.to_string(), "frag"));
        for (name, vs, fs) in crate::render::SCENE_SHADERS {
            list.push((format!("{name}_vs"), vs.to_string(), "vert"));
            list.push((format!("{name}_fs"), fs.to_string(), "frag"));
        }
        let mut errors = Vec::new();
        for (name, src, stage) in &list {
            for embedded in [false, true] {
                let file = dir.join(format!("{name}_{}.{stage}", if embedded { "es" } else { "gl" }));
                std::fs::write(&file, format!("{}{src}", crate::render::shader_header(embedded))).unwrap();
                let out = std::process::Command::new("glslangValidator").arg(&file).output().unwrap();
                if !out.status.success() {
                    errors.push(format!("{}:\n{}", file.display(), String::from_utf8_lossy(&out.stdout)));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }

    #[test]
    fn stack_order() {
        let mut p = PostDesc {
            look: Look { fog: true, bloom: true, ..Look::default() },
            quality: Quality::Medium,
            msaa: 2,
            post_scale: 0.5,
            world: [0.0; 3],
            transparent: false,
            time: 0.0,
            dof: Some(DofDesc { focus: 5.0, coc: 0.005, bg_only: false }),
            px_scale: 1.0,
            motion: None,
        };
        assert_eq!(stack(&p), vec![Stage::Fog, Stage::Dof, Stage::Bloom]);
        let mut q = p.clone();
        q.look.ssr = true; q.look.ssgi = true; q.look.contact_shadows = true; q.look.volumetric = true;
        assert_eq!(&stack(&q)[..4], &[Stage::Ssgi, Stage::Contact, Stage::Ssr, Stage::Volumetric]);
        p.look.ao=true; p.look.shafts=true;
        assert_eq!(stack(&p),vec![Stage::Ao,Stage::Shafts,Stage::Fog,Stage::Dof,Stage::Bloom]);
        p.look.ao=false; p.look.shafts=false;
        p.dof = None;
        p.look.fog = false;
        assert_eq!(stack(&p), vec![Stage::Bloom]);
    }
}
