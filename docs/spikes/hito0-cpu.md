# Hito 0 — Spike de viabilidad del backend CPU (path tracer de referencia)

> **SPIKE – NO FUSIONAR.** Código experimental en `spikes/pt-cpu/` (crate aislado con su propio `[workspace]` vacío; no
> forma parte de `cargo build --workspace`, `cargo metadata` del repo sigue listando solo `atlas-core` y `atlas3d`).
> No se integra en `atlas-core` ni en la app. Todo el código es propio (solo dependencia: `rayon`, MIT/Apache-2.0).
> Los registros en bruto de cada medición están en [`docs/spikes/hito0-cpu-data/`](hito0-cpu-data/).

## 0. Resumen ejecutivo (GO / NO-GO)

| Criterio de aceptación del plan (§4 / hito 0) | Resultado medido | Estado |
|---|---|---|
| BVH de 1 M triángulos construido en < 2 s con 8 núcleos | **0,177 s** (8 hilos; mediana de 5) | **Cumplido** |
| ≥ 20 Mrayos/s con 1 M triángulos en 8 núcleos | primarios **13,3**, rebote incoherente **6,2** Mrayos/s | **No cumplido** |
| Cornell box 256 spp < 10 s a 640×480 en 8 núcleos | **12,07 s** (Cornell clásica), 15,69 s (Cornell con vidrio+GGX) | **No cumplido** |
| Denoiser à-trous: PSNR +6 dB a 16 spp en Cornell | **+12,16 dB** (clásica), **+7,74 dB** (mixta) | **Cumplido** |
| Cancelación < 200 ms (§4, throttling) | mediana 7,3 ms, máx. 13,1 ms (8 hilos); máx. 8,2 ms (2 núcleos) | **Cumplido** |
| Determinismo (misma semilla → mismo resultado) | idéntico bit a bit entre ejecuciones **y** entre 1/3/8 hilos | **Cumplido** |
| Furnace test difuso albedo 1 | error relativo **−0,010 %** | **Cumplido** |
| Rendimiento en Celeron N4020 / Android real | — | **No medido** |
| Compute WGSL / GPU, `hello-compute` wgpu | fuera del alcance de este spike (lo cubre otro spike) | **No medido aquí** |

**Veredicto honesto: GO condicionado para el backend CPU (0.5).** La corrección (BVH, MIS, energía, determinismo,
cancelación) y el denoiser pasan. Dos de las tres metas numéricas de rendimiento **no se alcanzan en esta máquina con
este código** (Mrayos/s a 1 M triángulos y Cornell 256 spp). La brecha es moderada (≈ 1,5× en Mrayos/s, ≈ 1,2× en
tiempo de Cornell) pero **no está demostrado que se cierre**: el código usa trazado escalar de un solo rayo, sin SIMD ni
BVH ancho/paquetes, y no se ha probado ninguna de esas optimizaciones. Según el plan (§8 «Si algo falla…»), lo que falla
afecta al presupuesto de la meta, no a la viabilidad del backend: recomiendo **no cambiar las metas hasta optimizar
y re-medir**, y tratar «Cornell 256 spp < 10 s» como objetivo aún no validado. En un CPU de 2 núcleos reales el mismo
render tarda 33,1 s (i7-7700K limitado con `taskset`); **no se extrapola al Celeron N4020** (no medido).

## 1. Entorno y método (válido para todas las tablas)

- **CPU:** Intel Core i7-7700K @ 4,2 GHz, **4 núcleos físicos / 8 hilos lógicos (SMT)**. «8 hilos» en este informe = 4 núcleos
  + SMT, **no 8 núcleos físicos**. **RAM:** 15 GB. **GPU:** RTX 3060 (no usada por el path tracer; solo OIDN-CUDA en §6).
- **SO:** CachyOS, kernel 7.3.4. `rustc 1.99.1`, `--release` (opt-level 3, LTO thin, 1 codegen unit), ISA base x86-64
  (SSE2; **sin** `target-cpu=native` ni AVX). Backend: CPU, f32 escalar, rayon.
- **Máquina compartida:** otros agentes ejecutaban trabajos a la vez. Todo se serializó con `flock /tmp/atlas3d-heavy.lock
  nice -n 10`, pero la carga ajena (loadavg 3–17 según el instante, cabecera de cada log) añade ruido. Se reportan
  mediana y mín–máx de las repeticiones; **los tiempos absolutos pueden estar penalizados por esa carga** (no se ha
  repetido en máquina vacía). Cada medición descarta una ejecución de calentamiento.
- «2 núcleos» = `taskset -c 0,1` (CPU 0 y 1 son núcleos físicos distintos según `lscpu -e`) con 2 hilos. Es un i7 limitado,
  **no** un Celeron N4020 (el núcleo del i7 es bastante más rápido; no hay equivalencia medida).
- Escenas: ver cada sección. Comandos exactos en §9.

## 2. BVH (SAH binned, nodos de 32 B, hojas ≤ 4)

Escena procedural determinista «sopa»: terreno de relieve (≈ 50 % de los triángulos) + esferas UV solapadas (≈ 50 %);
99 848 y 999 200 triángulos. Rayos: 1024×768 primarios desde una cámara fija (coherentes) y rebotes incoherentes
(dirección coseno desde cada impacto primario). 5 repeticiones tras calentamiento; el tiempo de rayos excluye la
generación de rayos. Corrección verificada contra fuerza bruta: 0 discrepancias en 3 000 rayos (`closest` y `occluded`).

**Construcción** (mediana; mín–máx entre paréntesis), s:

| Triángulos | 1 hilo | 2 hilos | 4 hilos | 8 hilos | 2 núcleos (`taskset`) |
|---|---|---|---|---|---|
| 100 k | 0,053 (0,052–0,053) | 0,030 | 0,022 | 0,019 (0,018–0,019) | 0,031 |
| 1 M | 0,615 (0,607–0,646) | 0,325 | 0,193 | **0,177** (0,174–0,189) | 0,325 |

**Memoria** (estructura final, sin la malla original): nodos 18,5 B/tri + datos de triángulo 36,0 B/tri (v0+2 aristas)
+ mapa de índices 4,0 B/tri = **58,5 B/tri** a 1 M (58,3 a 100 k). 577 387 nodos, media 3,46 tri/hoja, profundidad máx. 23.
Pico RSS del proceso del benchmark completo (incluye malla, rayos y varios BVH a la vez): 511 MB (1 M), 152 MB (100 k) —
no es el coste del BVH solo.

**Mrayos/s** (mediana; mín–máx):

| Triángulos / tipo de rayo | 1 hilo | 2 hilos | 4 hilos | 8 hilos | 2 núcleos (`taskset`) |
|---|---|---|---|---|---|
| 100 k primarios (40 % impacto) | 4,55 | 9,17 | 18,02 | **25,26** (24,84–25,59) | 9,23 |
| 100 k rebote incoherente | 1,67 | 3,23 | 6,61 | 10,19 | 3,24 |
| 1 M primarios (57 % impacto) | 2,28 | 4,50 | 8,80 | **13,30** (13,14–13,32) | 4,52 |
| 1 M rebote incoherente | 1,03 | 1,98 | 3,84 | **6,16** (6,13–6,18) | 1,99 |

Escalado casi lineal hasta 4 hilos (núcleos físicos); de 4 a 8 (SMT) solo ≈ ×1,5. La meta «≥ 20 Mrayos/s a 1 M» **no se
cumple** (13,3); a 100 k los primarios sí la superan (25,3) pero no es la condición del plan. La escena es dura (esferas
solapadas ⇒ muchos nodos visitados); otras mallas darían otras cifras y no se han medido.
Optimización aplicada durante el spike: `min/max` simples en lugar de `f32::min/max` y acceso sin comprobación de límites en la
travesía (+17 % en 1 M/1 hilo: 1,94→2,27 Mrayos/s, medido en una pasada previa con carga distinta).

**Refit para animación** (deformación sinusoidal de todos los vértices; topología fija):

| Triángulos | Refit 1 hilo | Refit 8 hilos | Reconstrucción 8 hilos | Mrayos/s primarios 8 h: árbol refiteado vs. recién construido |
|---|---|---|---|---|
| 100 k | 1,8 ms | 1,6 ms | 17 ms | 24,13 vs 24,36 |
| 1 M | 16,9 ms | 15,6 ms | 182 ms | 11,94 vs 12,57 (−5 %) |

El refit es ≈ 11× más rápido que reconstruir y pierde ≈ 5 % de velocidad de trazado tras una deformación (SAH 72,4 vs
70,8). Deformación pequeña y suave; con movimientos grandes la calidad del árbol refiteado empeora (no medido).

## 3. Path tracer mínimo

Implementado: difuso (Lambert), plástico/metal (Lambert·(1−F0) + GGX con Smith separable y Fresnel Schlick), dieléctrico
liso (Fresnel exacto, IOR, escala 1/η² de radiancia), emisión; luz de área rectangular, sol (cono uniforme), entorno
(gradiente; en los tests uniforme); NEE + MIS (heurística de potencia) con una luz elegida al azar; ruleta rusa desde el
rebote 3; límites de rebotes por tipo (total 24, difuso 12, brillante 8, transmisión 12). Película progresiva en franjas de
8 filas, semilla por (píxel, muestra) ⇒ resultado independiente del número de hilos.

### 3.1 Validación (log: `hito0-cpu-data/validate.txt`)

Furnace: esfera (malla UV 64×128, normales suaves) en entorno uniforme de radiancia 1; 128×128, 256 spp; media sobre los
15 267 píxeles de la esfera (error estándar de la media ≤ 0,0003):

| Material / estrategia | Media | Error relativo | Esperado |
|---|---|---|---|
| Difuso albedo 1, MIS | 0,99990 | **−0,010 %** | 1 |
| Difuso albedo 1, solo BSDF / solo NEE | 0,99990 / 0,99990 | −0,010 % | 1 |
| Difuso albedo 0,5, MIS | 0,50070 | +0,14 % | 0,5 |
| Vidrio IOR 1,5 (24 / 100 rebotes) | 0,99995 / 0,99995 | −0,005 % | 1 |
| Metal GGX F0=1 rugosidad 0,2 | 0,99578 | −0,42 % | ≤ 1 |
| Metal GGX F0=1 rugosidad 0,5 | 0,88389 | −11,6 % | ≤ 1 (dispersión simple pierde energía; esperado) |
| **Plástico albedo 1 + F0 0,04, rugosidad 0,4** | **1,01307** | **+1,3 %** | ≤ 1 → **viola conservación** |

Otros tests:
- **Sol:** plano difuso (albedo 0,8) bajo sol de cono 0,1 rad; analítico 7,2692: MIS 7,2690, solo NEE 7,2690, solo BSDF (8192 spp) 7,2692 (≤ 0,002 %).
- **Acuerdo de estrategias en Cornell** (160×120): MIS 0,11851, NEE 0,11851, solo BSDF 0,11841 (diferencia máx. 0,078 %).
- **BSDF, reciprocidad:** error relativo máx. de f(wi,wo) vs f(wo,wi): difuso 0, GGX ≤ 5·10⁻⁶ (200 000 pares aleatorios).
- **BSDF, energía** (albedo direccional por muestreo de importancia): difuso 0,8000; metal/GGX ≤ 0,95 (≤ 1 ✔); dieléctrico |R+T−1| ≤ 6·10⁻⁸.
  **Fallo detectado:** el plástico (`albedo 0,8, F0 0,04, rug. 0,3`) llega a **1,148 > 1** a incidencia rasante (cosθ=0,05),
  porque el difuso solo se atenúa por `1−F0` y no por el Fresnel real. Es un defecto del modelo del spike (no conserva energía en
  rasante), **no** corregido; un `material.rs` real necesita una capa/atenuación adecuada. (La columna «∫pdf−1» del log mide
  masa de la pdf bajo el horizonte del muestreo de D de GGX; no es un error de normalización.)
- **BVH vs fuerza bruta:** 0/3 000 discrepancias.

### 3.2 Muestras/s y tiempo a 256 spp (640×480, sin AOV; mediana de 3; mín–máx en el log)

| Escena | 1 hilo | 2 hilos | 4 hilos | 8 hilos | 2 núcleos (`taskset`) |
|---|---|---|---|---|---|
| Cornell clásica (36 tri) — tiempo | 64,75 s | 32,81 s | 17,03 s | **12,07 s** (12,07–12,13) | 33,13 s |
| — Mmuestras/s | 1,215 | 2,397 | 4,619 | **6,514** | 2,374 |
| Cornell mixta (7 960 tri: esfera GGX + vidrio + caja plástica) — tiempo | 87,18 s | 45,74 s | 22,54 s | **15,69 s** | 45,03 s |
| — Mmuestras/s | 0,902 | 1,719 | 3,489 | 5,014 | 1,746 |

256 spp en 640×480 a 8 hilos = 12,07 s ⇒ **no cumple** < 10 s. Escalado 1→4 hilos ×3,8; 8 hilos (SMT) solo ×5,4 sobre 1 hilo.
Una «muestra» = un camino completo (≤ 24 rebotes) con NEE.

### 3.3 Determinismo y cancelación

- Misma semilla, 8 hilos, dos ejecuciones: hash FNV de todos los buffers idéntico (`d5b5b8476eb995a3`); con 1 hilo también
  idéntico; semilla distinta ⇒ distinto. (96×72, 8 spp, todos los AOV.)
- **Cancelación:** hilo externo marca la bandera y se mide hasta que `render` retorna. 30 pruebas (fase variada), Cornell
  mixta 640×480, trabajo mínimo = franja de 8 filas × 1 spp:

| Configuración | mín | mediana | p95 | máx |
|---|---|---|---|---|
| 8 hilos | 2,14 ms | 7,26 ms | 8,76 ms | 13,08 ms |
| 2 núcleos (`taskset`) | 0,48 ms | 4,38 ms | 7,05 ms | 8,18 ms |

Es latencia hasta el retorno de la función bajo carga ajena; no incluye propagación a la UI.

## 4. Denoiser à-trous guiado (propio)

5 iteraciones (pasos 1…16), kernel B3-spline 5×5, pesos de borde por luminancia (con varianza por píxel estimada de
Σlum², filtrada 3×3, estilo SVGF), normal (exponente), profundidad relativa (con tolerancia según distancia en píxeles) y
albedo; el albedo se **demodula** antes de filtrar y se re-modula después. Métricas sobre imagen LDR (exposición fija
calculada de la referencia: luminancia media → 0,18; sRGB; recorte [0,1]); PSNR sobre RGB, SSIM gaussiano 11×11 σ=1,5
sobre luma. Referencia: **4096 spp** (semilla 999; 198 s Cornell clásica, 275 s mixta), 640×480. Ruido de prueba: semillas
1–5 (distintas de la de referencia). **Parámetros afinados** con un barrido de 72 combinaciones sobre una semilla aparte (100,
16 spp) **de la misma escena**, así que los parámetros están ajustados a estas escenas (sin escenas de validación
independientes). Barrido completo en los logs `denoise-*.txt`.

| Escena | spp | PSNR ruidosa | PSNR à-trous | Ganancia (media; mín–máx, 5 semillas) | SSIM ruidosa → à-trous |
|---|---|---|---|---|---|
| Cornell clásica | 16 | 28,48 dB | 40,64 dB | **+12,16** (+12,13…+12,21) | 0,649 → 0,979 |
| Cornell clásica | 64 | 34,32 | 44,07 | +9,75 (+9,56…+9,92) | 0,821 → 0,988 |
| Cornell mixta | 16 | 26,73 | 34,46 | **+7,74** (+7,66…+7,82) | 0,662 → 0,922 |
| Cornell mixta | 64 | 27,19 | 36,12 | +8,93 (+8,83…+9,01) | 0,713 → 0,928 |

Criterio del plan (≥ 6 dB a 16 spp en Cornell): **cumplido** en ambas. En la escena mixta la imagen ruidosa casi no mejora
de 16 a 64 spp (26,73→27,19 dB) por los «fireflies» de cáusticas de vidrio/metal (sin recorte de luminancia, sin NEE a través
del vidrio): el PSNR lo dominan unos pocos píxeles muy brillantes. Las referencias tienen su propio ruido residual, que acota
el PSNR máximo alcanzable.

**Tiempo** (640×480 = 0,307 MP, 5 iteraciones, mediana de 5; tras calentamiento): clásica 1 hilo 1333 ms (4339 ms/MP), 2 hilos
675 ms (2199 ms/MP), 4 hilos 348 ms (1132 ms/MP), 8 hilos 248 ms (**809 ms/MP**); mixta 8 hilos 284 ms (925 ms/MP). Código
escalar con `exp`/`powf` por tap, sin optimizar. A 1080p (2,07 MP) serían ≈ 1,7 s en 8 hilos del i7 **(extrapolación lineal en
píxeles, no medida)**.

## 5. Coste de AOV

Memoria por píxel (acumulación; ID siempre `u32` — un `f16` no representa IDs exactos; 1080p = 2 073 600 px,
4K = 8 294 400 px; MB = 10⁶ B; log `aov.txt`):

| Pase | B/px f32 | B/px f16 | 1080p f32 | 1080p f16 | 4K f32 | 4K f16 |
|---|---|---|---|---|---|---|
| color (RGB) | 12 | 6 | 24,9 MB | 12,4 | 99,5 | 49,8 |
| albedo (RGB) | 12 | 6 | 24,9 | 12,4 | 99,5 | 49,8 |
| normal (XYZ) | 12 | 6 | 24,9 | 12,4 | 99,5 | 49,8 |
| profundidad | 4 | 2 | 8,3 | 4,1 | 33,2 | 16,6 |
| ID de objeto (u32) | 4 | 4 | 8,3 | 8,3 | 33,2 | 33,2 |
| AO | 4 | 2 | 8,3 | 4,1 | 33,2 | 16,6 |
| emisión (RGB) | 12 | 6 | 24,9 | 12,4 | 99,5 | 49,8 |
| **Total (7 pases)** | **60** | **32** | **124,4 MB** | **66,4** | **497,7** | **265,4** |

Más 4 B/px (f32) del acumulador Σlum² si se activa el denoiser. Conversión f32→f16 de un pase RGB 1080p: 3,57 ms (8 hilos),
7,76 ms (2 núcleos); error relativo máx. del redondeo 4,6·10⁻⁴.

**Efecto en muestras/s** (Cornell clásica, 8 hilos, mediana de 7 repeticiones intercaladas; cada fila vs «solo color»;
las diferencias de ±3 % están **dentro del ruido** medido, p. ej. «solo color» varía 5,23–6,10 en 640×480):

| Pases activos | 640×480 | 1080p | 4K |
|---|---|---|---|
| solo color | 5,898 Mm/s (ref.) | 8,148 | 8,048 |
| +albedo / +normal / +profundidad / +ID / +emisión / +varianza | +0,7 / +1,8 / +1,5 / +1,5 / +0,9 / +1,8 % | +0,5 / −2,1 / +0,9 / +1,4 / −1,2 / −1,6 % | −1,6 / +2,0 / +0,9 / −1,9 / −0,9 / +2,9 % |
| conjunto denoiser (albedo+normal+prof.+varianza) | +0,7 % | −1,8 % | +0,2 % |
| **+AO (1 rayo de sombra extra/muestra)** | **−9,6 %** | **−10,1 %** | **−11,8 %** |
| todos los pases | −11,8 % | −13,2 % | −11,6 % |

Con 2 núcleos (`aov-taskset01.txt`) el patrón es el mismo (AO −6,7…−13,4 %; conjunto denoiser −4,9…+1,2 %; todos −9,1…−14,4 %).
**Conclusión:** los pases «gratuitos» (primer impacto) escriben una vez por muestra y el camino domina: su efecto en rendimiento
no es distinguible del ruido (≤ ~3 %); el coste real es **memoria** (y el AO, que traza rayos extra). Este experimento no
mide saturación de ancho de banda con tamaños mayores que la caché más allá de 4K, ni dispositivos con memoria lenta (Celeron/ARM).

**Recomendación de pases por defecto:** *color* siempre (f32 acumulado); activar por defecto solo lo que el denoiser necesita
—**albedo + normal (+ profundidad)**, 28 B/px f32 (≈ 58 MB a 1080p, 232 MB a 4K) o 14 B/px con f16 al guardar, más la varianza si se
quiere la guía por ruido—; **ID, AO y emisión bajo petición** (el AO cuesta ≈ 10 % de muestras/s; ID/emisión son baratos en tiempo
pero 8–25 MB/pase a 1080p). En dispositivos con poca RAM, almacenar los pases auxiliares como f16 (mitad de memoria) y acumular
color en f32.

## 6. OIDN (Intel Open Image Denoise) — evaluación opcional solo PC

- **Licencia:** Apache-2.0 (API GitHub del repositorio `RenderKit/oidn`: `Apache-2.0`; `LICENSE.txt` del paquete). Compatible con
  GPL-3.0 (el proyecto es GPL-3.0-only). Incluye un fichero de licencias de terceros (oneTBB, DPC++); los pesos del filtro RT vienen
  en el paquete (README del repo: `OIDN_FILTER_RT` incluye los pesos entrenados). **No se ha revisado jurídicamente** la licencia de los
  pesos/datos de entrenamiento más allá de lo que declaran LICENSE y README.
- **Instalación:** `pacman -Si openimagedenoise` existe (2.5.1-1, Apache-2.0, descarga 54 MiB, instalado 247 MiB) pero **no se pudo
  instalar** con el gestor de paquetes: `sudo` pide contraseña (no se piden contraseñas). Alternativa usada: **binario oficial de la
  release v2.5.1 de GitHub** (`oidn-2.5.1.x86_64.linux.tar.gz`, 66,6 MB) extraído en un directorio temporal y ejecutado con
  `LD_LIBRARY_PATH`. No hay binario Android en las releases ⇒ **no evaluado en Android**.
- **Tamaño** (versión CPU): `libOpenImageDenoise_core.so` 49 MB (incluye pesos) + `device_cpu` 0,7 MB + API 0,12 MB + `libtbb` 4,3 MB
  ≈ **54 MB** adicionales; los backends CUDA/HIP/SYCL del tarball suman decenas de MB más y no harían falta. Memoria de trabajo a
  640×480 (CPU): 180,7 MB; (CUDA) 90,3 MB.
- **Cómo se enlazaría:** API C (`oidnNewDevice/NewFilter("RT")`, buffers color/albedo/normal) cargada con `dlopen`/`libloading` o
  como feature opcional de un crate `atlas-denoise-oidn`; nunca obligatorio. **No se ha implementado ni probado el enlace
  dinámico** en este spike (solo se ejecutó el CLI `oidnDenoise` sobre ficheros PFM).
- **Comparativa en las mismas imágenes** (640×480, color+albedo+normal HDR; filtro `RT` por defecto, mismo cálculo de PSNR/SSIM contra
  la misma referencia; log `oidn-compare.txt`; la guía de albedo/normal es la nuestra, promediada, no ruido-libre):

| Escena, spp | Ruidosa | à-trous (propio) | OIDN CPU | OIDN CUDA (RTX 3060) |
|---|---|---|---|---|
| Clásica 16 | 28,49 dB / 0,6496 | 40,61 / 0,9791 | **44,41 / 0,9927** | 44,39 / 0,9927 |
| Clásica 64 | 34,32 / 0,8205 | 44,14 / 0,9875 | **46,92 / 0,9938** | 46,89 / 0,9938 |
| Mixta 16 | 26,81 / 0,6641 | 34,47 / 0,9222 | **37,33 / 0,9340** | 37,34 / 0,9340 |
| Mixta 64 | 27,24 / 0,7165 | 36,13 / 0,9283 | **38,33 / 0,9357** | 38,33 / 0,9356 |

  (PSNR dB / SSIM; los valores del à-trous aquí provienen de la imagen exportada de la semilla 1, por eso difieren décimas de las medias de §4.)
  Tiempo a 640×480: OIDN **CPU 192–204 ms** (8 hilos, mediana ≈ 193 ms de 5) y **≈ 357 ms con 2 núcleos** (`taskset -c 0,1 --threads 2`),
  frente a nuestro à-trous 248 ms (8 hilos) / 675 ms (2 hilos); OIDN CUDA ≈ 7–43 ms por inferencia en las 5 repeticiones (la primera, con inicialización, 0,14–1,4 s). Es decir, OIDN CPU es más rápido **y** gana 2,2–3,8 dB de PSNR en estas imágenes. Esto es una prueba con dos escenas
  sintéticas y el à-trous con parámetros ajustados a ellas; no es una evaluación general.
- **Recomendación:** mantener el à-trous propio como referencia y para Android/CPU débiles (sin dependencia, ≈ 0 MB); ofrecer OIDN como
  opción **opcional solo en PC** (carga dinámica), dado el margen de calidad (+2–4 dB) medido.

## 7. Compilación multiplataforma (solo build; **no se ejecutó nada en Android**)

Se compila el crate completo (lib + bin `bench`, enlazado con el clang del NDK 28.2.13676358, API 26) con `--locked --release`:

| Destino | Comando | Resultado | Artefacto |
|---|---|---|---|
| `aarch64-linux-android` | `cargo build --release --locked --target aarch64-linux-android` | **OK** (exit 0) | `bench` ELF aarch64, 1 120 000 B |
| `armv7-linux-androideabi` | `… --target armv7-linux-androideabi` | **OK** (exit 0) | `bench` ELF ARM EABI5, 865 592 B |
| `x86_64-pc-windows-msvc` | `cargo xwin build --release --locked --target x86_64-pc-windows-msvc` | **OK** (exit 0) | `bench.exe` PE32+, 726 528 B |

Logs y estado en `hito0-cpu-data/build-*.txt`. **Importante:** los binarios Android **no se ejecutaron** (no hay dispositivo
Android ni emulador usados), por lo que no hay ninguna cifra de rendimiento, corrección en ARM ni térmica en móviles; lo único
verificado es que compila y enlaza. Tampoco se ejecutó el `.exe` de Windows. `rayon` pasa a hilos del SO en Android sin tratamiento especial
(no se probó la política de núcleos big.LITTLE).

## 8. Limitaciones conocidas

- Una sola CPU de sobremesa (4C/8T), con carga ajena durante las mediciones; sin repetir en máquina vacía; sin Celeron N4020 ni
  Android real. Las cifras de «2 núcleos» son un i7 limitado por `taskset`.
- Trazado escalar de rayo único: sin SIMD, sin BVH4/8, sin paquetes; sin ordenación de rayos. No se ha explorado qué parte de la brecha
  de rendimiento recuperaría cada optimización.
- Escenas: la «sopa» de BVH es sintética; la Cornell clásica solo tiene 36 triángulos (el coste lo dominan los rebotes, no el BVH).
- Material «plástico» no conserva energía a incidencia rasante (+14,8 % medido); GGX sin compensación de dispersión múltiple.
  Sin transmisión rugosa, sin sombra a través de vidrio (cáusticas ruidosas), sin HDRI con muestreo por importancia (el entorno se
  muestrea con coseno), sin texturas/UV, sin instancias. Sombreado plano salvo esferas (normal analítica).
- Denoiser: parámetros afinados sobre las mismas escenas (semilla aparte); sin pruebas con texturas, movimiento ni profundidad de
  campo; entradas de albedo/normal para vidrio y metal son simplificadas (vidrio = albedo 1).
- El AOV mide acumulación f32; el f16 solo se evaluó como coste de memoria y de conversión, no como acumulación.
- Código `unsafe` en la película (escrituras en filas disjuntas por franja) y en la travesía (acceso sin límites): válido en un spike.
- OIDN: ejecutado como CLI con un tarball oficial, no instalado con el gestor del sistema, no enlazado dinámicamente desde Rust, no en Android.

## 9. Cómo reproducir (comandos exactos, desde la raíz del repo)

```bash
# Todo (compila y deja los logs en docs/spikes/hito0-cpu-data/; ~1 h en esta máquina por la referencia de 4096 spp)
spikes/pt-cpu/run-all.sh
# Compilaciones cruzadas (build-only); requiere NDK en ~/Android/Sdk/ndk/28.2.13676358, targets de rustup y cargo-xwin
spikes/pt-cpu/cross-build.sh
# OIDN: extraer oidn-2.5.1.x86_64.linux.tar.gz (https://github.com/RenderKit/oidn/releases/tag/v2.5.1) y pasar su directorio
spikes/pt-cpu/oidn-compare.sh /ruta/a/oidn-2.5.1.x86_64.linux
```

Comandos individuales (todos con `flock /tmp/atlas3d-heavy.lock nice -n 10` delante en la ejecución real):

```bash
cargo build --release --manifest-path spikes/pt-cpu/Cargo.toml
B=spikes/pt-cpu/target/release/bench
$B validate threads=8                                             # §3.1, determinismo
$B bvh tris=1000000 threads=1,2,4,8 reps=5                        # §2 (también tris=100000)
taskset -c 0,1 $B bvh tris=1000000 threads=2 reps=5               # §2, 2 núcleos
$B pt scene=classic w=640 h=480 spp=256 threads=1,2,4,8 reps=3    # §3.2 (scene=mixed para la otra)
taskset -c 0,1 $B pt scene=classic w=640 h=480 spp=256 threads=2 reps=3
$B cancel threads=8 trials=30                                     # §3.3
$B denoise scene=classic w=640 h=480 ref_spp=4096 spps=16,64 seeds=5 threads=8 out=spikes/pt-cpu/out export=1   # §4
$B aov threads=8 reps=7                                           # §5
```

Reconstruir la figura `denoise-comparison.png` (ruidosa 16 spp / à-trous / OIDN / referencia; arriba clásica, abajo mixta) requiere
las salidas de `export=1` y `oidn-compare.sh`.

![Comparativa de denoise](hito0-cpu-data/denoise-comparison.png)
