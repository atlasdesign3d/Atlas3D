# Cámara realista (issue #96)

Escena sintética de prueba (sin archivos del dueño): cubo nítido, lámparas muy brillantes al fondo, profundidad de campo f/1.8.

- `before.png`: aspecto anterior (Filmic, sin efectos de cámara).
- `agx.png`, `motion.png`, `bokeh.png`, `glare.png`, `cavity.png`: cada efecto por separado.
- `after.png`: preset «Cámara real» (AgX + look vivo, desenfoque de movimiento, bokeh hexagonal con ojo de gato, destellos, cavidades, grano).
- `ui-es.png`: sección «Cámara real» en Propiedades → Render (pantalla horizontal tipo móvil 900×412).

Reproducir (Linux con EGL): `ATLAS_LENS_PROOF=docs/proof/realistic-camera cargo test -p atlas3d --features gpu-proof realistic_camera_gpu_proof -- --ignored --nocapture`.
La prueba usa contextos EGL sin ventana, GL 3.3 y GLES 3.2 (NVIDIA RTX 3060), comprueba que cada efecto cambia la imagen, que no hay errores GL y que repetir da la misma imagen. Cada captura de 960×540 tardó ~9–19 ms con lectura incluida.

Límites: el desenfoque de movimiento de objetos usa matrices de objeto (no deformaciones de huesos/modificadores); en el visor se ve al reproducir y en vista de cámara. En calidad Baja se apagan movimiento, destellos y cavidades; en Media se quitan los bordes de color del bokeh y se reducen fantasmas y muestras. No se midió en un teléfono real.
