# Interfaz adaptativa: alcance y validación

## Inspección previa

Existían dos composiciones: escritorio en `panels.rs` y móvil en
`ui_mobile.rs`. Ya existían los gestos, búsqueda F3, atajos, menús de contexto,
carril táctil, paneles móviles y componentes de objetos, propiedades y animación.
No se han reimplementado las operaciones de edición.

## Cambios por función

- `atlas-core/src/touch.rs`: política sin GUI para Compact, Regular y Wide,
  con tamaño lógico e influencia de entrada táctil. Tests de teléfono horizontal,
  escala 2,75, tableta, escritorio y mínimo de 44 puntos en carril/barra.
- `ui_mobile.rs`: composición compartida en modo Automático y Móvil. Compact
  usa hoja inferior; Regular usa inspector con pestañas; Wide muestra objetos
  y propiedades simultáneamente. La hoja sustituye temporalmente a la línea
  de tiempo en Compact. La vista limpia utiliza el botón existente para salir.
- `ui_adaptive.rs`: inspector compartido, con los componentes existentes de
  objetos y propiedades, sin duplicar lógica de escena.
- `app.rs`: preferencias compatibles con archivos antiguos mediante el
  `serde(default)` de `Prefs`; persisten lado y ancho del inspector, altura y
  apertura de animación y pestaña. Tests de migración y serialización.
- `panels.rs`: reutiliza el botón existente de salida de vista limpia.
- `lib.rs`: incorpora ambos módulos al test de textos traducidos.
- `selftest.rs`: escenarios `adaptive-properties` y `adaptive-timeline`;
  elimina la segunda solicitud de captura que sobrescribía el recorte.
- `lang.txt`: traducción de la preferencia de acoplamiento a la izquierda.

El selector Escritorio conserva el diseño anterior como opción explícita de
compatibilidad. Acoplar significa elegir izquierda/derecha en Preferencias;
no se implementa un sistema de arrastrar pestañas entre contenedores arbitrarios.

## Límites y pendiente

No se han añadido animaciones ni dependencias. La clasificación no asigna
memoria; esto no demuestra cero asignaciones en el resto de la UI existente.
Falta instrumentación de asignaciones por fotograma, p95/p99 y RAM comparativa:
el banco existente solo informa promedio y no hay `bench/baseline.json` en esta
base. No se afirma cumplir la puerta de regresión del 5 %.

Android real y entrada con dedo no están validados en esta máquina. Las capturas
de teléfono son ejecuciones de escritorio con tamaño lógico forzado. No se
presentan como pruebas en dispositivo. El tamaño mínimo de carril/barra no
certifica todos los controles de editores especializados ni diálogos.

Los atajos y menús contextuales existentes se reutilizan. Quedan pendientes
una auditoría completa de accesibilidad/foco y la interacción manual exhaustiva
con redimensionado, acoplamiento, reinicio y todos los editores especializados.
La habilidad `unslop` sí está disponible en esta sesión; no se ha invocado porque
este trabajo cambia composición y conserva la identidad y componentes actuales.

## Entorno y reproducción

Máquina: Intel Core i7-7700K, NVIDIA GeForce RTX 3060; `free -h` informa
15 GiB de RAM. CachyOS, Linux 7.3.4-1-cachyos. `glxinfo -B` identifica
OpenGL 4.6.0 NVIDIA 620.70.06, renderizado directo. Backend de la app: glow.
Se usa `Scene::startup()` (escena sintética incluida), sin archivos del dueño.

Comandos de validación local (siempre en serie mediante el bloqueo compartido):

```sh
flock /tmp/atlas3d-heavy.lock nice -n 10 cargo test --workspace
flock /tmp/atlas3d-heavy.lock nice -n 10 cargo clippy --workspace --all-targets -- -D warnings
ATLAS_SHOT=/tmp/127-phone.png ATLAS_SIZE=900x412 ATLAS_LANG=es ATLAS_SETUP=phone,adaptive-properties flock /tmp/atlas3d-heavy.lock nice -n 10 cargo run -p atlas3d
```

Las otras capturas se ejecutan con el mismo binario de desarrollo compilado,
`ATLAS_LANG=es`, `ATLAS_SHOT` y estos parámetros:

| Captura | ATLAS_SIZE | ATLAS_ZOOM | ATLAS_SETUP |
|---|---|---|---|
| Tableta | 1200x800 | 1 | adaptive-properties |
| Escritorio | 1920x1080 | 1 | adaptive-properties |
| Teléfono escalado | 872.7273x392.7273 | 2.75 | phone,adaptive-properties |
| Animación | 1200x800 | 1 | adaptive-timeline |

El banco usa una ventana de 1200×800 puntos y una ejecución con 120 fotogramas medidos después del calentamiento
existente de 15 fotogramas, con la cámara orbitando. Comando:

```sh
ATLAS_BENCH=120 flock /tmp/atlas3d-heavy.lock nice -n 10 python docs/validation/capture-adaptive.py bench 1200x800 orbit 1
```

No se considera una medición de lanzamiento: binario de desarrollo, sin
comparación con la base, sin aislamiento de procesos del escritorio y una sola
repetición. No se extrapola a Android ni a equipos modestos.

Chequeo Android: `cargo check -p atlas3d --target aarch64-linux-android` pasó
con el NDK instalado. La primera ejecución falló al no encontrar el compilador
C de destino; la repetición pasó con estas variables explícitas:

```sh
ANDROID_HOME=/home/skyyuno/Android/Sdk \
ANDROID_NDK_HOME=/home/skyyuno/Android/Sdk/ndk/28.2.13676358 \
CC_aarch64_linux_android=/home/skyyuno/Android/Sdk/ndk/28.2.13676358/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android26-clang \
AR_aarch64_linux_android=/home/skyyuno/Android/Sdk/ndk/28.2.13676358/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-ar \
flock /tmp/atlas3d-heavy.lock nice -n 10 cargo check -p atlas3d --target aarch64-linux-android
```

Esto comprueba compilación, no ejecución en Android ni generación/instalación de APK.

## Resultados automáticos

- `cargo test --workspace`: 625 tests de núcleo y 31 de aplicación pasaron;
  ninguno falló. Incluye traducciones, migración de preferencias, clasificación,
  tamaños de carril/barra y la regresión de recortes del framebuffer.
- `cargo clippy --workspace --all-targets -- -D warnings`: pasó sin avisos.
- Chequeo `aarch64-linux-android`: pasó con el comando anterior.

El gestor de ventanas de esta máquina es Hyprland 0.57.2. El script
`capture-adaptive.py` reproduce el ajuste de ventana y comprueba las dimensiones
del PNG; usa solo la biblioteca estándar de Python. Las ventanas de captura
se hacen flotantes y se redimensionan por su dirección de ventana, identificada
mediante el PID del proceso de prueba. No se cambia la resolución del monitor.
El código de captura conserva el framebuffer original y avisa si la región
solicitada no cabe, en vez de leer fuera de los límites o mezclar filas.


## Capturas revisadas

Los PNG generados por el binario final tienen estas dimensiones verificadas:
[Compact 900×412](127-phone.png), [Regular 1200×800](127-tablet.png),
[Wide 1920×1080](127-wide.png), [Compact a escala 2,75: 2400×1080](127-scaled.png)
y [línea de tiempo 1200×800](127-timeline.png). Se revisaron el reparto del
viewport, la hoja, el inspector y el solape de textos; se corrigió la etiqueta
de modo en Wide para dejar libre el nombre de la vista.

## Medición local del banco

Una repetición en el entorno anterior, área lógica forzada de 1200×800,
perfil Balanced, calidad High, escena inicial con 12 triángulos:

```text
BENCH setup=orbit profile=Some(Balanced) quality=High frames=120 avg_frame_ms=16.662 fps=60.0 tris=12/12
```

Son los valores observados del banco, sin interpretar el promedio como techo de
rendimiento ni como p95. La escena inicial es pequeña; queda pendiente medir las
escenas de referencia del plan, comparar contra una base guardada, obtener
p95/p99 y RAM, e instrumentar asignaciones. No se declara cumplida la aceptación
de rendimiento del hito 0.4.
