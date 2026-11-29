//! Opt-in real offscreen GPU proof of the real-camera effects (#96): no
//! window, no user assets. Writes before/after PNGs per effect.
use crate::render::*;
use atlas_core::{
    glam::{Mat4, Vec3},
    look::Look,
    primitives,
};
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
#[ignore = "Requires EGL; run explicitly for actual desktop/GLES offscreen PNG proof"]
fn realistic_camera_gpu_proof() {
    for es in [false, true] {
        unsafe {
            proof(es);
        }
    }
}

pub(crate) fn changed(a: &[u8], b: &[u8]) -> usize {
    a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).filter(|(x, y)| x != y).count()
}

unsafe fn proof(es: bool) {
    let null = std::ptr::null_mut();
    let d = eglGetPlatformDisplay(0x31DD, null, std::ptr::null());
    assert_ne!(eglInitialize(d, std::ptr::null_mut(), std::ptr::null_mut()), 0, "surfaceless EGL initialization");
    assert_ne!(eglBindAPI(if es { 0x30A0 } else { 0x30A2 }), 0);
    let attrs = [0x3033, 1, 0x3040, if es { 0x40 } else { 8 }, 0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3038];
    let mut config = null;
    let mut count = 0;
    assert_ne!(eglChooseConfig(d, attrs.as_ptr(), &mut config, 1, &mut count), 0);
    assert!(count > 0);
    let (w, h) = (960u32, 540u32);
    let surface = eglCreatePbufferSurface(d, config, [0x3057, w as i32, 0x3056, h as i32, 0x3038].as_ptr());
    let context = eglCreateContext(
        d,
        config,
        null,
        if es { [0x3098, 3, 0x3038, 0x3038, 0x3038] } else { [0x3098, 3, 0x30FB, 3, 0x3038] }.as_ptr(),
    );
    assert!(!context.is_null());
    assert_ne!(eglMakeCurrent(d, surface, surface, context), 0);
    let gl = glow::Context::from_loader_function(|s| eglGetProcAddress(CString::new(s).unwrap().as_ptr()));
    let mut renderer = Renderer::new(&gl).unwrap();
    eprintln!("LENS GPU {}", renderer.gpu_name);
    let item = |mesh, model, color: [f32; 4], metallic, emission: f32| DrawItem {
        mesh: Arc::new(RenderMesh::build(&mesh)),
        model,
        color,
        metallic,
        roughness: 0.35,
        emission,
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
    // A night street: a sharp cube in front, glowing lamps far behind it.
    let mut items = vec![item(primitives::plane(60.0), Mat4::IDENTITY, [0.16, 0.16, 0.18, 1.0], 0.0, 0.0)];
    let cube_at = |x: f32| Mat4::from_translation(Vec3::new(x, 0.0, 0.8)) * Mat4::from_rotation_z(0.5);
    items.push(item(primitives::cube(1.6), cube_at(0.0), [0.75, 0.3, 0.12, 1.0], 0.0, 0.0));
    items.push(item(primitives::uv_sphere(32, 16, 0.6), Mat4::from_translation(Vec3::new(-2.2, -1.0, 0.6)), [0.8, 0.85, 0.9, 1.0], 0.9, 0.0));
    let lamp_colors = [[1.0, 0.7, 0.35], [0.5, 0.75, 1.0], [1.0, 0.45, 0.45], [0.7, 1.0, 0.6], [1.0, 0.85, 0.5]];
    for (i, c) in lamp_colors.iter().enumerate() {
        let x = -9.0 + i as f32 * 4.4;
        items.push(item(primitives::uv_sphere(24, 12, 0.35), Mat4::from_translation(Vec3::new(x, 14.0 + (i % 2) as f32 * 5.0, 3.0 + (i % 3) as f32)), [c[0], c[1], c[2], 1.0], 0.0, 30.0));
    }
    let camera = Vec3::new(1.8, -6.5, 1.7);
    let target = Vec3::new(0.0, 0.0, 0.9);
    let proj = crate::camera::perspective(46_f32.to_radians(), w as f32 / h as f32, 0.1, 200.0);
    let view = crate::camera::look_at(camera, target, Vec3::Z);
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
        ambient: [0.05; 3],
        background: [0.02, 0.025, 0.04, 1.0],
        shading: Shading::Material,
        xray: false,
        grid: false,
        outline: false,
        outline_width: 1.6,
        grid_scale: 1.0,
        post: None,
        wire_on_top: false,
        face_orient: false,
        matcap: 0,
        cull: false,
        lod_budget: 0,
        lighting: Look::default(),
        shadow_light: Some(0),
        panorama: None,
    };
    // The cube slid 0.7 m and the camera drifted 0.12 m during the last frame.
    let prev_view = crate::camera::look_at(camera - Vec3::new(0.12, 0.0, 0.0), target - Vec3::new(0.12, 0.0, 0.0), Vec3::Z);
    let mut prev_models: Vec<Mat4> = frame.items.iter().map(|i| i.model).collect();
    prev_models[1] = cube_at(-0.7);
    let motion = crate::postfx::MotionDesc { prev_vp: proj * prev_view, prev_models };
    let fov = 46.0;
    let dof = atlas_core::look::Dof { enabled: true, focus_distance: 6.9, f_stop: 1.8, focus_object: None };
    let dof_desc = crate::postfx::DofDesc { focus: 6.9, coc: dof.coc_factor(fov, 6.9), bg_only: false };

    let base = Look { exposure: 0.1, ..Look::default() };
    let real = atlas_core::look::LookPreset::RealCamera.look();
    let lens = &real.lens;
    let off = atlas_core::lens::LensFx::default();
    let variants: Vec<(&str, Look)> = vec![
        ("before", base.clone()),
        ("agx", Look { tonemap: atlas_core::look::Tonemap::AgX, tone_look: atlas_core::lens::ToneLook::Punchy, ..base.clone() }),
        ("motion", Look { lens: atlas_core::lens::LensFx { motion_blur: true, shutter_deg: 180.0, ..off.clone() }, ..base.clone() }),
        ("bokeh", Look { lens: atlas_core::lens::LensFx { bokeh: true, ..off.clone() }, ..base.clone() }),
        ("glare", Look { lens: atlas_core::lens::LensFx { glare: true, ..off.clone() }, ..base.clone() }),
        ("cavity", Look { ao: false, lens: atlas_core::lens::LensFx { cavity: true, ..off.clone() }, ..base.clone() }),
        ("after", Look { lens: lens.clone(), ..real.clone() }),
    ];
    let folder = std::env::var("ATLAS_LENS_PROOF").unwrap_or_else(|_| "/tmp/atlas-lens-proof".into());
    std::fs::create_dir_all(&folder).unwrap();
    let mut images: Vec<(&str, Vec<u8>)> = vec![];
    for (name, look) in variants {
        let mut f = frame.clone();
        f.lighting = look.clone();
        f.post = Some(crate::postfx::PostDesc {
            look,
            quality: atlas_core::look::Quality::High,
            msaa: 1,
            post_scale: 1.0,
            world: [0.02, 0.025, 0.04],
            transparent: false,
            time: 0.0,
            dof: Some(dof_desc),
            px_scale: 1.0,
            motion: Some(motion.clone()),
        });
        gl.finish();
        let start = std::time::Instant::now();
        let px = renderer.render_image(&gl, &f, w, h, 1).unwrap();
        gl.finish();
        eprintln!("LENS es={es} {name} elapsed_with_readback_ms={:.2}", start.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(gl.get_error(), glow::NO_ERROR, "GL error for {name}");
        image::save_buffer(format!("{folder}/{}-{name}.png", if es { "gles" } else { "desktop" }), &px, w, h, image::ColorType::Rgba8).unwrap();
        images.push((name, px));
    }
    for (name, px) in images.iter().skip(1) {
        let n = changed(&images[0].1, px);
        eprintln!("LENS es={es} {name} changed_pixels={n}");
        assert!(n > 500, "{name} did not change the picture");
    }
    // The tone curve of the picture is deterministic.
    let again = {
        let mut f = frame.clone();
        let look = Look { lens: lens.clone(), ..real.clone() };
        f.lighting = look.clone();
        f.post = Some(crate::postfx::PostDesc {
            look,
            quality: atlas_core::look::Quality::High,
            msaa: 1,
            post_scale: 1.0,
            world: [0.02, 0.025, 0.04],
            transparent: false,
            time: 0.0,
            dof: Some(dof_desc),
            px_scale: 1.0,
            motion: Some(motion.clone()),
        });
        renderer.render_image(&gl, &f, w, h, 1).unwrap()
    };
    assert_eq!(again, images.last().unwrap().1, "same settings must give the same image");
    renderer.destroy(&gl);
    assert_eq!(gl.get_error(), glow::NO_ERROR);
    eglMakeCurrent(d, null, null, null);
    eglDestroyContext(d, context);
    eglDestroySurface(d, surface);
    eglTerminate(d);
}
