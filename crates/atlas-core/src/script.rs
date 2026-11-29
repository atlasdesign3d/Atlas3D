//! Embedded scripting (Rhai): a small, safe API over the scene.
//!
//! A script never touches the live scene. [`run`] works on a copy and hands
//! it back in [`Outcome`]; if the script fails half-way the caller simply
//! discards the copy, so a broken script can never leave the scene half
//! edited. There is no network API at all, and file access is limited to the
//! project folder unless the caller grants more ([`Options`]).
//!
//! Objects are plain integer ids (`objects()`, `find("Cube")`, ...). Numbers
//! can be written as `1` or `1.0` everywhere.

use crate::anim::Interp;
use crate::mesh::{Mesh, MeshRef};
use crate::primitives::Primitive;
use crate::scene::{Camera, Light, LightKind, ObjId, ObjKind, Object, Scene};
use glam::Vec3;
use rhai::{Array, Dynamic, Engine, EvalAltResult, Scope};
use std::cell::RefCell;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

/// What the caller allows a script to do besides editing the scene.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Folder of the open project. File functions work only inside it.
    pub project_dir: Option<PathBuf>,
    /// Explicit permission to read/write any file the user can access.
    pub files_anywhere: bool,
}

/// Variables that survive between console lines.
#[derive(Default)]
pub struct Session {
    scope: Scope<'static>,
}

/// Result of a script run. `scene` is only meant to be kept when `error` is `None`.
pub struct Outcome {
    pub scene: Scene,
    pub selection: Vec<ObjId>,
    pub frame: f32,
    /// Lines printed by the script (`print`, and the value of an expression in the console).
    pub output: Vec<String>,
    /// Short messages the script wants shown as toasts.
    pub toasts: Vec<String>,
    pub error: Option<String>,
}

struct Ctx {
    scene: Scene,
    selection: Vec<ObjId>,
    frame: f32,
    out: Vec<String>,
    toasts: Vec<String>,
    opts: Options,
}

type Shared = Rc<RefCell<Ctx>>;
type R<T> = Result<T, Box<EvalAltResult>>;

const MAX_OUTPUT_LINES: usize = 1000;

fn err<T>(msg: impl AsRef<str>) -> R<T> {
    Err(msg.as_ref().into())
}

fn num(d: &Dynamic) -> R<f32> {
    if let Ok(f) = d.as_float() {
        Ok(f as f32)
    } else if let Ok(i) = d.as_int() {
        Ok(i as f32)
    } else {
        err(format!("expected a number, got {}", d.type_name()))
    }
}

fn vec3(a: &Array) -> R<Vec3> {
    if a.len() != 3 {
        return err("expected [x, y, z]");
    }
    Ok(Vec3::new(num(&a[0])?, num(&a[1])?, num(&a[2])?))
}

fn to_arr(v: Vec3) -> Array {
    vec![Dynamic::from(v.x as f64), Dynamic::from(v.y as f64), Dynamic::from(v.z as f64)]
}

impl Ctx {
    fn obj(&self, id: i64) -> R<&Object> {
        match self.scene.get(id as ObjId) {
            Some(o) if id >= 0 => Ok(o),
            _ => err(format!("no object with id {id}")),
        }
    }

    fn obj_mut(&mut self, id: i64) -> R<&mut Object> {
        match self.scene.get_mut(id as ObjId) {
            Some(o) if id >= 0 => Ok(o),
            _ => err(format!("no object with id {id}")),
        }
    }

    fn mesh_mut(&mut self, id: i64) -> R<&mut Mesh> {
        match self.obj_mut(id)?.mesh_mut() {
            Some(m) => Ok(m),
            None => err(format!("object {id} is not a mesh")),
        }
    }

    fn add(&mut self, mut o: Object) -> i64 {
        o.location = self.scene.cursor;
        let id = self.scene.add(o);
        self.selection = vec![id];
        id as i64
    }

    fn add_light(&mut self, kind: &str) -> R<i64> {
        let (k, name, power) = match kind.to_lowercase().as_str() {
            "point" => (LightKind::Point, "Point", 1000.0),
            "sun" => (LightKind::Sun, "Sun", 3.0),
            "spot" => (LightKind::Spot, "Spot", 1000.0),
            _ => return err("light kind must be \"point\", \"sun\" or \"spot\""),
        };
        let mut o = Object::new(0, name, ObjKind::Light(Light { kind: k, color: [1.0; 3], power, spot_angle: 45.0 }));
        if k != LightKind::Point {
            o.rotation = Vec3::new(35.0, 0.0, 30.0);
        }
        Ok(self.add(o))
    }

    /// Where a script may read/write `rel`.
    fn path(&self, rel: &str) -> R<PathBuf> {
        let p = Path::new(rel);
        if self.opts.files_anywhere {
            return Ok(match &self.opts.project_dir {
                Some(d) if p.is_relative() => d.join(p),
                _ => p.to_path_buf(),
            });
        }
        let Some(root) = &self.opts.project_dir else {
            return err("Save the project first: scripts may only use files inside the project folder");
        };
        if p.components().any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_))) {
            return err("scripts may only use files inside the project folder (no absolute paths or ..)");
        }
        let full = root.join(p);
        // A symlink inside the project must not lead out of it.
        let root_c = root.canonicalize().map_err(|e| e.to_string())?;
        let mut probe = full.clone();
        while !probe.exists() {
            if !probe.pop() {
                break;
            }
        }
        if let Ok(c) = probe.canonicalize() {
            if !c.starts_with(&root_c) {
                return err("that path leaves the project folder");
            }
        }
        Ok(full)
    }
}

fn parse_primitive(name: &str) -> Option<Primitive> {
    let key = name.to_lowercase().replace(['_', '-'], " ");
    Primitive::ALL.into_iter().find(|p| p.name().to_lowercase() == key)
}

fn key_paths(group: &str) -> Option<&'static [&'static str]> {
    Some(match group {
        "location" => &["location.0", "location.1", "location.2"],
        "rotation" => &["rotation.0", "rotation.1", "rotation.2"],
        "scale" => &["scale.0", "scale.1", "scale.2"],
        "color" => &["color.0", "color.1", "color.2", "color.3"],
        "emission" => &["emission"],
        "power" => &["power"],
        "fov" => &["fov"],
        _ => return None,
    })
}

fn build_engine(ctx: &Shared) -> Engine {
    let mut e = Engine::new();
    e.set_max_operations(5_000_000);
    e.set_max_call_levels(48);
    e.set_max_expr_depths(64, 32);
    e.set_max_string_size(4 << 20);
    e.set_max_array_size(1_000_000);
    e.set_max_map_size(100_000);
    {
        let c = ctx.clone();
        e.on_print(move |s| push_line(&c, s.to_string()));
        let c = ctx.clone();
        e.on_debug(move |s, _, _| push_line(&c, s.to_string()));
    }

    // ---- reading the scene ----------------------------------------------
    let c = ctx.clone();
    e.register_fn("objects", move || -> Array { c.borrow().scene.objects.iter().map(|o| Dynamic::from(o.id as i64)).collect() });
    let c = ctx.clone();
    e.register_fn("selected", move || -> Array { c.borrow().selection.iter().map(|i| Dynamic::from(*i as i64)).collect() });
    let c = ctx.clone();
    e.register_fn("active", move || -> i64 { c.borrow().selection.last().map_or(-1, |i| *i as i64) });
    let c = ctx.clone();
    e.register_fn("find", move |name: &str| -> i64 { c.borrow().scene.objects.iter().find(|o| o.name == name).map_or(-1, |o| o.id as i64) });
    let c = ctx.clone();
    e.register_fn("exists", move |id: i64| -> bool { id >= 0 && c.borrow().scene.get(id as ObjId).is_some() });
    let c = ctx.clone();
    e.register_fn("name", move |id: i64| -> R<String> { Ok(c.borrow().obj(id)?.name.clone()) });
    let c = ctx.clone();
    e.register_fn("kind", move |id: i64| -> R<String> { Ok(c.borrow().obj(id)?.kind_name().to_string()) });
    let c = ctx.clone();
    e.register_fn("parent", move |id: i64| -> R<i64> { Ok(c.borrow().obj(id)?.parent.map_or(-1, |p| p as i64)) });
    let c = ctx.clone();
    e.register_fn("cursor", move || -> Array { to_arr(c.borrow().scene.cursor) });

    // ---- creating and removing objects -----------------------------------
    let c = ctx.clone();
    e.register_fn("add_primitive", move |kind: &str| -> R<i64> {
        let Some(p) = parse_primitive(kind) else {
            return err("unknown shape; try \"cube\", \"plane\", \"grid\", \"circle\", \"uv sphere\", \"ico sphere\", \"cylinder\", \"cone\" or \"torus\"");
        };
        let o = Object::new(0, p.name(), ObjKind::Mesh(MeshRef::new(p.build())));
        Ok(c.borrow_mut().add(o))
    });
    let c = ctx.clone();
    e.register_fn("add_cube", move || -> i64 {
        let o = Object::new(0, "Cube", ObjKind::Mesh(MeshRef::new(Primitive::Cube.build())));
        c.borrow_mut().add(o)
    });
    let c = ctx.clone();
    e.register_fn("add_light", move |kind: &str| -> R<i64> { c.borrow_mut().add_light(kind) });
    let c = ctx.clone();
    e.register_fn("add_camera", move || -> i64 {
        let o = Object::new(0, "Camera", ObjKind::Camera(Camera { fov_deg: 39.6, near: 0.1, far: 100.0, dof: Default::default(), format: None }));
        c.borrow_mut().add(o)
    });
    let c = ctx.clone();
    e.register_fn("add_empty", move || -> i64 { c.borrow_mut().add(Object::new(0, "Empty", ObjKind::Empty)) });
    let c = ctx.clone();
    e.register_fn("add_mesh", move |name: &str, verts: Array, faces: Array| -> R<i64> {
        let mut vs = Vec::with_capacity(verts.len());
        for v in &verts {
            vs.push(vec3(&v.clone().into_array().map_err(|_| "each vertex must be [x, y, z]")?)?);
        }
        let mut fs = Vec::with_capacity(faces.len());
        for f in &faces {
            let f = f.clone().into_array().map_err(|_| "each face must be a list of vertex numbers")?;
            let mut idx = Vec::with_capacity(f.len());
            for i in &f {
                let i = i.as_int().map_err(|_| "face entries must be whole numbers")?;
                if i < 0 || i as usize >= vs.len() {
                    return err(format!("face uses vertex {i} but there are only {} vertices", vs.len()));
                }
                idx.push(i as u32);
            }
            if idx.len() < 3 {
                return err("a face needs at least 3 vertices");
            }
            fs.push(idx);
        }
        let o = Object::new(0, name, ObjKind::Mesh(MeshRef::new(Mesh::new(vs, fs))));
        Ok(c.borrow_mut().add(o))
    });
    let c = ctx.clone();
    e.register_fn("delete", move |id: i64| -> R<()> {
        let mut c = c.borrow_mut();
        c.obj(id)?;
        c.scene.remove(&[id as ObjId]);
        c.selection.retain(|s| *s != id as ObjId);
        Ok(())
    });
    let c = ctx.clone();
    e.register_fn("duplicate", move |id: i64| -> R<i64> {
        let mut c = c.borrow_mut();
        let mut o = c.obj(id)?.clone();
        o.parent = None;
        let new = c.scene.add(o);
        c.selection = vec![new];
        Ok(new as i64)
    });
    let c = ctx.clone();
    e.register_fn("rename", move |id: i64, name: &str| -> R<()> {
        let mut c = c.borrow_mut();
        let unique = if c.obj(id)?.name == name { name.to_string() } else { c.scene.unique_name(name) };
        c.obj_mut(id)?.name = unique;
        Ok(())
    });
    let c = ctx.clone();
    e.register_fn("set_parent", move |id: i64, parent: i64| -> R<()> {
        let mut c = c.borrow_mut();
        c.obj(id)?;
        let p = if parent < 0 { None } else { c.obj(parent)?; Some(parent as ObjId) };
        if c.scene.set_parent(id as ObjId, p) {
            Ok(())
        } else {
            err("that parent would create a loop")
        }
    });
    let c = ctx.clone();
    e.register_fn("set_visible", move |id: i64, v: bool| -> R<()> {
        c.borrow_mut().obj_mut(id)?.visible = v;
        Ok(())
    });

    // ---- transforms ------------------------------------------------------
    macro_rules! transform {
        ($get:literal, $set:literal, $field:ident) => {
            let c = ctx.clone();
            e.register_fn($get, move |id: i64| -> R<Array> { Ok(to_arr(c.borrow().obj(id)?.$field)) });
            let c = ctx.clone();
            e.register_fn($set, move |id: i64, x: Dynamic, y: Dynamic, z: Dynamic| -> R<()> {
                let v = Vec3::new(num(&x)?, num(&y)?, num(&z)?);
                c.borrow_mut().obj_mut(id)?.$field = v;
                Ok(())
            });
            let c = ctx.clone();
            e.register_fn($set, move |id: i64, v: Array| -> R<()> {
                let v = vec3(&v)?;
                c.borrow_mut().obj_mut(id)?.$field = v;
                Ok(())
            });
        };
    }
    transform!("location", "set_location", location);
    transform!("rotation", "set_rotation", rotation);
    transform!("scale", "set_scale", scale);
    let c = ctx.clone();
    e.register_fn("move_by", move |id: i64, x: Dynamic, y: Dynamic, z: Dynamic| -> R<()> {
        let d = Vec3::new(num(&x)?, num(&y)?, num(&z)?);
        c.borrow_mut().obj_mut(id)?.location += d;
        Ok(())
    });

    // ---- meshes ----------------------------------------------------------
    let c = ctx.clone();
    e.register_fn("vert_count", move |id: i64| -> R<i64> {
        c.borrow().obj(id)?.mesh().map(|m| m.verts.len() as i64).ok_or_else(|| format!("object {id} is not a mesh").into())
    });
    let c = ctx.clone();
    e.register_fn("face_count", move |id: i64| -> R<i64> {
        c.borrow().obj(id)?.mesh().map(|m| m.faces.len() as i64).ok_or_else(|| format!("object {id} is not a mesh").into())
    });
    let c = ctx.clone();
    e.register_fn("verts", move |id: i64| -> R<Array> {
        let c = c.borrow();
        let m = c.obj(id)?.mesh().ok_or_else(|| format!("object {id} is not a mesh"))?;
        Ok(m.verts.iter().map(|v| Dynamic::from(to_arr(*v))).collect())
    });
    let c = ctx.clone();
    e.register_fn("set_vert", move |id: i64, i: i64, x: Dynamic, y: Dynamic, z: Dynamic| -> R<()> {
        let v = Vec3::new(num(&x)?, num(&y)?, num(&z)?);
        let mut c = c.borrow_mut();
        let m = c.mesh_mut(id)?;
        match usize::try_from(i).ok().and_then(|i| m.verts.get_mut(i)) {
            Some(slot) => {
                *slot = v;
                Ok(())
            }
            None => err(format!("vertex {i} does not exist")),
        }
    });
    let c = ctx.clone();
    e.register_fn("shade_smooth", move |id: i64, smooth: bool| -> R<()> {
        c.borrow_mut().mesh_mut(id)?.smooth = smooth;
        Ok(())
    });

    // ---- materials -------------------------------------------------------
    let c = ctx.clone();
    e.register_fn("color", move |id: i64| -> R<Array> {
        Ok(c.borrow().obj(id)?.material.base_color.iter().map(|v| Dynamic::from(*v as f64)).collect())
    });
    let c = ctx.clone();
    e.register_fn("set_color", move |id: i64, r: Dynamic, g: Dynamic, b: Dynamic| -> R<()> {
        let (r, g, b) = (num(&r)?, num(&g)?, num(&b)?);
        let mut c = c.borrow_mut();
        let mat = &mut c.obj_mut(id)?.material;
        mat.base_color = [r, g, b, mat.base_color[3]];
        Ok(())
    });
    let c = ctx.clone();
    e.register_fn("set_color", move |id: i64, r: Dynamic, g: Dynamic, b: Dynamic, a: Dynamic| -> R<()> {
        let v = [num(&r)?, num(&g)?, num(&b)?, num(&a)?];
        c.borrow_mut().obj_mut(id)?.material.base_color = v;
        Ok(())
    });
    macro_rules! material_prop {
        ($name:literal, $field:ident) => {
            let c = ctx.clone();
            e.register_fn($name, move |id: i64, v: Dynamic| -> R<()> {
                let v = num(&v)?.clamp(0.0, 1000.0);
                c.borrow_mut().obj_mut(id)?.material.$field = v;
                Ok(())
            });
        };
    }
    material_prop!("set_metallic", metallic);
    material_prop!("set_roughness", roughness);
    material_prop!("set_emission", emission);

    // ---- animation -------------------------------------------------------
    let c = ctx.clone();
    e.register_fn("frame", move || -> f64 { c.borrow().frame as f64 });
    let c = ctx.clone();
    e.register_fn("set_frame", move |f: Dynamic| -> R<()> {
        let f = num(&f)?;
        let mut c = c.borrow_mut();
        c.frame = f;
        let frame = c.frame;
        c.scene.apply_animation(frame);
        Ok(())
    });
    let c = ctx.clone();
    e.register_fn("frame_range", move || -> Array {
        let c = c.borrow();
        vec![Dynamic::from(c.scene.frame_start as i64), Dynamic::from(c.scene.frame_end as i64)]
    });
    let c = ctx.clone();
    e.register_fn("set_frame_range", move |start: i64, end: i64| -> R<()> {
        if end < start {
            return err("the end frame must not be before the start frame");
        }
        let mut c = c.borrow_mut();
        c.scene.frame_start = start as i32;
        c.scene.frame_end = end as i32;
        Ok(())
    });
    let c = ctx.clone();
    e.register_fn("fps", move || -> i64 { c.borrow().scene.fps as i64 });
    let c = ctx.clone();
    e.register_fn("insert_key", move |id: i64, group: &str| -> R<()> {
        let mut c = c.borrow_mut();
        let f = c.frame.round();
        key_group(c.obj_mut(id)?, group, f)
    });
    let c = ctx.clone();
    e.register_fn("insert_key", move |id: i64, group: &str, frame: Dynamic| -> R<()> {
        let f = num(&frame)?.round();
        key_group(c.borrow_mut().obj_mut(id)?, group, f)
    });
    // Key one exact channel with a chosen value, e.g. set_key(id, "location.2", 24, 3.0).
    let c = ctx.clone();
    e.register_fn("set_key", move |id: i64, path: &str, frame: Dynamic, value: Dynamic| -> R<()> {
        let (f, v) = (num(&frame)?.round(), num(&value)?);
        let mut c = c.borrow_mut();
        let o = c.obj_mut(id)?;
        if o.get_prop(path).is_none() {
            return err(format!("cannot animate \"{path}\" on this object (try \"location.0\", \"scale.2\", \"color.1\"...)"));
        }
        o.action.curves.entry(path.to_string()).or_default().insert(f, v, Interp::default());
        Ok(())
    });
    let c = ctx.clone();
    e.register_fn("clear_keys", move |id: i64| -> R<()> {
        c.borrow_mut().obj_mut(id)?.action.curves.clear();
        Ok(())
    });

    // ---- selection and messages -------------------------------------------
    let c = ctx.clone();
    e.register_fn("select", move |id: i64| -> R<()> {
        let mut c = c.borrow_mut();
        c.obj(id)?;
        c.selection.retain(|s| *s != id as ObjId);
        c.selection.push(id as ObjId);
        Ok(())
    });
    let c = ctx.clone();
    e.register_fn("select_only", move |id: i64| -> R<()> {
        let mut c = c.borrow_mut();
        c.obj(id)?;
        c.selection = vec![id as ObjId];
        Ok(())
    });
    let c = ctx.clone();
    e.register_fn("select_all", move || {
        let mut c = c.borrow_mut();
        c.selection = c.scene.objects.iter().map(|o| o.id).collect();
    });
    let c = ctx.clone();
    e.register_fn("deselect_all", move || c.borrow_mut().selection.clear());
    let c = ctx.clone();
    e.register_fn("toast", move |msg: &str| {
        let mut c = c.borrow_mut();
        if c.toasts.len() < 4 {
            c.toasts.push(msg.to_string());
        }
    });

    // ---- files (project folder only unless permitted) ---------------------
    let c = ctx.clone();
    e.register_fn("read_text", move |path: &str| -> R<String> {
        let p = c.borrow().path(path)?;
        std::fs::read_to_string(&p).map_err(|e| format!("cannot read {path}: {e}").into())
    });
    let c = ctx.clone();
    e.register_fn("write_text", move |path: &str, text: &str| -> R<()> {
        let p = c.borrow().path(path)?;
        std::fs::write(&p, text).map_err(|e| format!("cannot write {path}: {e}").into())
    });
    let c = ctx.clone();
    e.register_fn("file_exists", move |path: &str| -> R<bool> { Ok(c.borrow().path(path)?.exists()) });
    e
}

fn key_group(o: &mut Object, group: &str, frame: f32) -> R<()> {
    let Some(paths) = key_paths(group) else {
        return err("animatable groups: \"location\", \"rotation\", \"scale\", \"color\", \"emission\", \"power\", \"fov\"");
    };
    if o.get_prop(paths[0]).is_none() {
        return err(format!("this object has no \"{group}\" to animate"));
    }
    o.key_props(paths, frame, Interp::default());
    Ok(())
}

fn push_line(ctx: &Shared, s: String) {
    let mut c = ctx.borrow_mut();
    match c.out.len() {
        n if n < MAX_OUTPUT_LINES => c.out.push(s),
        MAX_OUTPUT_LINES => c.out.push("… (output cut)".into()),
        _ => {}
    }
}

/// Run `source` against a copy of `scene`. With `show_result` (the console)
/// the value of the last expression is printed like a calculator would.
pub fn run(source: &str, scene: &Scene, selection: &[ObjId], frame: f32, opts: &Options, session: &mut Session, show_result: bool) -> Outcome {
    let ctx: Shared = Rc::new(RefCell::new(Ctx {
        scene: scene.clone(),
        selection: selection.to_vec(),
        frame,
        out: Vec::new(),
        toasts: Vec::new(),
        opts: opts.clone(),
    }));
    let engine = build_engine(&ctx);
    let result = engine.eval_with_scope::<Dynamic>(&mut session.scope, source);
    drop(engine);
    let mut error = None;
    match result {
        Ok(v) if show_result && !v.is_unit() => push_line(&ctx, format!("{v:?}")),
        Ok(_) => {}
        Err(e) => error = Some(e.to_string()),
    }
    let c = Rc::try_unwrap(ctx).ok().expect("engine dropped").into_inner();
    let mut scene = c.scene;
    // Drop selection entries whose object a script deleted.
    let selection: Vec<ObjId> = c.selection.into_iter().filter(|i| scene.get(*i).is_some()).collect();
    scene.apply_animation(c.frame);
    Outcome { scene, selection, frame: c.frame, output: c.out, toasts: c.toasts, error }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go(src: &str) -> Outcome {
        run(src, &Scene::startup(), &[], 1.0, &Options::default(), &mut Session::default(), false)
    }

    #[test]
    fn creates_and_moves_objects() {
        let o = go(r#"let c = add_primitive("cube"); set_location(c, 1, 2, 3.5); rename(c, "Box"); print(name(c));"#);
        assert_eq!(o.error, None);
        assert_eq!(o.output, vec!["Box"]);
        let b = o.scene.objects.iter().find(|x| x.name == "Box").unwrap();
        assert_eq!(b.location, Vec3::new(1.0, 2.0, 3.5));
        assert_eq!(o.selection, vec![b.id]);
        assert_eq!(o.scene.objects.len(), 4);
    }

    #[test]
    fn errors_report_and_original_scene_is_untouched() {
        let scene = Scene::startup();
        let o = run("add_primitive(\"cube\"); nope();", &scene, &[], 1.0, &Options::default(), &mut Session::default(), false);
        assert!(o.error.unwrap().contains("nope"));
        assert_eq!(scene.objects.len(), 3);
    }

    #[test]
    fn runaway_loops_are_stopped() {
        let o = go("loop { }");
        assert!(o.error.is_some());
    }

    #[test]
    fn keys_materials_and_meshes() {
        let o = go(
            r#"
            let c = find("Cube");
            set_key(c, "location.2", 1, 0);
            set_key(c, "location.2", 24, 5);
            insert_key(c, "scale", 10);
            set_color(c, 1, 0, 0);
            set_metallic(c, 1);
            set_vert(c, 0, 9, 9, 9);
            let t = add_mesh("Tri", [[0,0,0],[1,0,0],[0,1,0]], [[0,1,2]]);
            print(vert_count(t) + face_count(t));
            "#,
        );
        assert_eq!(o.error, None);
        assert_eq!(o.output, vec!["4"]);
        let c = o.scene.objects.iter().find(|x| x.name == "Cube").unwrap();
        assert_eq!(c.action.curves["location.2"].keys.len(), 2);
        assert_eq!(c.action.curves["scale.0"].keys.len(), 1);
        assert_eq!(c.material.base_color[..3], [1.0, 0.0, 0.0]);
        assert_eq!(c.mesh().unwrap().verts[0], Vec3::splat(9.0));
    }

    #[test]
    fn bad_input_is_an_error_not_a_panic() {
        assert!(go("add_mesh(\"x\", [[0,0,0]], [[0,1,2]])").error.is_some());
        assert!(go("set_location(999, 0, 0, 0)").error.is_some());
        assert!(go("insert_key(find(\"Cube\"), \"power\")").error.is_some());
        assert!(go("add_light(\"laser\")").error.is_some());
    }

    #[test]
    fn console_keeps_variables_and_shows_results() {
        let scene = Scene::startup();
        let mut s = Session::default();
        let o = run("let a = 20;", &scene, &[], 1.0, &Options::default(), &mut s, true);
        assert!(o.error.is_none() && o.output.is_empty());
        let o = run("a + 22", &scene, &[], 1.0, &Options::default(), &mut s, true);
        assert_eq!(o.output, vec!["42"]);
    }

    #[test]
    fn files_stay_inside_the_project_folder() {
        let dir = std::env::temp_dir().join(format!("atlas-script-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let opts = Options { project_dir: Some(dir.clone()), files_anywhere: false };
        let scene = Scene::default();
        let r = |src: &str| run(src, &scene, &[], 1.0, &opts, &mut Session::default(), false);
        assert_eq!(r(r#"write_text("a.txt", "hi"); print(read_text("a.txt"));"#).output, vec!["hi"]);
        assert!(r(r#"read_text("../secret")"#).error.is_some());
        assert!(r(r#"read_text("/etc/passwd")"#).error.is_some());
        // No project folder at all: no files.
        let none = run(r#"read_text("a.txt")"#, &scene, &[], 1.0, &Options::default(), &mut Session::default(), false);
        assert!(none.error.is_some());
        // Explicit permission lifts the limit.
        let any = Options { project_dir: Some(dir.clone()), files_anywhere: true };
        let abs = dir.join("a.txt").display().to_string().replace('\\', "/");
        let o = run(&format!(r#"print(read_text("{abs}"))"#), &scene, &[], 1.0, &any, &mut Session::default(), false);
        assert_eq!(o.output, vec!["hi"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_and_parent() {
        let o = go(r#"let a = add_empty(); let b = add_empty(); set_parent(b, a); delete(a); print(exists(a));"#);
        assert_eq!(o.error, None);
        assert_eq!(o.output, vec!["false"]);
        assert!(o.selection.iter().all(|i| o.scene.get(*i).is_some()));
    }
}
