# Dupper — Documento de diseño

Fecha: 2026-11-28
Estado: borrador para validar

## 1. Objetivo

Aplicación de escritorio (Windows primero) para:

1. **Deduplicar** fotos y videos en una carpeta local o de red (SMB/NAS): detectar duplicados exactos y casi-duplicados, compararlos lado a lado y borrar manual o automáticamente por reglas.
2. **Renombrar / organizar** archivos con plantillas basadas en metadatos (EXIF, fecha de creación del video, cámara, etc.).
3. **Reconocer caras** en imágenes y videos (solo en el PC principal con GPU NVIDIA), agrupar por persona y permitir nombrarlas.

No-objetivos (v1): sincronización en la nube, edición de fotos, servidor multiusuario.

### 1.1 Decisiones confirmadas

| Tema | Decisión |
|---|---|
| GPU | RTX 5090 (Blackwell, `sm_120`) → requiere **CUDA ≥ 12.8**, cuDNN 9.x, **ONNX Runtime ≥ 1.22** con build CUDA 12, TensorRT ≥ 10.8. Fijar estas versiones desde el día 1 |
| Módulos solo-PC | **Todo lo que necesite GPU**: reconocimiento facial, similitud semántica (CLIP), decodificación NVDEC |
| Futuro | **App Android de galería** → el core debe ser portable (sin dependencias de Tauri, Windows ni CUDA) |
| UI | React + TypeScript |
| Volumen | Miles de fotos, cientos de videos → escala modesta; prioridad = compatibilidad de formatos y seguridad, no micro-optimización |
| Formatos | JPEG, PNG, **HEIC/HEIF**, **RAW** (DNG/ProRAW de iPhone y otros), MOV/MP4 HEVC, Live Photos (HEIC + MOV) |

### 1.2 Reparto por plataforma

| Capacidad | PC Windows | Android (futuro) |
|---|---|---|
| Escaneo + duplicados exactos (BLAKE3) | ✅ | ✅ (mismo crate Rust) |
| Casi-duplicados por pHash (imagen y video) | ✅ | ✅ |
| Renombrado / organización | ✅ | ✅ |
| Lectura de metadatos (EXIF/HEIC/MOV) | ✅ | ✅ |
| Caras, CLIP, NVDEC | ✅ GPU | ❌ — consume los resultados calculados en el PC (exportados a la DB/sync) |

Para el código esto significa: los crates `dupper-core`, `dupper-media`, `dupper-dedup` y `dupper-rename` son Rust puro y portable; todo lo de GPU vive en `dupper-ml`, que solo compila para escritorio.

## 2. ¿Rust? Veredicto: sí, con dos matices

| Aspecto | Rust | Comentario |
|---|---|---|
| Escaneo de archivos / hashing en paralelo | Excelente | `rayon`, `walkdir`/`jwalk`, `blake3`, `xxhash` — saturas el disco/red sin esfuerzo |
| Uso de memoria y estabilidad en escaneos de millones de archivos | Excelente | Sin GC, sin pausas |
| Seguridad al borrar/mover archivos | Muy buena | El sistema de tipos ayuda a modelar "plan de borrado" vs "borrado ejecutado" |
| UI | Débil nativamente | **Matiz 1:** usar **Tauri 2** (backend Rust + frontend web). Resuelve la UI sin sacrificar el core |
| Machine learning (caras) | Aceptable | **Matiz 2:** ecosistema ML es Python-céntrico. Se resuelve con **ONNX Runtime** vía crate `ort` (CUDA/TensorRT). Plan B: sidecar Python con InsightFace |
| Decodificación de video | Buena | FFmpeg (CLI `ffmpeg`/`ffprobe` como sidecar o `ffmpeg-next`) |

Alternativas consideradas:
- **C# / .NET 9 + WinUI/Avalonia**: muy productivo en Windows, buen ONNX Runtime. Opción válida si prefieres C#; un poco más pesado y menos rendimiento bruto en hashing masivo.
- **Python + Qt**: prototipado rápido y mejor ecosistema ML, pero lento en escaneo masivo y empaquetado doloroso.

**Recomendación:** Rust (core) + Tauri 2 (shell) + React/TypeScript o Svelte (UI) + ONNX Runtime (ML) + SQLite (estado/caché).

## 3. Arquitectura

```
┌──────────────────────── Tauri app ────────────────────────┐
│  UI (React + TS + Tailwind + shadcn/ui)                    │
│   Escaneo │ Duplicados │ Renombrar │ Caras │ Ajustes        │
└───────────────▲───────────────────────────┬────────────────┘
                │ eventos (progreso)         │ comandos (IPC)
┌───────────────┴───────────────────────────▼────────────────┐
│ dupper-app (src-tauri): comandos, job manager, cancelación │
├────────────────────────────────────────────────────────────┤
│ dupper-dedup │ dupper-rename │ dupper-ml (feature "gpu")    │
├────────────────────────────────────────────────────────────┤
│ dupper-media: metadatos (EXIF/ffprobe), thumbnails,        │
│               pHash, extracción de frames                  │
├────────────────────────────────────────────────────────────┤
│ dupper-core: escaneo FS, hashing, DB (SQLite), journal de  │
│              operaciones (undo), config                    │
└────────────────────────────────────────────────────────────┘
        dupper-cli (mismo core, para scripts / pruebas)
```

### Camino a Android

Dos opciones, a decidir cuando llegue el momento:
- **Tauri 2 Mobile** (soporta Android): reutiliza la UI React casi tal cual. Lo más rápido.
- **App nativa Kotlin + Jetpack Compose** que llama al core Rust vía **UniFFI** (`dupper-ffi`). Mejor experiencia de galería (scroll fluido, MediaStore, permisos).

En ambos casos el core no cambia. En Android el acceso a archivos va por MediaStore/SAF en vez de rutas, así que `dupper-core` define un trait `FileSource` (listar, leer por rangos, mover, borrar) con implementaciones `LocalFs`, `SmbPath` (escritorio) y `MediaStore` (Android).

### Estructura del repo (Cargo workspace)

```
dupper/
├─ Cargo.toml                 # workspace
├─ crates/
│  ├─ dupper-core/            # [portable] scan, hash, db, journal, config, errores
│  ├─ dupper-media/           # [portable] metadatos, decode, phash, thumbnails
│  │                          #   traits: FrameExtractor, ImageDecoder (impl por plataforma)
│  ├─ dupper-dedup/           # [portable] pipeline de duplicados + reglas de auto-borrado
│  ├─ dupper-rename/          # [portable] motor de plantillas, preview, conflictos
│  ├─ dupper-ml/              # [solo escritorio] caras, CLIP, NVDEC (ONNX Runtime + CUDA)
│  ├─ dupper-ffi/             # [futuro] bindings UniFFI → Kotlin para Android
│  └─ dupper-cli/             # binario CLI
├─ app/                      # React + Vite + TS + Tailwind (src/)
│  └─ src-tauri/              # comandos Tauri, escaneo en segundo plano
├─ models/                    # modelos ONNX (no versionados, descarga en 1er uso)
└─ docs/
```

## 4. Módulo de duplicados

### 4.1 Duplicados exactos (pipeline por etapas, minimiza lecturas en NAS)

1. **Escaneo**: listar archivos (extensiones de imagen/video configurables), guardar `path, size, mtime` en SQLite.
2. **Agrupar por tamaño**: archivos con tamaño único se descartan (sin leer el contenido).
3. **Hash parcial**: xxh3 de primeros + últimos 64 KB. Descarta la mayoría de falsos candidatos.
4. **Hash completo**: BLAKE3 solo de los que siguen empatados.
5. **Caché**: si `path + size + mtime` no cambió, se reutiliza el hash → re-escaneos casi instantáneos.

### 4.2 Casi-duplicados (redimensionadas, recomprimidas, distinto formato)

- **Imágenes** (implementado, `dupper-media::image` + `dupper-dedup::similar`): decodificación con el crate `image` (PNG/JPEG/WebP/GIF/BMP/TIFF), HEIC/AVIF con FFmpeg, RAW con la vista previa JPEG embebida; orientación EXIF aplicada; pHash DCT de 64 bits sobre 32×32 gris (el mismo que en videos). Comparación por ventana de proporción ordenada (sin BK-tree: 28k imágenes se comparan en < 1 s).
  - Biblioteca real del NAS: 83 % PNG (salidas de ComfyUI/IA), 17 % JPG, sin HEIC/RAW; primera pasada 16 min (67 GB leídos), segunda 9 s.
  - Criterio calibrado: re-guardados/redimensionados/ampliaciones = 0–4; generaciones consecutivas de IA = 2–6 con dimensiones idénticas; ráfagas e img2img = 6+. Reglas: proporción ±2 %, distancia ≤ 4, **dos archivos sin pérdida (PNG…) con las mismas dimensiones deben ser idénticos (0)**, fechas EXIF de captura distintas ⇒ no son duplicados.
  - Resultado: 68 grupos de fotos similares (el primer umbral de 6 daba 105, con muchas generaciones de IA consecutivas).
  - Pendiente: HEIC y RAW no se han probado con archivos reales (solo AVIF vía FFmpeg y un RAW sintético).
- **Videos** (implementado, `dupper-media` + `dupper-dedup::similar`): `ffprobe` para resolución/duración/bitrate/códec; 9 fotogramas al 10 %…90 % (una llamada a `ffmpeg` por fotograma, 32×32 gris) y pHash DCT de 64 bits por fotograma; fotogramas planos/negros se ignoran.
  - Criterio, calibrado con la biblioteca real del NAS (1,918 videos): re-subidas = 0, recompresiones/cambios de resolución = 0–8 (10.4 en un clip de 27 min), generaciones de IA distintas a partir de la misma imagen = 11.8–17, videos sin relación = 24–38.
    - Duración ±max(1 s, 2 %), ≥ 5 fotogramas comparables, ≥ 75 % con distancia ≤ 18.
    - Media de los fotogramas coincidentes ≤ 11; **≤ 6 en clips de menos de 15 s** (las generaciones de IA se parecen mucho entre sí).
    - Sin encadenamiento: un video entra a un grupo solo si coincide con todos sus miembros (pares más cercanos primero).
  - Primera calibración (media ≤ 15, unión simple) produjo grupos encadenados de 9 y 11 clips de IA; con los valores actuales: 58 grupos similares, el mayor de 5, 1.35 GiB recuperables.
  - Los videos conectados (similares o copias exactas) forman un solo grupo; queda "exacto" si es exactamente un grupo exacto, "similar" si mezcla codificaciones. Cada archivo aparece una sola vez.
  - Los grupos similares nunca se auto-seleccionan; las reglas solo deciden cuál se recomienda conservar (mayor resolución → mayor bitrate → …).
  - Coste medido en el NAS: primera pasada 14 min para 1,918 videos (12 hilos), segunda 7 s gracias a la caché (tabla `videos`, versionada con `FINGERPRINT_VERSION`). Pendiente: acelerar la primera pasada (decodificación NVDEC, menos fotogramas en videos largos).
- Opcional fase posterior (solo PC): embeddings CLIP en GPU para "fotos similares" (ráfagas, recortes).
- Con miles de archivos, comparar todos contra todos (XOR de u64) cuesta milisegundos; el BK-tree es opcional.

### 4.1b Soporte de formatos

| Formato | Metadatos | Decodificación para pHash/miniatura |
|---|---|---|
| JPEG / PNG / WebP | `nom-exif` / `kamadak-exif` | crate `image` |
| HEIC / HEIF (iPhone) | `nom-exif` | `libheif-rs` (libheif + libde265 vía vcpkg en Windows) |
| RAW (DNG/ProRAW, CR2/CR3, NEF, ARW, RW2…) | `rawler` / `nom-exif` | **preview JPEG embebida** (rápido, sin revelar el RAW) con `rawler`; fallback a revelado completo |
| MOV / MP4 (H.264, HEVC, Dolby Vision) | `ffprobe` (PC) / `nom-exif` | `ffmpeg` en PC; `MediaMetadataRetriever` en Android |

- **Live Photos**: HEIC + MOV con el mismo `ContentIdentifier` se tratan como **una unidad** — se deduplican, renombran y borran juntos.
- **RAW + JPEG del mismo disparo** (mismo nombre base y hora): no son "duplicados a borrar"; se agrupan y marcan como pareja, no se ofrecen para auto-borrado.
- Archivos sidecar (`.xmp`, `.aae` de ediciones de iPhone) siguen al archivo principal.

### 4.3 Revisión y borrado

- Vista por grupos: miniaturas lado a lado, resolución, tamaño, fecha, ruta, EXIF, diferencia visual.
- **Reglas de auto-selección** (ordenables, el usuario elige prioridad):
  mayor resolución → mayor bitrate → tiene EXIF → fecha más antigua → carpeta preferida (p. ej. "conservar lo que esté en `\\NAS\Fotos\Originales`") → **nombre descriptivo**.
  - "Nombre descriptivo" (aprendido del primer escaneo real, 30k archivos en el NAS): conservar `shakira.mp4` frente a `VIDEO_1619501366747.mp4`; penalizar nombres tipo hash/ID (`fenKHnHcRESGtGYy`, `de85c942415340188abff5e7de485777`, timestamps), sufijos de copia (`-2`, ` (1)`, `_copy`) y prefijos de descargadores (`Snaptik.app_`, `video-www_facebook_com-`). Si empatan, el más corto.
- **Borrado seguro, nunca directo** (implementado en fase 1, `dupper-core::quarantine`):
  - Local y NAS por igual: mover a `<carpeta escaneada>\.dupper-trash\op-<id>\<ruta relativa>`. Es un *rename* en el mismo volumen (instantáneo, también en SMB). Se descartó la Papelera de Windows porque no existe en rutas de red y tener un solo mecanismo simplifica el deshacer.
  - Antes de mover se verifica que tamaño y fecha no cambiaron desde el escaneo; nunca se sobrescribe nada al restaurar.
  - El backend rechaza cualquier selección que borre todas las copias de un grupo.
  - Todo queda en un **journal** (`%LOCALAPPDATA%\Dupper\journal.db`, separado de la caché) → "Deshacer" y "Vaciar" (borrado definitivo) desde Historial. Pendiente: vaciado automático tras X días.
- Modo "dry-run" obligatorio antes de auto-borrado: muestra cuántos archivos y GB se liberarían.

### 4.4 Rendimiento en red

- Concurrencia separada: I/O de red 4–8 hilos (más satura SMB y empeora), CPU (pHash/decode) = núcleos.
- Lecturas secuenciales con buffer grande (1–4 MB).
- Reintentos ante desconexión del NAS, escaneo reanudable (estado por archivo en DB).

## 5. Módulo de renombrado / organización

Implementado en fase 4 (`dupper-rename`, portable; lectura de metadatos en `dupper-media::capture`).

- Plantillas: `{fecha:%Y-%m-%d_%H%M%S}_{camara}_{secuencia:03}_{original}` (la extensión se conserva), carpetas `{fecha:%Y}/{fecha:%m}` relativas a la carpeta elegida. `{secuencia}` numera por orden de captura dentro de cada carpeta de destino. Nombres saneados para Windows (caracteres prohibidos, nombres reservados, máx. 120 caracteres); los separadores que deja un campo vacío (sin cámara) se eliminan.
- Fuentes de fecha en orden: EXIF `DateTimeOriginal` → QuickTime (`com.apple.quicktime.creationdate` con hora local; si no, `creation_time` UTC convertido a hora local) → fecha en el nombre (`IMG_20230514_193201`, `PXL_…`, `Screenshot_2021-03-02-16-03-11`, `WhatsApp Image 2022-03-04 at 10.15.22`, marcas Unix de 13 dígitos) → mtime. Un nombre con solo el día toma la hora del mtime si coincide el día.
  - **Aprendido en el NAS:** los números de 10 dígitos son IDs de descarga (`1105492443.jpg`), no segundos Unix: se descartan. En una biblioteca de descargas/IA el 84 % solo tiene mtime (fecha de copia, miles de archivos en el mismo segundo) → opción **"Omitir archivos sin fecha real"**.
- Lectura barata: fotos = primeros 256 KB (HEIC/RAW/WebP buscan más adentro si hace falta) o la caché de la búsqueda de similares; videos = un `ffprobe` de etiquetas. Todo en caché (`captures`). En `Z:\zen` (30 k archivos): 2 min la primera vez, 11 s después.
- Unidades que se renombran juntas: mismo nombre en la misma carpeta → Live Photos (imagen + video), RAW + JPEG; sidecars `.xmp`/`.aae` (`IMG_1.xmp` y `IMG_1.HEIC.aae`). El archivo principal (RAW > HEIC > imagen > video) aporta fecha y cámara.
- Conflictos: sufijo `_2`, `_3`… o dejar el archivo; nunca sobrescribir. Un destino ocupado por otro archivo del lote que se mueve cuenta como libre; volver a aplicar la misma plantilla no cambia nada. El índice de carpetas se lee una vez en paralelo (el plan de 30 k archivos tarda ~0,4 s).
- Ejecución con journal (`OpKind::Rename`): orden que nunca pisa nada (cadenas e intercambios A↔B resueltos con un nombre temporal), cambios solo de mayúsculas en Windows, carpetas vaciadas eliminadas; deshacer con el mismo algoritmo. La caché de hashes/huellas sigue a los archivos renombrados (`HashCache::rename_paths`), así renombrar videos no obliga a recalcular sus huellas.
- CLI `dupper rename RUTA --plantilla … --carpetas … [--solo-con-fecha]`: solo vista previa; aplicar es desde la app (con deshacer).

## 6. Módulo de reconocimiento facial (solo PC con GPU)

Fases 5a (fotos) y 5b (videos) implementadas. Dos crates:

- `dupper-faces` (**portable**): `faces.db` (`%LOCALAPPDATA%\Dupper\faces.db`) con fotos analizadas, caras (caja y puntos normalizados, embedding 512-d, miniatura JPEG de 128 px), personas, y el agrupado. La futura app Android puede leer y nombrar sin GPU.
- `dupper-ml` (**solo escritorio**): ONNX Runtime 1.31 (`ort` 2.0.0-rc.15, enlazado estático; solo `DirectML.dll` acompaña al ejecutable).
  - **DirectML en vez de CUDA**: funciona en la RTX 5090 sin instalar CUDA/cuDNN (que no están en el PC); si DirectML no arranca o falla al compilar el grafo, todo corre en CPU. CUDA/TensorRT-RTX quedan como opción si algún día hace falta más velocidad.
  - Modelos InsightFace `buffalo_l` (descarga única de 275 MB desde la release oficial; se extraen `det_10g.onnx` y `w600k_r50.onnx`, verificados por SHA-256).
- **Pipeline** (`analyze_faces`): decodificación en el pool de E/S (máx. 2048 px, HEIC/RAW como en duplicados) → SCRFD 640×640 en GPU (umbral 0.5, NMS 0.4) → se guardan caras con confianza ≥ 0.6 y ≥ 40 px (máx. 20 por foto) → alineación de 5 puntos (similitud por mínimos cuadrados) → ArcFace por lotes de 32 caras de varias fotos → `faces.db` cada 64 fotos (cancelar conserva lo hecho). Caché por ruta+tamaño+mtime+`FACES_VERSION`; las fotos que ya no existen se olvidan.
  - **Aprendido**: `w600k_r50` está exportado con lote 1 (salida `[1, 512]`); DirectML falla con lotes mayores salvo que se fije la dimensión (`with_dimension_override("None", 32)`). Con eso: 32 caras en 16 ms en GPU (211 ms en CPU). Solo se permite un entorno de ONNX Runtime por proceso: el respaldo a CPU reutiliza el mismo.
  - Comprobación sin mirar fotos: cara vs. su reflejo horizontal → similitud mediana 0.94 en 188 fotos del NAS.
- **Resultado en `Z:\zen`**: 28,648 fotos en 16 min (30.7 fotos/s, limitado por la lectura del NAS como en duplicados; la GPU sobra), 0 errores, 16,951 caras en 13,170 fotos; segunda pasada instantánea.
- **Agrupado**: DBSCAN por similitud coseno (vecinas ≥ 0.5, ≥ 3 caras por grupo), y cada grupo se verifica: si más del 5 % de sus pares de caras no se parecen (< 0.3) se reagrupa por separado, primero exigiendo más vecinas por cara (las cadenas pasan por caras ambiguas y escasas; cada persona es una multitud densa) y si no basta, más parecido.
  - **Aprendido en el NAS**: DBSCAN solo, con cualquier umbral (0.5–0.65), dejaba un grupo de 5,000–7,600 caras con 24 % de pares sin relación (encadenado), mientras los demás grupos tenían 0–3 %. Con la verificación: 165 grupos (el mayor de 3,806 caras, ahora coherente), 6,009 caras sueltas, 3 s.
  - Además, quién es cada cara se decide en capas: asignación explícita del usuario → dueño del grupo (la persona con más caras asignadas en él, si son ≥ 3 o un tercio: una cara movida a mano no arrastra un grupo entero) → grupo sin nombre. Así, las fotos nuevas de alguien con nombre se suman solas y nombrar sobrevive a reagrupar.
- **UI (Personas)**: buscar caras en una carpeta (progreso, cancelar), grupos con y sin nombre, detalle con nombrar/renombrar (un nombre existente une los grupos), unir con…, ocultar, olvidar; seleccionar caras → "No es esta persona" (salen de todo agrupado) o "Mover a…"; doble clic abre la foto. Miniaturas por el protocolo `face://` desde la base de datos.
- **Dibujos y personajes de anime** (`FACES_VERSION` 2): cada imagen pasa primero por un clasificador dibujo/foto (deepghs `anime_real_cls`, mobilenetv3, 384 px). Las fotos siguen con SCRFD + ArcFace; los dibujos con el detector de caras de anime (deepghs `anime_face_detection` v1.4-s, YOLOv8) y **CCIP** (deepghs `ccip_onnx` caformer-24, 768-d) sobre un recorte de cabeza y hombros (el pelo y la ropa identifican al personaje). Modelos fijados a revisiones exactas de Hugging Face y verificados por SHA-256 (≈ 210 MB más).
  - **Aprendido en el NAS**: el 73 % de `Z:\zen` es dibujo; antes, ArcFace juntaba todas sus caras en un "persona" de 3,806 caras. El detector de anime también detecta caras realistas de IA (98 % de las fotos): para separar estilos sirve el clasificador, no el detector.
  - La métrica de CCIP es `(1 − coseno) / 2` (su modelo `model_metrics.onnx` de 1.6 KB lo confirma): umbral mismo/distinto personaje 0.178 = coseno 0.644, radio DBSCAN 0.129 = coseno 0.742. Se agrupa con el mismo DBSCAN + verificación que las personas (`ClusterParams::ANIME`).
  - Resultado: 20,899 dibujos, 32,500 caras de personajes → 75 grupos (73 muy coherentes, mediana al centro 0.90–0.96; 2 aún mezclados), muchas caras sueltas (personajes que salen una o dos veces); 8,608 caras reales → 138 grupos de personas, todos coherentes. Reanálisis completo 17 min; agrupado 28 s (lo domina la comparación de 32 k huellas de 768-d).
  - Personas y personajes nunca se mezclan: tipo por cara y por persona, nombres independientes, no se pueden unir ni mover entre tipos. UI con pestañas Personas / Personajes.
  - Western cartoons (Simpsons…): el clasificador los marca como dibujo; CCIP está entrenado con anime, sin medir aún con ese tipo de imágenes.
- Renombrar archivos (fase 4) y deshacer mueven también sus caras (`FaceStore::rename_paths`).
- **Caras en videos (5b, solo personas)** (`analyze_video_faces`, `VIDEO_FACES_VERSION` 2): un fotograma cada 2 s, máx. 40 por video (repartidos en los largos), a color y reducidos a 960 px, ya derechos (FFmpeg aplica la rotación del móvil). Hasta 60 s se decodifica una sola pasada; en los largos se busca cada fotograma, en tandas de 8 por proceso de FFmpeg con un hilo de decodificación cada una. Los videos dibujados (mediana del clasificador en 8 fotogramas) se omiten: los personajes salen solo de imágenes.
  - Cada cara de cada fotograma se embebe; las del mismo video se unen por cadenas de similitud ≥ 0.4 (de perfil a frontal a otro perfil), y cada persona queda una vez por video con su cara más típica (la más parecida al resto) y el momento en que sale. Con ≥ 8 fotogramas, una cara vista una sola vez se descarta (borrosa o de paso). Luego se agrupan junto con las caras de las fotos.
  - **Aprendido en el NAS**: con 40 búsquedas en un solo proceso, una película 4K llevaba FFmpeg a 4–6 GB (40 decodificadores a la vez); en tandas de 8 con un hilo, 400 MB. Quedarse con "la mejor cara" con umbral 0.5 dejaba 20 "personas" en una película: el mismo actor en poses difíciles se queda en 0.40–0.47 consigo mismo. Con cadenas a 0.4: 4.
  - Resultado en `Z:\zen`: 1,918 videos (782 GB) en 33 min (0.96 videos/s), 1 error (archivo dañado), 335 dibujados omitidos, 2,334 caras de personas en 1,499 videos. Grupos de personas 138 → 224, todos coherentes (0–6 % de pares sin relación). Memoria máxima del proceso más FFmpeg: 4 GB. Agrupado 43 s.
  - UI: tarjetas con "N fotos · M videos"; en el detalle las caras de video llevan su minuto y el doble clic abre el video en ese momento (los códecs que el webview no reproduce muestran una vista previa).
- Nota de licencia: los modelos preentrenados de InsightFace son para uso no comercial/investigación — perfecto para uso personal, revisar si algún día se distribuye.
- Privacidad: todo local; lo único que sale a la red es la descarga única de los modelos. La telemetría de ONNX Runtime está desactivada.

## 6b. Fase 6: pulido

- **Ajustes**: similares por defecto, estado de FFmpeg, reglas de auto-selección y carpetas preferidas (mismo editor que Duplicados), vaciado automático de la cuarentena pasados 7/30/90 días al abrir Dupper (por defecto nunca; al activarlo confirma lo ya vencido), caras en videos sí/no, almacenamiento por partes con vaciado seguro (el historial no se puede vaciar), carpetas recientes.
- **Segundo plano**: FFmpeg arranca con prioridad "por debajo de lo normal" y los hilos de escaneo, renombrado, caras e índice bajan la suya (`storage::background_thread`), para no competir con juegos. Motivo: la búsqueda de caras en videos (6 FFmpeg decodificando) se notaba en un juego.
- **Búsqueda por contenido** (crates `dupper-search`, portable, y `dupper-ml::search`): Google SigLIP 2 base (multilingüe, entiende español, Apache 2.0), export ONNX de onnx-community fijado a una revisión y verificado por SHA-256 (≈ 690 MB, se descarga al preparar la primera carpeta). El codificador de imágenes corre en la GPU (DirectML, lotes de 16 a 224 px: 32 ms por lote); el de texto, cuantizado, en la CPU (~15 ms por búsqueda), separado para poder buscar mientras se indexa.
  - Preprocesado de SigLIP: imagen estirada a 224×224 sin recorte, (x/255 − 0.5)/0.5; texto en minúsculas, token de fin y relleno hasta 64 tokens. Imagen y texto salen como `pooler_output` de 768 valores en el mismo espacio.
  - Índice `search.db`: un vector por foto y uno por fotograma de video (cada 10 s, máx. 8). Buscar compara contra todos en memoria (45 k vectores) y ordena cada archivo por su mejor foto o fotograma; "más como esta" usa el vector de un resultado. Las miniaturas de resultados se generan al mostrarlas (en videos, el fotograma exacto) y quedan en la caché de vistas previas.
  - Comprobación sin mirar fotos: imágenes sintéticas (rojo, azul, tablero de ajedrez, sol) contra frases en español → 4/4. En `Z:\zen`: 28,648 fotos y 1,917 videos en 29 min (17.8 archivos/s), 1 error; «concierto de k-pop en un escenario» → 45 de los 50 primeros en `video\kpop`, «una persona bailando frente a la cámara» → carpetas de TikToks. Conceptos abstractos («generada por IA») funcionan poco.
- **Instalador MSI** (`npm run tauri build` en `app/`, tras `scripts/fetch-ffmpeg.ps1`): incluye `DirectML.dll`, FFmpeg 8.0 estático (essentials de Gyan, GPL, verificado por SHA-256) y los avisos de licencias, todo junto al ejecutable donde la app los busca; instalador en español, 93 MB. Los modelos se descargan al usarse, no van en el instalador.
## 7. Datos (SQLite, WAL)

Tablas principales: `roots`, `files(id, root_id, rel_path, size, mtime, kind, status)`, `hashes(file_id, partial, full)`, `phash(file_id, frame_idx, hash)`, `media_meta(file_id, width, height, duration, taken_at, camera, …)`, `dup_groups`, `dup_members`, `operations(journal)`, `faces(id, file_id, ts, bbox, embedding, person_id)`, `persons`.
Thumbnails en caché de disco (`%LOCALAPPDATA%\Dupper\thumbs`, WebP).

## 8. Jobs y UX técnica

- Job manager con cola, progreso (archivos/s, MB/s, ETA), pausa y cancelación (`tokio` + `CancellationToken`).
- Eventos Tauri → UI en tiempo real; logs con `tracing`.
- Nada destructivo sin confirmación + resumen.

## 9. Fases

| Fase | Entregable |
|---|---|
| 0 | Workspace, CLI: escaneo + duplicados exactos + reporte JSON. Probar contra el NAS real |
| 1 | App Tauri: pantalla de escaneo, revisión de grupos, borrado a cuarentena + deshacer. Vistas previas solo de formatos nativos del webview (JPEG/PNG/WebP/MP4); HEIC/RAW/HEVC en fase 2 |
| 2 | Casi-duplicados de imágenes (pHash) y reglas de auto-borrado |
| 3 | Casi-duplicados de video (frames + pHash) |
| 4 | Módulo de renombrado |
| 5 | Caras en imágenes, luego en videos |
| 6 | Pulido: CLIP similares, ajustes, instalador (MSI vía Tauri bundler) |
| 7 | App Android de galería (Tauri Mobile o Kotlin + UniFFI) reutilizando el core |

Desde la fase 0, CI compila los crates portables también para `aarch64-linux-android` para no romper la portabilidad sin darnos cuenta.

## 10. Riesgos

- Rendimiento SMB → mitigado con pipeline por tamaño + hash parcial + caché.
- Formatos (HEIC, RAW, códecs raros) → FFmpeg + thumbnails embebidos.
- Integración `ort` + CUDA en Windows (versiones de CUDA/cuDNN) → fijar versiones; plan B sidecar Python.
- Falsos positivos en casi-duplicados → nunca auto-borrar casi-duplicados sin revisión; auto-borrado solo para exactos por defecto.

## 10b. Pendientes (para después)

Guardados el 2026-12-05, al cerrar la fase 6:

- **CI**: no existe aún. El plan pedía compilar los crates portables (`dupper-core`, `dupper-faces`, `dupper-search`…) también para `aarch64-linux-android` y correr pruebas y clippy en cada push.
- **Personajes**: 2 grupos siguen mezclados (29 % y 15 % de pares sin relación); hoy se arreglan a mano con "No es este personaje".
- **Pausar tareas largas**: escaneo, caras e índice solo se pueden cancelar (lo hecho se conserva), no pausar.
- Otros vistos de pasada: agrupar personajes tarda 28–43 s (32 k huellas de 768-d); CCIP sin medir con caricaturas occidentales; las carpetas `*.trickplay` de Jellyfin se indexan como fotos.
## 11. Prompt para Claude Design

> Diseña una aplicación de escritorio para Windows llamada **Dupper**, para encontrar y eliminar fotos y videos duplicados en carpetas locales y NAS, renombrar archivos y reconocer caras. Estilo: moderno, sobrio, tipo herramienta profesional (inspiración: Linear, Raycast, Lightroom), **tema oscuro por defecto** con tema claro, un color de acento (verde azulado / teal) y rojo solo para acciones destructivas. Tipografía Inter, esquinas redondeadas 8px, densidad media.
>
> Layout: barra lateral izquierda fija con navegación (Inicio, Escanear, Duplicados, Renombrar, Personas, Historial, Ajustes) y un indicador de tareas en segundo plano abajo. Área principal a la derecha.
>
> Pantallas:
> 1. **Inicio**: tarjetas con carpetas monitoreadas (local / NAS con icono de red y estado de conexión), espacio recuperable total, último escaneo, botón grande "Nuevo escaneo".
> 2. **Escanear**: selector de carpeta (permite ruta UNC `\\NAS\fotos`), opciones (imágenes / videos, exactos / similares, umbral de similitud con slider), y vista de progreso con etapas (Listando → Agrupando por tamaño → Hash → Similares), archivos/s, MB/s, ETA, botón pausar/cancelar.
> 3. **Duplicados**: arriba resumen (N grupos, N archivos, GB recuperables) y filtros (exactos/similares, imagen/video, carpeta). Lista de grupos a la izquierda; a la derecha comparación lado a lado con miniaturas grandes, metadatos (resolución, tamaño, fecha, cámara, ruta) resaltando diferencias, insignia "Recomendado conservar", checkboxes para marcar a borrar, comparador con slider para imágenes y reproductor sincronizado para videos. Barra inferior fija: "Auto-seleccionar por reglas", "Mover a papelera (X GB)".
> 4. **Modal de reglas de auto-borrado**: lista reordenable por arrastre (mayor resolución, más antiguo, carpeta preferida…), vista previa del impacto y advertencia clara.
> 5. **Renombrar**: editor de plantilla con chips insertables ({fecha}, {cámara}, {secuencia}), tabla "Nombre actual → Nombre nuevo" con conflictos en ámbar, botón "Aplicar" y "Deshacer".
> 6. **Personas**: cuadrícula de caras agrupadas por persona (avatar circular, nombre editable, número de fotos/videos), grupos "Sin nombre", acciones fusionar/separar; al abrir una persona, galería de sus fotos y momentos en videos con marca de tiempo.
> 7. **Historial**: línea de tiempo de operaciones (borrados, renombrados) con botón deshacer.
>
> Incluye estados vacíos, estados de carga, confirmaciones destructivas y la versión del componente de tarea en segundo plano.
>
> Muestra insignias de formato en las miniaturas (HEIC, RAW, LIVE para Live Photos, duración en videos). Define el sistema de diseño (colores, tipografía, componentes) de forma que se pueda reutilizar después en una **app Android de galería**: incluye 2 pantallas móviles de referencia (galería en cuadrícula y vista de persona) con el mismo lenguaje visual.
