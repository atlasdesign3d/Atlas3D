//! Viewport navigation camera (orbit around a target, Z-up).

use atlas_core::glam::{Mat4, Vec2, Vec3};

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ViewCam {
    pub target: Vec3,
    pub dist: f32,
    /// Degrees. yaw around Z, pitch above the XY plane.
    pub yaw: f32,
    pub pitch: f32,
    pub fov: f32,
    pub ortho: bool,
}

impl Default for ViewCam {
    fn default() -> Self {
        Self { target: Vec3::ZERO, dist: 15.0, yaw: -50.0, pitch: 25.0, fov: 50.0, ortho: false }
    }
}

/// Camera used for one frame: matrices + helpers for picking.
#[derive(Clone, Copy)]
pub struct Eye {
    pub view: Mat4,
    pub proj: Mat4,
    pub pos: Vec3,
    pub ortho: bool,
    /// Viewport rect in points.
    pub rect_min: Vec2,
    pub size: Vec2,
}

impl ViewCam {
    pub fn eye_pos(&self) -> Vec3 {
        let (y, p) = (self.yaw.to_radians(), self.pitch.to_radians());
        // yaw = -90 looks from -Y (front view).
        self.target + Vec3::new(p.cos() * y.cos(), p.cos() * y.sin(), p.sin()) * self.dist
    }

    pub fn up(&self) -> Vec3 {
        let (y, p) = (self.yaw.to_radians(), self.pitch.to_radians());
        // Derivative of the eye direction w.r.t. pitch: always perpendicular.
        Vec3::new(-p.sin() * y.cos(), -p.sin() * y.sin(), p.cos())
    }

    pub fn view(&self) -> Mat4 {
        crate::camera::look_at(self.eye_pos(), self.target, self.up())
    }

    pub fn proj(&self, aspect: f32) -> Mat4 {
        let near = (self.dist * 0.002).clamp(0.001, 0.1);
        let far = (self.dist * 50.0).max(1000.0);
        if self.ortho {
            let h = self.dist * (self.fov.to_radians() * 0.5).tan();
            crate::camera::orthographic(-h * aspect, h * aspect, -h, h, -far, far)
        } else {
            crate::camera::perspective(self.fov.to_radians(), aspect, near, far)
        }
    }

    pub fn orbit(&mut self, d: Vec2) {
        self.yaw -= d.x * 0.4;
        self.pitch = (self.pitch + d.y * 0.4).clamp(-89.9, 89.9);
    }

    pub fn pan(&mut self, d: Vec2, viewport_h: f32) {
        let scale = 2.0 * self.dist * (self.fov.to_radians() * 0.5).tan() / viewport_h.max(1.0);
        let fwd = (self.target - self.eye_pos()).normalize();
        let right = fwd.cross(self.up()).normalize();
        self.target += (-right * d.x + self.up() * d.y) * scale;
    }

    /// Closest the orbit distance gets in perspective; nearer than this the
    /// view walks forward instead (see `zoom`).
    pub const DOLLY_MIN: f32 = 0.35;

    pub fn zoom(&mut self, factor: f32) {
        // Zooming in multiplies the distance to the orbit centre, so near the
        // centre every step was smaller than the last: the view seemed stuck
        // («it won't let me get closer»), and panning (scaled by the same
        // distance) almost stopped too. Close to the centre the camera now
        // moves forward through it, centre and all, at a steady pace.
        if !self.ortho && factor < 1.0 && self.dist * factor < Self::DOLLY_MIN {
            let fwd = (self.target - self.eye_pos()).normalize_or_zero();
            let step = (Self::DOLLY_MIN * (1.0 - factor)).max(0.002);
            let keep = self.dist.max(Self::DOLLY_MIN);
            let eye = self.eye_pos() + fwd * step;
            self.dist = keep;
            self.target = eye + fwd * keep;
            return;
        }
        self.dist = (self.dist * factor).clamp(0.01, 10_000.0);
    }

    pub fn set_view(&mut self, yaw: f32, pitch: f32) {
        self.yaw = yaw;
        self.pitch = pitch;
    }

    pub fn frame(&mut self, lo: Vec3, hi: Vec3) {
        self.target = (lo + hi) * 0.5;
        let r = ((hi - lo).length() * 0.5).max(0.25);
        self.dist = r / (self.fov.to_radians() * 0.5).sin() * 1.1;
    }

    pub fn eye(&self, rect_min: Vec2, size: Vec2) -> Eye {
        Eye { view: self.view(), proj: self.proj(size.x / size.y.max(1.0)), pos: self.eye_pos(), ortho: self.ortho, rect_min, size }
    }
}

impl Eye {
    pub fn from_matrices(view: Mat4, proj: Mat4, ortho: bool, rect_min: Vec2, size: Vec2) -> Self {
        Eye { view, proj, pos: view.inverse().w_axis.truncate(), ortho, rect_min, size }
    }

    /// World -> screen point (None if behind the camera).
    pub fn project(&self, p: Vec3) -> Option<Vec2> {
        let c = self.proj * self.view * p.extend(1.0);
        if c.w <= 1e-6 {
            return None;
        }
        let n = c.truncate() / c.w;
        Some(self.rect_min + Vec2::new((n.x * 0.5 + 0.5) * self.size.x, (0.5 - n.y * 0.5) * self.size.y))
    }

    /// Screen point -> world ray (origin, direction).
    pub fn ray(&self, s: Vec2) -> (Vec3, Vec3) {
        let l = s - self.rect_min;
        let ndc = Vec2::new(l.x / self.size.x * 2.0 - 1.0, 1.0 - l.y / self.size.y * 2.0);
        let inv = (self.proj * self.view).inverse();
        let a = inv.project_point3(ndc.extend(-1.0));
        let b = inv.project_point3(ndc.extend(1.0));
        (a, (b - a).normalize())
    }

    /// World units per screen pixel at a point (for drag scaling).
    pub fn units_per_px(&self, p: Vec3) -> f32 {
        let (Some(a), Some(b)) = (self.project(p), self.project(p + self.right() * 1.0)) else { return 0.01 };
        1.0 / (b - a).length().max(1e-6)
    }

    pub fn right(&self) -> Vec3 {
        self.view.inverse().x_axis.truncate().normalize()
    }
    pub fn up(&self) -> Vec3 {
        self.view.inverse().y_axis.truncate().normalize()
    }
    pub fn forward(&self) -> Vec3 {
        -self.view.inverse().z_axis.truncate().normalize()
    }

    /// Move a point on the plane facing the camera by a screen delta.
    pub fn screen_delta_to_world(&self, p: Vec3, d: Vec2) -> Vec3 {
        let k = self.units_per_px(p);
        (self.right() * d.x - self.up() * d.y) * k
    }
}

/// Right-handed view matrix (OpenGL conventions).
pub fn look_at(eye: Vec3, target: Vec3, up: Vec3) -> Mat4 {
    let f = (target - eye).normalize();
    let s = f.cross(up).normalize();
    let u = s.cross(f);
    Mat4::from_cols(
        atlas_core::glam::Vec4::new(s.x, u.x, -f.x, 0.0),
        atlas_core::glam::Vec4::new(s.y, u.y, -f.y, 0.0),
        atlas_core::glam::Vec4::new(s.z, u.z, -f.z, 0.0),
        atlas_core::glam::Vec4::new(-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0),
    )
}

/// OpenGL perspective projection (clip z in -1..1).
pub fn perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let f = 1.0 / (fov_y * 0.5).tan();
    let nf = 1.0 / (near - far);
    Mat4::from_cols_array(&[f / aspect, 0., 0., 0., 0., f, 0., 0., 0., 0., (far + near) * nf, -1., 0., 0., 2. * far * near * nf, 0.])
}

/// OpenGL orthographic projection.
pub fn orthographic(l: f32, r: f32, b: f32, t: f32, n: f32, f: f32) -> Mat4 {
    Mat4::from_cols_array(&[
        2. / (r - l), 0., 0., 0.,
        0., 2. / (t - b), 0., 0.,
        0., 0., -2. / (f - n), 0.,
        -(r + l) / (r - l), -(t + b) / (t - b), -(f + n) / (f - n), 1.,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_roundtrip() {
        let cam = ViewCam::default();
        let eye = cam.eye(Vec2::ZERO, Vec2::new(800.0, 600.0));
        // The target is in the middle of the screen.
        let c = eye.project(cam.target).unwrap();
        assert!((c - Vec2::new(400.0, 300.0)).length() < 0.01, "{c}");
        let (o, d) = eye.ray(Vec2::new(400.0, 300.0));
        assert!((o + d * (cam.target - o).length() - cam.target).length() < 1e-2);
    }

    #[test]
    fn zoom_in_keeps_moving_near_the_centre() {
        let mut v = ViewCam::default();
        let start_eye = v.eye_pos();
        for _ in 0..400 {
            v.zoom(0.9);
        }
        // Never stuck at the centre: the eye went past where the centre was.
        assert!(v.dist >= ViewCam::DOLLY_MIN - 1e-4);
        assert!((v.eye_pos() - start_eye).length() > 15.0 + 1.0, "the camera must keep moving forward");
        // Zooming out still works afterwards.
        let d = v.dist;
        v.zoom(1.5);
        assert!(v.dist > d);
    }
}
