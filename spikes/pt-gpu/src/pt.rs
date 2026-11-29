use std::{time::Instant,sync::mpsc};
use wgpu::util::DeviceExt;
pub fn run(d:&wgpu::Device,q:&wgpu::Queue){
 let size=640*480*16;let film=d.create_buffer(&wgpu::BufferDescriptor{label:None,size,usage:wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_SRC,mapped_at_creation:false});
 let uniform=d.create_buffer_init(&wgpu::util::BufferInitDescriptor{label:None,contents:bytemuck::cast_slice(&[0u32,640,480,0]),usage:wgpu::BufferUsages::UNIFORM|wgpu::BufferUsages::COPY_DST});
 let read=d.create_buffer(&wgpu::BufferDescriptor{label:None,size,usage:wgpu::BufferUsages::MAP_READ|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
 let shader=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:None,source:wgpu::ShaderSource::Wgsl(include_str!("pt.wgsl").into())});
 let pipeline=d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor{label:None,layout:None,module:&shader,entry_point:Some("main"),compilation_options:Default::default(),cache:None});
 let bg=d.create_bind_group(&wgpu::BindGroupDescriptor{label:None,layout:&pipeline.get_bind_group_layout(0),entries:&[wgpu::BindGroupEntry{binding:0,resource:film.as_entire_binding()},wgpu::BindGroupEntry{binding:1,resource:uniform.as_entire_binding()}]});
 let start=Instant::now();let mut worst=0f64;
 for sample in 0..256u32 {let tick=Instant::now();q.write_buffer(&uniform,0,bytemuck::cast_slice(&[sample,640,480,0]));let mut e=d.create_command_encoder(&Default::default());{let mut p=e.begin_compute_pass(&Default::default());p.set_pipeline(&pipeline);p.set_bind_group(0,&bg,&[]);p.dispatch_workgroups(4800,1,1);}q.submit(Some(e.finish()));d.poll(wgpu::Maintain::Wait);worst=worst.max(tick.elapsed().as_secs_f64());if sample%32==31{println!("PROGRESS spp={} elapsed={}",sample+1,start.elapsed().as_secs_f64());}}
 let seconds=start.elapsed().as_secs_f64();println!("PT seconds={seconds} pixel_samples/s={} cancellation_boundary_max_ms={}",640.*480.*256./seconds,worst*1000.);
 let t=Instant::now();let mut e=d.create_command_encoder(&Default::default());e.copy_buffer_to_buffer(&film,0,&read,0,size);q.submit(Some(e.finish()));let(tx,rx)=mpsc::channel();read.slice(..).map_async(wgpu::MapMode::Read,move|x|tx.send(x).unwrap());d.poll(wgpu::Maintain::Wait);rx.recv().unwrap().unwrap();let data=read.slice(..).get_mapped_range();let pixels:Vec<[f32;4]>=bytemuck::cast_slice::<u8,[f32;4]>(&data).to_vec();println!("READBACK bytes={size} ms={}",t.elapsed().as_secs_f64()*1000.);
 std::fs::create_dir_all("spikes/pt-gpu/output").unwrap();let mut ppm=b"P6\n640 480\n255\n".to_vec();for p in &pixels {for c in &p[..3]{let x=c/256.;ppm.push((x.max(0.).sqrt().min(1.)*255.) as u8);}}std::fs::write("spikes/pt-gpu/output/cornell.ppm",ppm).unwrap();
}
