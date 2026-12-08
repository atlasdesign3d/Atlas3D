//! Progressive final renders (several jittered passes averaged) and the
//! render queue (several jobs one after another). The data and math live in
//! `atlas_core::cinema`; this file drives the existing render machinery.

use crate::app::App;
use atlas_core::cinema::{Accum, JobFormat, JobStatus, PassJitter, Progressive, QueueJob};
use atlas_core::glam::{Mat4, Vec3};
use atlas_core::i18n::tr;
use atlas_core::scene::{ObjKind, RenderSettings};
use eframe::egui::{self, RichText};
use std::path::PathBuf;

/// Settings borrowed from the scene while a queue job runs.
struct Saved {
    render: RenderSettings,
    frame_start: i32,
    frame_end: i32,
    passes: u32,
    frame: f32,
    /// Active camera and its own format, put back after the job.
    cam: Option<(atlas_core::scene::ObjId, Option<atlas_core::cam_format::CameraFormat>)>,
}

#[derive(Default)]
pub struct State {
    pub open: bool,
    /// The queue was started and keeps feeding jobs.
    pub running: bool,
    pub paused: bool,
    /// Index of the job being rendered.
    active: Option<usize>,
    saved: Option<Saved>,
    /// Passes of the current image.
    prog: Option<ProgState>,
    /// Set by "Stop" in progressive renders: finish with the passes so far.
    stop_passes: bool,
    /// Error of the last render (set by `poll_render`).
    pub error: Option<String>,
    /// Frame number of the last pass request (egui can drop the paint of a
    /// frame it redoes, and then the pass would never come back).
    requested: u64,
    /// Name typed in the "add" row.
    new_name: String,
    new_format: JobFormat,
    /// Job whose settings are being edited.
    edit: Option<usize>,
}

struct ProgState {
    accum: Accum,
    total: u32,
}

impl State {
    pub fn mark_requested(&mut self, frame: u64) {
        self.requested = frame;
    }

    pub fn pass_text(&self) -> Option<String> {
        self.prog.as_ref().map(|p| format!("{} {} / {}", tr("Pass"), p.accum.count + 1, p.total))
    }
}

/// Lens radius (metres) of a thin lens at f-stop `n` with horizontal field of view `fov_deg`.
pub fn lens_radius(f_stop: f32, fov_deg: f32) -> f32 {
    let focal = (atlas_core::look::SENSOR_MM * 0.5 / (fov_deg.to_radians() * 0.5).tan().max(1e-4)) / 1000.0;
    focal / (2.0 * f_stop.max(0.5))
}

impl App {
    /// A render is running and wants its next pass drawn.
    pub fn render_ready(&self) -> bool {
        let Some(job) = self.render_job.as_ref() else { return false };
        if self.rq.paused {
            return false;
        }
        // A request whose frame was redone by egui never gets drawn: ask again.
        let lost = job.waiting && job.encoding.is_none() && self.frames_seen() > self.rq.requested + 4 && self.render_slot.lock().is_ok_and(|s| s.is_none());
        !job.waiting || lost
    }

    /// Progressive settings and the jitter of the pass about to be drawn.
    pub fn pass_jitter(&self) -> (Progressive, PassJitter) {
        let p = self.scene.progressive;
        let pass = self.rq.prog.as_ref().map_or(0, |s| s.accum.count);
        (p, if p.is_on() { p.jitter(pass) } else { p.jitter(0) })
    }

    /// Shift view and projection for one pass: sub-pixel jitter and a point on the lens.
    pub fn jitter_matrices(&self, view: Mat4, mut proj: Mat4, w: f32, h: f32, p: &Progressive, j: &PassJitter) -> (Mat4, Mat4) {
        if !p.is_on() {
            return (view, proj);
        }
        proj.z_axis.x -= 2.0 * j.pixel[0] / w;
        proj.z_axis.y -= 2.0 * j.pixel[1] / h;
        let mut view = view;
        if p.lens && (j.lens[0] != 0.0 || j.lens[1] != 0.0) {
            if let Some(cam) = self.scene.active_camera {
                if let Some(ObjKind::Camera(c)) = self.scene.get(cam).map(|o| &o.kind) {
                    if c.dof.enabled {
                        if let Some(focus) = self.focus_distance(cam, c).filter(|f| *f > 0.01) {
                            let r = lens_radius(c.dof.f_stop, c.fov_deg);
                            let (lx, ly) = (j.lens[0] * r, j.lens[1] * r);
                            view = Mat4::from_translation(Vec3::new(-lx, -ly, 0.0)) * view;
                            proj.z_axis.x -= proj.x_axis.x * lx / focus;
                            proj.z_axis.y -= proj.y_axis.y * ly / focus;
                        }
                    }
                }
            }
        }
        (view, proj)
    }

    /// True when the lens passes replace the post-process blur.
    pub fn lens_dof_active(&self) -> bool {
        let p = &self.scene.progressive;
        p.is_on() && p.lens
    }

    /// A pass came back: add it. `Some(pixels)` when the image is complete.
    pub fn accumulate_pass(&mut self, ctx: &egui::Context, w: u32, h: u32, px: Vec<u8>) -> Option<Vec<u8>> {
        let p = self.scene.progressive;
        if !p.is_on() {
            return Some(px);
        }
        let total = p.passes();
        let anim = self.render_job.as_ref().is_some_and(|j| j.anim);
        let st = self.rq.prog.get_or_insert_with(|| ProgState { accum: Accum::new(w, h), total });
        if st.accum.width != w || st.accum.height != h {
            *st = ProgState { accum: Accum::new(w, h), total };
        }
        st.accum.add(&px);
        let done = st.accum.count >= st.total || std::mem::take(&mut self.rq.stop_passes);
        let avg = st.accum.average();
        if done {
            self.rq.prog = None;
            return Some(avg);
        }
        if !anim {
            let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &avg);
            self.render_tex = Some(ctx.load_texture("render", img, egui::TextureOptions::LINEAR));
            self.render_image = Some((w, h, avg));
            self.ui_state.render_view = true;
        }
        if let Some(job) = self.render_job.as_mut() {
            job.waiting = false;
        }
        ctx.request_repaint();
        None
    }

    /// "Stop": keep what is ready of a progressive still, or cancel the render.
    pub fn stop_render(&mut self) {
        let still_progress = self.rq.prog.as_ref().is_some_and(|p| p.accum.count > 0) && self.render_job.as_ref().is_some_and(|j| !j.anim);
        if still_progress {
            self.rq.stop_passes = true;
            self.rq.paused = false;
        } else {
            self.cancel_render();
        }
    }

    /// Abort the running render (nothing is saved) and put the frame back.
    pub fn cancel_render(&mut self) {
        let Some(mut job) = self.render_job.take() else { return };
        self.rq.prog = None;
        self.rq.stop_passes = false;
        if job.encoding.is_none() {
            if let Some(g) = job.gif.take() {
                drop(g);
                if let Some(p) = &job.out {
                    let _ = std::fs::remove_file(p);
                }
            }
            if job.kind == crate::app::RenderKind::Mp4 {
                if let Some(d) = &job.dir {
                    let _ = std::fs::remove_dir_all(d);
                }
            }
        }
        self.set_frame(job.restore_frame);
        self.toast(tr("Render stopped"));
    }

    // ------------------------------------------------------------ queue

    fn output_dir(&self) -> PathBuf {
        let q = &self.scene.render_queue.folder;
        if !q.is_empty() {
            return PathBuf::from(q);
        }
        if let Some(dir) = self.file.as_ref().and_then(|f| f.parent()) {
            return dir.join("renders");
        }
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Atlas3D renders")).unwrap_or_else(|| std::env::temp_dir().join("Atlas3D renders"))
    }

    /// A job for the current render settings.
    pub fn queue_add_current(&mut self, format: JobFormat) {
        let name = if self.rq.new_name.trim().is_empty() {
            self.file.as_ref().and_then(|f| f.file_stem()).and_then(|s| s.to_str()).unwrap_or("Render").to_string()
        } else {
            self.rq.new_name.trim().to_string()
        };
        let r = &self.scene.render;
        let (width, height) = self.scene.render_size();
        let job = QueueJob {
            name,
            width,
            height,
            samples: r.samples,
            passes: self.scene.progressive.passes(),
            frame_start: self.scene.frame_start,
            frame_end: self.scene.frame_end,
            format,
            status: JobStatus::Waiting,
            transparent: r.transparent,
            note: String::new(),
        };
        self.scene.render_queue.add(job);
        self.rq.new_name.clear();
        self.label("Render Queue");
    }

    pub fn queue_start(&mut self) {
        if self.scene.render_queue.waiting() == 0 {
            self.toast(tr("The queue has nothing waiting"));
            return;
        }
        self.rq.running = true;
        self.rq.paused = false;
        self.rq.open = true;
    }

    pub fn queue_pause(&mut self, pause: bool) {
        self.rq.paused = pause;
    }

    /// Stop the queue and cancel the job in progress.
    pub fn queue_stop(&mut self) {
        self.rq.running = false;
        self.rq.paused = false;
        if let Some(i) = self.rq.active.take() {
            self.cancel_render();
            self.restore_after_job();
            if let Some(j) = self.scene.render_queue.jobs.get_mut(i) {
                j.status = JobStatus::Cancelled;
            }
            self.accept_scene_state();
        }
    }

    fn restore_after_job(&mut self) {
        if let Some(s) = self.rq.saved.take() {
            self.scene.render = s.render;
            if let Some((id, f)) = s.cam {
                if let Some(ObjKind::Camera(c)) = self.scene.get_mut(id).map(|o| &mut o.kind) {
                    c.format = f;
                }
            }
            self.scene.frame_start = s.frame_start;
            self.scene.frame_end = s.frame_end;
            self.scene.progressive.passes = s.passes;
            self.accept_scene_state();
            self.set_frame(s.frame);
        }
    }

    fn start_job(&mut self, i: usize) {
        let Some(job) = self.scene.render_queue.jobs.get(i).cloned() else { return };
        let dir = self.output_dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.finish_job(i, JobStatus::Failed, format!("{}: {e}", tr("Could not save")));
            return;
        }
        self.commit();
        self.rq.saved = Some(Saved { render: self.scene.render.clone(), frame_start: self.scene.frame_start, frame_end: self.scene.frame_end, passes: self.scene.progressive.passes, frame: self.frame, cam: self.scene.active_camera.and_then(|id| match &self.scene.get(id)?.kind {
            ObjKind::Camera(c) => Some((id, c.format)),
            _ => None,
        }) });
        self.scene.render.width = job.width.max(16);
        self.scene.render.height = job.height.max(16);
        // The job size also goes to the camera that renders (its own format wins).
        if let Some(id) = self.scene.active_camera {
            let mut f = self.scene.camera_format(id);
            f.set_size(job.width, job.height);
            if let Some(ObjKind::Camera(c)) = self.scene.get_mut(id).map(|o| &mut o.kind) {
                c.format = Some(f);
            }
        }
        self.scene.render.samples = job.samples.clamp(1, 4);
        self.scene.render.transparent = job.transparent;
        self.scene.progressive.passes = job.passes.clamp(1, Progressive::MAX_PASSES);
        self.scene.frame_start = job.frame_start;
        self.scene.frame_end = job.frame_end.max(job.frame_start);
        self.accept_scene_state();
        self.rq.active = Some(i);
        self.rq.error = None;
        self.scene.render_queue.jobs[i].status = JobStatus::Running;
        let stem = job.stem();
        match job.format {
            JobFormat::Png => {
                self.set_frame(job.frame_start as f32);
                self.render_image = None;
                self.begin_render(false, None);
            }
            JobFormat::PngSequence => {
                let d = dir.join(&stem);
                if let Err(e) = std::fs::create_dir_all(&d) {
                    self.finish_job(i, JobStatus::Failed, format!("{}: {e}", tr("Could not save")));
                    return;
                }
                self.begin_render(true, Some(d));
            }
            JobFormat::Gif => self.render_gif_to(dir.join(format!("{stem}.gif"))),
            JobFormat::Mp4 => {
                if crate::media::find_ffmpeg().is_none() {
                    self.finish_job(i, JobStatus::Failed, tr("Install ffmpeg to export MP4 (ffmpeg.org)").to_string());
                    return;
                }
                self.render_mp4_to(dir.join(format!("{stem}.mp4")));
            }
            JobFormat::Webm => {
                if crate::media::find_ffmpeg().is_none() {
                    self.finish_job(i, JobStatus::Failed, tr("Install ffmpeg to export WebM (ffmpeg.org)").to_string());
                    return;
                }
                self.render_mp4_to(dir.join(format!("{stem}.webm")));
            }
        }
        if self.render_job.is_none() {
            self.finish_job(i, JobStatus::Failed, tr("Could not start the render").to_string());
        }
    }

    fn finish_job(&mut self, i: usize, status: JobStatus, note: String) {
        self.rq.active = None;
        self.restore_after_job();
        if let Some(j) = self.scene.render_queue.jobs.get_mut(i) {
            j.status = status;
            j.note = note;
        }
        self.accept_scene_state();
    }

    /// Called every frame: starts jobs and notices when one is done.
    pub fn poll_queue(&mut self) {
        if !self.rq.running {
            return;
        }
        if let Some(i) = self.rq.active {
            if self.render_job.is_some() {
                return;
            }
            // The render ended: saved, or failed.
            let job = self.scene.render_queue.jobs.get(i).cloned();
            let dir = self.output_dir();
            let (status, note) = match (job, self.rq.error.take()) {
                (_, Some(e)) => (JobStatus::Failed, e),
                (Some(j), None) if j.format == JobFormat::Png => {
                    let path = dir.join(format!("{}.png", j.stem()));
                    match &self.render_image {
                        Some((w, h, px)) => match image::save_buffer(&path, px, *w, *h, image::ExtendedColorType::Rgba8) {
                            Ok(()) => (JobStatus::Done, path.display().to_string()),
                            Err(e) => (JobStatus::Failed, e.to_string()),
                        },
                        None => (JobStatus::Failed, tr("Render failed").to_string()),
                    }
                }
                (Some(j), None) => {
                    (JobStatus::Done, dir.join(format!("{}{}", j.stem(), j.format.extension())).display().to_string())
                }
                (None, None) => (JobStatus::Failed, String::new()),
            };
            self.finish_job(i, status, note);
            return;
        }
        if self.rq.paused || self.render_job.is_some() {
            return;
        }
        match self.scene.render_queue.next_waiting() {
            Some(i) => self.start_job(i),
            None => {
                self.rq.running = false;
                self.toast(tr("Render queue finished"));
            }
        }
    }
}

// ------------------------------------------------------------------ window

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.rq.open {
        return;
    }
    let mut open = true;
    let win = egui::Window::new(tr("Render Queue").to_string()).open(&mut open).default_size([460.0, 420.0]);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
        ui.label(RichText::new(tr("Line up several renders and let them run one after another. The list is saved with the project.")).weak());
        ui.add_space(4.0);

        // Controls.
        ui.horizontal_wrapped(|ui| {
            let busy = app.rq.running;
            if !busy {
                let waiting = app.scene.render_queue.waiting();
                if ui.add_enabled(waiting > 0 && app.render_job.is_none(), egui::Button::new(RichText::new(format!("▶ {} ({waiting})", tr("Start queue"))).strong())).clicked() {
                    app.queue_start();
                }
            } else {
                let paused = app.rq.paused;
                if ui.button(if paused { format!("▶ {}", tr("Resume")) } else { tr("Pause").to_string() }).clicked() {
                    app.queue_pause(!paused);
                }
                if ui.button(format!("■ {}", tr("Stop and cancel"))).clicked() {
                    app.queue_stop();
                }
            }
            if ui.add_enabled(!app.scene.render_queue.jobs.iter().all(|j| matches!(j.status, JobStatus::Waiting | JobStatus::Running)), egui::Button::new(tr("Clear finished"))).clicked() {
                app.scene.render_queue.clear_finished();
                app.rq.edit = None;
                app.label("Render Queue");
            }
        });
        if app.rq.running {
            let txt = match (app.rq.paused, app.rq.pass_text(), app.render_job.as_ref().filter(|j| j.anim)) {
                (true, _, _) => tr("Paused").to_string(),
                (_, _, Some(j)) => format!("{} {} / {}", tr("Rendering frame"), j.frame, app.scene.frame_end),
                (_, Some(p), _) => p,
                _ => tr("Rendering…").to_string(),
            };
            ui.horizontal(|ui| {
                if !app.rq.paused {
                    ui.spinner();
                }
                ui.label(txt);
            });
        }
        ui.separator();

        // Jobs.
        let mut remove = None;
        let mut edit = app.rq.edit;
        let mut changed = false;
        egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
            if app.scene.render_queue.jobs.is_empty() {
                ui.label(RichText::new(tr("No jobs yet. Set up a render and press “Add to queue”.")).weak());
            }
            for (i, job) in app.scene.render_queue.jobs.iter_mut().enumerate() {
                let (icon, color) = match job.status {
                    JobStatus::Waiting => ("⏳", None),
                    JobStatus::Running => ("🎬", Some(egui::Color32::from_rgb(230, 170, 60))),
                    JobStatus::Done => ("✔", Some(egui::Color32::from_rgb(90, 190, 110))),
                    JobStatus::Cancelled => ("⊘", None),
                    JobStatus::Failed => ("⚠", Some(egui::Color32::from_rgb(230, 90, 80))),
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon).color(color.unwrap_or(ui.visuals().text_color())));
                    ui.label(RichText::new(&job.name).strong());
                    ui.label(RichText::new(tr(job.status.name())).weak());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let waiting = job.status == JobStatus::Waiting;
                        if ui.add_enabled(job.status != JobStatus::Running, egui::Button::new("🗑")).on_hover_text(tr("Remove from the queue")).clicked() {
                            remove = Some(i);
                        }
                        if ui.add_enabled(waiting, egui::Button::new("✎")).on_hover_text(tr("Edit this job")).clicked() {
                            edit = if edit == Some(i) { None } else { Some(i) };
                        }
                    });
                });
                let mut summary = format!("{}×{} · {} · {}", job.width, job.height, tr(job.format.name()), if job.passes > 1 { format!("{} {}", job.passes, tr("passes")) } else { tr("1 pass").to_string() });
                if job.transparent {
                    summary += &format!(" · {}", tr("transparent"));
                }
                if job.format.is_animation() {
                    summary += &format!(" · {} {}–{}", tr("frames"), job.frame_start, job.frame_end);
                }
                ui.label(RichText::new(summary).weak().size(12.0));
                if !job.note.is_empty() {
                    ui.label(RichText::new(&job.note).weak().size(11.0));
                }
                if edit == Some(i) && job.status == JobStatus::Waiting {
                    egui::Grid::new(("qjob", i)).num_columns(2).spacing([6.0, 6.0]).show(ui, |ui| {
                        ui.label(tr("Name"));
                        changed |= ui.text_edit_singleline(&mut job.name).changed();
                        ui.end_row();
                        ui.label(tr("Size"));
                        ui.horizontal(|ui| {
                            changed |= ui.add(egui::DragValue::new(&mut job.width).update_while_editing(false).range(16..=8192).suffix(" px")).changed();
                            ui.label("×");
                            changed |= ui.add(egui::DragValue::new(&mut job.height).update_while_editing(false).range(16..=8192).suffix(" px")).changed();
                        });
                        ui.end_row();
                        ui.label(tr("Quality"));
                        ui.horizontal(|ui| {
                            changed |= ui.add(egui::DragValue::new(&mut job.samples).update_while_editing(false).range(1..=4).prefix(format!("{} ", tr("Smooth edges")))).changed();
                            changed |= ui.add(egui::DragValue::new(&mut job.passes).update_while_editing(false).range(1..=Progressive::MAX_PASSES).suffix(format!(" {}", tr("passes")))).changed();
                        });
                        ui.end_row();
                        ui.label(tr("Format"));
                        ui.horizontal_wrapped(|ui| {
                            for f in JobFormat::ALL {
                                if ui.selectable_label(job.format == f, tr(f.name())).clicked() {
                                    job.format = f;
                                    changed = true;
                                }
                            }
                        });
                        ui.end_row();
                        ui.label("");
                        changed |= ui.checkbox(&mut job.transparent, tr("Transparent background")).changed();
                        ui.end_row();
                        if job.transparent && !job.format.keeps_alpha() {
                            ui.label("");
                            ui.label(RichText::new(tr("MP4 cannot be transparent: the background becomes black. Use WebM or PNG images to keep it.")).weak().size(11.0));
                            ui.end_row();
                        }
                        if job.format.is_animation() {
                            ui.label(tr("Frames"));
                            ui.horizontal(|ui| {
                                changed |= ui.add(egui::DragValue::new(&mut job.frame_start).update_while_editing(false)).changed();
                                ui.label("–");
                                changed |= ui.add(egui::DragValue::new(&mut job.frame_end).update_while_editing(false)).changed();
                            });
                            ui.end_row();
                        } else {
                            ui.label(tr("Frame"));
                            changed |= ui.add(egui::DragValue::new(&mut job.frame_start).update_while_editing(false)).changed();
                            ui.end_row();
                        }
                    });
                }
                ui.separator();
            }
        });
        app.rq.edit = edit;
        if let Some(i) = remove {
            app.scene.render_queue.jobs.remove(i);
            app.rq.edit = None;
            changed = true;
        }
        if changed {
            app.label("Render Queue");
        }

        // Add row.
        ui.label(RichText::new(tr("Add the current render settings")).strong());
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut app.rq.new_name).hint_text(tr("Name")).desired_width(140.0));
        });
        ui.horizontal_wrapped(|ui| {
            for f in JobFormat::ALL {
                if ui.selectable_label(app.rq.new_format == f, tr(f.name())).clicked() {
                    app.rq.new_format = f;
                }
            }
        });
        if ui.button(RichText::new(format!("+ {}", tr("Add to queue")))).clicked() {
            let f = app.rq.new_format;
            app.queue_add_current(f);
        }
        ui.separator();
        let folder = app.output_dir();
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Save in"));
            ui.label(RichText::new(folder.display().to_string()).weak());
            #[cfg(not(target_os = "android"))]
            if ui.button(tr("Choose folder…")).clicked() {
                if let Some(d) = rfd::FileDialog::new().set_title(tr("Choose a folder for the results")).pick_folder() {
                    app.scene.render_queue.folder = d.display().to_string();
                    app.label("Render Queue");
                }
            }
        });
    });
    app.rq.open = open;
}
