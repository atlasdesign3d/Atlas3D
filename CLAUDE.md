ATLAS 3D (Rust) - notas del proyecto

- Habla en español con el dueño del proyecto. Las decisiones del producto son suyas.
- Comprueba siempre: `cargo test --workspace` y `cargo clippy --workspace`.
- Cada orden nueva va en `apps/atlas3d/src/actions.rs` (`Act`): así sale en menús,
  búsqueda F3 y atajos a la vez.
- Textos nuevos de la interfaz: `tr("English")` y una línea en
  `crates/atlas-core/src/lang.txt` (`English§Español`). El test
  `every_ui_text_is_translated` falla si falta alguno.
- Escena en Z arriba (como Blender). Los formatos con Y arriba se convierten en `io/`.
- Campos nuevos de `Object`/`Scene` llevan `#[serde(default)]` para abrir archivos viejos.
- Sube la versión en `Cargo.toml` (workspace.package.version) en cada entrega.
- Privacidad: no subir modelos ni archivos del dueño a servicios externos.
- Android: la app es SOLO horizontal (`orientation = "sensorLandscape"` en
  apps/atlas3d/Cargo.toml). Nunca permitir vertical. Probar el móvil con
  capturas apaisadas (por ejemplo ATLAS_SIZE=880x420).
