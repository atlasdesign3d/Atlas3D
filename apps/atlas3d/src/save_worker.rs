//! Dedicated background SaveWorker thread owning `atlas_core::atlas_v2::SaveCache`.
//!
//! Uses a latest-wins slot for A/B recovery snapshots and a bounded per-scene
//! queue (`VecDeque`) for project saves so multi-scene bundle writes and named
//! milestones are never dropped, while rapid unlabeled saves to the same
//! `(project_dir, scene_file)` coalesce cleanly.

use atlas_core::atlas_v2::{encode_scene_v2_cached, SaveCache};
use atlas_core::projects::{self, RecoveryMeta};
use atlas_core::scene::Scene;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Work item accepted by [`SaveWorker::submit`].
pub enum SaveJob {
    /// Dual-slot atomic A/B recovery snapshot (skipped if `meta.edit_generation == 0`).
    Recovery {
        scene: Scene,
        root: PathBuf,
        meta: RecoveryMeta,
    },
    /// Project scene save in binary `.atlas` v2 format, optionally also writing
    /// a named milestone snapshot into `versiones/`.
    ProjectSave {
        scene: Scene,
        project_dir: PathBuf,
        scene_file: String,
        version_label: Option<String>,
        version_keep: usize,
    },
}

/// Snapshot of background worker status polled by the UI thread.
#[derive(Clone, Debug, Default)]
pub struct SaveWorkerStatus {
    pub last_error: Option<String>,
    pub last_project_error: Option<String>,
}

struct RecoveryPayload {
    scene: Scene,
    root: PathBuf,
    meta: RecoveryMeta,
}

struct ProjectPayload {
    scene: Scene,
    project_dir: PathBuf,
    scene_file: String,
    version_label: Option<String>,
    version_keep: usize,
}

#[derive(Default)]
struct SharedState {
    pending_recovery: Option<RecoveryPayload>,
    pending_projects: VecDeque<ProjectPayload>,
    clear_cache: bool,
    in_flight: bool,
    shutdown: bool,
    last_error: Option<String>,
    last_project_error: Option<String>,
}

impl SharedState {
    fn is_idle(&self) -> bool {
        !self.in_flight
            && !self.clear_cache
            && self.pending_recovery.is_none()
            && self.pending_projects.is_empty()
    }
}

/// Background persistence worker owning `atlas_v2::SaveCache`.
pub struct SaveWorker {
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    handle: Option<JoinHandle<()>>,
}

impl SaveWorker {
    /// Spawns the dedicated background save thread.
    pub fn spawn() -> Self {
        let shared = Arc::new((Mutex::new(SharedState::default()), Condvar::new()));
        let bg = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("atlas-save-worker".to_string())
            .spawn(move || worker_loop(bg))
            .ok();
        Self { shared, handle }
    }

    /// Submits a job without blocking the UI thread.
    ///
    /// Recovery snapshots use a latest-wins slot; project saves use a FIFO queue
    /// that coalesces only unlabeled jobs targeting the exact same
    /// `(project_dir, scene_file)` so different bundle scenes and named
    /// milestones are never overwritten.
    pub fn submit(&self, job: SaveJob) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut st) = lock.lock() {
            match job {
                SaveJob::Recovery { scene, root, meta } => {
                    if meta.edit_generation == 0 {
                        return;
                    }
                    st.pending_recovery = Some(RecoveryPayload { scene, root, meta });
                }
                SaveJob::ProjectSave {
                    scene,
                    project_dir,
                    scene_file,
                    version_label,
                    version_keep,
                } => {
                    if version_label.is_none() {
                        if let Some(existing) = st.pending_projects.iter_mut().rev().find(|p| {
                            p.version_label.is_none()
                                && p.project_dir == project_dir
                                && p.scene_file == scene_file
                        }) {
                            existing.scene = scene;
                            existing.version_keep = version_keep;
                            cvar.notify_all();
                            return;
                        }
                    }
                    st.pending_projects.push_back(ProjectPayload {
                        scene,
                        project_dir,
                        scene_file,
                        version_label,
                        version_keep,
                    });
                }
            }
            cvar.notify_all();
        }
    }

    /// Requests the worker thread to drop cached blobs/textures from its
    /// `SaveCache` (e.g. when switching projects or resetting the scene).
    pub fn clear_cache(&self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut st) = lock.lock() {
            st.clear_cache = true;
            cvar.notify_all();
        }
    }

    /// Clears any stale project save error before starting a synchronous
    /// `submit` + `flush_blocking` sequence.
    pub fn clear_project_error(&self) {
        let (lock, _) = &*self.shared;
        if let Ok(mut st) = lock.lock() {
            st.last_project_error = None;
        }
    }

    /// Returns `true` if any save or recovery job is queued or currently running.
    pub fn has_pending_work(&self) -> bool {
        let (lock, _) = &*self.shared;
        lock.lock().map(|st| !st.is_idle()).unwrap_or(false)
    }

    /// Blocks until all queued and in-flight jobs finish, or until `timeout` elapses.
    /// Returns `true` if the worker became completely idle before timing out.
    pub fn flush_blocking(&self, timeout: Duration) -> bool {
        let (lock, cvar) = &*self.shared;
        let Ok(mut st) = lock.lock() else {
            return false;
        };
        let deadline = Instant::now() + timeout;
        while !st.is_idle() {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let wait = deadline - now;
            let Ok((guard, res)) = cvar.wait_timeout(st, wait) else {
                return false;
            };
            st = guard;
            if res.timed_out() && !st.is_idle() {
                return false;
            }
        }
        true
    }

    /// Polls worker status and consumes any one-shot error notification.
    pub fn poll_status(&self) -> SaveWorkerStatus {
        let (lock, _) = &*self.shared;
        let Ok(mut st) = lock.lock() else {
            return SaveWorkerStatus::default();
        };
        SaveWorkerStatus {
            last_error: st.last_error.take(),
            last_project_error: st.last_project_error.take(),
        }
    }
}

impl Drop for SaveWorker {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut st) = lock.lock() {
            st.shutdown = true;
            cvar.notify_all();
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn worker_loop(shared: Arc<(Mutex<SharedState>, Condvar)>) {
    let mut cache = SaveCache::new();
    let (lock, cvar) = &*shared;

    loop {
        let next_job = {
            let Ok(mut st) = lock.lock() else {
                return;
            };
            while st.pending_projects.is_empty()
                && st.pending_recovery.is_none()
                && !st.clear_cache
                && !st.shutdown
            {
                let Ok(guard) = cvar.wait(st) else {
                    return;
                };
                st = guard;
            }
            if st.clear_cache {
                st.clear_cache = false;
                cache = SaveCache::new();
                if st.pending_projects.is_empty() && st.pending_recovery.is_none() {
                    cvar.notify_all();
                    if st.shutdown {
                        return;
                    }
                    continue;
                }
            }
            if st.pending_projects.is_empty() && st.pending_recovery.is_none() && st.shutdown {
                return;
            }
            st.in_flight = true;
            if let Some(proj) = st.pending_projects.pop_front() {
                EitherJob::Project(proj)
            } else {
                EitherJob::Recovery(st.pending_recovery.take().expect("checked above"))
            }
        };

        let mut recovery_err: Option<String> = None;
        let mut project_err: Option<String> = None;

        match next_job {
            EitherJob::Recovery(mut job) => {
                job.scene.saved_by_version = crate::app::VERSION.to_string();
                if let Err(e) = encode_scene_v2_cached(&job.scene, &mut cache)
                    .and_then(|bytes| projects::write_recovery_slot(&job.root, &mut job.meta, &bytes))
                {
                    recovery_err = Some(e);
                }
            }
            EitherJob::Project(mut job) => {
                job.scene.saved_by_version = crate::app::VERSION.to_string();
                match encode_scene_v2_cached(&job.scene, &mut cache) {
                    Ok(bytes) => {
                        match projects::save_bundle_scene_bytes(
                            &job.project_dir,
                            &job.scene_file,
                            &bytes,
                        ) {
                            Ok(_) => {
                                if let Some(lbl) = job.version_label {
                                    let opt_lbl = (!lbl.is_empty()).then_some(lbl.as_str());
                                    if let Err(e) = projects::save_named_version_bytes(
                                        &job.project_dir,
                                        &bytes,
                                        opt_lbl,
                                        job.version_keep,
                                    ) {
                                        project_err = Some(e);
                                    }
                                }
                            }
                            Err(e) => {
                                project_err = Some(e);
                            }
                        }
                    }
                    Err(e) => {
                        project_err = Some(e);
                    }
                }
            }
        }

        if let Ok(mut st) = lock.lock() {
            st.in_flight = false;
            if let Some(err) = recovery_err {
                st.last_error = Some(err);
            }
            if let Some(err) = project_err {
                st.last_project_error = Some(err.clone());
                st.last_error = Some(err);
            }
            cvar.notify_all();
        }
    }
}

enum EitherJob {
    Recovery(RecoveryPayload),
    Project(ProjectPayload),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_writes_recovery_and_project_v2_and_flushes() {
        let root = std::env::temp_dir().join(format!("atlas_save_worker_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let rec_dir = root.join("recovery");
        let proj_dir = projects::create_project(&root, "WorkerProj").unwrap();

        let worker = SaveWorker::spawn();

        // Submit 5 rapid recovery edits (latest-wins coalescing).
        let mut last_scene = Scene::startup();
        for i in 1..=5u64 {
            last_scene.objects[0].location.x = i as f32;
            worker.submit(SaveJob::Recovery {
                scene: last_scene.clone(),
                root: rec_dir.clone(),
                meta: RecoveryMeta {
                    edit_generation: i,
                    project_dir: Some(proj_dir.clone()),
                    project_name: "WorkerProj".into(),
                    saved_unix: 1000 + i,
                    app_version: crate::app::VERSION.to_string(),
                    ..Default::default()
                },
            });
        }

        // Submit binary v2 project save + milestone version.
        worker.submit(SaveJob::ProjectSave {
            scene: last_scene.clone(),
            project_dir: proj_dir.clone(),
            scene_file: "scene.atlas".into(),
            version_label: Some("milestone".into()),
            version_keep: 10,
        });

        assert!(worker.flush_blocking(Duration::from_secs(5)));
        assert!(!worker.has_pending_work());
        let st = worker.poll_status();
        assert!(st.last_error.is_none(), "unexpected error: {:?}", st.last_error);
        assert!(st.last_project_error.is_none());

        // Verify recovery slot matches latest edit generation (5).
        let (meta, slot_path) = projects::check_pending_recovery(&rec_dir).unwrap();
        assert_eq!(meta.edit_generation, 5);
        let rec_bytes = std::fs::read(&slot_path).unwrap();
        assert!(atlas_core::atlas_v2::is_v2_bytes(&rec_bytes));
        let rec_scene = Scene::from_bytes(&rec_bytes).unwrap();
        assert_eq!(rec_scene.objects[0].location.x, 5.0);

        // Verify project save is binary v2 and milestone exists in versiones/.
        let proj_bytes = std::fs::read(proj_dir.join("scene.atlas")).unwrap();
        assert!(atlas_core::atlas_v2::is_v2_bytes(&proj_bytes));
        let versions = projects::list_versions(&proj_dir);
        assert_eq!(versions.len(), 1);
        assert!(versions[0].filename.contains("milestone"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn worker_preserves_multi_scene_queue_and_milestones() {
        let root = std::env::temp_dir().join(format!(
            "atlas_save_worker_multi_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let proj_dir = projects::create_project(&root, "MultiQueue").unwrap();

        let worker = SaveWorker::spawn();

        let mut s1 = Scene::startup();
        s1.frame_end = 111;
        let mut s2 = Scene::startup();
        s2.frame_end = 222;
        let mut s1_latest = Scene::startup();
        s1_latest.frame_end = 333;

        // Enqueue a milestone on scene.atlas, a save on scene_2.atlas, and an
        // unlabeled update on scene.atlas: NONE of these may overwrite scene_2
        // or drop the named milestone!
        worker.submit(SaveJob::ProjectSave {
            scene: s1,
            project_dir: proj_dir.clone(),
            scene_file: "scene.atlas".into(),
            version_label: Some("alpha".into()),
            version_keep: 10,
        });
        worker.submit(SaveJob::ProjectSave {
            scene: s2,
            project_dir: proj_dir.clone(),
            scene_file: "scene_2.atlas".into(),
            version_label: None,
            version_keep: 10,
        });
        worker.submit(SaveJob::ProjectSave {
            scene: s1_latest,
            project_dir: proj_dir.clone(),
            scene_file: "scene.atlas".into(),
            version_label: None,
            version_keep: 10,
        });

        assert!(worker.flush_blocking(Duration::from_secs(5)));
        let st = worker.poll_status();
        assert!(st.last_project_error.is_none());

        let (loaded1, _) = projects::load_bundle_scene_bytes(&proj_dir, "scene.atlas").unwrap();
        let (loaded2, _) = projects::load_bundle_scene_bytes(&proj_dir, "scene_2.atlas").unwrap();
        assert_eq!(loaded1.frame_end, 333);
        assert_eq!(loaded2.frame_end, 222);

        let versions = projects::list_versions(&proj_dir);
        assert_eq!(versions.len(), 1);
        assert!(versions[0].filename.contains("alpha"));

        worker.clear_cache();
        assert!(worker.flush_blocking(Duration::from_secs(2)));
        assert!(!worker.has_pending_work());

        let _ = std::fs::remove_dir_all(&root);
    }
}
