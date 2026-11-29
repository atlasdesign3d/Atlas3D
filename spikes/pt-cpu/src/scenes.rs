//! Procedural scenes: triangle soups for BVH benchmarks and renderable test scenes.
use crate::bsdf::*;
use crate::math::*;
use crate::pt::*;

fn hash(i: u32) -> f32 {
    let mut r = Rng::new(0xC0FFEE, i as u64, 7);
    r.f32()
}

pub fn uv_sphere(c: V3, r: f32, nlat: usize, nlon: usize, out: &mut Vec<[V3; 3]>) {
    let p = |i: usize, j: usize| {
        let th = PI * i as f32 / nlat as f32;
        let ph = 2.0 * PI * j as f32 / nlon as f32;
        c + v3(th.sin() * ph.cos(), th.cos(), th.sin() * ph.sin()) * r
    };
    for i in 0..nlat {
        for j in 0..nlon {
            let (a, b, cc, d) = (p(i, j), p(i + 1, j), p(i + 1, j + 1), p(i, j + 1));
            if i > 0 {
                out.push([a, b, d]);
            }
            if i < nlat - 1 {
                out.push([b, cc, d]);
            }
        }
    }
}

/// ~n triangles: half heightfield terrain + half small overlapping spheres. Deterministic.
pub fn soup(n: usize) -> Vec<[V3; 3]> {
    let mut t = Vec::with_capacity(n + 2048);
    let g = ((n / 2) as f64 / 2.0).sqrt() as usize;
    let h = |x: f32, z: f32| 0.12 * ((3.0 * x).sin() + (4.0 * z).cos() + 0.5 * (11.0 * x + 7.0 * z).sin());
    let pt = |i: usize, j: usize| {
        let x = -1.0 + 2.0 * i as f32 / g as f32;
        let z = -1.0 + 2.0 * j as f32 / g as f32;
        v3(x, h(x, z), z)
    };
    for i in 0..g {
        for j in 0..g {
            let (a, b, c, d) = (pt(i, j), pt(i + 1, j), pt(i + 1, j + 1), pt(i, j + 1));
            t.push([a, b, c]);
            t.push([a, c, d]);
        }
    }
    let per = 16 * 32 * 2 - 64;
    let k = (n - t.len()) / per;
    for s in 0..k as u32 {
        let c = v3(-1.0 + 2.0 * hash(s * 4), 0.1 + 0.7 * hash(s * 4 + 1), -1.0 + 2.0 * hash(s * 4 + 2));
        let r = 0.02 + 0.04 * hash(s * 4 + 3);
        uv_sphere(c, r, 16, 32, &mut t);
    }
    t
}

/// Animated version of the soup (for refit): smooth displacement over time `ph`.
pub fn deform(src: &[[V3; 3]], ph: f32) -> Vec<[V3; 3]> {
    src.iter()
        .map(|t| {
            let f = |p: V3| v3(p.x + 0.02 * (5.0 * p.z + ph).sin(), p.y + 0.03 * (4.0 * p.x + ph).cos(), p.z);
            [f(t[0]), f(t[1]), f(t[2])]
        })
        .collect()
}

pub fn soup_camera() -> Camera {
    Camera::new(v3(0.0, 1.2, -2.2), v3(0.0, 0.2, 0.0), v3(0.0, 1.0, 0.0), 50.0, 4.0 / 3.0)
}

fn add_quad(b: &mut SceneBuilder, p: [V3; 4], mat: u32, obj: u32) {
    b.add_tri([p[0], p[1], p[2]], mat, obj, None);
    b.add_tri([p[0], p[2], p[3]], mat, obj, None);
}
fn add_box(b: &mut SceneBuilder, c: V3, half: V3, ang: f32, mat: u32, obj: u32) {
    let (s, co) = ang.sin_cos();
    let rot = |p: V3| v3(c.x + p.x * co - p.z * s, c.y + p.y, c.z + p.x * s + p.z * co);
    let k = |x: f32, y: f32, z: f32| rot(v3(x * half.x, y * half.y, z * half.z));
    let v = [k(-1., -1., -1.), k(1., -1., -1.), k(1., 1., -1.), k(-1., 1., -1.), k(-1., -1., 1.), k(1., -1., 1.), k(1., 1., 1.), k(-1., 1., 1.)];
    for f in [[0, 3, 2, 1], [4, 5, 6, 7], [0, 1, 5, 4], [3, 7, 6, 2], [0, 4, 7, 3], [1, 2, 6, 5]] {
        add_quad(b, [v[f[0]], v[f[1]], v[f[2]], v[f[3]]], mat, obj);
    }
}

/// Cornell box (units 0..555). `mixed`: replaces the two blocks by a GGX sphere and a glass sphere.
pub fn cornell(mixed: bool) -> Scene {
    let mut b = SceneBuilder::new();
    let white = b.mat(Material::diffuse(v3(0.73, 0.73, 0.73)));
    let red = b.mat(Material::diffuse(v3(0.65, 0.05, 0.05)));
    let green = b.mat(Material::diffuse(v3(0.12, 0.45, 0.15)));
    let s = 555.0;
    add_quad(&mut b, [v3(0., 0., 0.), v3(s, 0., 0.), v3(s, 0., s), v3(0., 0., s)], white, 1); // floor
    add_quad(&mut b, [v3(0., s, 0.), v3(0., s, s), v3(s, s, s), v3(s, s, 0.)], white, 2); // ceiling
    add_quad(&mut b, [v3(0., 0., s), v3(s, 0., s), v3(s, s, s), v3(0., s, s)], white, 3); // back
    add_quad(&mut b, [v3(s, 0., 0.), v3(s, s, 0.), v3(s, s, s), v3(s, 0., s)], red, 4);
    add_quad(&mut b, [v3(0., 0., 0.), v3(0., 0., s), v3(0., s, s), v3(0., s, 0.)], green, 5);
    if mixed {
        let metal = b.mat(Material::glossy(V3::ZERO, v3(0.95, 0.64, 0.54), 0.25));
        let glass = b.mat(Material::glass(1.5));
        b.add_sphere(v3(170.0, 100.0, 170.0), 100.0, 32, 64, metal, 6);
        b.add_sphere(v3(380.0, 100.0, 310.0), 100.0, 32, 64, glass, 7);
        let plastic = b.mat(Material::glossy(v3(0.2, 0.3, 0.7), v3(0.04, 0.04, 0.04), 0.35));
        add_box(&mut b, v3(300.0, 90.0, 80.0), v3(60.0, 90.0, 60.0), 0.4, plastic, 8);
    } else {
        add_box(&mut b, v3(185.0, 82.5, 169.0), v3(82.5, 82.5, 82.5), -0.3, white, 6);
        add_box(&mut b, v3(368.0, 165.0, 351.0), v3(82.5, 165.0, 82.5), 0.3, white, 7);
    }
    // area light on the ceiling, facing down (cross(e1,e2) = -y)
    b.add_area_light(v3(213.0, 554.0, 227.0), v3(130.0, 0.0, 0.0), v3(0.0, 0.0, 105.0), v3(15.0, 15.0, 15.0), 9);
    b.cam = Camera::new(v3(278.0, 273.0, -800.0), v3(278.0, 273.0, 0.0), v3(0.0, 1.0, 0.0), 40.0, 4.0 / 3.0);
    b.build()
}

/// Unit diffuse (or other) sphere in a uniform white environment, radiance 1.
pub fn furnace(mat: Material) -> Scene {
    let mut b = SceneBuilder::new();
    let m = b.mat(mat);
    b.add_sphere(V3::ZERO, 1.0, 64, 128, m, 1);
    b.env = Some((V3::ONE, V3::ONE));
    b.cam = Camera::new(v3(0.0, 0.0, -4.0), V3::ZERO, v3(0.0, 1.0, 0.0), 25.0, 1.0);
    b.build()
}

/// Large diffuse plane seen from above under a sun only (analytic radiance = albedo*Ls*omega*cos/pi).
pub fn sun_plane(albedo: f32, sun_dir: V3, ang_radius: f32, le: f32) -> Scene {
    let mut b = SceneBuilder::new();
    let m = b.mat(Material::diffuse(V3::splat(albedo)));
    let s = 5000.0;
    add_quad(&mut b, [v3(-s, 0., -s), v3(-s, 0., s), v3(s, 0., s), v3(s, 0., -s)], m, 1);
    b.set_sun(sun_dir, ang_radius, V3::splat(le));
    b.cam = Camera::new(v3(0.0, 10.0, 0.0), v3(0.0, 0.0, 0.01), v3(0.0, 0.0, 1.0), 20.0, 1.0);
    b.build()
}
