# Android: compilación de distribución y firma

## Qué produce CI (`.github/workflows/ci.yml`)

| Trabajo | Artefacto | Perfil | Depurable | Firma | ¿Se publica? |
|---|---|---|---|---|---|
| `android-debug` | `ATLAS3D-Android-DEBUG-interno` → `ATLAS3D-<versión>-DEBUG-interno-NO-DISTRIBUIR.apk` | `dev` (opt-level 1 en el código de ATLAS) | sí | clave de depuración **nueva en cada ejecución** | **nunca** |
| `android-release` | `ATLAS3D-Android-release` → `ATLAS3D-<versión>-Android.apk` + `SHA256SUMS.txt` | `release` (opt-level 3, LTO fat, 1 codegen unit, `panic=abort`, sin símbolos) | **no** | **clave oficial** (secretos) | sí, con `release.yml` |

Los dos APK pasan `scripts/verify-apk.sh`, que comprueba:
- el identificador `com.atlasdesign3d.atlas3d` y la versión de `Cargo.toml`;
- si es depurable o no, según el tipo;
- la firma (`apksigner verify`) y que un release no lleve la clave «Android Debug»;
- el certificado oficial, si está fijado;
- las bibliotecas nativas arm64-v8a y armeabi-v7a, sin información de depuración en el release;
- la orientación solo horizontal.

**Sin los secretos**, `android-release` compila y verifica igualmente el APK release. Para ello lo firma con una clave creada solo para esa ejecución, que se borra al terminar. **No sube nada**: deja un aviso en el resumen de la ejecución, y `release.yml` se niega a publicar.

## Configuración pendiente (la hace el dueño, una sola vez)

1. **Elegir la clave oficial.** No está en el repositorio y nunca debe estarlo. Hay dos opciones; la decisión es del dueño:
   - **Reutilizar** la clave de la versión Unity (`atlas3d.keystore`, alias `atlas3d`, la misma contraseña para el almacén y la clave). Es la misma identidad de desarrollador, aunque sea otra app (`org.atlas3d.unity`).
   - **Crear una nueva** en el ordenador del dueño (nunca en el chat ni en un servicio externo):
     ```bash
     keytool -genkeypair -keystore atlas3d-rust.keystore -alias atlas3d -keyalg RSA -keysize 4096 -validity 10000
     ```
     Debe tener **una sola clave**, con la **misma contraseña** para el almacén y para la clave (`cargo-apk` usa una sola contraseña).
2. **Guardar copias de seguridad** del archivo `.keystore` y de su contraseña en dos sitios seguros. **Si se pierden, no se podrá volver a publicar ninguna actualización** de esta app.
3. **Convertirla a base64** en el mismo ordenador:
   ```bash
   base64 -w0 atlas3d-rust.keystore > keystore.b64
   ```
4. **Crear los secretos** en GitHub → `atlasdesign3d/Atlas3D` → Settings → Secrets and variables → Actions → **Secrets**:
   - `ANDROID_KEYSTORE_BASE64`: el contenido de `keystore.b64`.
   - `ANDROID_KEYSTORE_PASSWORD`: la contraseña.
5. **Lanzar CI** (un push o un PR). En el paso «Verify release APK» aparece:
   `Signer #1 certificate SHA-256 digest: <64 caracteres>`.
6. **Fijar ese valor** como **variable** (no secreto) en la misma página, pestaña **Variables**:
   - `ANDROID_RELEASE_CERT_SHA256`: los 64 caracteres.

   A partir de ahí, CI y `release.yml` rechazan cualquier APK firmado con otra clave.
7. **Opcional:** `DESCARGAS_TOKEN` (un token de acceso con permisos *Contents: read/write*, solo sobre `Daniel25r/atlas3d-descargas`), para que `release.yml` publique directamente en el repositorio de descargas.

## Aviso a los usuarios (una sola vez)

Hasta la 0.3.37, cada APK publicado se firmaba con una clave de depuración distinta (comprobado: 0.3.32 y 0.3.34 tienen certificados diferentes). El primer APK oficial **no se puede instalar encima** de esos: hay que desinstalar la versión anterior. Antes, conviene **exportar los proyectos**, porque se guardan dentro de la app. Después, todas las actualizaciones se instalarán encima sin perder nada.

## Publicar una versión

Haz que la rama `descargas` apunte al commit que quieres publicar y súbela. También puedes lanzar «Release» a mano con el SHA del commit. Solo se publica si ese commit tiene una ejecución de CI correcta con el APK release oficial.
