//! Opt-in real offscreen GPU proof: no window, no user assets.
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
fn realtime_lighting_gpu_proof() {
    for es in [false, true] {
        unsafe {
            proof(es);
        }
    }
}

unsafe fn proof(es: bool) {
    let null = std::ptr::null_mut();
    let d = eglGetPlatformDisplay(0x31DD, null, std::ptr::null());
    assert_ne!(
        eglInitialize(d, std::ptr::null_mut(), std::ptr::null_mut()),
        0,
        "surfaceless EGL initialization"
    );
    assert_ne!(eglBindAPI(if es { 0x30A0 } else { 0x30A2 }), 0);
    let attrs = [
        0x3033,
        1,
        0x3040,
        if es { 0x40 } else { 8 },
        0x3024,
        8,
        0x3023,
        8,
        0x3022,
        8,
        0x3038,
    ];
    let mut config = null;
    let mut count = 0;
    assert_ne!(
        eglChooseConfig(d, attrs.as_ptr(), &mut config, 1, &mut count),
        0
    );
    assert!(count > 0);
    let surface = eglCreatePbufferSurface(d, config, [0x3057, 640, 0x3056, 360, 0x3038].as_ptr());
    let context = eglCreateContext(
        d,
        config,
        null,
        if es {
            [0x3098, 3, 0x3038, 0x3038, 0x3038]
        } else {
            [0x3098, 3, 0x30FB, 3, 0x3038]
        }
        .as_ptr(),
    );
    assert!(!context.is_null());
    assert_ne!(eglMakeCurrent(d, surface, surface, context), 0);
    let gl = glow::Context::from_loader_function(|s| {
        eglGetProcAddress(CString::new(s).unwrap().as_ptr())
    });
    let mut renderer = Renderer::new(&gl).unwrap();
    eprintln!("LIGHTING GPU {}", renderer.gpu_name);
    let item = |mesh, model, color, metallic| DrawItem {
        mesh: Arc::new(RenderMesh::build(&mesh)),
        model,
        color,
        metallic,
        roughness: 0.22,
        emission: 0.0,
        toon: false,
        toon_style: Default::default(),
        pure_emission: false,
        uv_transform: [1.0, 1.0, 0.0, 0.0],
        bump: 1.0,
        base_tex: None,
        norm_tex: None,
        emit_tex: None,
        surface: Default::default(),
        selected: 0,
        wire: None,
        cast_shadow: true,
        receive_shadow: true,
    };
    let camera = Vec3::new(8.0, -11.0, 7.0);
    let mut frame = FrameDesc {
        view: crate::camera::look_at(camera, Vec3::new(0.0, 0.0, 0.5), Vec3::Z),
        proj: crate::camera::perspective(50_f32.to_radians(), 640.0 / 360.0, 0.1, 100.0),
        cam_pos: camera,
        items: vec![
            item(
                primitives::plane(14.0),
                Mat4::IDENTITY,
                [0.6, 0.6, 0.6, 1.0],
                0.0,
            ),
            item(
                primitives::cube(2.0),
                Mat4::from_translation(Vec3::new(-1.5, 0.0, 1.0)),
                [0.65, 0.22, 0.08, 1.0],
                0.0,
            ),
            item(
                primitives::uv_sphere(32, 16, 1.0),
                Mat4::from_translation(Vec3::new(1.5, 0.0, 1.0)),
                [0.8, 0.85, 0.9, 1.0],
                0.95,
            ),
        ],
        quads: vec![],
        tint: vec![],
        batches: vec![],
        particles: vec![],
        lights: vec![GpuLight {
            pos: [-0.5, 0.85, 0.15, 0.0],
            color: [2.0, 1.8, 1.6, 0.0],
            dir: [0.0; 3],
            ..Default::default()
        }],
        ambient: [0.06; 3],
        background: [0.1, 0.12, 0.15, 1.0],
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
    let folder = std::env::var("ATLAS_LIGHTING_PROOF")
        .unwrap_or_else(|_| "/tmp/atlas-lighting-proof".into());
    std::fs::create_dir_all(&folder).unwrap();
    let mut images = vec![];
    for mode in ["before", "shadow", "environment", "ao", "shafts", "after"] {
        frame.lighting = Look::default();
        frame.lighting.shadows = matches!(mode, "shadow" | "after");
        frame.lighting.environment = matches!(mode, "environment" | "after");
        frame.lighting.ao = matches!(mode, "ao" | "after");
        frame.lighting.shafts = matches!(mode, "shafts" | "after");
        frame.post = Some(crate::postfx::PostDesc {
            look: frame.lighting.clone(),
            quality: Default::default(),
            msaa: 1,
            post_scale: 1.0,
            world: [0.1; 3],
            transparent: false,
            time: 0.0,
            dof: None,
            px_scale: 1.0,
            motion: None,
        });
        gl.finish();
        let start = std::time::Instant::now();
        let px = renderer.render_image(&gl, &frame, 640, 360, 1).unwrap();
        gl.finish();
        eprintln!(
            "LIGHTING {es} {mode} elapsed_with_readback_ms={:.2}",
            start.elapsed().as_secs_f64() * 1000.0
        );
        assert_eq!(gl.get_error(), glow::NO_ERROR, "GL error for {mode}");
        image::save_buffer(
            format!(
                "{folder}/{}-{mode}.png",
                if es { "gles" } else { "desktop" }
            ),
            &px,
            640,
            360,
            image::ColorType::Rgba8,
        )
        .unwrap();
        images.push(px);
    }
    for i in 1..images.len() {
        let changed = images[0]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(images[i].as_chunks::<4>().0.iter())
            .filter(|(a, b)| a != b)
            .count();
        eprintln!("LIGHTING mode={i} changed_pixels={changed}");
        assert!(changed > 500, "effect {i} did not alter scene");
    }
    // Issue 95: screen reflections, contact shadows, bounce light, fog beams.
    let mut realistic = vec![];
    for mode in ["ssr", "contact", "gi", "volumetric", "realistic"] {
        frame.lighting = Look::default();
        let all = mode == "realistic";
        frame.lighting.shadows = matches!(mode, "volumetric") || all;
        frame.lighting.environment = all;
        frame.lighting.ao = all;
        frame.lighting.ssr = matches!(mode, "ssr") || all;
        frame.lighting.contact_shadows = matches!(mode, "contact") || all;
        frame.lighting.contact_length = 1.5;
        frame.lighting.ssgi = matches!(mode, "gi") || all;
        frame.lighting.volumetric = matches!(mode, "volumetric") || all;
        frame.post.as_mut().unwrap().look = frame.lighting.clone();
        gl.finish();
        let start = std::time::Instant::now();
        let px = renderer.render_image(&gl, &frame, 640, 360, 1).unwrap();
        gl.finish();
        eprintln!("LIGHTING95 {es} {mode} elapsed_with_readback_ms={:.2}", start.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(gl.get_error(), glow::NO_ERROR, "GL error for {mode}");
        image::save_buffer(format!("{folder}/{}-{mode}.png", if es { "gles" } else { "desktop" }), &px, 640, 360, image::ColorType::Rgba8).unwrap();
        let changed = images[0].as_chunks::<4>().0.iter().zip(px.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
        eprintln!("LIGHTING95 mode={mode} changed_pixels={changed}");
        assert!(changed > 300, "effect {mode} did not alter scene");
        realistic.push(px);
    }
    assert_eq!(realistic[0], {
        frame.lighting = Look { ssr: true, ..Look::default() };
        frame.post.as_mut().unwrap().look = frame.lighting.clone();
        renderer.render_image(&gl, &frame, 640, 360, 1).unwrap()
    }, "SSR must be deterministic");
    let artistic_base = frame.clone();
    frame.lighting = Look::default();
    frame.post = None;
    let plain = renderer.render_image(&gl, &frame,640,360,1).unwrap();
    for style in 1..=3 {
        for it in &mut frame.items { it.toon_style = atlas_core::scene::ToonStyle::preset(style); }
        let pixels = renderer.render_image(&gl,&frame,640,360,1).unwrap();
        let changed = pixels.as_chunks::<4>().0.iter().zip(plain.as_chunks::<4>().0).filter(|(a,b)| a != b).count();
        eprintln!("TOON es={es} style={style} changed_pixels={changed} GL_error={}",gl.get_error());
        assert!(changed > 100);
        image::save_buffer(format!("{folder}/{}-toon-{style}.png",if es {"gles"} else {"desktop"}),&pixels,640,360,image::ColorType::Rgba8).unwrap();
        assert_eq!(pixels,renderer.render_image(&gl,&frame,640,360,1).unwrap());
        assert_eq!(gl.get_error(),glow::NO_ERROR);
    }
    for it in &mut frame.items { it.toon_style = Default::default(); }
    frame.items[1].toon_style.outline = 4.0;
    let hull = renderer.render_image(&gl,&frame,640,360,1).unwrap();
    let changed = hull.iter().zip(&plain).filter(|(a,b)|a != b).count();
    eprintln!("TOON es={es} outline_only_changed_channels={changed}");
    assert!(changed > 100);
    frame.items[1].color[3] = 0.5;
    let transparent_hull = renderer.render_image(&gl,&frame,640,360,1).unwrap();
    frame.items[1].toon_style.outline = 0.0;
    assert_eq!(transparent_hull,renderer.render_image(&gl,&frame,640,360,1).unwrap());
    frame.items[1].color[3] = 1.0;
    frame.items[1].base_tex = Some(Arc::new(crate::textures::TexImage {
        width: 2, height: 2, rgba: [255,0,0,255, 0,255,0,255, 0,0,255,255, 255,255,0,255].to_vec(), hdr_f16: None, live:false, patch: None,
    }));
    for style in 0..=3 {
        frame.items[1].toon = true;
        frame.items[1].toon_style = atlas_core::scene::ToonStyle::preset(style);
        let textured = renderer.render_image(&gl,&frame,640,360,1).unwrap();
        let tex = frame.items[1].base_tex.take();
        let untextured = renderer.render_image(&gl,&frame,640,360,1).unwrap();
        assert!(textured != untextured,"textures must survive style {style}");
        frame.items[1].base_tex = tex;
    }
    assert_eq!(gl.get_error(),glow::NO_ERROR);
    frame.items.truncate(1);
    frame.items[0].mesh = Arc::new(RenderMesh::build(&primitives::uv_sphere(64,32,1.0)));
    frame.items[0].model = Mat4::IDENTITY;
    frame.items[0].color = [1.0;4];
    frame.items[0].base_tex = None;
    frame.items[0].toon = false;
    frame.items[0].toon_style = Default::default();
    frame.items[0].toon_style.outline = 4.0;
    frame.items[0].toon_style.outline_color = [0.0;3];
    frame.background = [1.0;4];
    frame.shading = Shading::Solid;
    for ortho in [false,true] {
        for distance in [5.0,10.0] {
            frame.cam_pos = Vec3::new(0.0,-distance,0.0);
            frame.view = crate::camera::look_at(frame.cam_pos,Vec3::ZERO,Vec3::Z);
            frame.proj = if ortho { crate::camera::orthographic(-3.0,3.0,-1.6875,1.6875,0.1,100.0) }
                else { crate::camera::perspective(50_f32.to_radians(),640.0/360.0,0.1,100.0) };
            let px = renderer.render_image(&gl,&frame,640,360,1).unwrap();
            let row = &px[180*640*4..181*640*4];
            let width = row.as_chunks::<4>().0[..320].iter().filter(|c| c[0]<30 && c[1]<30 && c[2]<30).count();
            eprintln!("TOON es={es} ortho={ortho} distance={distance} left_outline_pixels={width}");
            assert!((2..=6).contains(&width),"4px hull must remain constant within raster tolerance");
        }
    }
    assert_eq!(gl.get_error(),glow::NO_ERROR);
    frame = artistic_base;
    frame.lighting = Look {
        shadows: true,
        ..Default::default()
    };
    frame.post.as_mut().unwrap().look = frame.lighting.clone();
    for it in &mut frame.items {
        it.cast_shadow = false;
    }
    let no_cast = renderer.render_image(&gl, &frame, 640, 360, 1).unwrap();
    assert_eq!(no_cast, images[0], "cast flag must remove all shadowing");
    for it in &mut frame.items {
        it.cast_shadow = true;
        it.receive_shadow = false;
    }
    let no_receive = renderer.render_image(&gl, &frame, 640, 360, 1).unwrap();
    assert_eq!(
        no_receive, images[0],
        "receive flag must remove all shadowing"
    );
    for it in &mut frame.items {
        it.receive_shadow = true;
    }
    assert_eq!(
        renderer.render_image(&gl, &frame, 640, 360, 1).unwrap(),
        images[1],
        "repeat export must be deterministic"
    );
    let mut post = crate::postfx::PostFx::new(&gl, es).unwrap();
    let p = frame.post.as_ref().unwrap();
    let mut viewport = vec![0; 640 * 360 * 4];
    let mut export = viewport.clone();
    post.run(
        &mut renderer,
        &gl,
        &frame,
        p,
        crate::postfx::Slot::View,
        640,
        360,
        false,
    )
    .unwrap();
    post.read(&gl, crate::postfx::Slot::View, &mut viewport);
    post.run(
        &mut renderer,
        &gl,
        &frame,
        p,
        crate::postfx::Slot::Render,
        640,
        360,
        false,
    )
    .unwrap();
    post.read(&gl, crate::postfx::Slot::Render, &mut export);
    assert_eq!(
        viewport, export,
        "same settings must match between viewport and export"
    );
    post.destroy(&gl);
    // Resize exercises disposal/recreation of post targets; shadow stays bounded.
    renderer.render_image(&gl, &frame, 320, 180, 1).unwrap();
    renderer.destroy(&gl);
    assert_eq!(gl.get_error(), glow::NO_ERROR);
    eglMakeCurrent(d, null, null, null);
    eglDestroyContext(d, context);
    eglDestroySurface(d, surface);
    eglTerminate(d);
}
