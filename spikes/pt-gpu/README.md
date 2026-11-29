# Hito 0: GPU experimental

Workspace aislado; no se integra en la aplicación. Ejecutar desde la raíz del repositorio.

```sh
flock /tmp/atlas3d-heavy.lock nice -n 10 cargo build --release --locked --manifest-path spikes/pt-gpu/Cargo.toml
spikes/pt-gpu/target/release/atlas-pt-gpu-spike probe
SPIKE_BACKEND=gl spikes/pt-gpu/target/release/atlas-pt-gpu-spike probe
SPIKE_BACKEND=none spikes/pt-gpu/target/release/atlas-pt-gpu-spike probe
flock /tmp/atlas3d-heavy.lock nice -n 10 cargo build --release --locked --manifest-path spikes/pt-gpu/coexist/Cargo.toml
spikes/pt-gpu/measure-runtime.sh
spikes/pt-gpu/cross-build.sh
spikes/pt-gpu/measure-size.sh
```

`intersect N`: BVH propio, partición por mediana del eje más largo; hojas ≤4;
4096 rayos de semilla fija, primera pasada fría y tres calientes; validación de
1000 rayos contra fuerza bruta CPU. Distancias en unidades de escena;
tolerancia `1e-4 + 1e-5 * abs(t_cpu)`, coincidencia hit/miss obligatoria.
El tiempo incluye submit, espera, copia y map; excluye subida de escena,
compilación de shader y construcción de BVH. No es un temporizador GPU puro.
La pila tiene 64 entradas; suficiente para estos árboles balanceados.

`pt`: Cornell vacía analítica, Z arriba, cinco paredes (frontal abierto), luz
cuadrada emisiva, muestreo coseno difuso, seis rebotes; sin NEE, MIS ni
ruleta rusa. 640×480, 256 spp, pasos de una muestra con espera. La pared y
la luz son analíticas: este kernel no mide recorrido BVH. `output/cornell.ppm`
es una vista con raíz cuadrada y recorte, no AgX ni referencia de color.
CPU propia, mismos seeds: compara 1000 píxeles distribuidos, no imagen
completa ni SSIM. No representa un motor de producción ni la escena CPU
que está elaborando otro agente.

`SPIKE_CANCEL_MS=10 ... pt`: un hilo pide cancelar después de 10 ms;
comprueba el canal entre despachos y registra tiempo petición→observación.
No aborta un despacho en vuelo.

Coexistencia: eframe 0.37/glow, tres segundos de base, diez renders consecutivos en hilo separado (incluyen inicialización y referencia CPU),
lectura final del PPM y textura egui, tres segundos después. Los intervalos
son entre llamadas a UI (incluyen compositor/vsync y arranque), no queries
GPU. La carga base son 1000 círculos; no es el viewport 3D de ATLAS. La
métrica de carga de textura mide preparar/encolar en CPU; la subida GL real
se ejecuta después por egui. `pt` debe pasarse a la app de coexistencia.

Tamaños: app consola sin GPU frente al ejecutable completo del spike.
No estima el incremento exacto de ATLAS al enlazar dependencias compartidas.
Cada compilación de tamaño usa directorio target nuevo; registro de crates,
descargas y caché de páginas del SO calientes. No se borra caché del sistema
ni se modifican controladores. El tiempo excluye esperar al lock.

Las compilaciones Android/MSVC solo generan binarios, no los ejecutan.
