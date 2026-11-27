//! System file picker (SAF) on Android, through a tiny embedded Java helper.
//!
//! `NativeActivity` cannot receive `onActivityResult`, and `cargo-apk` does
//! not package Java code. So `java/AtlasBridge.java` is compiled to a dex
//! (`java/build.sh`), embedded here and loaded at runtime with
//! `InMemoryDexClassLoader`. The helper copies what the user picks into
//! app storage (so the rest of the app keeps working with plain paths) and
//! writes its outcome to `saf/last.txt`, which [`poll`] reads.

use atlas_core::incoming::{parse_saf_status, SafEvent};
use std::path::{Path, PathBuf};

static DEX: &[u8] = include_bytes!("../java/atlas_bridge.dex");

fn saf_dir() -> Option<PathBuf> {
    let dir = crate::android::internal_data_dir()?.join("saf");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn status_file() -> Option<PathBuf> {
    Some(saf_dir()?.join("last.txt"))
}

/// Reads (and consumes) the helper's outcome, if one arrived.
pub fn poll() -> Option<SafEvent> {
    let file = status_file()?;
    let text = std::fs::read_to_string(&file).ok()?;
    let event = parse_saf_status(&text);
    if event.is_some() {
        let _ = std::fs::remove_file(&file);
    }
    event
}

/// Opens the system "open file" picker. Picks are copied into a new
/// folder under app storage, reported by [`poll`] as `Picked`.
pub fn pick(multiple: bool, mimes: &[&str]) -> Result<(), String> {
    let dir = saf_dir().ok_or("no app storage")?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let dest = dir.join(format!("p_{stamp:x}"));
    call(Call::Pick { multiple, mimes, dest: &dest })
}

/// Opens the system "save as" picker and copies `src` into the document.
pub fn save(name: &str, mime: &str, src: &Path) -> Result<(), String> {
    call(Call::Save { name, mime, src })
}

enum Call<'a> {
    Pick { multiple: bool, mimes: &'a [&'a str], dest: &'a Path },
    Save { name: &'a str, mime: &'a str, src: &'a Path },
}

fn call(request: Call) -> Result<(), String> {
    use jni::objects::{JClass, JObject, JValue};
    use jni::{jni_sig, jni_str, Env};
    let status = status_file().ok_or("no app storage")?;
    let _ = std::fs::remove_file(&status);
    let status = status.to_string_lossy().into_owned();
    let ctx = ndk_context::android_context();
    // The VM and Activity are owned by android-activity for the whole run.
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) };
    let activity_ptr = ctx.context() as jni::sys::jobject;
    vm.attach_current_thread(|env: &mut Env<'_>| -> Result<(), Box<dyn std::error::Error>> {
        let activity = unsafe { JObject::from_raw(env, activity_ptr) };
        // Load the helper from the embedded dex.
        let buffer = unsafe { env.new_direct_byte_buffer(DEX.as_ptr() as *mut u8, DEX.len())? };
        let parent = env.call_method(&activity, jni_str!("getClassLoader"), jni_sig!("()Ljava/lang/ClassLoader;"), &[])?.l()?;
        let loader = env.new_object(
            jni_str!("dalvik/system/InMemoryDexClassLoader"),
            jni_sig!("(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V"),
            &[JValue::Object(&buffer), JValue::Object(&parent)],
        )?;
        let name = JObject::from(env.new_string("com.atlasdesign3d.atlas3d.AtlasBridge")?);
        let class = env.call_method(&loader, jni_str!("loadClass"), jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"), &[JValue::Object(&name)])?.l()?;
        let class = env.cast_local::<JClass>(class)?;
        let status = JObject::from(env.new_string(&status)?);
        match request {
            Call::Pick { multiple, mimes, dest } => {
                let string_class = env.find_class(jni_str!("java/lang/String"))?;
                let array = env.new_object_array(mimes.len() as i32, &string_class, &JObject::null())?;
                for (i, mime) in mimes.iter().enumerate() {
                    let s = env.new_string(mime)?;
                    array.set_element(env, i, &s)?;
                }
                let dest = JObject::from(env.new_string(dest.to_string_lossy().as_ref())?);
                env.call_static_method(
                    &class,
                    jni_str!("pick"),
                    jni_sig!("(Landroid/app/Activity;Z[Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
                    &[JValue::Object(&activity), JValue::Bool(multiple), JValue::Object(&array), JValue::Object(&dest), JValue::Object(&status)],
                )?;
            }
            Call::Save { name, mime, src } => {
                let name = JObject::from(env.new_string(name)?);
                let mime = JObject::from(env.new_string(mime)?);
                let src = JObject::from(env.new_string(src.to_string_lossy().as_ref())?);
                env.call_static_method(
                    &class,
                    jni_str!("save"),
                    jni_sig!("(Landroid/app/Activity;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
                    &[JValue::Object(&activity), JValue::Object(&name), JValue::Object(&mime), JValue::Object(&src), JValue::Object(&status)],
                )?;
            }
        }
        Ok(())
    })
    .map_err(|e| e.to_string())
}
