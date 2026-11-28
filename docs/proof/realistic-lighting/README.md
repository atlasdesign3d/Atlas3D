# Issue 95: iluminación realista (versión 0.3.6)

Todo es opcional y está apagado por defecto (Render → Look → Iluminación en tiempo real). Calidad Baja/Media/Alta compartida con las sombras existentes.

- **Sombras suaves por tamaño de luz** (PCSS): penumbra que crece con la distancia al oclusor; `Light size` en grados (0 = filtro 3×3 antiguo). Por defecto 1.5°.
- **Sombras de contacto**: rayos cortos en pantalla hacia la luz con sombra.
- **Reflejos en pantalla (SSR)**: raymarch en el buffer de profundidad con refinado binario; peso tipo Fresnel (sin G-buffer no se conoce la rugosidad). Si el rayo sale de pantalla se conserva el reflejo del cielo/panorama que ya calcula el material.
- **Luz rebotada (SSGI)** a media resolución, filtrada con conciencia de profundidad.
- **Niebla volumétrica** que lee el mapa de sombras de la luz principal (haces visibles) con fase Henyey-Greenstein.

Los nuevos shaders se validan con glslangValidator (GL 3.3 y GLES 3.0) en el test existente.

## Pruebas
`cargo test -p atlas3d --features gpu-proof realtime_lighting_gpu_proof -- --ignored --nocapture` renderiza en GL y GLES (EGL offscreen) y comprueba que cada efecto cambia píxeles, sin errores GL y con SSR determinista. `sheet.png`: antes, SSR, contacto, rebote, niebla, todo junto. Tiempos 640×360 con lectura: 5–12 ms (RTX 3060, no es una medida móvil).

## Límites
- No hecho: sombras de foco/punto (cubemap), cascadas del sol y luces de área; solo hay un mapa de sombras (la luz principal).
- SSR/SSGI/contacto solo ven lo que hay en pantalla. Sin G-buffer, SSR no distingue materiales brillantes de mates (usa Fresnel).
- Niebla volumétrica a resolución completa con ruido de jitter; en móvil usar Baja o apagarla.
- No medido en dispositivo Android.
