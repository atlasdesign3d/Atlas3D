//! Spike benchmark driver. Usage: bench <cmd> key=value ...   (see docs/spikes/hito0-cpu.md for exact commands)
use pt_cpu::aov::*;
use pt_cpu::bsdf::*;
use pt_cpu::bvh::*;
use pt_cpu::denoise;
use pt_cpu::math::*;
use pt_cpu::metrics::*;
use pt_cpu::pt::*;
use pt_cpu::scenes;
use rayon::prelude::*;
use rayon::ThreadPoolBuilder;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn args() -> (String, HashMap<String, String>) {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let cmd = a.first().cloned().unwrap_or_default();
    let m = a.iter().skip(1).filter_map(|s| s.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))).collect();
    (cmd, m)
}
fn geti(m: &HashMap<String, String>, k: &str, d: usize) -> usize {
    m.get(k).map(|v| v.parse().unwrap()).unwrap_or(d)
}
fn getl(m: &HashMap<String, String>, k: &str, d: &str) -> Vec<usize> {
    m.get(k).map(|s| s.as_str()).unwrap_or(d).split(',').map(|v| v.parse().unwrap()).collect()
}
fn pool(t: usize) -> rayon::ThreadPool {
    ThreadPoolBuilder::new().num_threads(t).build().unwrap()
}
fn secs<R>(f: impl FnOnce() -> R) -> (R, f64) {
    let t = Instant::now();
    let r = f();
    (r, t.elapsed().as_secs_f64())
}
fn stats(v: &mut Vec<f64>) -> (f64, f64, f64) {
    let (mn, mx) = (v.iter().cloned().fold(f64::INFINITY, f64::min), v.iter().cloned().fold(0.0, f64::max));
    (median(v), mn, mx)
}
fn peak_rss_mb() -> f64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    s.lines().find(|l| l.starts_with("VmHWM")).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) / 1024.0
}
fn hostinfo() {
    let cpu = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let name = cpu.lines().find(|l| l.starts_with("model name")).map(|l| l.split(':').nth(1).unwrap_or("").trim().to_string()).unwrap_or_default();
    println!("# host: {} | logical CPUs visible: {} | pid affinity-aware parallelism: {}", name, std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0), std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0));
    println!("# loadavg: {}", std::fs::read_to_string("/proc/loadavg").unwrap_or_default().trim());
}

// ------------------------------------------------------------------------------------------------ bvh
fn cmd_bvh(m: &HashMap<String, String>) {
    let n = geti(m, "tris", 1_000_000);
    let reps = geti(m, "reps", 5);
    let threads = getl(m, "threads", "1,2,4,8");
    hostinfo();
    let (soup, tg) = secs(|| scenes::soup(n));
    println!("scene: procedural soup (heightfield terrain + overlapping UV spheres), {} triangles (gen {:.2}s)", soup.len(), tg);
    for &t in &threads {
        let p = pool(t);
        println!("--- threads={} reps={} ---", t, reps);
        let mut bt = vec![];
        let mut bvh = None;
        for r in 0..reps + 1 {
            let (b, s) = secs(|| p.install(|| Bvh::build(&soup)));
            if r > 0 {
                bt.push(s);
            }
            bvh = Some(b);
        }
        let bvh = bvh.unwrap();
        let (med, mn, mx) = stats(&mut bt);
        println!("build_s median={:.3} min={:.3} max={:.3}", med, mn, mx);
        if t == threads[0] {
            let (nb, tb, pb) = bvh.bytes();
            let (leaves, avg, depth, sah) = bvh.stats();
            let nt = soup.len() as f64;
            println!("mem: nodes {} ({:.1} B/tri) + tri data {} ({:.1} B/tri) + prim ids {} ({:.1} B/tri) = {:.1} B/tri; nodes={} leaves={} avg tris/leaf={:.2} max depth={} SAH={:.1}", nb, nb as f64 / nt, tb, tb as f64 / nt, pb, pb as f64 / nt, (nb + tb + pb) as f64 / nt, bvh.nodes.len(), leaves, avg, depth, sah);
        }
        // rays
        let (w, h) = (1024usize, 768usize);
        let cam = scenes::soup_camera();
        let primary: Vec<(V3, V3)> = (0..w * h).map(|i| cam.ray(((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32)).collect();
        let hits: Vec<Option<Hit>> = p.install(|| primary.par_iter().map(|&(o, d)| bvh.closest(o, d, f32::INFINITY)).collect());
        let nhit = hits.iter().filter(|h| h.is_some()).count();
        let mut inco: Vec<(V3, V3)> = Vec::new();
        for (i, hh) in hits.iter().enumerate() {
            if let Some(hh) = hh {
                let tr = &bvh.tris[hh.slot as usize];
                let mut ng = tr.e1.cross(tr.e2).norm();
                let (o, d) = primary[i];
                if ng.dot(d) > 0.0 {
                    ng = -ng;
                }
                let pnt = o + d * hh.t + ng * 1e-4;
                let mut rng = Rng::new(5, i as u64, 0);
                let fr = Onb::new(ng);
                inco.push((pnt, fr.to_world(cosine_hemisphere(rng.f32(), rng.f32()))));
            }
        }
        for (name, rays) in [("primary", &primary), ("incoherent bounce (cosine, from primary hits)", &inco)] {
            let mut v = vec![];
            let mut sink = 0usize;
            for r in 0..reps + 1 {
                let (c, s) = secs(|| {
                    p.install(|| rays.par_chunks(2048).map(|ch| ch.iter().filter(|(o, d)| bvh.closest(*o, *d, f32::INFINITY).is_some()).count()).sum::<usize>())
                });
                sink += c;
                if r > 0 {
                    v.push(rays.len() as f64 / s / 1e6);
                }
            }
            let (med, mn, mx) = stats(&mut v);
            println!("rays {:<46} n={} (hit {:.1}%) Mrays/s median={:.2} min={:.2} max={:.2} [{}]", name, rays.len(), 100.0 * sink as f64 / (reps + 1) as f64 / rays.len() as f64, med, mn, mx, sink % 2);
            if name == "primary" {
                let _ = nhit;
            }
        }
        // refit vs rebuild
        let mut bvh2 = Bvh::build(&soup);
        let mut rf = vec![];
        let mut rb = vec![];
        let mut last = soup.clone();
        for r in 0..reps + 1 {
            let def = scenes::deform(&soup, 0.5 + r as f32 * 0.3);
            let (_, s) = secs(|| p.install(|| bvh2.refit(&def)));
            let (_, s2) = secs(|| p.install(|| Bvh::build(&def)));
            if r > 0 {
                rf.push(s);
                rb.push(s2);
            }
            last = def;
        }
        let (a, b, c) = stats(&mut rf);
        let (a2, b2, c2) = stats(&mut rb);
        println!("refit_s median={:.4} min={:.4} max={:.4} | rebuild_s (same deformed mesh) median={:.3} min={:.3} max={:.3}", a, b, c, a2, b2, c2);
        // quality after 6 consecutive refits vs fresh build on the same mesh
        let fresh = Bvh::build(&last);
        let mut v1 = vec![];
        let mut v2 = vec![];
        for _ in 0..reps {
            let (_, s) = secs(|| p.install(|| primary.par_chunks(2048).map(|ch| ch.iter().filter(|(o, d)| bvh2.closest(*o, *d, f32::INFINITY).is_some()).count()).sum::<usize>()));
            v1.push(primary.len() as f64 / s / 1e6);
            let (_, s) = secs(|| p.install(|| primary.par_chunks(2048).map(|ch| ch.iter().filter(|(o, d)| fresh.closest(*o, *d, f32::INFINITY).is_some()).count()).sum::<usize>()));
            v2.push(primary.len() as f64 / s / 1e6);
        }
        println!("primary Mrays/s on deformed mesh: refitted tree median={:.2} | freshly built tree median={:.2} (SAH refit={:.1} fresh={:.1})", median(&mut v1), median(&mut v2), bvh2.stats().3, fresh.stats().3);
    }
    println!("peak RSS (whole process, includes soup + ray arrays + several BVHs alive): {:.0} MB", peak_rss_mb());
}

// ------------------------------------------------------------------------------------------------ pt timing
fn scene_by_name(s: &str) -> Scene {
    match s {
        "mixed" => scenes::cornell(true),
        _ => scenes::cornell(false),
    }
}
fn cmd_pt(m: &HashMap<String, String>) {
    let (w, h, spp, reps) = (geti(m, "w", 640), geti(m, "h", 480), geti(m, "spp", 256) as u32, geti(m, "reps", 3));
    let flags = geti(m, "flags", 0) as u32;
    let sc = scene_by_name(m.get("scene").map(|s| s.as_str()).unwrap_or("classic"));
    hostinfo();
    println!("scene={} tris={} {}x{} spp={} flags={} reps={} (first run discarded as warm-up)", m.get("scene").map(|s| s.as_str()).unwrap_or("classic"), sc.bvh.tris.len(), w, h, spp, flags, reps);
    let cfg = PathCfg::default();
    let no_cancel = AtomicBool::new(false);
    for &t in &getl(m, "threads", "1,2,4,8") {
        let p = pool(t);
        let mut v = vec![];
        for r in 0..reps + 1 {
            let mut f = Film::new(w, h, flags);
            let (_, s) = secs(|| p.install(|| f.render(&sc, &cfg, 1, spp, &no_cancel)));
            if r > 0 {
                v.push(s);
            }
        }
        let (med, mn, mx) = stats(&mut v);
        let ms = w as f64 * h as f64 * spp as f64 / med / 1e6;
        println!("threads={} time_s median={:.3} min={:.3} max={:.3} | Msamples(paths)/s={:.3} ", t, med, mn, mx, ms);
    }
}

// ------------------------------------------------------------------------------------------------ validation
fn mean_region(f: &Film, id: u32) -> (f64, f64, usize) {
    let r = f.resolve();
    let (mut s, mut s2, mut n) = (0.0f64, 0.0f64, 0usize);
    for i in 0..f.w * f.h {
        if f.id[i] == id {
            let v = v3(r.color[i * 3], r.color[i * 3 + 1], r.color[i * 3 + 2]).lum() as f64;
            s += v;
            s2 += v * v;
            n += 1;
        }
    }
    let mean = s / n as f64;
    let sd = (s2 / n as f64 - mean * mean).max(0.0).sqrt();
    (mean, sd, n)
}
fn furnace(mat: Material, strat: Strategy, spp: u32, maxd: u32) -> (f64, f64, usize) {
    let sc = scenes::furnace(mat);
    let mut cfg = PathCfg::default();
    cfg.strategy = strat;
    cfg.max_total = maxd;
    cfg.max_trans = maxd;
    cfg.max_glossy = maxd;
    cfg.max_diffuse = maxd;
    let mut f = Film::new(128, 128, AOV_ID);
    f.render(&sc, &cfg, 7, spp, &AtomicBool::new(false));
    let (mean, sd, n) = mean_region(&f, 1);
    // standard error of the mean over covered pixels (each pixel is already an average of `spp` samples)
    (mean, sd / (n as f64).sqrt(), n)
}
fn cmd_validate(m: &HashMap<String, String>) {
    hostinfo();
    let p = pool(geti(m, "threads", 8));
    p.install(|| {
        println!("\n## Furnace test (unit sphere, uniform white environment L=1; expected radiance 1.0 for energy-conserving materials)");
        println!("128x128, 256 spp; values = mean luminance over sphere pixels, +/- standard error of that mean (pixel-to-pixel)");
        let rows: Vec<(&str, Material, Strategy, u32)> = vec![
            ("diffuse albedo 1, MIS", Material::diffuse(V3::ONE), Strategy::Mis, 24),
            ("diffuse albedo 1, BSDF-only", Material::diffuse(V3::ONE), Strategy::BsdfOnly, 24),
            ("diffuse albedo 1, NEE-only", Material::diffuse(V3::ONE), Strategy::NeeOnly, 24),
            ("diffuse albedo 0.5 (expect 0.5), MIS", Material::diffuse(V3::splat(0.5)), Strategy::Mis, 24),
            ("glass IOR 1.5 smooth, MIS (24 bounces)", Material::glass(1.5), Strategy::Mis, 24),
            ("glass IOR 1.5 smooth, MIS (100 bounces)", Material::glass(1.5), Strategy::Mis, 100),
            ("GGX metal F0=1 rough 0.5 (single-scatter loses energy; <1 expected)", Material::glossy(V3::ZERO, V3::ONE, 0.5), Strategy::Mis, 24),
            ("GGX metal F0=1 rough 0.2, MIS", Material::glossy(V3::ZERO, V3::ONE, 0.2), Strategy::Mis, 24),
            ("plastic albedo 1 + F0 0.04 rough 0.4, MIS", Material::glossy(V3::ONE, V3::splat(0.04), 0.4), Strategy::Mis, 24),
        ];
        for (name, mat, st, md) in rows {
            let (mean, se, n) = furnace(mat, st, 256, md);
            println!("{:<70} mean={:.5} (rel.err vs 1.0: {:+.3}%) +/-{:.5}  pixels={}", name, mean, (mean - 1.0) * 100.0, se, n);
        }

        println!("\n## Sun test (diffuse plane albedo 0.8 under a sun, no sky; analytic L = albedo/pi * Le * omega * cos_theta)");
        for &(ang, le) in &[(0.1f32, 1000.0f32)] {
            let dir = v3(0.3, 0.8, 0.2).norm();
            let omega = 2.0 * PI * (1.0 - ang.cos());
            // exact irradiance of a uniform cone: E = Le * pi * sin^2(a) * cos(theta) for a cone fully above the horizon
            let e = le * PI * ang.sin().powi(2) * dir.y;
            let expect = 0.8 / PI * e;
            let _ = omega;
            let sc = scenes::sun_plane(0.8, dir, ang, le);
            for st in [Strategy::Mis, Strategy::NeeOnly, Strategy::BsdfOnly] {
                let mut cfg = PathCfg::default();
                cfg.strategy = st;
                let mut f = Film::new(64, 64, AOV_ID);
                let spp = if st == Strategy::BsdfOnly { 8192 } else { 256 };
                f.render(&sc, &cfg, 3, spp, &AtomicBool::new(false));
                let r = f.resolve();
                let n = 64 * 64;
                let mean: f64 = (0..n).map(|i| v3(r.color[i * 3], r.color[i * 3 + 1], r.color[i * 3 + 2]).lum() as f64).sum::<f64>() / n as f64;
                println!("{:?}: spp={} mean radiance={:.4} expected={:.4} rel.err={:+.3}%", st, spp, mean, expect, (mean / expect as f64 - 1.0) * 100.0);
            }
        }

        println!("\n## Strategy agreement on Cornell box (mean image luminance; all three estimators must converge to the same value)");
        let sc = scenes::cornell(false);
        let mut res = vec![];
        for st in [Strategy::Mis, Strategy::NeeOnly, Strategy::BsdfOnly] {
            let mut cfg = PathCfg::default();
            cfg.strategy = st;
            let mut f = Film::new(160, 120, 0);
            let spp = if st == Strategy::BsdfOnly { 4096 } else { 1024 };
            f.render(&sc, &cfg, 11, spp, &AtomicBool::new(false));
            let r = f.resolve();
            let mean = mean_lum(&r.color);
            println!("{:?}: spp={} mean luminance={:.5}", st, spp, mean);
            res.push(mean);
        }
        println!("max relative difference between strategies: {:.3}%", 100.0 * (res.iter().cloned().fold(0.0, f64::max) / res.iter().cloned().fold(f64::INFINITY, f64::min) - 1.0));

        println!("\n## BSDF reciprocity and energy (local frame, 200000 random direction pairs / samples per row)");
        let mats = [
            ("diffuse 0.8", Material::diffuse(V3::splat(0.8))),
            ("plastic a=0.8 F0=0.04 r=0.3", Material::glossy(V3::splat(0.8), V3::splat(0.04), 0.3)),
            ("plastic a=0.8 F0=0.04 r=0.8", Material::glossy(V3::splat(0.8), V3::splat(0.04), 0.8)),
            ("metal F0=0.9 r=0.1", Material::glossy(V3::ZERO, V3::splat(0.9), 0.1)),
            ("metal F0=0.9 r=0.5", Material::glossy(V3::ZERO, V3::splat(0.9), 0.5)),
            ("metal F0=1.0 r=1.0", Material::glossy(V3::ZERO, V3::ONE, 1.0)),
        ];
        let mut rng = Rng::new(42, 0, 0);
        for (name, mat) in mats {
            let mut max_rel = 0.0f64;
            for _ in 0..200000 {
                let a = cosine_hemisphere(rng.f32(), rng.f32());
                let b = cosine_hemisphere(rng.f32(), rng.f32());
                let (f1, _) = eval(&mat, a, b);
                let (f2, _) = eval(&mat, b, a);
                let d = (f1.x - f2.x).abs() as f64;
                let s = (f1.x.abs().max(f2.x.abs())) as f64;
                if s > 1e-6 {
                    max_rel = max_rel.max(d / s);
                }
            }
            // directional albedo for several wo: E = mean(w) (w = f cos / pdf)
            let mut emax: f64 = 0.0;
            let mut emin: f64 = 2.0;
            let mut pdf_int_dev: f64 = 0.0;
            for &cz in &[0.05f32, 0.2, 0.5, 0.8, 1.0] {
                let wo = v3((1.0 - cz * cz).max(0.0).sqrt(), 0.0, cz);
                let n = 200000;
                let mut s = 0.0f64;
                for _ in 0..n {
                    if let Some(bs) = sample(&mat, wo, [rng.f32(), rng.f32(), rng.f32()]) {
                        s += bs.w.x as f64;
                    }
                }
                let e = s / n as f64;
                emax = emax.max(e);
                emin = emin.min(e);
                // pdf normalisation: integral of pdf over the hemisphere with uniform sampling (should be ~1)
                let mut ip = 0.0f64;
                for _ in 0..n {
                    let u = rng.f32();
                    let z = u;
                    let r = (1.0 - z * z).sqrt();
                    let ph = 2.0 * PI * rng.f32();
                    let wi = v3(r * ph.cos(), r * ph.sin(), z);
                    ip += eval(&mat, wo, wi).1 as f64 * 2.0 * std::f64::consts::PI;
                }
                pdf_int_dev = pdf_int_dev.max(((ip / n as f64) - 1.0).abs());
            }
            println!("{:<30} max reciprocity rel.err={:.2e} | directional albedo over cos(wo) in {{.05..1}}: min={:.4} max={:.4} (must be <= 1) | max |int pdf - 1|={:.3}", name, max_rel, emin, emax, pdf_int_dev);
        }
        // dielectric: energy = reflect+transmit weights
        let g = Material::glass(1.5);
        let mut rng2 = Rng::new(5, 5, 5);
        let mut worst: f64 = 0.0;
        for &cz in &[0.05f32, 0.3, 0.7, 1.0, -0.05, -0.3, -0.7, -1.0] {
            let wo = v3((1.0 - cz * cz).sqrt(), 0.0, cz);
            let n = 200000;
            let mut e = 0.0;
            for _ in 0..n {
                let bs = sample_dielectric(&g, wo, rng2.f32()).unwrap();
                // reflection carries weight 1; refraction 1/eta^2 -> convert refraction back to energy by eta^2
                let eta = if cz > 0.0 { 1.5f32 } else { 1.0 / 1.5 };
                let is_t = bs.wi.z * wo.z < 0.0;
                e += if is_t { (bs.w.x * eta * eta) as f64 } else { bs.w.x as f64 };
            }
            worst = worst.max((e / n as f64 - 1.0).abs());
        }
        println!("dielectric IOR 1.5: max |R+T-1| (energy, both sides, 200k samples) = {:.2e}", worst);

        println!("\n## BVH correctness vs brute force (20k tris, 3000 random rays, closest-hit t and occlusion)");
        let soup = scenes::soup(20000);
        let bvh = Bvh::build(&soup);
        let mut rng = Rng::new(9, 1, 1);
        let (mut bad, mut hits) = (0, 0);
        for _ in 0..3000 {
            let o = v3(rng.f32() * 3.0 - 1.5, rng.f32() * 1.5, rng.f32() * 3.0 - 1.5);
            let d = v3(rng.f32() - 0.5, rng.f32() - 0.5, rng.f32() - 0.5).norm();
            let a = bvh.closest(o, d, f32::INFINITY).map(|h| h.t);
            let b = brute_closest(&soup, o, d).map(|x| x.0);
            let ok = match (a, b) {
                (None, None) => true,
                (Some(x), Some(y)) => (x - y).abs() <= 1e-5 * y.max(1.0),
                _ => false,
            };
            if a.is_some() {
                hits += 1;
            }
            let occ = bvh.occluded(o, d, f32::INFINITY);
            if !ok || occ != b.is_some() {
                bad += 1;
            }
        }
        println!("mismatches: {} / 3000 (rays with hit: {})", bad, hits);

        println!("\n## Determinism");
        let sc = scenes::cornell(true);
        let cfg = PathCfg::default();
        let run = |t: usize, seed: u64| {
            let mut f = Film::new(96, 72, AOV_ALL);
            pool(t).install(|| f.render(&sc, &cfg, seed, 8, &AtomicBool::new(false)));
            f
        };
        let hash = |f: &Film| -> u64 {
            let mut h = 1469598103934665603u64;
            for v in f.color.iter().chain(f.albedo.iter()).chain(f.normal.iter()).chain(f.depth.iter()).chain(f.ao.iter()).chain(f.emis.iter()).chain(f.lum2.iter()) {
                h = (h ^ v.to_bits() as u64).wrapping_mul(1099511628211);
            }
            for v in &f.id {
                h = (h ^ *v as u64).wrapping_mul(1099511628211);
            }
            h
        };
        let (a, b, c, d) = (hash(&run(8, 123)), hash(&run(8, 123)), hash(&run(1, 123)), hash(&run(3, 456)));
        println!("same seed, 8 threads, run 1: {:016x}\nsame seed, 8 threads, run 2: {:016x}\nsame seed, 1 thread:         {:016x}\ndifferent seed (456):        {:016x}", a, b, c, d);
        println!("bit-identical across runs: {} | across thread counts: {} | different seed differs: {}", a == b, a == c, a != d);
    });
}

// ------------------------------------------------------------------------------------------------ cancel
fn cmd_cancel(m: &HashMap<String, String>) {
    let t = geti(m, "threads", 8);
    let trials = geti(m, "trials", 30);
    let sc = scenes::cornell(true);
    let cfg = PathCfg::default();
    hostinfo();
    let p = pool(t);
    let mut lat = vec![];
    for k in 0..trials {
        let mut f = Film::new(640, 480, 0);
        let cancel = Arc::new(AtomicBool::new(false));
        let stamp: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
        let (c2, s2) = (cancel.clone(), stamp.clone());
        let delay = 300 + (k as u64 * 37) % 400; // vary the phase of the cancel relative to the render passes
        let th = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(delay));
            *s2.lock().unwrap() = Some(Instant::now());
            c2.store(true, Ordering::SeqCst);
        });
        p.install(|| f.render(&sc, &cfg, 1, 100000, &cancel));
        let t1 = Instant::now();
        th.join().unwrap();
        let t0 = stamp.lock().unwrap().unwrap();
        lat.push(t1.duration_since(t0).as_secs_f64() * 1000.0);
    }
    lat.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("cancel latency ms over {} trials, threads={}: min={:.2} median={:.2} p95={:.2} max={:.2} (640x480 mixed Cornell, band of {} rows x 1 spp per work unit)", trials, t, lat[0], lat[lat.len() / 2], lat[(lat.len() as f64 * 0.95) as usize - 1], lat[lat.len() - 1], BAND);
}

// ------------------------------------------------------------------------------------------------ denoise
fn render_img(sc: &Scene, w: usize, h: usize, spp: u32, seed: u64, flags: u32) -> Film {
    let mut f = Film::new(w, h, flags);
    f.render(sc, &PathCfg::default(), seed, spp, &AtomicBool::new(false));
    f
}
fn cmd_denoise(m: &HashMap<String, String>) {
    let (w, h) = (geti(m, "w", 640), geti(m, "h", 480));
    let ref_spp = geti(m, "ref_spp", 4096) as u32;
    let seeds = geti(m, "seeds", 5);
    let spps = getl(m, "spps", "16,64");
    let scene_name = m.get("scene").map(|s| s.as_str()).unwrap_or("classic").to_string();
    let out = m.get("out").cloned().unwrap_or("out".into());
    std::fs::create_dir_all(&out).unwrap();
    hostinfo();
    let sc = scene_by_name(&scene_name);
    let p = pool(geti(m, "threads", 8));
    p.install(|| {
        let ref_path = format!("{}/ref_{}_{}x{}_{}spp.pfm", out, scene_name, w, h, ref_spp);
        let reference = if let Ok((_, _, v)) = read_pfm(&ref_path) {
            println!("reference loaded from cache {}", ref_path);
            v
        } else {
            let (f, s) = secs(|| render_img(&sc, w, h, ref_spp, 999, 0));
            println!("reference: {} spp rendered in {:.1}s (seed 999)", ref_spp, s);
            let v = f.resolve().color;
            write_pfm(&ref_path, w, h, &v).unwrap();
            v
        };
        let exposure = (0.18 / mean_lum(&reference)) as f32;
        println!("exposure (fixed from the reference: mean luminance -> 0.18) = {:.5}; metrics on sRGB-encoded clamped LDR, PSNR over RGB, SSIM on luma", exposure);
        let ref_ldr = to_ldr(&reference, exposure);
        write_ppm(&format!("{}/{}_ref.ppm", out, scene_name), w, h, &ref_ldr).unwrap();
        let eval = |img: &[f32]| -> (f64, f64) {
            let l = to_ldr(img, exposure);
            (psnr(&l, &ref_ldr), ssim(&l, &ref_ldr, w, h))
        };
        // ---- parameter sweep on a held-out noise seed (seed 100, 16 spp), NOT in the test seeds 1..=seeds
        let tune = render_img(&sc, w, h, 16, 100, AOV_DENOISE).resolve();
        let mut best = (denoise::Params::default(), -1.0);
        if m.get("sweep").map(|s| s == "1").unwrap_or(true) {
            println!("\nparameter sweep (16 spp, seed 100, PSNR dB after denoise; noisy PSNR = {:.2}):", eval(&tune.color).0);
            println!("sig_l sig_n sig_z sig_a -> PSNR");
            for &sl in &[1.0f32, 2.0, 4.0, 8.0] {
                for &sn in &[32.0f32, 64.0, 128.0] {
                    for &sz in &[1.0f32, 2.0, 4.0] {
                        for &sa in &[0.1f32, 0.4] {
                            let pr = denoise::Params { iters: 5, sig_l: sl, sig_n: sn, sig_z: sz, sig_a: sa };
                            let d = denoise::atrous(&tune, &pr);
                            let ps = eval(&d).0;
                            println!("{} {} {} {} -> {:.3}", sl, sn, sz, sa, ps);
                            if ps > best.1 {
                                best = (pr, ps);
                            }
                        }
                    }
                }
            }
            println!("best: {:?} -> {:.3} dB", best.0, best.1);
        }
        let prm = best.0;
        println!("\nscene={} {}x{}; params used: {:?}; {} test seeds (1..={})", scene_name, w, h, prm, seeds, seeds);
        println!("spp | seed | noisy PSNR | denoised PSNR | gain dB | noisy SSIM | denoised SSIM | denoise ms");
        for &spp in &spps {
            let mut gains = vec![];
            let mut tms = vec![];
            let (mut np, mut dp, mut ns, mut ds) = (0.0, 0.0, 0.0, 0.0);
            for seed in 1..=seeds as u64 {
                let r = render_img(&sc, w, h, spp as u32, seed, AOV_DENOISE).resolve();
                let (d, s) = secs(|| denoise::atrous(&r, &prm));
                let (n_p, n_s) = eval(&r.color);
                let (d_p, d_s) = eval(&d);
                println!("{} | {} | {:.2} | {:.2} | {:+.2} | {:.4} | {:.4} | {:.0}", spp, seed, n_p, d_p, d_p - n_p, n_s, d_s, s * 1000.0);
                gains.push(d_p - n_p);
                tms.push(s * 1000.0);
                np += n_p;
                dp += d_p;
                ns += n_s;
                ds += d_s;
                if seed == 1 {
                    write_ppm(&format!("{}/{}_{}spp_noisy.ppm", out, scene_name, spp), w, h, &to_ldr(&r.color, exposure)).unwrap();
                    write_ppm(&format!("{}/{}_{}spp_atrous.ppm", out, scene_name, spp), w, h, &to_ldr(&d, exposure)).unwrap();
                    if m.contains_key("export") {
                        let nrm: Vec<f32> = r.normal.chunks(3).flat_map(|n| { let v = v3(n[0], n[1], n[2]).norm(); [v.x, v.y, v.z] }).collect();
                        write_pfm(&format!("{}/{}_{}spp_color.pfm", out, scene_name, spp), w, h, &r.color).unwrap();
                        write_pfm(&format!("{}/{}_{}spp_albedo.pfm", out, scene_name, spp), w, h, &r.albedo).unwrap();
                        write_pfm(&format!("{}/{}_{}spp_normal.pfm", out, scene_name, spp), w, h, &nrm).unwrap();
                        write_pfm(&format!("{}/{}_{}spp_atrous.pfm", out, scene_name, spp), w, h, &d).unwrap();
                    }
                }
            }
            let n = seeds as f64;
            println!("MEAN spp={} noisy {:.2} dB -> denoised {:.2} dB (gain mean {:+.2}, min {:+.2}, max {:+.2}); SSIM {:.4} -> {:.4}; denoise {:.0} ms/img = {:.0} ms/MP", spp, np / n, dp / n, gains.iter().sum::<f64>() / n, gains.iter().cloned().fold(f64::INFINITY, f64::min), gains.iter().cloned().fold(f64::NEG_INFINITY, f64::max), ns / n, ds / n, tms.iter().sum::<f64>() / n, tms.iter().sum::<f64>() / n / (w * h) as f64 * 1e6);
        }
    });
    // denoise timing vs thread count
    let r = render_img(&sc, w, h, 16, 1, AOV_DENOISE).resolve();
    println!("\ndenoise time per megapixel vs threads (5 iterations, 5x5 taps, {}x{}; median of 5)", w, h);
    for &t in &getl(m, "dthreads", "1,2,4,8") {
        let pl = pool(t);
        let mut v = vec![];
        for rep in 0..6 {
            let (_, s) = secs(|| pl.install(|| denoise::atrous(&r, &denoise::Params::default())));
            if rep > 0 {
                v.push(s * 1000.0);
            }
        }
        let md = median(&mut v);
        println!("threads={} median {:.0} ms/img = {:.0} ms/MP", t, md, md / ((w * h) as f64 / 1e6));
    }
}

// ------------------------------------------------------------------------------------------------ aov
fn cmd_aov(m: &HashMap<String, String>) {
    hostinfo();
    println!("## Memory per pass (bytes/pixel; 1080p = 2 073 600 px, 4K = 8 294 400 px)");
    println!("| pass | B/px f32 | B/px f16 | 1080p f32 MB | 1080p f16 MB | 4K f32 MB | 4K f16 MB |");
    let (p1, p4) = (1920.0 * 1080.0, 3840.0 * 2160.0);
    let (mut t32, mut t16) = (0, 0);
    for p in PASSES.iter() {
        let (a, b) = (p.bpp32(), p.bpp16());
        t32 += a;
        t16 += b;
        println!("| {} | {} | {} | {:.1} | {:.1} | {:.1} | {:.1} |", p.name, a, b, a as f64 * p1 / 1e6, b as f64 * p1 / 1e6, a as f64 * p4 / 1e6, b as f64 * p4 / 1e6);
    }
    println!("| TOTAL (all 7) | {} | {} | {:.1} | {:.1} | {:.1} | {:.1} |", t32, t16, t32 as f64 * p1 / 1e6, t16 as f64 * p1 / 1e6, t32 as f64 * p4 / 1e6, t16 as f64 * p4 / 1e6);
    println!("(+4 B/px f32 for the lum^2 variance accumulator used by the denoiser when enabled; MB = 1e6 bytes)");
    let sc = scenes::cornell(false);
    let cfg = PathCfg::default();
    let nc = AtomicBool::new(false);
    let sets: [(&str, u32); 10] = [
        ("color only", 0),
        ("+albedo", AOV_ALBEDO),
        ("+normal", AOV_NORMAL),
        ("+depth", AOV_DEPTH),
        ("+ID", AOV_ID),
        ("+AO (1 extra shadow ray/sample)", AOV_AO),
        ("+emission", AOV_EMIT),
        ("+variance (lum^2)", AOV_VAR),
        ("albedo+normal+depth+variance (denoise set)", AOV_DENOISE),
        ("ALL passes", AOV_ALL),
    ];
    let reps = geti(m, "reps", 7);
    for (w, h, spp) in [(640usize, 480usize, 8u32), (1920, 1080, 2), (3840, 2160, 1)] {
        for &t in &getl(m, "threads", "8") {
            let pl = pool(t);
            println!("\n## Effect on samples/s: {}x{} spp={} threads={} reps={} (median; interleaved order to spread machine-load drift)", w, h, spp, t, reps);
            let mut res: Vec<Vec<f64>> = vec![vec![]; sets.len()];
            for r in 0..reps + 1 {
                for (k, (_, fl)) in sets.iter().enumerate() {
                    let mut f = Film::new(w, h, *fl);
                    let (_, s) = secs(|| pl.install(|| f.render(&sc, &cfg, 1, spp, &nc)));
                    if r > 0 {
                        res[k].push(w as f64 * h as f64 * spp as f64 / s / 1e6);
                    }
                }
            }
            let base = median(&mut res[0].clone());
            println!("| passes | Msamples/s median (min..max) | vs color only |");
            for (k, (name, _)) in sets.iter().enumerate() {
                let (md, mn, mx) = stats(&mut res[k]);
                println!("| {} | {:.3} ({:.3}..{:.3}) | {:+.1}% |", name, md, mn, mx, (md / base - 1.0) * 100.0);
            }
        }
    }
    // f16 conversion cost
    let n = 1920 * 1080 * 3;
    let src: Vec<f32> = (0..n).map(|i| (i % 1000) as f32 * 0.01).collect();
    let mut v = vec![];
    for _ in 0..7 {
        let (d, s) = secs(|| src.par_iter().map(|&x| f32_to_f16(x)).collect::<Vec<u16>>());
        std::hint::black_box(&d);
        v.push(s * 1000.0);
    }
    let mut err: f32 = 0.0;
    for &x in src.iter().take(100000) {
        err = err.max(((f16_to_f32(f32_to_f16(x)) - x) / x.max(1e-6)).abs());
    }
    println!("\nf32->f16 conversion of one RGB 1080p pass ({} values), all threads: median {:.2} ms; max rel. round-trip error in test data {:.2e} (half precision ~ 4.9e-4)", n, median(&mut v), err);
}

// ------------------------------------------------------------------------------------------------ metrics
fn cmd_metrics(m: &HashMap<String, String>) {
    let (w, h, r) = read_pfm(&m["ref"]).unwrap();
    let (_, _, i) = read_pfm(&m["img"]).unwrap();
    let e: f32 = m["exposure"].parse().unwrap();
    let (a, b) = (to_ldr(&r, e), to_ldr(&i, e));
    println!("{} vs {}: PSNR {:.2} dB, SSIM {:.4}", m["img"], m["ref"], psnr(&a, &b), ssim(&a, &b, w, h));
}

fn main() {
    let (cmd, m) = args();
    match cmd.as_str() {
        "bvh" => cmd_bvh(&m),
        "pt" => cmd_pt(&m),
        "validate" => cmd_validate(&m),
        "cancel" => cmd_cancel(&m),
        "denoise" => cmd_denoise(&m),
        "aov" => cmd_aov(&m),
        "metrics" => cmd_metrics(&m),
        _ => eprintln!("usage: bench <bvh|pt|validate|cancel|denoise|aov|metrics> key=value..."),
    }
}
