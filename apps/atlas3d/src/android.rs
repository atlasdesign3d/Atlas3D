//! Android entry point (`android_main`) and app-storage paths.
//!
//! The app runs as a `NativeActivity` (see `[package.metadata.android]` in
//! Cargo.toml); eframe receives the `AndroidApp` through
//! `NativeOptions::android_app`. Files live in app-specific directories, so
//! no storage permission is needed.

use std::path::PathBuf;
use std::sync::OnceLock;

static INTERNAL_DIR: OnceLock<PathBuf> = OnceLock::new();
static EXTERNAL_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();

// ndk-context exposes Application, not Activity, in android-activity 0.6.1.
// Keep the runtime handle instead of passing that Context to Activity-only JNI.
static ACTIVE_APP: std::sync::Mutex<Option<android_activity::AndroidApp>> = std::sync::Mutex::new(None);
static INSETS_CACHE: std::sync::Mutex<Option<(std::time::Instant, [f32; 4])>> = std::sync::Mutex::new(None);

/// Safe-area insets `[top, bottom, left, right]` in physical pixels (status bar,
/// navigation/gesture bar, and display cutout). Cached briefly so frame rendering
/// never stalls on JNI while still tracking rotations and system bar changes.
pub fn safe_insets_px() -> [f32; 4] {
    if let Ok(guard) = INSETS_CACHE.lock() {
        if let Some((at, cached)) = *guard {
            if at.elapsed() < std::time::Duration::from_millis(250) {
                return cached;
            }
        }
    }

    let mut out = [0.0_f32; 4];
    if let Some(app) = ACTIVE_APP.lock().ok().and_then(|g| g.clone()) {
        if let Some(win) = app.native_window() {
            let cr = app.content_rect();
            let ww = win.width();
            let wh = win.height();
            if ww > 0 && wh > 0 && cr.right > cr.left && cr.bottom > cr.top {
                out[0] = out[0].max(cr.top.max(0) as f32);
                out[1] = out[1].max((wh - cr.bottom).max(0) as f32);
                out[2] = out[2].max(cr.left.max(0) as f32);
                out[3] = out[3].max((ww - cr.right).max(0) as f32);
            }
        }
    }

    if let Ok(jni_insets) = with_activity(|env, activity| {
        let res = query_window_insets_jni(env, activity);
        if res.is_err() {
            env.exception_clear();
        }
        res
    }) {
        for (dst, src) in out.iter_mut().zip(jni_insets) {
            *dst = dst.max(src);
        }
    }

    if let Ok(mut guard) = INSETS_CACHE.lock() {
        *guard = Some((std::time::Instant::now(), out));
    }
    out
}

fn query_window_insets_jni(
    env: &mut jni::Env<'_>,
    activity: &jni::objects::JObject<'_>,
) -> jni::errors::Result<[f32; 4]> {
    use jni::objects::JValue;
    use jni::{jni_sig, jni_str};

    let window = env
        .call_method(activity, jni_str!("getWindow"), jni_sig!("()Landroid/view/Window;"), &[])?
        .l()?;
    if window.is_null() {
        return Ok([0.0; 4]);
    }
    let decor = env
        .call_method(&window, jni_str!("getDecorView"), jni_sig!("()Landroid/view/View;"), &[])?
        .l()?;
    if decor.is_null() {
        return Ok([0.0; 4]);
    }
    let insets = env
        .call_method(
            &decor,
            jni_str!("getRootWindowInsets"),
            jni_sig!("()Landroid/view/WindowInsets;"),
            &[],
        )?
        .l()?;
    if insets.is_null() {
        return Ok([0.0; 4]);
    }

    let sdk = env
        .get_static_field(
            jni_str!("android/os/Build$VERSION"),
            jni_str!("SDK_INT"),
            jni_sig!("I"),
        )?
        .i()?;

    if sdk >= 30 {
        let sys_bars = env
            .call_static_method(
                jni_str!("android/view/WindowInsets$Type"),
                jni_str!("systemBars"),
                jni_sig!("()I"),
                &[],
            )?
            .i()?;
        let cutout = env
            .call_static_method(
                jni_str!("android/view/WindowInsets$Type"),
                jni_str!("displayCutout"),
                jni_sig!("()I"),
                &[],
            )?
            .i()?;
        let mask = sys_bars | cutout;
        let gi = env
            .call_method(
                &insets,
                jni_str!("getInsets"),
                jni_sig!("(I)Landroid/graphics/Insets;"),
                &[JValue::Int(mask)],
            )?
            .l()?;
        if !gi.is_null() {
            let top = env.get_field(&gi, jni_str!("top"), jni_sig!("I"))?.i()?.max(0) as f32;
            let bottom = env.get_field(&gi, jni_str!("bottom"), jni_sig!("I"))?.i()?.max(0) as f32;
            let left = env.get_field(&gi, jni_str!("left"), jni_sig!("I"))?.i()?.max(0) as f32;
            let right = env.get_field(&gi, jni_str!("right"), jni_sig!("I"))?.i()?.max(0) as f32;
            return Ok([top, bottom, left, right]);
        }
        return Ok([0.0; 4]);
    }

    let mut top = env
        .call_method(&insets, jni_str!("getSystemWindowInsetTop"), jni_sig!("()I"), &[])?
        .i()?
        .max(0) as f32;
    let mut bottom = env
        .call_method(&insets, jni_str!("getSystemWindowInsetBottom"), jni_sig!("()I"), &[])?
        .i()?
        .max(0) as f32;
    let mut left = env
        .call_method(&insets, jni_str!("getSystemWindowInsetLeft"), jni_sig!("()I"), &[])?
        .i()?
        .max(0) as f32;
    let mut right = env
        .call_method(&insets, jni_str!("getSystemWindowInsetRight"), jni_sig!("()I"), &[])?
        .i()?
        .max(0) as f32;

    if sdk >= 28 {
        if let Ok(cutout_val) = env.call_method(
            &insets,
            jni_str!("getDisplayCutout"),
            jni_sig!("()Landroid/view/DisplayCutout;"),
            &[],
        ) {
            if let Ok(cutout) = cutout_val.l() {
                if !cutout.is_null() {
                    for (slot, method) in [
                        (&mut top, jni_str!("getSafeInsetTop")),
                        (&mut bottom, jni_str!("getSafeInsetBottom")),
                        (&mut left, jni_str!("getSafeInsetLeft")),
                        (&mut right, jni_str!("getSafeInsetRight")),
                    ] {
                        match env.call_method(&cutout, method, jni_sig!("()I"), &[]).and_then(|v| v.i()) {
                            Ok(v) => *slot = slot.max(v.max(0) as f32),
                            Err(_) => env.exception_clear(),
                        }
                    }
                }
            }
        } else {
            env.exception_clear();
        }
    }

    Ok([top, bottom, left, right])
}

pub(crate) fn with_activity<R>(
    f: impl for<'j> FnOnce(&mut jni::Env<'j>, &jni::objects::JObject<'j>) -> jni::errors::Result<R>,
) -> Result<R, String> {
    let app = ACTIVE_APP.lock().map_err(|_| "Android activity state unavailable")?
        .clone().ok_or("Android activity is not running")?;
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
    vm.attach_current_thread(|env| -> jni::errors::Result<R> {
        // The cloned AndroidApp owns the activity reference throughout this call.
        let activity = unsafe { jni::objects::JObject::from_raw(env, app.activity_as_ptr().cast()) };
        if !env.is_instance_of(&activity, jni::jni_str!("android/app/Activity"))? {
            return Err(jni::errors::Error::WrongObjectType);
        }
        f(env, &activity)
    }).map_err(|error| error.to_string())
}

/// Opens `url` in the browser (`Intent.ACTION_VIEW`).
pub fn open_url(url: &str) -> Result<(), String> {
    use jni::objects::{JObject, JValue};
    use jni::{jni_sig, jni_str, Env};
    let url = url.to_owned();
    with_activity(move |env: &mut Env<'_>, activity| -> jni::errors::Result<()> {
        let text = JObject::from(env.new_string(&url)?);
        let uri = env
            .call_static_method(jni_str!("android/net/Uri"), jni_str!("parse"), jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"), &[JValue::Object(&text)])?
            .l()?;
        let action = JObject::from(env.new_string("android.intent.action.VIEW")?);
        let intent = env.new_object(
            jni_str!("android/content/Intent"),
            jni_sig!("(Ljava/lang/String;Landroid/net/Uri;)V"),
            &[JValue::Object(&action), JValue::Object(&uri)],
        )?;
        env.call_method(activity, jni_str!("startActivity"), jni_sig!("(Landroid/content/Intent;)V"), &[JValue::Object(&intent)])?;
        Ok(())
    })
}

/// Copies a finished render into the phone's Gallery (MediaStore), in
/// `folder` («Movies/ATLAS 3D», «Pictures/ATLAS 3D»), like the earlier
/// ATLAS did. Android 10+ needs no permission for this; on older phones
/// it returns `Ok(false)` and the file stays where it was written.
pub fn add_to_gallery(src: &std::path::Path, mime: &str, folder: &str) -> Result<bool, String> {
    use jni::objects::{JObject, JValue};
    use jni::{jni_sig, jni_str, Env};
    let bytes = std::fs::read(src).map_err(|e| e.to_string())?;
    let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "ATLAS3D".into());
    let (mime, folder) = (mime.to_owned(), folder.to_owned());
    with_activity(move |env: &mut Env<'_>, activity| -> jni::errors::Result<bool> {
        let sdk = env.get_static_field(jni_str!("android/os/Build$VERSION"), jni_str!("SDK_INT"), jni_sig!("I"))?.i()?;
        if sdk < 29 {
            return Ok(false);
        }
        let collection = if mime.starts_with("video/") {
            env.get_static_field(jni_str!("android/provider/MediaStore$Video$Media"), jni_str!("EXTERNAL_CONTENT_URI"), jni_sig!("Landroid/net/Uri;"))?
        } else {
            env.get_static_field(jni_str!("android/provider/MediaStore$Images$Media"), jni_str!("EXTERNAL_CONTENT_URI"), jni_sig!("Landroid/net/Uri;"))?
        }
        .l()?;
        let values = env.new_object(jni_str!("android/content/ContentValues"), jni_sig!("()V"), &[])?;
        for (key, value) in [("_display_name", name.as_str()), ("mime_type", mime.as_str()), ("relative_path", folder.as_str())] {
            let k = JObject::from(env.new_string(key)?);
            let v = JObject::from(env.new_string(value)?);
            env.call_method(&values, jni_str!("put"), jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"), &[JValue::Object(&k), JValue::Object(&v)])?;
        }
        let resolver = env.call_method(activity, jni_str!("getContentResolver"), jni_sig!("()Landroid/content/ContentResolver;"), &[])?.l()?;
        let uri = env
            .call_method(&resolver, jni_str!("insert"), jni_sig!("(Landroid/net/Uri;Landroid/content/ContentValues;)Landroid/net/Uri;"), &[JValue::Object(&collection), JValue::Object(&values)])?
            .l()?;
        if uri.is_null() {
            return Ok(false);
        }
        let stream = env.call_method(&resolver, jni_str!("openOutputStream"), jni_sig!("(Landroid/net/Uri;)Ljava/io/OutputStream;"), &[JValue::Object(&uri)])?.l()?;
        if stream.is_null() {
            return Ok(false);
        }
        let data = env.byte_array_from_slice(&bytes)?;
        env.call_method(&stream, jni_str!("write"), jni_sig!("([B)V"), &[JValue::Object(&data)])?;
        env.call_method(&stream, jni_str!("close"), jni_sig!("()V"), &[])?;
        Ok(true)
    })
}

/// App-private files directory. Set during startup, before the UI runs.
pub fn internal_data_dir() -> Option<PathBuf> {
    INTERNAL_DIR.get().cloned()
}

/// App-specific directory on shared storage, if the device has one mounted.
pub fn external_data_dir() -> Option<PathBuf> {
    EXTERNAL_DIR.get().cloned().flatten()
}

/// Called by `NativeActivity` on startup (`android-activity` wires the
/// `ANativeActivity_onCreate` glue for us).
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    *ACTIVE_APP.lock().unwrap() = Some(app.clone());
    android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info));
    std::panic::set_hook(Box::new(|info| {
        log::error!("panic: {info}");
    }));

    // Practically infallible on a real device; if it ever fails, say so
    // loudly instead of silently writing into a read-only directory.
    let internal = app.internal_data_path().unwrap_or_else(|| {
        log::error!("internal_data_path() is missing; falling back to the current directory");
        PathBuf::from(".")
    });
    let _ = std::fs::create_dir_all(&internal);
    let _ = INTERNAL_DIR.set(internal.clone());
    let external = app.external_data_path();
    if let Some(dir) = &external {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = EXTERNAL_DIR.set(external);
    // Android has no LANG / LC_* variables: without this the first start (and
    // any start without saved preferences) was always in English. The phone's
    // own language becomes the «system» language.
    if std::env::var_os("LANG").is_none() {
        if let Some(code) = app.config().language() {
            std::env::set_var("LANG", code);
        }
    }
    // Error log file + panic capture (chains to the hook above).
    crate::stability::install();
    log::info!("ATLAS 3D starting, files at {}", internal.display());

    if let Err(e) = receive_intent(&app, &internal.join("incoming")) {
        log::error!("Cannot receive shared files: {e}");
        // A revoked URI grant must not leave a Java exception pending when
        // eframe starts using the same native thread.
        let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
        let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
            env.exception_clear();
            Ok(())
        });
    }
    let mut options = crate::native_options();
    // eframe has no default storage dir on Android, so point its file
    // storage (used for preferences) at the app-private directory.
    options.persistence_path = Some(internal.join("prefs.ron"));
    options.android_app = Some(app);
    let run = || eframe::run_native(crate::app::APP_NAME, options, Box::new(|cc| Ok(Box::new(crate::app::App::new(cc)))));
    if let Err(e) = run() {
        log::error!("eframe exited with an error: {e:?}");
    }
    ACTIVE_APP.lock().unwrap().take();
}

/// Copy URI grants into app storage before the sender can revoke them.
fn receive_intent(app: &android_activity::AndroidApp, root: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    use jni::objects::{JObject, JString, JValue};
    use jni::{jni_sig, jni_str, Env};
    use std::io::Write;
    // The VM and Activity are owned by android-activity for the whole run.
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let activity_ptr = app.activity_as_ptr() as jni::sys::jobject;
    vm.attach_current_thread(|env: &mut Env<'_>| -> Result<(), Box<dyn std::error::Error>> {
    let activity = unsafe { JObject::from_raw(env, activity_ptr) };
    let intent = env.call_method(&activity, jni_str!("getIntent"), jni_sig!("()Landroid/content/Intent;"), &[])?.l()?;
    if intent.is_null() { return Ok(()); }
    let action = env.call_method(&intent, jni_str!("getAction"), jni_sig!("()Ljava/lang/String;"), &[])?.l()?;
    if action.is_null() { return Ok(()); }
    let action: String = env.cast_local::<JString>(action)?.try_to_string(env)?;
    let mut uris = Vec::new();
    if action == "android.intent.action.VIEW" {
        uris.push(env.call_method(&intent, jni_str!("getData"), jni_sig!("()Landroid/net/Uri;"), &[])?.l()?);
    } else if action == "android.intent.action.SEND" {
        let key = JObject::from(env.new_string("android.intent.extra.STREAM")?);
        uris.push(env.call_method(&intent, jni_str!("getParcelableExtra"), jni_sig!("(Ljava/lang/String;)Landroid/os/Parcelable;"), &[JValue::Object(&key)])?.l()?);
    } else if action == "android.intent.action.SEND_MULTIPLE" {
        let key = JObject::from(env.new_string("android.intent.extra.STREAM")?);
        let list = env.call_method(&intent, jni_str!("getParcelableArrayListExtra"), jni_sig!("(Ljava/lang/String;)Ljava/util/ArrayList;"), &[JValue::Object(&key)])?.l()?;
        if !list.is_null() {
            let count = env.call_method(&list, jni_str!("size"), jni_sig!("()I"), &[])?.i()?.min(64);
            for i in 0..count { uris.push(env.call_method(&list, jni_str!("get"), jni_sig!("(I)Ljava/lang/Object;"), &[JValue::Int(i)])?.l()?); }
        }
    } else { return Ok(()); }
    let resolver = env.call_method(&activity, jni_str!("getContentResolver"), jni_sig!("()Landroid/content/ContentResolver;"), &[])?.l()?;
    // One folder per arrival (`b_<time>`): the app imports it once, with
    // all the files of that share together (model + textures).
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let root = &root.join(format!("b_{stamp:x}.part"));
    std::fs::create_dir_all(root)?;
    for uri in uris {
        if uri.is_null() { continue; }
        let cursor = env.call_method(&resolver, jni_str!("query"), jni_sig!("(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;"), &[JValue::Object(&uri), JValue::Object(&JObject::null()), JValue::Object(&JObject::null()), JValue::Object(&JObject::null()), JValue::Object(&JObject::null())])?.l()?;
        let mut name = String::new();
        if !cursor.is_null() {
            if env.call_method(&cursor, jni_str!("moveToFirst"), jni_sig!("()Z"), &[])?.z()? {
                let column = JObject::from(env.new_string("_display_name")?);
                let index = env.call_method(&cursor, jni_str!("getColumnIndex"), jni_sig!("(Ljava/lang/String;)I"), &[JValue::Object(&column)])?.i()?;
                if index >= 0 {
                    let value = env.call_method(&cursor, jni_str!("getString"), jni_sig!("(I)Ljava/lang/String;"), &[JValue::Int(index)])?.l()?;
                    if !value.is_null() { name = env.cast_local::<JString>(value)?.try_to_string(env)?; }
                }
            }
            env.call_method(&cursor, jni_str!("close"), jni_sig!("()V"), &[])?;
        }
        let name = std::path::Path::new(&name).file_name().and_then(|s| s.to_str()).filter(|s| *s != "." && *s != "..").unwrap_or("received.glb");
        let stream = env.call_method(&resolver, jni_str!("openInputStream"), jni_sig!("(Landroid/net/Uri;)Ljava/io/InputStream;"), &[JValue::Object(&uri)])?.l()?;
        if stream.is_null() { continue; }
        let tmp = root.join(format!("{name}.part"));
        let mut file = std::fs::File::create(&tmp)?;
        let buffer = env.new_byte_array(64 * 1024)?;
        let mut total = 0usize;
        loop {
            let n = env.call_method(&stream, jni_str!("read"), jni_sig!("([B)I"), &[JValue::Object(buffer.as_ref())])?.i()?;
            if n < 0 { break; }
            total += n as usize;
            if total > 128 * 1024 * 1024 { return Err("received file exceeds 128 MB".into()); }
            let bytes = env.convert_byte_array(&buffer)?;
            file.write_all(&bytes[..n as usize])?;
        }
        env.call_method(&stream, jni_str!("close"), jni_sig!("()V"), &[])?;
        file.sync_all()?;
        std::fs::rename(tmp, root.join(name))?;
    }
    // Only now is the batch visible to the app (a half-copied one is not).
    let ready = root.with_extension("");
    if std::fs::read_dir(root).map_or(true, |mut d| d.next().is_none()) {
        let _ = std::fs::remove_dir(root);
    } else {
        std::fs::rename(root, ready)?;
    }
    Ok(())
    })
}
