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
