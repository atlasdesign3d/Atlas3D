//! `ATLAS_SHOT=/tmp/x.png ATLAS_SETUP=formatedges cargo run -p atlas3d`
//!
//! End-to-end check that the real render path draws the camera frame where
//! the maths says: a flat plane covering exactly 90 % of the frame is
//! rendered in each aspect format × sensor fit, and the edges of what was
//! drawn are compared with the expected 5 % / 95 % lines (limit: 1 px).
//! Results go to stderr as `SELFTEST ...` lines.

use crate::app::App;
use atlas_core::cam_format::{self as cf, AspectPreset, CameraFormat, SensorFit};
use atlas_core::glam::{Mat4, Vec3};
use atlas_core::scene::{Camera, ObjKind, Object, Scene};
use eframe::egui;
use std::cell::RefCell;

#[derive(Default)]
struct St {
    case: usize,
    waiting: bool,
    worst: f32,
    failed: u32,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
}

fn cases() -> Vec<CameraFormat> {
    let mut v = Vec::new();
    for fit in SensorFit::ALL {
        for p in AspectPreset::ALL {
            let mut f = CameraFormat::new(854, 480, fit);
            if p == AspectPreset::Custom {
                f.set_size(777, 401);
            } else {
                f.set_preset(p);
            }
            f.sensor_fit = fit;
            v.push(f);
        }
    }
    v
}

/// True while this self-test owns the run.
pub fn step(app: &mut App, ctx: &egui::Context, frame: u64) -> bool {
    if frame < 6 {
        return true;
    }
    let cases = cases();
    let i = ST.with(|s| s.borrow().case);
    if !ST.with(|s| s.borrow().waiting) {
        if i == 0 {
            // A clean scene: one camera above a plane, default sun.
            app.ui_state.welcome = false;
            app.scene = Scene::default();
            let cam = app.scene.add(Object::new(0, "Camera", ObjKind::Camera(Camera { fov_deg: 50.0, near: 0.1, far: 100.0, dof: Default::default(), format: None })));
            app.scene.set_world_matrix(cam, Mat4::from_translation(Vec3::new(0.0, 0.0, 10.0)));
            app.scene.active_camera = Some(cam);
            let plane = atlas_core::primitives::Primitive::Plane.build();
            let m = atlas_core::mesh::MeshRef::new(plane);
            app.scene.add(Object::new(0, "Plane", ObjKind::Mesh(m)));
            app.scene.render.samples = 2;
            app.scene.look.enabled = false;
        }
        if i >= cases.len() {
            let (worst, failed) = ST.with(|s| (s.borrow().worst, s.borrow().failed));
            eprintln!("SELFTEST format edges: {} cases, worst edge error {worst:.2} px, failed {failed}: {}", cases.len(), if failed == 0 { "ok" } else { "FAILED" });
            app.saved_marker();
            app.ui_state.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return true;
        }
        let f = cases[i];
        let cam = app.scene.active_camera.unwrap();
        if let Some(ObjKind::Camera(c)) = app.scene.get_mut(cam).map(|o| &mut o.kind) {
            c.format = Some(f);
        }
        // Plane at z = 0 (distance 10) covering 90 % of the frame.
        let (tx, ty) = cf::half_tans(50.0, f.width, f.height, f.sensor_fit);
        let plane = app.scene.objects.iter().find(|o| o.name == "Plane").map(|o| o.id).unwrap();
        let ext = app.scene.get(plane).and_then(|o| o.mesh()).map(|m| {
            let (mut mx, mut my) = (0.0f32, 0.0f32);
            for v in &m.verts {
                mx = mx.max(v.x.abs());
                my = my.max(v.y.abs());
            }
            (mx, my)
        });
        let (bx, by) = ext.unwrap();
        app.scene.get_mut(plane).unwrap().scale = Vec3::new(tx * 10.0 * 0.9 / bx, ty * 10.0 * 0.9 / by, 1.0);
        app.render_image = None;
        app.begin_render(false, None);
        ST.with(|s| s.borrow_mut().waiting = true);
        return true;
    }
    if app.render_job.is_some() {
        return true;
    }
    let Some((w, h, px)) = app.render_image.clone() else { return true };
    let f = cases[i];
    let bg = [px[0], px[1], px[2]];
    let differs = |x: u32, y: u32| {
        let p = &px[((y * w + x) * 4) as usize..];
        (0..3).any(|k| (p[k] as i32 - bg[k] as i32).abs() > 24)
    };
    let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
    for y in 0..h {
        for x in 0..w {
            if differs(x, y) {
                x0 = x0.min(x);
                x1 = x1.max(x + 1);
                y0 = y0.min(y);
                y1 = y1.max(y + 1);
            }
        }
    }
    let (fw, fh) = (w as f32, h as f32);
    let err = [(x0 as f32 - fw * 0.05).abs(), (x1 as f32 - fw * 0.95).abs(), (y0 as f32 - fh * 0.05).abs(), (y1 as f32 - fh * 0.95).abs()].into_iter().fold(0.0f32, f32::max);
    let ok = (w, h) == (f.width, f.height) && err <= 1.0;
    eprintln!("SELFTEST format {}x{} {:?} {:?}: image {w}x{h}, bbox x {x0}..{x1} y {y0}..{y1}, max edge error {err:.2} px: {}", f.width, f.height, f.preset, f.sensor_fit, if ok { "ok" } else { "FAILED" });
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.worst = s.worst.max(err);
        s.failed += !ok as u32;
        s.case += 1;
        s.waiting = false;
    });
    true
}
