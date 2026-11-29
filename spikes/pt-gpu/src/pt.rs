use std::{sync::mpsc, time::Instant};
use wgpu::util::DeviceExt;
pub fn run(d: &wgpu::Device, q: &wgpu::Queue) {
    let size = 640 * 480 * 16;
    let film = d.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let uniform = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&[0u32, 640, 480, 0]),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let read = d.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(include_str!("pt.wgsl").into()),
    });
    let pipeline = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: film.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: uniform.as_entire_binding(),
            },
        ],
    });
    let (cancel_tx, cancel_rx) = mpsc::channel();
    if let Ok(ms) = std::env::var("SPIKE_CANCEL_MS") {
        let ms: u64 = ms.parse().unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            cancel_tx.send(Instant::now()).unwrap();
        });
    }
    let start = Instant::now();
    let mut worst = 0f64;
    for sample in 0..256u32 {
        if let Ok(requested) = cancel_rx.try_recv() {
            println!(
                "CANCEL completed_spp={sample} latency_ms={}",
                requested.elapsed().as_secs_f64() * 1000.
            );
            return;
        }
        let tick = Instant::now();
        q.write_buffer(&uniform, 0, bytemuck::cast_slice(&[sample, 640, 480, 0]));
        let mut e = d.create_command_encoder(&Default::default());
        {
            let mut p = e.begin_compute_pass(&Default::default());
            p.set_pipeline(&pipeline);
            p.set_bind_group(0, &bg, &[]);
            p.dispatch_workgroups(4800, 1, 1);
        }
        q.submit(Some(e.finish()));
        d.poll(wgpu::Maintain::Wait);
        worst = worst.max(tick.elapsed().as_secs_f64());
        if sample % 32 == 31 {
            println!(
                "PROGRESS spp={} elapsed={}",
                sample + 1,
                start.elapsed().as_secs_f64()
            );
        }
    }
    let seconds = start.elapsed().as_secs_f64();
    println!(
        "PT seconds={seconds} pixel_samples/s={} cancellation_boundary_max_ms={}",
        640. * 480. * 256. / seconds,
        worst * 1000.
    );
    let t = Instant::now();
    let mut e = d.create_command_encoder(&Default::default());
    e.copy_buffer_to_buffer(&film, 0, &read, 0, size);
    q.submit(Some(e.finish()));
    let (tx, rx) = mpsc::channel();
    read.slice(..)
        .map_async(wgpu::MapMode::Read, move |x| tx.send(x).unwrap());
    d.poll(wgpu::Maintain::Wait);
    rx.recv().unwrap().unwrap();
    let data = read.slice(..).get_mapped_range();
    let pixels: Vec<[f32; 4]> = bytemuck::cast_slice::<u8, [f32; 4]>(&data).to_vec();
    println!(
        "READBACK bytes={size} ms={}",
        t.elapsed().as_secs_f64() * 1000.
    );
    cpu_compare(&pixels);
    std::fs::create_dir_all("spikes/pt-gpu/output").unwrap();
    let mut ppm = b"P6\n640 480\n255\n".to_vec();
    for p in &pixels {
        for c in &p[..3] {
            let x = c / 256.;
            ppm.push((x.max(0.).sqrt().min(1.) * 255.) as u8);
        }
    }
    std::fs::write("spikes/pt-gpu/output/cornell.ppm", ppm).unwrap();
}

fn cpu_compare(gpu: &[[f32; 4]]) {
    use glam::Vec3 as V;
    let start = Instant::now();
    let mut mse = 0f64;
    let mut maximum = 0f32;
    // Deterministic sparse image reference: 1000 pixels, same 256 seeds and six bounces.
    for k in 0..1000u32 {
        let id = k * 307;
        let mut sum = V::ZERO;
        for sample in 0..256u32 {
            let mut seed = id
                .wrapping_mul(747796405)
                .wrapping_add(sample.wrapping_mul(2891336453))
                .wrapping_add(17);
            let x = ((id % 640) as f32 + super::rand(&mut seed)) / 640.;
            let y = ((id / 640) as f32 + super::rand(&mut seed)) / 480.;
            let mut o = V::new(0., -3., 1.);
            let mut d = V::new((x - 0.5) * 1.6, 2., (0.5 - y) * 1.2).normalize();
            let mut throughput = V::ONE;
            for _ in 0..6 {
                let mut best = 1e30;
                let mut normal = V::ZERO;
                let mut albedo = V::splat(0.75);
                let mut emissive = false;
                for plane in 0..5 {
                    let (axis, value, n, color) = match plane {
                        0 => (0, -1., V::X, V::new(0.75, 0.1, 0.1)),
                        1 => (0, 1., -V::X, V::new(0.1, 0.75, 0.1)),
                        2 => (1, 1., -V::Y, V::splat(0.75)),
                        3 => (2, 0., V::Z, V::splat(0.75)),
                        _ => (2, 2., -V::Z, V::splat(0.75)),
                    };
                    let t = (value - o[axis]) / d[axis];
                    let p = o + t * d;
                    if t > 0.0001
                        && t < best
                        && p.x.abs() <= 1.00001
                        && p.y >= -1.00001
                        && p.y <= 1.00001
                        && p.z >= -0.00001
                        && p.z <= 2.00001
                    {
                        best = t;
                        normal = n;
                        albedo = color;
                        emissive = plane == 4 && p.x.abs() < 0.35 && p.y.abs() < 0.35;
                    }
                }
                if best == 1e30 {
                    break;
                }
                if emissive {
                    sum += throughput * 12.;
                    break;
                }
                o += best * d + normal * 0.0002;
                throughput *= albedo;
                let u = super::rand(&mut seed);
                let phi = std::f32::consts::TAU * super::rand(&mut seed);
                let tangent = (if normal.z.abs() > 0.9 { V::Y } else { V::Z })
                    .cross(normal)
                    .normalize();
                d = tangent * (u.sqrt() * phi.cos())
                    + normal.cross(tangent) * (u.sqrt() * phi.sin())
                    + normal * (1. - u).sqrt();
            }
        }
        for c in 0..3 {
            let delta = (sum[c] - gpu[id as usize][c]) / 256.;
            maximum = maximum.max(delta.abs());
            mse += f64::from(delta).powi(2);
        }
    }
    println!("PT_CPU_PARITY pixels=1000 spp=256 MSE={} max_abs={} cpu_seconds={} threshold_MSE=0.001 passed={}",mse/3000.,maximum,start.elapsed().as_secs_f64(),mse/3000.<=0.001);
}
