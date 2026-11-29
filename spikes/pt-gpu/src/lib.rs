mod pt;
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use std::time::Instant;
use wgpu::util::DeviceExt;
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Tri {
    a: [f32; 4],
    b: [f32; 4],
    c: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Node {
    lo: [f32; 3],
    left: u32,
    hi: [f32; 3],
    count: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Ray {
    o: [f32; 4],
    d: [f32; 4],
}
fn rand(s: &mut u32) -> f32 {
    *s = s.wrapping_mul(1664525).wrapping_add(1013904223);
    (*s >> 8) as f32 / 16777216.
}
fn v(a: [f32; 4]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}
fn hit(t: &Tri, r: &Ray) -> f32 {
    let e = v(t.b) - v(t.a);
    let f = v(t.c) - v(t.a);
    let p = v(r.d).cross(f);
    let det = e.dot(p);
    if det.abs() < 1e-7 {
        return 1e30;
    }
    let q = v(r.o) - v(t.a);
    let u = q.dot(p) / det;
    let c = q.cross(e);
    let w = v(r.d).dot(c) / det;
    let d = f.dot(c) / det;
    if u >= 0. && w >= 0. && u + w <= 1. && d > 1e-4 {
        d
    } else {
        1e30
    }
}
fn bvh(ts: &mut [Tri], offset: usize, ns: &mut Vec<Node>) -> u32 {
    let i = ns.len() as u32;
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = -lo;
    for t in ts.iter() {
        for p in [t.a, t.b, t.c] {
            lo = lo.min(v(p));
            hi = hi.max(v(p));
        }
    }
    ns.push(Node {
        lo: lo.to_array(),
        hi: hi.to_array(),
        left: offset as u32,
        count: ts.len() as u32,
    });
    if ts.len() > 4 {
        let extent = hi - lo;
        let ax = if extent.x > extent.y && extent.x > extent.z {
            0
        } else if extent.y > extent.z {
            1
        } else {
            2
        };
        ts.sort_unstable_by(|a, b| {
            ((v(a.a) + v(a.b) + v(a.c))[ax]).total_cmp(&((v(b.a) + v(b.b) + v(b.c))[ax]))
        });
        let mid = ts.len() / 2;
        let (a, b) = ts.split_at_mut(mid);
        let l = bvh(a, offset, ns);
        let r = bvh(b, offset + mid, ns);
        ns[i as usize].left = l;
        ns[i as usize].count = 0;

        ns[i as usize].count = r | 0x80000000;
    }
    i
}
pub async fn run() {
    let mode = std::env::args().nth(1).unwrap_or("probe".into());
    let back = match std::env::var("SPIKE_BACKEND").as_deref() {
        Ok("gl") => wgpu::Backends::GL,
        Ok("none") => wgpu::Backends::empty(),
        _ => wgpu::Backends::VULKAN,
    };
    let inst = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: back,
        ..Default::default()
    });
    let adapters = inst.enumerate_adapters(back);
    for a in &adapters {
        println!(
            "ADAPTER {:?}\nLIMITS {:?}\nFEATURES {:?}\nDOWNLEVEL {:?}",
            a.get_info(),
            a.limits(),
            a.features(),
            a.get_downlevel_capabilities()
        );
    }
    let Some(a) = adapters.into_iter().find(|a| {
        a.get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::COMPUTE_SHADERS)
    }) else {
        println!("sin GPU compute → usar CPU");
        return;
    };
    let (d, q) = match a
        .request_device(
            &wgpu::DeviceDescriptor {
                label: None,
                required_features: wgpu::Features::empty(),
                required_limits: a.limits(),
                memory_hints: Default::default(),
            },
            None,
        )
        .await
    {
        Ok(x) => x,
        Err(e) => {
            println!("sin GPU compute → usar CPU: {e}");
            return;
        }
    };
    if mode == "probe" {
        return;
    }
    if mode == "pt" {
        pt::run(&d, &q);
        return;
    }
    let n: usize = std::env::args()
        .nth(2)
        .unwrap_or("100000".into())
        .parse()
        .unwrap();
    let mut seed = 17;
    let mut ts: Vec<Tri> = (0..n)
        .map(|_| {
            let a = [
                rand(&mut seed) * 20. - 10.,
                rand(&mut seed) * 20. - 10.,
                rand(&mut seed) * 20.,
                0.,
            ];
            Tri {
                a,
                b: [a[0] + 0.15, a[1], a[2], 0.],
                c: [a[0], a[1] + 0.15, a[2], 0.],
            }
        })
        .collect();
    let start = Instant::now();
    let mut ns = vec![];
    bvh(&mut ts, 0, &mut ns);
    println!(
        "BVH triangles={n} nodes={} seconds={}",
        ns.len(),
        start.elapsed().as_secs_f64()
    );
    let rays: Vec<Ray> = (0..4096)
        .map(|_| Ray {
            o: [0., 0., -1., 0.],
            d: Vec3::new(rand(&mut seed) - 0.5, rand(&mut seed) - 0.5, 1.)
                .normalize()
                .extend(0.)
                .to_array(),
        })
        .collect();
    let buf = |label, data: &[u8], usage| {
        d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: data,
            usage,
        })
    };
    let t = buf(
        "tri",
        bytemuck::cast_slice(&ts),
        wgpu::BufferUsages::STORAGE,
    );
    let nodes = buf(
        "bvh",
        bytemuck::cast_slice(&ns),
        wgpu::BufferUsages::STORAGE,
    );
    let r = buf(
        "rays",
        bytemuck::cast_slice(&rays),
        wgpu::BufferUsages::STORAGE,
    );
    let size = (rays.len() * 4) as u64;
    let out = d.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = d.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(include_str!("intersect.wgsl").into()),
    });
    let pipe = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipe.get_bind_group_layout(0),
        entries: &[
            t.as_entire_binding(),
            nodes.as_entire_binding(),
            r.as_entire_binding(),
            out.as_entire_binding(),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, resource)| wgpu::BindGroupEntry {
            binding: i as u32,
            resource,
        })
        .collect::<Vec<_>>(),
    });
    for rep in 0..4 {
        let start = Instant::now();
        let mut enc = d.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(64, 1, 1);
        }
        enc.copy_buffer_to_buffer(&out, 0, &read, 0, size);
        q.submit(Some(enc.finish()));
        let (tx, rx) = std::sync::mpsc::channel();
        read.slice(..)
            .map_async(wgpu::MapMode::Read, move |x| tx.send(x).unwrap());
        d.poll(wgpu::Maintain::Wait);
        rx.recv().unwrap().unwrap();
        let seconds = start.elapsed().as_secs_f64();
        let data = read.slice(..).get_mapped_range();
        let hits: &[f32] = bytemuck::cast_slice(&data);
        println!(
            "RUN rep={rep} seconds={seconds} Mrays/s={}",
            rays.len() as f64 / seconds / 1e6
        );
        if rep == 0 {
            let mut max = 0f32;
            let mut misses = 0;
            for (ray, gpu) in rays.iter().zip(hits).take(1000) {
                let cpu = ts.iter().map(|t| hit(t, ray)).fold(1e30, f32::min);
                if (cpu == 1e30) != (*gpu == 1e30) {
                    misses += 1;
                } else if cpu != 1e30 {
                    max = max.max((cpu - gpu).abs());
                    assert!((cpu - gpu).abs() <= 1e-4 + 1e-5 * cpu.abs());
                }
            }
            println!(
                "PARITY rays=1000 max_abs={max} hit_mismatch={misses} tolerance=1e-4+1e-5*abs(t)"
            );
            assert_eq!(misses, 0);
        }
        drop(data);
        read.unmap();
    }
}
