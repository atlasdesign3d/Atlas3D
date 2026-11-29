use std::{sync::mpsc, time::Instant};
struct App {
    start: Instant,
    last: Instant,
    rx: Option<mpsc::Receiver<()>>,
    frames: [Vec<f64>; 3],
    phase: usize,
    done: Option<Instant>,
    texture: Option<eframe::egui::TextureHandle>,
}
impl eframe::App for App {
    fn ui(&mut self, ui: &mut eframe::egui::Ui, _: &mut eframe::Frame) {
        let c = ui.ctx().clone();
        let now = Instant::now();
        self.frames[self.phase].push(now.duration_since(self.last).as_secs_f64() * 1000.);
        self.last = now;
        if self.phase == 0 && self.start.elapsed().as_secs_f64() > 3. {
            let (tx, rx) = mpsc::channel();
            self.rx = Some(rx);
            self.phase = 1;
            std::thread::spawn(move || {
                pollster::block_on(atlas_pt_gpu_spike::run());
                tx.send(()).unwrap();
            });
        }
        if self.phase == 1 && self.rx.as_ref().unwrap().try_recv().is_ok() {
            self.phase = 2;
            self.done = Some(now);
            let t = Instant::now();
            let bytes = std::fs::read("spikes/pt-gpu/output/cornell.ppm").unwrap();
            let header = b"P6\n640 480\n255\n".len();
            let image = eframe::egui::ColorImage::from_rgb([640, 480], &bytes[header..]);
            self.texture = Some(c.load_texture("GPU", image, Default::default()));
            println!("GLOW_UPLOAD_CPU_ms={}", t.elapsed().as_secs_f64() * 1000.);
        }
        eframe::egui::CentralPanel::default().show(ui, |ui| {
            ui.label("Independent wgpu compute + glow viewport");
            if let Some(t) = &self.texture {
                ui.image(t);
            } else {
                let time = self.start.elapsed().as_secs_f32();
                let painter = ui.painter();
                for i in 0..1000 {
                    let x = (i % 40) as f32 * 16.;
                    let y = (i / 40) as f32 * 16.;
                    painter.circle_filled(
                        eframe::egui::pos2(x, y),
                        3. + time.sin(),
                        eframe::egui::Color32::LIGHT_BLUE,
                    );
                }
            }
        });
        if self.done.is_some_and(|t| t.elapsed().as_secs_f64() > 3.) {
            for (phase, values) in self.frames.iter_mut().enumerate() {
                values.sort_by(f64::total_cmp);
                let mean = values.iter().sum::<f64>() / values.len() as f64;
                println!(
                    "GLOW phase={phase} n={} mean_ms={mean} fps={} p95_ms={}",
                    values.len(),
                    1000. / mean,
                    values[values.len() * 95 / 100]
                );
            }
            c.send_viewport_cmd(eframe::egui::ViewportCommand::Close);
        }
        c.request_repaint();
    }
}
fn main() -> eframe::Result {
    eframe::run_native(
        "GPU/glow spike",
        eframe::NativeOptions {
            renderer: eframe::Renderer::Glow,
            ..Default::default()
        },
        Box::new(|_| {
            let now = Instant::now();
            Ok(Box::new(App {
                start: now,
                last: now,
                rx: None,
                frames: Default::default(),
                phase: 0,
                done: None,
                texture: None,
            }))
        }),
    )
}
