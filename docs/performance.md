# Rendimiento en equipos modestos

Notas de la entrega «Rendimiento en hardware débil» (issue #103).

## Qué cambia con cada nivel de calidad

Un solo sitio decide todo: `atlas_core::perf::Profile` (`crates/atlas-core/src/perf.rs`).
Cada nivel fija estos límites y la vista los lee de ahí; los renders (imagen, GIF, MP4) **nunca** los usan.

| | Tostadora | Ligero | Equilibrado | Avanzado |
|---|---|---|---|---|
| Resolución de la vista | 55 % | 75 % | 100 % | 100 % |
| Resolución automática si va lento | sí | sí | sí | no |
| Resolución mientras se mueve la cámara | 50 % | 70 % | 85 % | 100 % |
| Objetos pesados como cajas al mover la cámara (más de) | 150 k tri | 400 k tri | 1,5 M tri | sin límite |
| Suavizado de bordes de la ventana (MSAA) | 0 | 2x | 4x | 4x |
| Calidad máxima de sombras/efectos | baja | baja | media | la elegida |
| Resolución del desenfoque (bloom…) | 50 % | 50 % | 100 % | 100 % |
| Sombras, oclusión ambiental, rayos de luz, profundidad de campo, lluvia, suciedad de lente, grano, aberración | no | sí | sí | sí |
| Distancia máxima de sombras | 10 | 20 | 60 | 200 |
| Partículas en la vista | no | sí | sí | sí |
| Límite de FPS | 30 | sin límite | sin límite | sin límite |

Los efectos realistas nuevos (#98, #99, #102) se apagan en Tostadora con `ProfileSettings::limit_look`
(un único punto: basta con añadir su interruptor ahí) y se limitan en calidad en Ligero y Equilibrado.

## Modo automático

«Automático» (por defecto) elige el nivel según el equipo: memoria, núcleos y nombre de la gráfica
(`Profile::detect_pc`). Un Celeron N4020 con UHD 600 y 4 GB sale en Tostadora; un i5 de 6.ª generación
con HD 520 y poca VRAM, en Ligero; una gráfica dedicada, en Equilibrado. Si la vista sigue yendo
por debajo de 14 FPS durante 4 segundos con la resolución automática ya al mínimo, baja un nivel
(`AutoProfile`). Elegir un nivel a mano desactiva el automático.

El suavizado MSAA de la ventana se fija al crearla, así que el nivel elegido se guarda en
`window-msaa.txt` y se aplica la próxima vez que se abre el programa (la primera vez se estima por
memoria y núcleos). `ATLAS_MSAA=0|2|4` lo fuerza.

## Qué se ha optimizado en el dibujado

- **Culling por frustum**: los objetos fuera de pantalla (o de menos de un píxel) no se envían a la GPU
  (`viewcost::box_visible`). Sus búferes se mantienen para que no den tirones al volver.
- **Cajas LOD al mover la cámara**: por encima del presupuesto de triángulos del nivel, los objetos
  menos visibles se dibujan como una caja hasta que la cámara se para (`viewcost::plan_moving_lod`).
  Lo seleccionado y el modo edición nunca se sustituyen.
- **Resolución dinámica al mover la cámara**: la vista se dibuja más pequeña mientras se orbita y vuelve
  a plena nitidez a los 0,3 s.
- **Mapa de sombras reutilizado**: depende de la luz y de los objetos, no de la cámara, así que no se
  vuelve a dibujar al orbitar.
- **Menos trabajo por objeto**: ubicaciones de uniforms fuera del bucle; las copias de `Object` para
  dibujar ya no copian los pesos de piel ni los morph targets (`shared::Shared`, copy-on-write).
- **Límite de FPS** opcional (Preferencias → Rendimiento).
- **Estadísticas** (Mostrar FPS…): FPS, tiempo de app, preparación de la escena, tiempo de la gráfica
  (consulta de tiempo GL cuando el driver la tiene), triángulos dibujados / de la escena, objetos
  ocultos y cajas.

## Cómo medir

`ATLAS_BENCH=<fotogramas> ATLAS_SETUP=<escenas> atlas3d` mide el tiempo medio por fotograma sin esperar
a la pantalla y sale. Escenas de prueba (sin archivos de nadie): `heavy` (12 esferas, ≈ 600 000
triángulos), `many` (3000 objetos pequeños), `orbit` (gira la cámara en cada fotograma), `material`,
`profile-toaster|light|balanced|advanced`.

Para simular una gráfica débil sin tenerla: `LIBGL_ALWAYS_SOFTWARE=1 LP_NUM_THREADS=2` (Mesa llvmpipe).
Los resultados medidos están en la descripción del PR de la issue #103.
