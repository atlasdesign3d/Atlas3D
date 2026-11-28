# Materiales realistas (issue #94)

`before.png` / `after.png`: capturas reales de la app (`ATLAS_SETUP=realistic-before` y `realistic`, Material Preview, cielo activado).
Misma escena y mismos colores; "después" usa los presets Vidrio, Agua, Piel, Cera, Jade, Metal cepillado, Barniz de coche y Terciopelo.

Límites: la refracción no deforma lo que hay detrás (solo el cielo refractado y desenfocado); subsurface es una aproximación (envoltura de luz + translucidez), sin mapa de grosor; GLB no exporta mapas PBR empaquetados ni subsurface (no hay extensión KHR ratificada).
No se ha probado en móvil real.
