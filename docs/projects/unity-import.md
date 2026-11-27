# Importación de proyectos Unity (#71)

Proyectos → **Importar proyecto Unity…** → seleccionar el `scene.json` del proyecto. También disponible en F3. Se crea una copia nueva con sufijo `Rust`; repetir la importación crea otro nombre. La escena abierta no se reemplaza. Abrir la tarjeta nueva para editarla.

Escritorio usa el selector de archivos existente. Android usa el navegador interno: la carpeta completa debe estar en almacenamiento accesible para la aplicación, con sus recursos junto a `scene.json`. No se ha probado en un dispositivo Android físico ni en Windows.

## Conversión actual

- `SceneData.version = 1`; fps y rango de fotogramas (acotados a 1–240 fps y ±1.000.000 frames).
- Posición global, rotación Euler Unity YXZ, escala, visibilidad, bloqueo y grupo de selección. Unity guarda estos objetos sin enlaces de padre; el grupo no se interpreta como padre.
- Metros sin reescalado y conversión de ejes `(x,y,z) → (x,z,y)`.
- AMSH versiones 1–4: vértices, polígonos, índices y UV por esquina. Se valida el resto del archivo; suavizado/subdivisión, costuras y formas se conservan sin aplicar.
- Claves de posición, rotación quaternion y escala, con máscara `skip`. Valores de los fotogramas convertidos a curvas Rust; interpolación linear/constant. Otras interpolaciones se aproximan a lineal, y la interpolación Euler de rotación puede diferir de la quaternion de Unity. Se informa de ambas diferencias.
- Color RGBA, metallic, `roughness = 1 - smoothness`, emisión y opacidad. Texturas base, normal y emisión remapeadas a rutas relativas portátiles.
- Modelos GLB/glTF mediante el importador existente de Rust: nodos, jerarquía representable, geometría y materiales. Los recursos relativos pueden usar `..` si permanecen dentro de la copia. Se conservan las limitaciones del importador: unión de primitivas con primer material y sin reconstrucción completa de rigs. Los overrides `mats` de Unity no se aplican.

Los objetos sin AMSH ni modelo GLB/glTF convertible quedan como vacíos con su transformación. Esto incluye primitivas sin malla guardada, cámaras, luces y tipos procedurales. Otros modelos, medios, audio, ajustes de entorno/cámara, animación de huesos/morphs, NLA, restricciones, física, efectos y restantes campos no se reconstruyen. Cada campo presente sin conversión se enumera en `unity-import-report.txt`; los dos primeros avisos también se muestran al importar.

Todos los archivos originales se copian, manteniendo su estructura en `unity-source/`, incluidos modelos, texturas, medios y snapshots. Las copias `versiones/`, backups y snapshots se conservan como archivos fuente, **no como historial Rust**. Los archivos `.atlas` siguen usando su cargador habitual.

## Seguridad y pruebas

Límites: 64 MiB por archivo, 512 MiB por proyecto, 10.000 entradas, profundidad de carpetas 24, arrays JSON hasta 10.000 y geometría de modelos hasta 1.000.000 vértices instanciados. Se rechazan enlaces simbólicos, archivos especiales, rutas absolutas y referencias que escapan de la copia. Un error elimina la importación incompleta; nunca reutiliza un proyecto existente.

Fixtures sintéticos cubren AMSH binario y truncamientos, ejes/unidades, UV, claves, recursos, igualdad byte a byte del original, reintentos, guardado/reapertura, jerarquía glTF, materiales, recursos relativos con `..` y rechazo de escapes, entrada dañada o recursos ausentes. Ningún archivo de modelos del usuario forma parte de estas pruebas o capturas.

Prueba visual reproducible con el harness existente, usando una carpeta sintética:

```sh
ATLAS_SHOT=/tmp/unity-import.png ATLAS_LANG=es ATLAS_SETUP=unity-import ATLAS_UNITY_FIXTURE=/ruta/fixture cargo run -p atlas3d --bin atlas3d
# ATLAS_SETUP=unity-home muestra la tarjeta y el botón de importación.
```

El harness importa a su almacenamiento temporal, comprueba que aparece un proyecto nuevo con geometría e informe y lo reabre. Capturas tomadas en Linux; la selección nativa del archivo no se automatizó.

![Copia importada con geometría sintética y avisos](unity-import-scene-es.png)

![Acción de importación y dos copias distintas](unity-import-home-es.png)

Validación final: `cargo test --workspace` (436 atlas-core + 24 atlas3d; 0 fallos; doctests 0 + 0 correctos) y `cargo clippy --workspace --all-targets -- -D warnings` sin avisos. Revisión independiente Muse Spark 1.2 contributor en d92b6fe: 9/10, deducción Lean −1. Sus observaciones se corrigieron después: publicación compatible con Windows, URIs relativos contenidos y avisos visibles. Las correcciones y el harness se comprobaron localmente; no se encargó una segunda revisión.
