# Hito 0 — viabilidad GPU (wgpu), experimental

Este spike no integra un backend en ATLAS. El viewport sigue en glow. Código,
workspaces y dependencias experimentales están bajo `spikes/pt-gpu/`. El cambio
de versión del workspace a 0.3.10 identifica esta entrega; no añade funciones
a la aplicación. Base: origin/main, commit `44315c252f957ee9b4af982b097bb1094c4b8e11`.

## Entorno y método

Medido el 29-11-2026: Intel Core i7-7700K, **4 núcleos físicos / 8 hilos**,
16 GB RAM nominal; NVIDIA GeForce RTX 3060, 12 GB VRAM, driver 620.70.06;
CachyOS Linux x86_64, kernel 7.3.4-1-cachyos. Máquina compartida con escritorio
Hyprland activo: no es un banco dedicado. CPU, memoria, GPU, SO y rustc exactos
se guardan en `hito0-gpu-logs/`. No se ha medido en CPU de ocho núcleos físicos.

Todos los builds/tests/clippy se ejecutan mediante
`flock /tmp/atlas3d-heavy.lock nice -n 10 cargo ...`; los bancos de ejecución
también toman ese lock. El lock impide las compilaciones pesadas cooperantes,
pero no elimina la carga del escritorio ni de otras aplicaciones.
Las tablas proceden de las salidas guardadas; no se extrapolan a otros equipos.

## Reproducir

Desde la raíz, seguir `spikes/pt-gpu/README.md`. Comandos completos del banco:

```sh
flock /tmp/atlas3d-heavy.lock nice -n 10 cargo build --release --locked --manifest-path spikes/pt-gpu/Cargo.toml
spikes/pt-gpu/target/release/atlas-pt-gpu-spike probe
SPIKE_BACKEND=gl spikes/pt-gpu/target/release/atlas-pt-gpu-spike probe
SPIKE_BACKEND=none spikes/pt-gpu/target/release/atlas-pt-gpu-spike probe
spikes/pt-gpu/probe-software.sh
flock /tmp/atlas3d-heavy.lock nice -n 10 cargo build --release --locked --manifest-path spikes/pt-gpu/coexist/Cargo.toml
spikes/pt-gpu/measure-runtime.sh
spikes/pt-gpu/measure-size.sh
spikes/pt-gpu/cross-build.sh
flock /tmp/atlas3d-heavy.lock nice -n 10 cargo test --workspace
flock /tmp/atlas3d-heavy.lock nice -n 10 cargo clippy --workspace
```

Los scripts contienen todos los argumentos y variables del NDK. El paquete
lavapipe se extrae en `/tmp`: no se instala ni sustituye el driver del sistema.
Su URL/versionado está fijado en `probe-software.sh`; depende de que el mirror
conserve ese paquete y de tener sus bibliotecas compartidas compatibles.

## Sondeo y reserva CPU

Una ejecución por configuración. Se enumeran adaptadores, límites completos,
features y flags downlevel. Se requiere `COMPUTE_SHADERS`; si no hay adaptador
o falla `request_device`, se devuelve «sin GPU compute → usar CPU» sin panic.
Esto demuestra selección de reserva; no conecta un renderer CPU de producción.

| Configuración | Resultado observado |
|---|---|
| RTX 3060, Vulkan | Adaptador compute y dispositivo disponibles |
| Lavapipe, Vulkan | llvmpipe LLVM 23.1.4, Mesa 26.2.6, compute disponible |
| RTX 3060, GL | Enumera compute; `request_device` falla: `Parent device is lost`; reserva CPU |
| Backends vacíos | Reserva CPU, sin adaptador |

| Límite anunciado | RTX/Vulkan | RTX/GL | Lavapipe/Vulkan |
|---|---:|---:|---:|
| Storage binding (bytes) | 2147483647 | 2147483647 | 134217728 |
| Storage buffers/stage | 1048576 | 16 | 1015808 |
| Compute invocations/workgroup | 1024 | 1024 | 1024 |
| Workgroup X | 1024 | 1024 | 1024 |
| Workgroup storage (bytes) | 49152 | 49152 | 32768 |
| Float32 atomic anunciado | Sí | No | Sí |

Los logs `probe-*.txt` conservan los límites y features sin seleccionar solo
los favorables. El soporte anunciado de float atomic no se usa: cada invocación
es propietaria de su píxel y no requiere extensiones atómicas flotantes.
No se midió ejecución de kernels en lavapipe, solamente sondeo/dispositivo.
El fallo GL no permite afirmar soporte GLES compute en Android.

## Geometría e imagen

BVH plano propio en CPU, partición mediana del eje más largo y hojas de cuatro
triángulos. Nodos de 32 B, triángulos de 48 B; almacenamiento GPU explícito.
Semilla 17, triángulos pequeños distribuidos aleatoriamente y 4096 rayos desde
el mismo origen con direcciones aleatorias. Se comparan los primeros 1000 con
fuerza bruta CPU. Es una distribución específica, no escenas de producción ni
un ensayo exhaustivo de triángulos degenerados y rayos paralelos.

Tolerancia de distancia: `abs(t_gpu-t_cpu) <= 1e-4 + 1e-5*abs(t_cpu)`;
hit/miss debe coincidir. Cuatro despachos por tamaño: primero frío, tres
calientes. Mrayos/s incluye submit, espera y lectura; excluye subida inicial,
shader y BVH. No son tiempos de queries GPU ni trazado con hardware RTX.

El path tracer usa Cornell vacía con cinco paredes analíticas, frontal abierto,
luz cuadrada emisiva, seis rebotes difusos y muestreo coseno. No usa el BVH del
banco geométrico. Acumula una muestra por despacho, 640×480 y 256 spp. No tiene
NEE/MIS, denoiser ni materiales de producción. Z arriba. `cornell.ppm` es salida
local ignorada por Git con visualización sqrt/recorte; no se suben archivos del
dueño. La referencia CPU es propia: al consultar `spike/hito0-cpu`, la rama
existía sin archivos del spike disponibles. Compara 1000 píxeles distribuidos,
mismos seeds y 256 spp, MSE en RGB lineal con umbral 0.001; **no mide SSIM ni
paridad de la imagen completa**. No se infiere aceleración contra CPU de ocho
núcleos a partir de esta referencia secuencial parcial.

Cancelación: un hilo envía petición tras 10 ms; se mide petición→observación
entre despachos. El máximo tiempo de paso también se registra; no se puede
interrumpir un despacho ya enviado. Progreso por número de spp cada 32 pasos.
Una medición no demuestra una garantía temporal en todos los drivers.

## Coexistencia y límites de interpretación

App separada eframe 0.37/glow: base de tres segundos con 1000 círculos; después
instancia y dispositivo Vulkan propios en un hilo, diez renders consecutivos
(incluyen inicialización, readback y referencia CPU de cada trabajo), lectura final;
textura egui y tres segundos adicionales. No comparte contextos. Se registran
intervalos entre llamadas UI, media/FPS y p95: incluyen compositor, vsync y
arranque. La subida registrada mide lectura del PPM + conversión + encolar
textura en CPU; no mide con query el DMA/upload OpenGL real. El readback wgpu
sí incluye copia, espera, map y copia al vector CPU. No se ha medido el viewport
3D de ATLAS ni su puerta de regresión p95 ≤5%; esta app prueba coexistencia.

## Tamaño, licencias y plataformas

Release usa el perfil del repo: opt-level 3, fat LTO, codegen-units 1,
panic abort, strip. Baseline consola sin dependencias frente al spike completo;
no es una medición del incremento exacto de la app ATLAS. Targets nuevos en cada
variante: compilación fría de artefactos, registro/descargas/caché SO calientes.
Una repetición, tiempo fuera de la espera del lock. `reduced` elimina defaults
de wgpu y activa WGSL + vulkan-portability. En wgpu 24, Linux/Android habilitan
Vulkan y GLES por dependencias de plataforma incluso sin defaults: **esta
variante no elimina GLES**. No se declara un backend ausente basándose solo en
el nombre de la feature. Se usa wgpu 24.0.5, no se evalúan otras versiones.

Licencias verificadas leyendo los Cargo.toml descargados (versiones fijadas en
los Cargo.lock): wgpu 24.0.5, naga 24.0.0, glam 0.34.3 y eframe 0.37.0:
MIT OR Apache-2.0; pollster 0.4.0: Apache-2.0/MIT; bytemuck 1.25.2:
Zlib OR Apache-2.0 OR MIT. MIT es una opción compatible con GPL-3.0 para todas.
Véase `hito0-gpu-logs/licenses.txt`. No se ha hecho auditoría legal completa de
cada dependencia transitiva.

Android: NDK 28.2.13676358, API 26, clang y llvm-ar del NDK; arm64 y armv7.
Windows: `cargo xwin build --release`, target x86_64-pc-windows-msvc.
Son builds de consola para comprobar enlace del stack compute, no APK ni
integración de actividad/surface Android. Backends potenciales Android: Vulkan
y GLES 3.1+ si el contexto/driver y sondeo lo permiten. El viewport GLES 3.0
no basta para compute. **No se ejecutó en Android real ni en Windows.**

Riesgos: drivers GLES, pérdida de dispositivo, diferencias de precisión,
límites de storage buffers y de memoria móvil, competencia por GPU con glow,
calor/batería y throttling no evaluados, copia GPU→CPU→GL y latencia de pasos.
El spike no implementa gestión de memoria ni recuperación de dispositivo
perdido durante un trabajo. Hace falta particionar escenas que excedan los
límites del adaptador antes de un backend de producción.
