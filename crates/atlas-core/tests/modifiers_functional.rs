//! Functional tests of the 24 modifiers: known input meshes, topology /
//! volume / UV / material-slot checks, degenerate inputs (no panic, finite
//! output), serialisation round trip, undo/redo and a time budget.

use atlas_core::csg::BooleanOp;
use atlas_core::deform::{CastShape, Lattice, ShrinkMode};
use atlas_core::history::History;
use atlas_core::mesh::{Mesh, MeshRef};
use atlas_core::modifiers::{self, EvalCtx, ModKind, Modifier, Target};
use atlas_core::primitives;
use atlas_core::scene::{ObjKind, Object, Scene};
use glam::{Mat4, Vec2, Vec3};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Instant;

const MESH_T: u64 = 1; // sphere target (Shrinkwrap)
const LAT_T: u64 = 2; // lattice target
const EMPTY_T: u64 = 3; // hook target / boolean cutter id (resolved separately)

/// Kinds with every target wired to something real.
fn kinds() -> Vec<ModKind> {
    ModKind::TEMPLATES
        .iter()
        .map(|(_, f)| {
            let mut k = f();
            let id = match k {
                ModKind::Shrinkwrap { .. } => MESH_T,
                ModKind::Lattice { .. } => LAT_T,
                _ => EMPTY_T,
            };
            if let Some(t) = k.target_mut() {
                *t = Some(id);
            }
            k
        })
        .collect()
}

fn eval(m: &Mesh, k: &ModKind, frame: f32) -> Mesh {
    let sphere = MeshRef::new(primitives::uv_sphere(12, 8, 1.2));
    let mut lat = Lattice::new([2, 2, 2]);
    // Push the top face of the lattice sideways.
    for (i, p) in lat.points.iter_mut().enumerate() {
        if i >= 4 {
            p.x += 0.3;
        }
    }
    let target = move |id: u64| match id {
        MESH_T => Some(Target { world: Mat4::from_translation(Vec3::new(0.2, 0.0, 0.0)), mesh: Some(sphere.clone()), lattice: None }),
        LAT_T => Some(Target { world: Mat4::IDENTITY, mesh: None, lattice: Some(lat.clone()) }),
        EMPTY_T => Some(Target { world: Mat4::from_translation(Vec3::new(0.0, 0.0, 0.5)), mesh: None, lattice: None }),
        _ => None,
    };
    let cutter = |id: u64| (id == EMPTY_T).then(|| {
        let mut c = primitives::cube(0.8);
        c.transform(Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0)));
        c
    });
    let curve = |id: u64| (id == EMPTY_T).then(|| vec![Vec3::ZERO, Vec3::new(1.0, 0.0, 1.0), Vec3::new(2.0, 0.0, 0.0)]);
    let ctx = EvalCtx { world: Mat4::IDENTITY, target: &target, quality: modifiers::SubdivQuality::VIEW };
    modifiers::apply_with(m, k, frame, &cutter, &curve, &ctx)
}

/// Structural validity every output must have.
fn check_valid(name: &str, input: &str, m: &Mesh) {
    for (i, v) in m.verts.iter().enumerate() {
        assert!(v.is_finite(), "{name} on {input}: vertex {i} is not finite: {v:?}");
    }
    for (fi, f) in m.faces.iter().enumerate() {
        assert!(f.iter().all(|&i| (i as usize) < m.verts.len()), "{name} on {input}: face {fi} points outside the vertices");
    }
    if !m.uvs.is_empty() {
        assert_eq!(m.uvs.len(), m.faces.len(), "{name} on {input}: UV rows != faces");
        for (fi, (f, u)) in m.faces.iter().zip(&m.uvs).enumerate() {
            assert_eq!(f.len(), u.len(), "{name} on {input}: face {fi} has {} corners but {} UVs", f.len(), u.len());
            assert!(u.iter().all(|c| c.is_finite()), "{name} on {input}: non-finite UV");
        }
    }
    if !m.sculpt_mask.is_empty() {
        assert_eq!(m.sculpt_mask.len(), m.verts.len(), "{name} on {input}: sculpt mask length");
    }
    if !m.vcolors.is_empty() {
        assert_eq!(m.vcolors.len(), m.verts.len(), "{name} on {input}: vertex colour length");
    }
    if !m.face_materials.is_empty() {
        assert_eq!(
            m.face_materials.len(),
            m.faces.len(),
            "{name} on {input}: face_materials length != faces"
        );
    }
}

fn signed_volume(m: &Mesh) -> f32 {
    m.triangles().map(|[a, b, c]| m.verts[a as usize].dot(m.verts[b as usize].cross(m.verts[c as usize])) / 6.0).sum()
}

fn area(m: &Mesh) -> f32 {
    m.triangles().map(|[a, b, c]| (m.verts[b as usize] - m.verts[a as usize]).cross(m.verts[c as usize] - m.verts[a as usize]).length() * 0.5).sum()
}

/// Every edge shared by exactly two faces (a closed 2-manifold).
fn is_closed(m: &Mesh) -> bool {
    let mut count = std::collections::HashMap::new();
    for f in &m.faces {
        for i in 0..f.len() {
            let (a, b) = (f[i], f[(i + 1) % f.len()]);
            *count.entry((a.min(b), a.max(b))).or_insert(0u32) += 1;
        }
    }
    !count.is_empty() && count.values().all(|&c| c == 2)
}

fn uv_cube() -> Mesh {
    let mut c = primitives::cube(2.0);
    c.unwrap_box(None);
    assert!(c.has_uvs());
    c
}

fn degenerate_inputs() -> Vec<(&'static str, Mesh)> {
    let v = Vec3::new;
    vec![
        ("empty", Mesh::default()),
        ("one vertex", Mesh::new(vec![Vec3::ZERO], vec![])),
        ("one triangle", Mesh::new(vec![v(0., 0., 0.), v(1., 0., 0.), v(0., 1., 0.)], vec![vec![0, 1, 2]])),
        ("zero-area triangle", Mesh::new(vec![Vec3::ZERO; 3], vec![vec![0, 1, 2]])),
        ("collinear quad", Mesh::new(vec![v(0., 0., 0.), v(1., 0., 0.), v(2., 0., 0.), v(3., 0., 0.)], vec![vec![0, 1, 2, 3]])),
        ("vertices without faces", Mesh::new(vec![v(0., 0., 0.), v(1., 1., 1.)], vec![])),
        ("flat flat", Mesh::new(vec![v(0., 0., 5.), v(1., 0., 5.), v(1., 1., 5.), v(0., 1., 5.)], vec![vec![0, 1, 2, 3]])),
        ("huge", { let mut c = primitives::cube(1.0e6); c.transform(Mat4::from_translation(Vec3::splat(1.0e6))); c }),
        ("tiny", primitives::cube(1.0e-6)),
        ("duplicate vertices", { let mut c = primitives::cube(1.0); let d = c.clone(); c.append(&d); c }),
    ]
}

#[test]
fn there_are_24_modifiers_and_all_have_a_name() {
    assert_eq!(ModKind::TEMPLATES.len(), 24);
    let mut names: Vec<_> = kinds().iter().map(|k| k.name()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 24, "names must be unique");
    for (label, f) in ModKind::TEMPLATES.iter() {
        assert_eq!(*label, f().name());
    }
}

#[test]
fn all_modifiers_give_valid_meshes_on_known_inputs() {
    let inputs: Vec<(&str, Mesh)> = vec![
        ("cube", primitives::cube(2.0)),
        ("uv cube", uv_cube()),
        ("sphere", primitives::uv_sphere(16, 8, 1.0)),
        ("torus", primitives::torus(16, 8, 1.0, 0.3)),
        ("grid", primitives::grid(4, 2.0)),
        ("cylinder", primitives::cylinder(12, 0.5, 2.0)),
    ];
    for k in kinds() {
        for (n, m) in &inputs {
            for frame in [0.0, 7.0] {
                let out = eval(m, &k, frame);
                check_valid(k.name(), n, &out);
            }
        }
    }
}

#[test]
fn all_modifiers_survive_degenerate_input_without_panic() {
    for k in kinds() {
        for (n, m) in degenerate_inputs() {
            let r = catch_unwind(AssertUnwindSafe(|| eval(&m, &k, 3.0)));
            let out = r.unwrap_or_else(|_| panic!("{} panicked on degenerate input '{n}'", k.name()));
            // Garbage in must not become NaN/out-of-range out, except for
            // the 'huge' input where f32 overflow in a derived value is possible.
            if n != "huge" {
                check_valid(k.name(), n, &out);
            }
        }
    }
}

#[test]
fn extreme_parameters_do_not_panic_or_produce_nan() {
    let cube = primitives::cube(2.0);
    let weird = [1.0e8, -1.0e9, 0.0, -0.0, 1.0e-30, f32::NAN, f32::INFINITY];
    let mut cases: Vec<ModKind> = Vec::new();
    for &x in &weird {
        cases.extend([
            ModKind::Solidify { thickness: x },
            ModKind::Smooth { factor: x, iterations: 3 },
            ModKind::Smooth { factor: 0.5, iterations: 100_000 },
            ModKind::Displace { strength: x, scale: x, seed: 0 },
            ModKind::Wave { height: x, width: x, speed: x },
            ModKind::Twist { angle_deg: x },
            ModKind::Bend { axis: 9, angle_deg: x },
            ModKind::Taper { axis: 9, factor: x },
            ModKind::Weld { distance: x },
            ModKind::Decimate { ratio: x },
            ModKind::Cast { shape: CastShape::Cube, factor: x, radius: x },
            ModKind::Screw { angle_deg: x, offset: x, steps: 0, iterations: 0 },
            ModKind::Wireframe { thickness: x, depth: x },
            ModKind::Skin { radius: x },
            ModKind::Bevel { width: x, segments: 1, profile: 0.5 },
            ModKind::Hook { target: Some(EMPTY_T), rest: None, radius: x, strength: x },
            ModKind::Lattice { target: Some(LAT_T), strength: x },
            ModKind::Shrinkwrap { target: Some(MESH_T), mode: ShrinkMode::Project, offset: x },
        ]);
    }
    cases.extend([
        ModKind::Array { count: 0, offset: Vec3::X },
        ModKind::Array { count: u32::MAX, offset: Vec3::X },
        ModKind::Subdivision { levels: u32::MAX, render_levels: Some(u32::MAX) },
        ModKind::Screw { angle_deg: 360.0, offset: 0.0, steps: u32::MAX, iterations: u32::MAX },
    ]);
    for k in cases {
        let t = Instant::now();
        let r = catch_unwind(AssertUnwindSafe(|| eval(&cube, &k, 0.0)));
        let out = r.unwrap_or_else(|_| panic!("{k:?} panicked"));
        assert!(t.elapsed().as_secs_f32() < 10.0, "{k:?} took {:?}", t.elapsed());
        let parameters_finite = format!("{k:?}").matches("NaN").count() + format!("{k:?}").matches("inf").count() == 0;
        if parameters_finite {
            check_valid(k.name(), &format!("{k:?}"), &out);
        } else {
            // Non-finite parameter: structure must still be sound (indices in range).
            for f in &out.faces {
                assert!(f.iter().all(|&i| (i as usize) < out.verts.len()), "{k:?}: bad indices");
            }
        }
    }
}

// ------------------------------------------------------------ specific behaviour

#[test]
fn subdivision_counts_closedness_and_shrinks_volume() {
    let cube = primitives::cube(2.0);
    let out = eval(&cube, &ModKind::Subdivision { levels: 2, render_levels: None }, 0.0);
    assert_eq!(out.faces.len(), 6 * 16);
    assert!(out.faces.iter().all(|f| f.len() == 4));
    assert!(is_closed(&out));
    let v = signed_volume(&out);
    assert!(v > 0.0 && v < signed_volume(&cube), "smoothing a cube lowers its volume, got {v}");
}

#[test]
fn mirror_doubles_geometry_and_keeps_normals_outward() {
    let mut half = primitives::cube(1.0);
    half.transform(Mat4::from_translation(Vec3::new(1.0, 0.0, 0.0)));
    let out = eval(&half, &ModKind::Mirror { axis: [true, false, false], merge: false }, 0.0);
    assert_eq!(out.faces.len(), 12);
    assert_eq!(out.verts.len(), 16);
    let (lo, hi) = out.bounds().unwrap();
    assert!((lo.x + hi.x).abs() < 1e-5, "symmetric about x=0");
    // Both halves wind outwards: positive total volume.
    assert!(signed_volume(&out) > 0.0);
    assert!((signed_volume(&out) - 2.0 * signed_volume(&half)).abs() < 1e-4);
}

#[test]
fn array_count_and_offset() {
    let cube = primitives::cube(1.0);
    let out = eval(&cube, &ModKind::Array { count: 5, offset: Vec3::new(0.0, 3.0, 0.0) }, 0.0);
    assert_eq!(out.verts.len(), 40);
    assert_eq!(out.faces.len(), 30);
    assert!((signed_volume(&out) - 5.0 * signed_volume(&cube)).abs() < 1e-3);
    let (lo, hi) = out.bounds().unwrap();
    assert!((hi.y - lo.y - (12.0 + cube.bounds().map(|(a, b)| b.y - a.y).unwrap())).abs() < 1e-4);
}

#[test]
fn array_keeps_uvs_and_smooth_flag() {
    let mut c = uv_cube();
    c.smooth = true;
    let out = eval(&c, &ModKind::Array { count: 3, offset: Vec3::X * 3.0 }, 0.0);
    assert!(out.smooth);
    assert_eq!(out.uvs.len(), out.faces.len());
}

#[test]
fn solidify_adds_a_shell_and_volume() {
    let plane = primitives::grid(2, 2.0);
    let out = eval(&plane, &ModKind::Solidify { thickness: 0.2 }, 0.0);
    assert!(out.faces.len() >= plane.faces.len() * 2, "front + back at least");
    let (lo, hi) = out.bounds().unwrap();
    assert!(hi.z - lo.z > 0.15, "has thickness: {}", hi.z - lo.z);
    assert!(is_closed(&out) || out.faces.len() > plane.faces.len() * 2);
    assert!(signed_volume(&out).abs() > 0.2 * 4.0 * 0.5, "volume ~ area*thickness, got {}", signed_volume(&out));
}

#[test]
fn smooth_relaxes_without_changing_topology_and_never_grows_bounds() {
    let mut sphere = primitives::uv_sphere(16, 8, 1.0);
    // roughen
    for (i, v) in sphere.verts.iter_mut().enumerate() {
        *v *= 1.0 + 0.05 * ((i % 5) as f32 - 2.0);
    }
    let out = eval(&sphere, &ModKind::Smooth { factor: 0.5, iterations: 5 }, 0.0);
    assert_eq!(out.faces, sphere.faces);
    assert_eq!(out.verts.len(), sphere.verts.len());
    let (a, b) = (sphere.bounds().unwrap(), out.bounds().unwrap());
    assert!(b.1.cmple(a.1 + Vec3::splat(1e-4)).all() && b.0.cmpge(a.0 - Vec3::splat(1e-4)).all());
    let rough = |m: &Mesh| { let r: Vec<f32> = m.verts.iter().map(|v| v.length()).collect(); let mean = r.iter().sum::<f32>() / r.len() as f32; r.iter().map(|x| (x - mean).powi(2)).sum::<f32>() };
    assert!(rough(&out) < rough(&sphere), "smoothing reduces radial variance");
}

#[test]
fn displace_is_deterministic_and_seed_dependent_and_zero_is_identity() {
    let s = primitives::uv_sphere(12, 8, 1.0);
    let k = |strength, seed| ModKind::Displace { strength, scale: 1.5, seed };
    assert_eq!(eval(&s, &k(0.3, 1), 0.0).verts, eval(&s, &k(0.3, 1), 0.0).verts);
    assert_ne!(eval(&s, &k(0.3, 1), 0.0).verts, eval(&s, &k(0.3, 2), 0.0).verts);
    assert_eq!(eval(&s, &k(0.0, 1), 0.0).verts, s.verts);
    assert_eq!(eval(&s, &k(0.3, 1), 0.0).faces, s.faces);
}

#[test]
fn wave_depends_on_frame_only_when_animated() {
    let g = primitives::grid(8, 4.0);
    let still = ModKind::Wave { height: 0.3, width: 1.0, speed: 0.0 };
    assert!(!still.animated());
    assert_eq!(eval(&g, &still, 0.0).verts, eval(&g, &still, 30.0).verts);
    let moving = ModKind::Wave { height: 0.3, width: 1.0, speed: 0.25 };
    assert!(moving.animated());
    assert_ne!(eval(&g, &moving, 0.0).verts, eval(&g, &moving, 30.0).verts);
    // The wave only moves vertices along Z.
    let w = eval(&g, &moving, 12.0);
    assert!(w.verts.iter().zip(&g.verts).all(|(a, b)| a.x == b.x && a.y == b.y));
}

#[test]
fn twist_rotates_layers_and_keeps_z_and_radius() {
    let c = primitives::cylinder(16, 1.0, 4.0);
    let out = eval(&c, &ModKind::Twist { angle_deg: 90.0 }, 0.0);
    for (a, b) in out.verts.iter().zip(&c.verts) {
        assert!((a.z - b.z).abs() < 1e-5);
        assert!((a.truncate().length() - b.truncate().length()).abs() < 1e-4, "twist keeps distance to the axis");
    }
    assert_eq!(out.faces, c.faces);
    // The top layer is turned by the full angle.
    let top = c.verts.iter().position(|v| v.z > 1.9 && v.x > 0.9).unwrap();
    assert!((out.verts[top].y - 1.0).abs() < 1e-3 && out.verts[top].x.abs() < 1e-3, "{:?}", out.verts[top]);
}

#[test]
fn bend_curls_a_beam_around_the_axis_and_keeps_topology() {
    // Bend turns X into an arc in the XY plane (the vertex's "up" is the next axis).
    let mut beam = primitives::grid(16, 1.0);
    beam.transform(Mat4::from_scale(Vec3::new(8.0, 1.0, 1.0)));
    let out = eval(&beam, &ModKind::Bend { axis: 0, angle_deg: 90.0 }, 0.0);
    assert_eq!(out.faces, beam.faces);
    let (lo, hi) = out.bounds().unwrap();
    assert!(hi.y - lo.y > 1.5, "the beam curls: y extent {}", hi.y - lo.y);
    // 90 degrees: the arc length is kept for the centre line (radius = len / angle).
    let r = 8.0 / std::f32::consts::FRAC_PI_2;
    for v in out.verts.iter().filter(|v| v.z.abs() < 1e-4) {
        let d = (Vec3::new(v.x, v.y, 0.0) - Vec3::new(0.0, r, 0.0)).length();
        assert!((d - (r - 0.0)).abs() < 0.6 + 0.5 * 1.0, "vertex off the arc: {d}");
    }
}

#[test]
fn taper_scales_the_ends_differently() {
    let c = primitives::cube(2.0);
    let out = eval(&c, &ModKind::Taper { axis: 2, factor: -1.0 }, 0.0);
    let width = |m: &Mesh, top: bool| {
        let z = if top { m.bounds().unwrap().1.z } else { m.bounds().unwrap().0.z };
        m.verts.iter().filter(|v| (v.z - z).abs() < 1e-3).map(|v| v.x.abs()).fold(0.0, f32::max)
    };
    assert!(width(&out, true) < width(&out, false) * 0.9);
    assert_eq!(out.faces, c.faces);
}

#[test]
fn weld_merges_within_distance_and_drops_degenerate_faces() {
    let c = primitives::cube(1.0);
    let mut dup = c.clone();
    dup.append(&c);
    let out = eval(&dup, &ModKind::Weld { distance: 1e-3 }, 0.0);
    assert_eq!(out.verts.len(), 8);
    check_valid("Weld", "dup cubes", &out);
    // Distance 0 merges nothing that is apart.
    assert_eq!(eval(&c, &ModKind::Weld { distance: 0.0 }, 0.0).verts.len(), 8);
    // A huge distance collapses everything without panicking.
    let all = eval(&c, &ModKind::Weld { distance: 100.0 }, 0.0);
    check_valid("Weld", "collapse", &all);
}

#[test]
fn decimate_hits_the_ratio_roughly_and_keeps_shape() {
    let s = primitives::uv_sphere(32, 16, 1.0);
    let before = s.tri_count();
    for ratio in [0.75, 0.5, 0.25] {
        let out = eval(&s, &ModKind::Decimate { ratio }, 0.0);
        let got = out.tri_count() as f32 / before as f32;
        println!("decimate ratio {ratio}: {} -> {} triangles ({got:.2})", before, out.tri_count());
        assert!(got < ratio + 0.15, "ratio {ratio} gave {got}");
        assert!(got > ratio * 0.4, "ratio {ratio} destroyed the mesh: {got}");
        let (lo, hi) = out.bounds().unwrap();
        assert!(((hi - lo).length() - 2.0 * 3f32.sqrt()).abs() < 0.8, "overall size kept");
    }
    assert_eq!(eval(&s, &ModKind::Decimate { ratio: 1.0 }, 0.0).tri_count(), before);
}

#[test]
fn boolean_difference_union_intersect_volumes() {
    let a = primitives::cube(2.0);
    let b = {
        let mut c = primitives::cube(0.8);
        c.transform(Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0)));
        c
    };
    let (va, vb) = (signed_volume(&a), signed_volume(&b));
    // Overlap: the cutter sticks out of the +X face (x from 0.1 to 0.9 -> inside a (|x|<=1)), so it is fully inside.
    let run = |op| eval(&a, &ModKind::Boolean { target: Some(EMPTY_T), op }, 0.0);
    let diff = run(BooleanOp::Difference);
    let uni = run(BooleanOp::Union);
    let int = run(BooleanOp::Intersection);
    for (n, m) in [("difference", &diff), ("union", &uni), ("intersect", &int)] {
        check_valid("Boolean", n, m);
    }
    println!("boolean volumes: a={va} b={vb} diff={} union={} intersect={}", signed_volume(&diff), signed_volume(&uni), signed_volume(&int));
    assert!((signed_volume(&diff) - (va - vb)).abs() < 0.05, "diff {}", signed_volume(&diff));
    assert!((signed_volume(&uni) - va).abs() < 0.05, "union {}", signed_volume(&uni));
    assert!((signed_volume(&int) - vb).abs() < 0.05, "intersect {}", signed_volume(&int));
}

#[test]
fn boolean_without_target_is_identity() {
    let a = primitives::cube(2.0);
    assert_eq!(eval(&a, &ModKind::Boolean { target: None, op: BooleanOp::Union }, 0.0), a);
    assert_eq!(eval(&a, &ModKind::Boolean { target: Some(999), op: BooleanOp::Union }, 0.0), a);
}

#[test]
fn curve_modifier_bends_along_the_points() {
    let mut beam = primitives::grid(16, 1.0);
    beam.transform(Mat4::from_scale(Vec3::new(4.0, 0.5, 1.0)));
    let out = eval(&beam, &ModKind::Curve { target: Some(EMPTY_T), axis: 0 }, 0.0);
    assert_eq!(out.faces, beam.faces);
    let top = out.bounds().unwrap().1.z;
    assert!(top > 0.7 && top < 1.3, "follows the rising curve (peak z = 1 at the middle), got {top}");
    let (lo, hi) = out.bounds().unwrap();
    assert!(lo.x > -0.7 && hi.x < 2.7, "stays on the curve's x range: {lo:?} {hi:?}");
    // No curve -> still valid (uses its default).
    check_valid("Curve", "no curve", &eval(&beam, &ModKind::Curve { target: None, axis: 0 }, 0.0));
}

#[test]
fn triangulate_makes_only_triangles_keeps_area_and_uvs() {
    let c = uv_cube();
    let out = eval(&c, &ModKind::Triangulate, 0.0);
    assert!(out.faces.iter().all(|f| f.len() == 3));
    assert_eq!(out.faces.len(), 12);
    assert!((area(&out) - area(&c)).abs() < 1e-4);
    assert!((signed_volume(&out) - signed_volume(&c)).abs() < 1e-4);
    assert_eq!(out.uvs.len(), 12);
    // Triangulating again changes nothing.
    assert_eq!(eval(&out, &ModKind::Triangulate, 0.0).faces, out.faces);
}

#[test]
fn triangulate_keeps_vertex_groups_and_seams() {
    let mut c = primitives::cube(2.0);
    c.vertex_groups.push(atlas_core::mesh_ops::VertexGroup::new("g"));
    c.vertex_groups[0].weights.insert(0, 1.0);
    c.seams.insert((0, 1));
    let out = eval(&c, &ModKind::Triangulate, 0.0);
    assert_eq!(out.vertex_groups.len(), 1, "vertex groups must survive Triangulate");
    assert!(!out.seams.is_empty(), "seams must survive Triangulate");
}

#[test]
fn lattice_moves_the_top_of_the_mesh() {
    let c = primitives::cube(1.0);
    let out = eval(&c, &ModKind::Lattice { target: Some(LAT_T), strength: 1.0 }, 0.0);
    let top: Vec<_> = out.verts.iter().zip(&c.verts).filter(|(_, b)| b.z > 0.0).collect();
    assert!(top.iter().all(|(a, b)| a.x > b.x + 0.01), "top vertices pushed to +X");
    let none = eval(&c, &ModKind::Lattice { target: None, strength: 1.0 }, 0.0);
    assert_eq!(none.verts, c.verts);
    let off = eval(&c, &ModKind::Lattice { target: Some(LAT_T), strength: 0.0 }, 0.0);
    for (a, b) in off.verts.iter().zip(&c.verts) {
        assert!(a.distance(*b) < 1e-5);
    }
}

#[test]
fn shrinkwrap_nearest_puts_vertices_on_the_target() {
    let mut plane = primitives::grid(6, 1.0);
    plane.transform(Mat4::from_translation(Vec3::new(0.0, 0.0, 3.0)));
    let k = ModKind::Shrinkwrap { target: Some(MESH_T), mode: ShrinkMode::Nearest, offset: 0.0 };
    let out = eval(&plane, &k, 0.0);
    // Target: sphere r=1.2 centred (0.2,0,0). Points must be near its surface.
    for v in &out.verts {
        let d = (*v - Vec3::new(0.2, 0.0, 0.0)).length();
        assert!((d - 1.2).abs() < 0.25, "vertex at distance {d} from the centre");
    }
    assert_eq!(out.faces, plane.faces);
    assert_eq!(eval(&plane, &ModKind::Shrinkwrap { target: None, mode: ShrinkMode::Nearest, offset: 0.0 }, 0.0).verts, plane.verts);
}

#[test]
fn hook_pulls_vertices_near_the_target_only() {
    let c = primitives::cube(2.0);
    let rest = Mat4::IDENTITY;
    let k = ModKind::Hook { target: Some(EMPTY_T), rest: Some(rest), radius: 3.0, strength: 1.0 };
    let out = eval(&c, &k, 0.0);
    // The target is at z=+0.5 relative to rest: vertices near the origin move up.
    let moved = out.verts.iter().zip(&c.verts).filter(|(a, b)| a.distance(**b) > 1e-4).count();
    assert!(moved > 0 && moved <= c.verts.len());
    let s0 = ModKind::Hook { target: Some(EMPTY_T), rest: Some(rest), radius: 3.0, strength: 0.0 };
    assert_eq!(eval(&c, &s0, 0.0).verts, c.verts);
}

#[test]
fn cast_sphere_makes_a_cube_round() {
    let c = primitives::cube(2.0);
    let out = eval(&c, &ModKind::Cast { shape: CastShape::Sphere, factor: 1.0, radius: 0.0 }, 0.0);
    let r: Vec<f32> = out.verts.iter().map(|v| v.length()).collect();
    let (lo, hi) = (r.iter().cloned().fold(f32::MAX, f32::min), r.iter().cloned().fold(0.0, f32::max));
    assert!(hi - lo < 0.05, "all vertices on one sphere: {lo}..{hi}");
    assert_eq!(out.faces, c.faces);
    assert_eq!(eval(&c, &ModKind::Cast { shape: CastShape::Sphere, factor: 0.0, radius: 0.0 }, 0.0).verts, c.verts);
}

#[test]
fn screw_makes_a_lathe_of_a_profile() {
    let profile = Mesh::new(vec![Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 1.0)], vec![]);
    let out = eval(&profile, &ModKind::Screw { angle_deg: 360.0, offset: 0.0, steps: 16, iterations: 1 }, 0.0);
    assert!(out.verts.len() >= 2 * 16, "{} vertices", out.verts.len());
    for v in &out.verts {
        assert!((v.truncate().length() - 1.0).abs() < 1e-3, "lathe keeps the radius");
    }
    check_valid("Screw", "profile", &out);
}

#[test]
fn wireframe_turns_faces_into_struts() {
    let c = primitives::cube(2.0);
    let out = eval(&c, &ModKind::Wireframe { thickness: 0.1, depth: 0.0 }, 0.0);
    assert!(out.faces.len() > c.faces.len());
    assert!(signed_volume(&out) < signed_volume(&c), "hollow");
    check_valid("Wireframe", "cube", &out);
}

#[test]
fn skin_makes_volume_around_edges() {
    let edges = Mesh::new(vec![Vec3::ZERO, Vec3::new(0.0, 0.0, 2.0), Vec3::new(1.0, 0.0, 2.0)], vec![vec![0, 1, 2]]);
    let out = eval(&edges, &ModKind::Skin { radius: 0.2 }, 0.0);
    check_valid("Skin", "path", &out);
    assert!(!out.faces.is_empty());
    let (lo, hi) = out.bounds().unwrap();
    assert!(hi.z - lo.z >= 2.0 - 1e-3);
}

#[test]
fn bevel_adds_faces_stays_closed_oriented_and_keeps_most_volume() {
    let c = primitives::cube(2.0);
    let out = eval(&c, &ModKind::Bevel { width: 0.1, segments: 1, profile: 0.5 }, 0.0);
    assert!(out.faces.len() > c.faces.len(), "{} faces", out.faces.len());
    check_valid("Bevel", "cube", &out);
    assert!(is_closed(&out), "bevelled cube must be watertight");
    // Regression: the edge strips used to wind inwards, so some directed edges
    // were used twice and the signed volume came out 26 % too small.
    let mut dir = std::collections::HashMap::new();
    for f in &out.faces {
        for i in 0..f.len() {
            *dir.entry((f[i], f[(i + 1) % f.len()])).or_insert(0u32) += 1;
        }
    }
    assert!(dir.values().all(|&n| n == 1), "an edge is used twice in the same direction (flipped faces)");
    for f in &out.faces {
        assert!(out.face_normal(f).dot(out.face_center(f)) > 0.0, "a face looks inwards");
    }
    let (lo, hi) = out.bounds().unwrap();
    assert!((hi.x - lo.x - 2.0).abs() < 0.05);
    let (v, v0) = (signed_volume(&out), signed_volume(&c));
    assert!(v < v0 && v > 0.9 * v0, "volume {v} of {v0}");
    assert_eq!(eval(&c, &ModKind::Bevel { width: 0.0, segments: 1, profile: 0.5 }, 0.0).faces.len(), c.faces.len(), "zero width keeps the original mesh");
}

#[test]
fn geometry_nodes_default_graph_is_a_pass_through() {
    let c = uv_cube();
    let k = ModKind::TEMPLATES[23].1();
    assert_eq!(k.name(), "Geometry Nodes");
    let out = eval(&c, &k, 0.0);
    assert_eq!(out.verts, c.verts);
    assert_eq!(out.faces, c.faces);
}

// ------------------------------------------------------------ whole-pipeline properties

#[test]
fn disabled_modifiers_do_nothing() {
    let c = primitives::cube(2.0);
    let stack: Vec<Modifier> = kinds().into_iter().map(|kind| Modifier { kind, enabled: false }).collect();
    assert_eq!(modifiers::evaluate(&c, &stack, 5.0), c);
}

#[test]
fn every_modifier_serialises_and_loads_back_identically() {
    for kind in kinds() {
        let m = Modifier { kind, enabled: false };
        let json = serde_json::to_string(&m).unwrap();
        let back: Modifier = serde_json::from_str(&json).unwrap();
        assert_eq!(back, m, "{} lost data in JSON", m.kind.name());
    }
}

#[test]
fn a_scene_with_all_modifiers_saves_and_reopens_with_the_same_result() {
    let mut s = Scene::default();
    let mut o = Object::new(0, "Subject", ObjKind::Mesh(MeshRef::new(uv_cube())));
    // Only target-less, topology-safe kinds in the stack, in order.
    o.modifiers = kinds()
        .into_iter()
        .filter(|k| k.target().is_none() && !matches!(k, ModKind::Subdivision { .. } | ModKind::Wireframe { .. } | ModKind::Screw { .. } | ModKind::Array { .. }))
        .map(|kind| Modifier { kind, enabled: true })
        .collect();
    let id = s.add(o);
    let before = s.evaluated(id, 3.0).unwrap();
    let back = Scene::from_json(&s.to_json()).unwrap();
    assert_eq!(back, s);
    let after = back.evaluated(id, 3.0).unwrap();
    assert_eq!(before, after);
    check_valid("stack", "uv cube", &after);
}

#[test]
fn old_modifier_files_without_new_fields_still_open() {
    let m: Modifier = serde_json::from_str(r#"{"kind":{"Boolean":{}},"enabled":true}"#).unwrap();
    assert!(matches!(m.kind, ModKind::Boolean { target: None, .. }));
    let m: Modifier = serde_json::from_str(r#"{"kind":"Triangulate"}"#).unwrap();
    assert!(m.enabled);
    let m: Modifier = serde_json::from_str(r#"{"kind":{"Curve":{}}}"#).unwrap();
    assert!(matches!(m.kind, ModKind::Curve { target: None, axis: 0 }));
}

#[test]
fn undo_and_redo_restore_the_modifier_stack_and_the_evaluated_mesh() {
    let mut scene = Scene::default();
    let id = scene.add(Object::new(0, "Cube", ObjKind::Mesh(MeshRef::new(primitives::cube(2.0)))));
    let mut history = History::default();
    let mut states = vec![(scene.clone(), scene.evaluated(id, 1.0).unwrap())];
    for (name, make) in ModKind::TEMPLATES.iter().filter(|(n, _)| !matches!(*n, "Subdivision Surface" | "Screw" | "Wireframe" | "Array")) {
        history.push(scene.clone(), *name);
        scene.get_mut(id).unwrap().modifiers.push(Modifier { kind: make(), enabled: true });
        states.push((scene.clone(), scene.evaluated(id, 1.0).unwrap()));
    }
    // Undo everything, checking every state, then redo everything.
    for i in (0..states.len() - 1).rev() {
        let (prev, _) = history.undo(&scene).expect("undo");
        scene = prev;
        assert_eq!(scene, states[i].0);
        assert_eq!(scene.evaluated(id, 1.0).unwrap(), states[i].1, "evaluated mesh after undo to step {i}");
    }
    assert!(!history.can_undo());
    for (state, mesh) in states.iter().skip(1) {
        let (next, _) = history.redo(&scene).expect("redo");
        scene = next;
        assert_eq!(&scene, state);
        assert_eq!(&scene.evaluated(id, 1.0).unwrap(), mesh);
    }
}

#[test]
fn material_slots_survive_modifiers_that_keep_faces() {
    // Mesh has no per-face material index; the object material must be untouched by evaluation.
    let mut s = Scene::default();
    let mut o = Object::new(0, "Cube", ObjKind::Mesh(MeshRef::new(primitives::cube(2.0))));
    o.material.base_color = [0.2, 0.4, 0.6, 1.0];
    o.modifiers = vec![Modifier { kind: ModKind::Bevel { width: 0.1, segments: 1, profile: 0.5 }, enabled: true }, Modifier { kind: ModKind::Triangulate, enabled: true }];
    let id = s.add(o);
    s.evaluated(id, 1.0).unwrap();
    assert_eq!(s.get(id).unwrap().material.base_color, [0.2, 0.4, 0.6, 1.0]);
}

#[test]
fn time_budget_per_modifier_on_a_5k_triangle_sphere() {
    let s = primitives::uv_sphere(64, 40, 1.0);
    println!("budget input: {} verts, {} triangles", s.verts.len(), s.tri_count());
    let mut rows = Vec::new();
    for k in kinds() {
        let t = Instant::now();
        let out = eval(&s, &k, 1.0);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        rows.push((k.name(), ms, out.tri_count()));
        assert!(ms < 2000.0, "{} took {ms:.0} ms (budget 2000 ms)", k.name());
        check_valid(k.name(), "5k sphere", &out);
    }
    for (n, ms, tris) in rows {
        println!("TIME {n:22} {ms:9.2} ms -> {tris} triangles");
    }
}

#[test]
fn evaluation_is_deterministic() {
    let s = primitives::uv_sphere(16, 8, 1.0);
    for k in kinds() {
        assert_eq!(eval(&s, &k, 2.0), eval(&s, &k, 2.0), "{} is not deterministic", k.name());
    }
}

#[test]
fn uv_coords_stay_inside_the_unit_square_through_uv_preserving_modifiers() {
    let c = uv_cube();
    for k in [ModKind::Triangulate, ModKind::Smooth { factor: 0.5, iterations: 2 }, ModKind::Twist { angle_deg: 45.0 }, ModKind::Bend { axis: 0, angle_deg: 30.0 }, ModKind::Taper { axis: 2, factor: 0.3 }, ModKind::Subdivision { levels: 1, render_levels: None }] {
        let out = eval(&c, &k, 0.0);
        assert_eq!(out.uvs.len(), out.faces.len(), "{} lost the UVs", k.name());
        for u in out.uvs.iter().flatten() {
            assert!(u.x >= -1e-4 && u.x <= 1.0001 && u.y >= -1e-4 && u.y <= 1.0001 && *u != Vec2::splat(f32::NAN), "{}: UV {u:?}", k.name());
        }
    }
}

#[test]
fn per_face_materials_survive_all_face_preserving_and_splitting_modifiers() {
    let mut cube = uv_cube();
    for fi in 0..cube.faces.len() {
        cube.set_face_material(fi, (fi % 3) as u16);
    }
    let mut grid = primitives::grid(4, 2.0);
    for fi in 0..grid.faces.len() {
        grid.set_face_material(fi, (fi % 3) as u16);
    }
    let mut sphere = primitives::uv_sphere(16, 10, 1.0);
    for fi in 0..sphere.faces.len() {
        sphere.set_face_material(fi, (fi % 3) as u16);
    }

    let cases: Vec<(&str, &Mesh, ModKind)> = vec![
        ("Subdivision", &cube, ModKind::Subdivision { levels: 1, render_levels: None }),
        ("Mirror", &cube, ModKind::Mirror { axis: [true, false, false], merge: false }),
        ("Array", &cube, ModKind::Array { count: 3, offset: Vec3::X * 2.5 }),
        ("Solidify", &grid, ModKind::Solidify { thickness: 0.15 }),
        ("Triangulate", &cube, ModKind::Triangulate),
        ("Smooth", &cube, ModKind::Smooth { factor: 0.5, iterations: 2 }),
        ("Displace", &cube, ModKind::Displace { strength: 0.1, scale: 1.5, seed: 3 }),
        ("Wave", &grid, ModKind::Wave { height: 0.2, width: 1.0, speed: 0.2 }),
        ("Twist", &cube, ModKind::Twist { angle_deg: 45.0 }),
        ("Bend", &cube, ModKind::Bend { axis: 0, angle_deg: 45.0 }),
        ("Taper", &cube, ModKind::Taper { axis: 2, factor: -0.3 }),
        ("Weld", &cube, ModKind::Weld { distance: 0.01 }),
        ("Decimate", &sphere, ModKind::Decimate { ratio: 0.5 }),
        ("Boolean-Diff", &cube, ModKind::Boolean { target: Some(EMPTY_T), op: BooleanOp::Difference }),
        ("Boolean-Union", &cube, ModKind::Boolean { target: Some(EMPTY_T), op: BooleanOp::Union }),
        ("Boolean-Inter", &cube, ModKind::Boolean { target: Some(EMPTY_T), op: BooleanOp::Intersection }),
        ("Bevel", &cube, ModKind::Bevel { width: 0.1, segments: 1, profile: 0.5 }),
        ("Wireframe", &cube, ModKind::Wireframe { thickness: 0.08, depth: 0.05 }),
        ("Shrinkwrap", &grid, ModKind::Shrinkwrap { target: Some(MESH_T), mode: ShrinkMode::Nearest, offset: 0.0 }),
        ("Hook", &cube, ModKind::Hook { target: Some(EMPTY_T), rest: Some(Mat4::IDENTITY), radius: 3.0, strength: 1.0 }),
        ("Cast", &cube, ModKind::Cast { shape: CastShape::Sphere, factor: 0.5, radius: 0.0 }),
        ("Lattice", &cube, ModKind::Lattice { target: Some(LAT_T), strength: 1.0 }),
        ("Curve", &grid, ModKind::Curve { target: Some(EMPTY_T), axis: 0 }),
    ];

    for (label, input, kind) in cases {
        let out = eval(input, &kind, 1.0);
        check_valid(label, "multi-material", &out);
        assert!(
            out.has_face_materials() || label == "Boolean-Inter",
            "{label} dropped face_materials"
        );
        if out.has_face_materials() {
            assert_eq!(out.face_materials.len(), out.faces.len(), "{label} length mismatch");
            assert!(
                out.face_materials.iter().all(|&s| s <= 2),
                "{label} emitted out-of-range material slot: {:?}",
                out.face_materials.iter().max()
            );
            if label != "Boolean-Inter" {
                let unique: std::collections::HashSet<u16> =
                    out.face_materials.iter().copied().collect();
                assert!(unique.len() >= 2, "{label} collapsed material slots: {unique:?}");
            }
        }
    }

    // Boolean with a cutter that has high foreign material slots (e.g. slot 9)
    // must keep A's slots and never leak foreign slot indices from B.
    let mut cutter = primitives::cube(0.8);
    cutter.transform(Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0)));
    for fi in 0..cutter.faces.len() {
        cutter.set_face_material(fi, 9);
    }
    for op in BooleanOp::ALL {
        let res = atlas_core::csg::boolean(&cube, &cutter, op).unwrap();
        check_valid("Boolean foreign cutter", &format!("{op:?}"), &res);
        assert!(
            res.face_materials.iter().all(|&s| s <= 2),
            "Boolean {op:?} leaked cutter material slot > 2"
        );
    }
}

#[test]
fn triangulate_concave_ngons_end_to_end() {
    // Build an extruded L-shaped prism (height 2, cross-section area 3 -> volume 6).
    let bot = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(2.0, 0.0, 0.0),
        Vec3::new(2.0, 1.0, 0.0),
        Vec3::new(1.0, 1.0, 0.0),
        Vec3::new(1.0, 2.0, 0.0),
        Vec3::new(0.0, 2.0, 0.0),
    ];
    let mut verts: Vec<Vec3> = bot.to_vec();
    verts.extend(bot.iter().map(|&p| p + Vec3::new(0.0, 0.0, 2.0)));
    let mut faces = vec![
        vec![5, 4, 3, 2, 1, 0],     // bottom (-Z)
        vec![6, 7, 8, 9, 10, 11],   // top (+Z)
    ];
    for i in 0..6u32 {
        let j = (i + 1) % 6;
        faces.push(vec![i, j, j + 6, i + 6]);
    }
    let mut prism = Mesh::new(verts, faces);
    prism.unwrap_smart(None);
    prism.set_face_material(0, 1);
    prism.set_face_material(1, 2);

    assert!((signed_volume(&prism) - 6.0).abs() < 1e-4, "volume {}", signed_volume(&prism));
    // Ray through the open notch (1.5, 1.5, 5) straight down must miss the L-prism!
    assert!(prism.raycast(Vec3::new(1.5, 1.5, 5.0), -Vec3::Z).is_none());

    let tri = eval(&prism, &ModKind::Triangulate, 0.0);
    check_valid("Triangulate", "concave L-prism", &tri);
    assert!(tri.faces.iter().all(|f| f.len() == 3));
    assert!(is_closed(&tri), "triangulated L-prism must stay closed manifold");
    assert!((signed_volume(&tri) - 6.0).abs() < 1e-4, "triangulated volume {}", signed_volume(&tri));
    assert!(tri.raycast(Vec3::new(1.5, 1.5, 5.0), -Vec3::Z).is_none());
    assert_eq!(tri.uvs.len(), tri.faces.len());
    assert_eq!(tri.face_materials.len(), tri.faces.len());
    // Bottom face yielded 4 tris with slot 1; top face yielded 4 tris with slot 2.
    assert_eq!(tri.face_materials.iter().filter(|&&s| s == 1).count(), 4);
    assert_eq!(tri.face_materials.iter().filter(|&&s| s == 2).count(), 4);

    // CSG Boolean on the concave L-prism preserves exact concave geometry (no notch bridge)
    // and mesh A's material slots.
    let mut box_b = primitives::cube(1.0); // [-0.5, 0.5]^3 -> overlaps [0, 0.5]x[0, 0.5]x[0, 0.5] = 0.125
    let diff = atlas_core::csg::boolean(&prism, &box_b, BooleanOp::Difference).unwrap();
    check_valid("Boolean", "concave L-prism", &diff);
    assert!(is_closed(&diff));
    assert!((signed_volume(&diff) - (6.0 - 0.125)).abs() < 0.05, "diff vol {}", signed_volume(&diff));
    assert!(diff.raycast(Vec3::new(1.5, 1.5, 5.0), -Vec3::Z).is_none());
    assert!(diff.has_face_materials());
    assert!(diff.face_materials.contains(&2));
    // And box_b placed strictly inside the open notch (1.5, 1.5, 1.0) must NOT intersect the L-prism!
    box_b.transform(Mat4::from_translation(Vec3::new(1.5, 1.5, 1.0)));
    let notch_inter = atlas_core::csg::boolean(&prism, &box_b, BooleanOp::Intersection).unwrap();
    assert!(notch_inter.faces.is_empty(), "box inside open L-notch must have empty intersection");
}
