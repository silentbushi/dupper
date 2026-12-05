# Dupper

Dupper organiza una biblioteca grande de fotos y videos, local o en un NAS. Tiene app de escritorio para Windows, app de Android, servidor para el NAS y una CLI.

- **Duplicados**: encuentra copias exactas (BLAKE3) y fotos y videos casi iguales (pHash), aunque estén redimensionados, recomprimidos o en otro formato. Elige qué copia conservar con reglas, y lo borrado va a una cuarentena que se puede deshacer.
- **Renombrar y organizar**: plantillas con la fecha de captura, la cámara, una secuencia o el nombre original, y carpetas como `{fecha:%Y}/{fecha:%m}`. Se puede deshacer.
- **Personas y personajes**: detecta caras en fotos y videos y las agrupa por persona para ponerles nombre. Los dibujos y el anime van aparte, agrupados por personaje.
- **Búsqueda por contenido**: busca con frases en español («un perro en la playa») o con «más como esta». En los videos llega al fotograma exacto.
- **Biblioteca en el NAS**: un servidor en Docker guarda caras, índice, duplicados y cuarentena. El teléfono puede verla, buscar, nombrar, poner en cuarentena, descargar y compartir aunque el PC esté apagado, también desde fuera de casa por Tailscale.
- **Este teléfono**: el teléfono muestra sus fotos por mes, encuentra sus propios duplicados y manda las copias a la papelera de Android.

Formatos soportados: JPEG, PNG, WebP, HEIC/HEIF, RAW (DNG/ProRAW y otros), Live Photos, MP4/MOV (H.264, HEVC) y lo demás que entienda FFmpeg.

## Cómo encaja

```
 PC (Windows, GPU)                 NAS (Docker)                    Teléfono (Android)
 ┌──────────────────┐   HTTPS    ┌─────────────────────┐   HTTPS   ┌──────────────────┐
 │ app de escritorio │ ────────▶ │ dupper-server :8790 │ ◀──────── │ app de Android   │
 │ analiza caras e   │  sube     │ caras, índice,      │  ve, busca│ + fotos y        │
 │ índice en la GPU  │ resultados│ duplicados, cuaren- │  nombra   │ duplicados del   │
 └──────────────────┘            │ tena, miniaturas    │           │ propio teléfono  │
                                 └─────────────────────┘           └──────────────────┘
```

El análisis pesado (caras, índice de búsqueda, escaneo de duplicados) corre en el PC con DirectML y deja los resultados en el NAS. El NAS atiende al teléfono: búsqueda por texto en la CPU, miniaturas y video en streaming por partes. Cada dispositivo se empareja una vez con un código. La conexión es HTTPS con el certificado propio del servidor fijado en cada cliente, y cada dispositivo usa su propio token, que se puede revocar.

Sin un NAS, la app de escritorio funciona sola con su biblioteca local.

## Estructura

| Ruta | Qué es |
|---|---|
| `crates/dupper-core` | Escaneo, hashing, caché, journal de operaciones (deshacer), cuarentena |
| `crates/dupper-media` | Metadatos (EXIF, ffprobe), decodificación (HEIC/RAW), miniaturas, pHash |
| `crates/dupper-dedup` | Grupos de duplicados exactos y similares, reglas de selección |
| `crates/dupper-rename` | Plantillas de nombres y planes de renombrado |
| `crates/dupper-faces` | Base de caras y personas, agrupado (portable, sin GPU) |
| `crates/dupper-search` | Índice de búsqueda por contenido (portable) |
| `crates/dupper-ml` | ONNX Runtime: InsightFace, modelos de anime (deepghs) y SigLIP 2 |
| `crates/dupper-server` | Servidor de la biblioteca para el NAS (axum + rustls) y su `Dockerfile` |
| `crates/dupper-remote` | Cliente del servidor, usado por el PC y la CLI |
| `crates/dupper-cli` | CLI `dupper` |
| `app/` | App de escritorio (Tauri 2 + React + TypeScript) |
| `mobile/` | App de Android (Tauri Mobile + React; plugin Kotlin para la galería) |
| `scripts/` | `fetch-ffmpeg.ps1` (FFmpeg para el instalador), `deploy-nas.ps1` (despliegue al NAS) |
| `docs/plans/` | Documentos de diseño y estado de cada fase |

## Compilar

Requisitos: Rust estable (edición 2024) y Node.js. Para Android hacen falta además el SDK, el NDK 30 y el target `aarch64-linux-android`.

```powershell
# Pruebas y lint de todo el workspace
cargo test --workspace
cargo clippy --workspace

# App de escritorio (instalador MSI en target\release\bundle\msi)
scripts/fetch-ffmpeg.ps1
cd app; npm install; npm run tauri build

# App de Android (APK firmado; la clave vive fuera del repo)
cd mobile; npm install
$env:NDK_HOME = "<ruta al NDK 30>"
npx tauri android build --apk --target aarch64

# Servidor del NAS: compila la imagen y recrea el contenedor por la API de Portainer
$env:DUPPER_PORTAINER_TOKEN = '…'; scripts/deploy-nas.ps1
```

Los modelos (InsightFace, deepghs, SigLIP 2) se descargan la primera vez que se usan. Están fijados a versiones exactas y se comprueban por SHA-256. No van en el instalador.

## CLI

```powershell
dupper scan Z:\Fotos --similar -o reporte.json   # duplicados (solo lectura)
dupper rename Z:\Fotos --plantilla "{fecha:%Y-%m-%d_%H%M%S}" --carpetas "{fecha:%Y}"
dupper faces Z:\Fotos                            # caras y agrupado
dupper buscar Z:\Fotos --texto "un perro en la playa"   # índice y búsqueda
dupper nas estado                                # también: emparejar, subir, buscar
```

Los comandos de la CLI no borran ni mueven nada. Las acciones que cambian archivos se hacen desde la app, que permite deshacerlas.

## Privacidad

Todo se procesa en tus equipos. Lo único que sale a internet es la descarga de los modelos. La telemetría de ONNX Runtime está desactivada, y el acceso desde fuera de casa va por Tailscale.

## Licencias de terceros

- Los modelos preentrenados de InsightFace son solo para uso no comercial o de investigación.
- SigLIP 2 es Apache 2.0.
- El instalador incluye FFmpeg (GPL) y sus avisos de licencia.
