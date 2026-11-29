//! Opt-in real offscreen GPU proof of screen filters, background blur and
//! transparent renders (#113): no window, no user assets.
//! `cargo test -p atlas3d render_proof -- --ignored --nocapture`
use crate::render::*;
use atlas_core::{
    glam::{Mat4, Vec3},
    look::Look,
    primitives,
};
use crate::lens_proof::changed;
use glow::HasContext;
use std::{
    ffi::{c_void, CString},
    sync::Arc,
};

#[link(name = "EGL")]
unsafe extern "C" {
    fn eglGetPlatformDisplay(
        platform: u32,
        native: *mut c_void,
        attrs: *const isize,
    ) -> *mut c_void;
    fn eglInitialize(d: *mut c_void, major: *mut i32, minor: *mut i32) -> u32;
    fn eglBindAPI(api: u32) -> u32;
    fn eglChooseConfig(
        d: *mut c_void,
        attrs: *const i32,
        config: *mut *mut c_void,
        n: i32,
        count: *mut i32,
    ) -> u32;
    fn eglCreatePbufferSurface(d: *mut c_void, c: *mut c_void, a: *const i32) -> *mut c_void;
    fn eglCreateContext(
        d: *mut c_void,
        c: *mut c_void,
        share: *mut c_void,
        a: *const i32,
    ) -> *mut c_void;
    fn eglMakeCurrent(d: *mut c_void, draw: *mut c_void, read: *mut c_void, c: *mut c_void) -> u32;
    fn eglGetProcAddress(name: *const i8) -> *const c_void;
    fn eglDestroySurface(d: *mut c_void, s: *mut c_void) -> u32;
    fn eglDestroyContext(d: *mut c_void, c: *mut c_void) -> u32;
    fn eglTerminate(d: *mut c_void) -> u32;
}


#[test]
#[ignore = "Requires EGL; run explicitly for the offscreen GPU proof"]
fn screen_filters_blur_and_alpha_gpu_proof() {
    for es in [false, true] {
        unsafe {
            proof(es);
        }
    }
}

fn post(look: Look, transparent: bool, dof: Option<crate::postfx::DofDesc>) -> crate::postfx::PostDesc {
    crate::postfx::PostDesc {
        look,
        quality: atlas_core::look::Quality::High,
        msaa: 1,
        post_scale: 1.0,
        world: [0.3, 0.35, 0.45],
        transparent,
        time: 0.0,
        dof,
        px_scale: 1.0,
        motion: None,
    }
}

fn px(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [img[i], img[i + 1], img[i + 2], img[i + 3]]
}

unsafe fn proof(es: bool) {
    use atlas_core::screen_fx::{BackgroundBlur, FilterKind, ScreenFilter};
    let null = std::ptr::null_mut();
    let d = eglGetPlatformDisplay(0x31DD, null, std::ptr::null());
    assert_ne!(eglInitialize(d, std::ptr::null_mut(), std::ptr::null_mut()), 0, "surfaceless EGL initialization");
    assert_ne!(eglBindAPI(if es { 0x30A0 } else { 0x30A2 }), 0);
    let attrs = [0x3033, 1, 0x3040, if es { 0x40 } else { 8 }, 0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3038];
    let mut config = null;
    let mut count = 0;
    assert_ne!(eglChooseConfig(d, attrs.as_ptr(), &mut config, 1, &mut count), 0);
    assert!(count > 0);
    let (w, h) = (480u32, 270u32);
    let surface = eglCreatePbufferSurface(d, config, [0x3057, w as i32, 0x3056, h as i32, 0x3038].as_ptr());
    let context = eglCreateContext(d, config, null, if es { [0x3098, 3, 0x3038, 0x3038, 0x3038] } else { [0x3098, 3, 0x30FB, 3, 0x3038] }.as_ptr());
    assert!(!context.is_null());
    assert_ne!(eglMakeCurrent(d, surface, surface, context), 0);
    let gl = glow::Context::from_loader_function(|s| eglGetProcAddress(CString::new(s).unwrap().as_ptr()));
    let mut renderer = Renderer::new(&gl).unwrap();
    eprintln!("RENDER GPU es={es} {}", renderer.gpu_name);
    let item = |mesh, model, color: [f32; 4]| DrawItem {
        mesh: Arc::new(RenderMesh::build(&mesh)),
        model,
        color,
        metallic: 0.0,
        roughness: 0.6,
        emission: 0.0,
        toon: false,
        toon_style: Default::default(),
        pure_emission: false,
        uv_transform: [1.0, 1.0, 0.0, 0.0],
        bump: 1.0,
        base_tex: None,
        norm_tex: None,
        emit_tex: None,
        selected: 0,
        wire: None,
        cast_shadow: true,
        receive_shadow: true,
        surface: Default::default(),
    };
    // A cube near the camera (sharp) and a red ball far behind it, no floor:
    // the sky shows around them.
    let items = vec![
        item(primitives::cube(1.4), Mat4::from_translation(Vec3::new(0.0, 0.0, 0.0)), [0.2, 0.55, 0.9, 1.0]),
        item(primitives::uv_sphere(32, 16, 1.2), Mat4::from_translation(Vec3::new(6.5, 14.0, 0.5)), [0.9, 0.2, 0.2, 1.0]),
    ];
    let camera = Vec3::new(0.0, -6.0, 0.4);
    let proj = crate::camera::perspective(46_f32.to_radians(), w as f32 / h as f32, 0.1, 200.0);
    let view = crate::camera::look_at(camera, Vec3::new(0.0, 0.0, 0.2), Vec3::Z);
    let frame = FrameDesc {
        view,
        proj,
        cam_pos: camera,
        items,
        quads: vec![],
        tint: vec![],
        batches: vec![],
        particles: vec![],
        lights: vec![GpuLight { pos: [-0.4, -0.5, 0.8, 0.0], color: [1.1, 1.0, 1.0, 0.0], dir: [0.0; 3], ..Default::default() }],
        ambient: [0.2; 3],
        background: [0.3, 0.35, 0.45, 1.0],
        shading: Shading::Material,
        xray: false,
        grid: false,
        outline: false,
        grid_scale: 1.0,
        post: None,
        wire_on_top: false,
        face_orient: false,
        matcap: 0,
        cull: false,
        lod_budget: 0,
        lighting: Look::default(),
        shadow_light: None,
        panorama: None,
    };
    let folder = std::env::var("ATLAS_RENDER_PROOF").unwrap_or_else(|_| "/tmp/atlas-render-proof".into());
    std::fs::create_dir_all(&folder).unwrap();
    let tag = if es { "gles" } else { "desktop" };
    let mut render = |name: &str, look: Look, transparent: bool, dof: Option<crate::postfx::DofDesc>, samples: u32| {
        let mut f = frame.clone();
        f.lighting = look.clone();
        f.post = Some(post(look, transparent, dof));
        let t = std::time::Instant::now();
        let img = renderer.render_image(&gl, &f, w, h, samples).unwrap();
        gl.finish();
        eprintln!("RENDER es={es} {name} ms_with_readback={:.1}", t.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(gl.get_error(), glow::NO_ERROR, "GL error for {name}");
        image::save_buffer(format!("{folder}/{tag}-{name}.png"), &img, w, h, image::ColorType::Rgba8).unwrap();
        img
    };
    let base_look = Look::default();
    let base = render("base", base_look.clone(), false, None, 1);

    // ---- screen filters: the shader agrees with the CPU reference.
    let to_f = |p: [u8; 4]| [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0];
    for kind in [FilterKind::Mono, FilterKind::Sepia, FilterKind::Invert, FilterKind::Posterize, FilterKind::Duotone, FilterKind::Scanlines] {
        let mut sf = ScreenFilter { kind, ..Default::default() };
        if let Some((_, _, def)) = ScreenFilter::size_range(kind) {
            sf.size = def;
        }
        let img = render(&format!("filter-{kind:?}"), Look { screen: sf.clone(), ..base_look.clone() }, false, None, 1);
        let mut worst = 0.0f32;
        for y in 0..h {
            for x in 0..w {
                let want = sf.apply(to_f(px(&base, w, x, y)), (y as f32 + 0.5) / h as f32);
                let got = to_f(px(&img, w, x, y));
                for c in 0..3 {
                    worst = worst.max((want[c] - got[c]).abs());
                }
            }
        }
        eprintln!("RENDER es={es} filter {kind:?} worst_channel_error={worst:.4}");
        // Posterize is a step function: a one-level rounding difference at a
        // tone boundary is allowed; the rest must match within 8-bit rounding.
        let tol = if kind == FilterKind::Posterize { 0.26 } else { 0.03 };
        assert!(worst <= tol, "{kind:?} differs from the CPU reference by {worst}");
    }
    // Pixelate: every cell is one flat color and the picture changed.
    let pix = ScreenFilter { kind: FilterKind::Pixelate, size: 48.0, ..Default::default() };
    let img = render("filter-Pixelate", Look { screen: pix.clone(), ..base_look.clone() }, false, None, 1);
    let aspect = w as f32 / h as f32;
    let (nx, ny) = (48u32, (48.0 / aspect).round() as u32);
    let mut flat = 0usize;
    let mut total = 0usize;
    for cy in 0..ny {
        for cx in 0..nx {
            let (x0, x1) = ((cx * w) / nx + 1, ((cx + 1) * w) / nx - 1);
            let (y0, y1) = ((cy * h) / ny + 1, ((cy + 1) * h) / ny - 1);
            let first = px(&img, w, x0, y0);
            total += 1;
            if (x0..=x1).all(|x| (y0..=y1).all(|y| px(&img, w, x, y) == first)) {
                flat += 1;
            }
        }
    }
    eprintln!("RENDER es={es} pixelate flat_cells={flat}/{total}");
    assert!(flat * 100 >= total * 95, "pixelate cells are not flat: {flat}/{total}");
    assert!(changed(&base, &img) > 500);

    // ---- background blur: the near cube stays sharp, the far ball blurs.
    let focus = 6.0; // distance to the cube
    let coc = BackgroundBlur { enabled: true, amount: 1.0 }.coc();
    let blur = render("bgblur", Look { bg_blur: BackgroundBlur { enabled: true, amount: 1.0 }, ..base_look.clone() }, false, Some(crate::postfx::DofDesc { focus, coc, bg_only: true }), 1);
    let near_changed = {
        // The cube covers the centre of the frame.
        let mut n = 0;
        for y in h / 2 - 20..h / 2 + 20 {
            for x in w / 2 - 20..w / 2 + 20 {
                if px(&base, w, x, y) != px(&blur, w, x, y) {
                    n += 1;
                }
            }
        }
        n
    };
    // Gradient energy of the far ball region before/after (blur lowers it).
    let edge = |img: &[u8]| {
        let mut e = 0u64;
        // Only the right part of the frame: the far ball and the sky, no cube.
        for y in 0..h {
            for x in (w * 2 / 3)..w {
                let (a, b) = (px(img, w, x - 1, y), px(img, w, x, y));
                let g = (a[0] as i64 - b[0] as i64).unsigned_abs();
                e += g * g; // squared: a blurred step has the same total variation but lower energy
            }
        }
        e
    };
    eprintln!("RENDER es={es} bgblur changed_px={}", changed(&base, &blur));
    eprintln!("RENDER es={es} bgblur near_changed={near_changed}/1600 edge_energy {} -> {}", edge(&base), edge(&blur));
    assert!(near_changed < 80, "the subject in front of the focus must stay sharp");
    assert!(edge(&blur) < edge(&base), "the background must get blurrier");
    // With the camera DoF the same cube would blur on the other side too: bg_only differs.
    let both = render("dof-both-sides", base_look.clone(), false, Some(crate::postfx::DofDesc { focus: 12.0, coc, bg_only: false }), 1);
    let both_bg = render("dof-bg-only-same-focus", base_look.clone(), false, Some(crate::postfx::DofDesc { focus: 12.0, coc, bg_only: true }), 1);
    assert!(changed(&both, &both_bg) > 300, "in front of the focus plane only the normal DoF blurs");

    // ---- transparency: sky is see-through, objects opaque, edges clean.
    for s in [1u32, 2] {
        let t = render(&format!("transparent-s{s}"), base_look.clone(), true, None, s);
        assert_eq!(px(&t, w, 2, 2)[3], 0, "corner (sky) must be transparent");
        assert_eq!(px(&t, w, w / 2, h / 2)[3], 255, "the cube must be opaque");
        // Edge pixels: partly covered ones keep the object's colour (no dark halo).
        let mut partial = 0;
        let mut dark_halo = 0;
        for y in 0..h {
            for x in 0..w {
                let p = px(&t, w, x, y);
                if p[3] > 20 && p[3] < 235 {
                    partial += 1;
                    // The ball and the cube are never black: a near-black edge is a halo.
                    if (p[0] as u32 + p[1] as u32 + p[2] as u32) < 30 {
                        dark_halo += 1;
                    }
                }
            }
        }
        eprintln!("RENDER es={es} transparent samples={s} partial_alpha_px={partial} dark_halo_px={dark_halo}");
        assert!(partial > 0, "supersampled edges should have partial alpha");
        assert!(dark_halo * 20 <= partial.max(1), "edges must not be dark: {dark_halo}/{partial}");
    }
    renderer.destroy(&gl);
    assert_eq!(gl.get_error(), glow::NO_ERROR);
    eglMakeCurrent(d, null, null, null);
    eglDestroyContext(d, context);
    eglDestroySurface(d, surface);
    eglTerminate(d);
}
