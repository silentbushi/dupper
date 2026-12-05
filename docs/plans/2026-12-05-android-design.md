# Dupper para Android — Plan (fase 7)

Decidido el 2026-12-05:

| Pregunta | Decisión |
|---|---|
| Para qué | **Las dos cosas**: galería del teléfono y visor de la biblioteca del NAS, en una app con dos pestañas |
| Dónde vive la biblioteca | **En el NAS** (Synology DS224+, Celeron J4125 x86-64, 18 GB de RAM), en un contenedor de Dupper que atiende al teléfono y al PC. Funciona con el PC apagado y desde fuera de casa por Tailscale |
| Papel del PC | Analizar con la GPU (caras, índice de búsqueda, duplicados) y enviar los resultados al NAS |
| Tecnología del teléfono | **Tauri Mobile**: reutiliza la interfaz React y el núcleo en Rust |
| Qué puede hacer el teléfono | Ver y buscar · nombrar y organizar · borrar a cuarentena · descargar y compartir |

Primera versión del plan: el PC hacía de servidor. Se cambió porque la biblioteca debe verse con el PC apagado y fuera de casa (Tailscale).

## 1. Cómo encaja

```
 Teléfono (Tauri Mobile)                 NAS: contenedor «dupper-server»           PC (Dupper de escritorio)
┌──────────────────────────┐  HTTPS    ┌───────────────────────────────────┐ HTTPS ┌──────────────────────────┐
│ «Biblioteca» ────────────┼──────────▶│ Biblioteca: faces.db · search.db · │◀──────┤ Análisis con la GPU:      │
│  Personas · Buscar ·     │ (casa o   │ duplicados · historial             │ envía │ caras, vectores, pHash    │
│  Duplicados · Visor      │ Tailscale)│ Lee los archivos en el propio disco│ resul-│ La app del PC también usa │
│                          │           │ Búsqueda por texto en su CPU       │ tados │ la biblioteca del NAS     │
│ «Este teléfono» ─ local  │           │ Cuarentena: mueve dentro del NAS   │       └──────────────────────────┘
│  (MediaStore, sin red)   │           └───────────────────────────────────┘
└──────────────────────────┘                   ▲ /volume1/… (los mismos archivos que Z:\ en el PC)
```

- **Una sola fuente de verdad**: nombres, grupos, cuarentena e historial viven en el NAS. Lo que hagas en el teléfono aparece en el PC y viceversa. Hay que hacerlo así porque SQLite no se puede compartir con seguridad por SMB.
- **El NAS no necesita GPU**: el análisis pesado (caras, vectores de imágenes, huellas de video) lo hace el PC y lo sube. El NAS solo guarda, agrupa y responde.
- **Con el PC apagado** funciona todo menos analizar fotos nuevas. Lo nuevo se analiza la próxima vez que el PC prepare la carpeta.
- **Archivos rápidos**: el servidor lee las fotos y los videos de su propio disco, sin pasar por la red de casa.

## 2. El servidor en el NAS (`dupper-server`)

- Un binario Rust para Linux x86-64, en una imagen Docker pequeña, que se instala con Container Manager.
- Monta la carpeta compartida en solo lectura más una carpeta de trabajo para la cuarentena, y guarda su estado (`/data`: bases de datos, miniaturas, certificado) en un volumen.
- **Mapa de rutas**: el PC ve `Z:\zen\…` y el NAS `/volume1/<carpeta>/zen/…`. El servidor guarda rutas relativas a cada biblioteca y cada cliente las traduce.
- Reutiliza los crates portables: `dupper-core` (diario de cuarentena), `dupper-faces` (biblioteca de caras y agrupado), `dupper-search` (índice).
- **Búsqueda por texto en la CPU del NAS**: el codificador de texto cuantizado (≈ 280 MB) con ONNX Runtime para Linux. Estimado: unos cientos de ms por búsqueda (en el PC, 15 ms). «Más como esta» son solo multiplicaciones: decenas de ms.
- **Miniaturas**: el PC las genera mientras analiza y las sube, así el NAS no decodifica HEIC ni RAW. Si falta alguna, el servidor la genera con FFmpeg estático para Linux y la guarda en caché.
- **Agrupar caras**: se hace en el NAS al recibir resultados nuevos (CPU; en el PC tardaba 43 s, en el J4125 serán unos minutos, en segundo plano).

**Acceso y seguridad**:
- HTTPS con certificado propio; los clientes fijan su huella.
- Token por dispositivo; se empareja escaneando un QR que muestra la app del PC o la página del propio servidor.
- Accesible en la red de casa y por Tailscale (`100.65.75.24`, o su nombre MagicDNS). No se abre al internet público.
- Revocar dispositivos desde Ajustes.

**API** (JSON):

| Área | Qué expone |
|---|---|
| Estado | versión, bibliotecas, tareas en curso |
| Ingesta (PC) | qué archivos necesitan análisis; subir caras, vectores, miniaturas y resultados de escaneo; avisar que una carpeta terminó para reagrupar y olvidar lo borrado |
| Personas | grupos (con filtro fotos/videos), caras, miniaturas; nombrar, unir, mover, quitar, ocultar, olvidar |
| Búsqueda | texto → resultados; «más como esta» |
| Duplicados | la última sesión de escaneo; mandar a cuarentena (se mueve dentro del NAS, sin copiar por la red); historial, deshacer, vaciar |
| Archivos | miniaturas; el archivo completo con `Range` para streaming y descarga |

## 3. La app del PC

- Nuevo ajuste **Biblioteca: en este PC / en el NAS**. En «en el NAS», Personas, Buscar, Duplicados e Historial leen y escriben en el servidor. Analizar sigue siendo local, con la GPU, y al terminar sube los resultados.
- Migración: un botón sube la biblioteca actual (caras con sus nombres e índice) al NAS para no volver a analizar nada.
- La capa `api.ts` tiene dos transportes con las mismas funciones: `invoke()` local o HTTPS al servidor. Lo mismo sirve para el teléfono.

## 4. La app del teléfono

Navegación inferior: **Biblioteca** · **Este teléfono** · **Ajustes**.

**Biblioteca** (necesita llegar al NAS, en casa o por Tailscale; el PC puede estar apagado):
- Personas y Personajes: cuadrícula, detalle, nombrar, unir, «No es esta persona», mover; filtro Todo / Imágenes / Videos.
- Buscar: texto, ejemplos, resultados, «más como esta».
- Duplicados de la última sesión, cuarentena, deshacer.
- Visor a pantalla completa con gestos; videos en streaming desde el momento exacto.
- Descargar al teléfono (álbum «Dupper») y compartir con otra app.

**Este teléfono** (sin red):
- Fotos y videos por fecha (MediaStore).
- Duplicados exactos y fotos parecidas del teléfono.
- Borrar con la papelera de Android (30 días): la cuarentena del teléfono.
- Los videos parecidos quedan fuera al principio.

**Ajustes**: emparejar (QR), estado de la conexión (casa / Tailscale / sin conexión), caché de miniaturas.

Plugins de Tauri: escáner QR (`tauri-plugin-barcode-scanner`), plugin propio en Kotlin para MediaStore y la papelera, menú nativo de compartir.

## 5. Fases

| Fase | Entrega | Cómo se prueba |
|---|---|---|
| **7a** | `dupper-server` en el NAS: Docker, HTTPS, token, API de solo lectura (personas, búsqueda, miniaturas, archivos), con la biblioteca actual subida desde el PC. Primero, una **prueba del J4125**: ONNX Runtime y el codificador de texto en su CPU | `curl` desde el PC y desde el teléfono por Tailscale |
| **7b** | App del PC con «Biblioteca en el NAS»: lectura y escritura, ingesta tras analizar, cuarentena en el servidor | Nombrar en el PC y verlo en el servidor |
| **7c** | Esqueleto de la app Android + emparejamiento + Biblioteca: Personas, Buscar, visor, videos | APK en tu teléfono, en casa y por Tailscale con el PC apagado |
| **7d** | Acciones en el teléfono: nombrar, unir, quitar, cuarentena, descargar y compartir | Cambios del teléfono que se ven en el PC |
| **7e** | Este teléfono: fotos por fecha, duplicados, papelera | Con tus fotos del teléfono, validando solo con números |
| **7f** | Pulido: reconexión, caché de miniaturas, APK firmado, actualizar el contenedor | Uso diario |

## 5b. Estado

**7a hecha (2026-12-05).** `dupper-server` corre en el NAS como contenedor `dupper` (puerto 8790, datos en `/volume1/docker/dupper`, `media` montada en `/media`, como root (las ACL de Synology no dejan leer las carpetas compartidas a un uid normal dentro de Docker), prioridad de CPU a la mitad que los demás contenedores). Se despliega con `scripts/deploy-nas.ps1` por la API de Portainer. El PC se empareja con `dupper nas emparejar`, sube su biblioteca con `dupper nas subir` y la conexión queda en `%LOCALAPPDATA%\Dupper\nas.json`.

- Biblioteca subida: 10,942 caras, 32,500 de personajes y 30,565 archivos indexados (462 MB + 161 MB, en 13 s por la red de casa).
- Búsqueda por texto en el J4125: 250–520 ms; «más como esta»: 16–45 ms. Miniaturas al vuelo con FFmpeg y archivos completos con `Range` (206).
- Funciona por la IP de casa y por Tailscale, con el certificado fijado.
- **Aprendido**: el ONNX Runtime precompilado que enlaza `ort` usa AVX y en el J4125 muere con «Illegal instruction». En Linux se carga en tiempo de ejecución la versión oficial de Microsoft (paquete NuGet 1.32.0, verificado por SHA-256), que elige las instrucciones según la CPU. Además pide glibc 2.38+ (Debian trixie). El kernel de Synology no permite limitar núcleos (`NanoCpus`): se usa `CpuShares`. El registro por defecto de Synology (`db`) no se lee por la API: se usa `json-file`.
**7b hecha (2026-12-05).** La app del PC usa la biblioteca del NAS cuando está emparejada y activa (Ajustes › Biblioteca en el NAS): Personas, Buscar e Historial leen y escriben allí, y las miniaturas de caras llegan del servidor. Al analizar, caras e índice se escriben en el NAS por la misma interfaz que la base local (`FaceSink`/`SearchSink`); al terminar, el NAS olvida lo borrado y reagrupa en segundo plano, con una conexión propia para no frenar la navegación. Cada escaneo terminado se sube al NAS (para el teléfono), la cuarentena mueve archivos dentro del NAS con su propio historial (con «NAS» en Historial), y los renombrados del PC actualizan las rutas en el servidor. Un test de integración levanta el servidor real y recorre emparejar, ingesta, nombrar, cuarentena, deshacer y renombrar.
**7c hecha (2026-12-05).** App Android en `mobile/` (Tauri Mobile, proyecto propio que comparte `dupper-remote` y los tipos del escritorio): emparejar con código, Personas y Personajes con filtro, detalle con caras de fotos y videos, Buscar con «más como esta», visor a pantalla completa (deslizar, videos desde el momento exacto) y Ajustes. Las imágenes y videos llegan por el protocolo `dupper://`, que los pide al servidor con el certificado fijado (videos en trozos de 2 MB con `Range`). El PC pide un código de un solo uso para el teléfono en Ajustes › Biblioteca en el NAS. Probada en el emulador (Android 15) contra el NAS real, verificando sin mirar la pantalla (volcado de accesibilidad y DevTools del WebView): 61/61 miniaturas cargan, búsqueda, trozos de video y saltos (206) en ~0.3 s.

- **Aprendido**: el contenedor debe correr como root: las ACL de Synology no dejan a un uid normal leer `media` dentro de Docker. La miniatura de un fotograma de video tarda ~4 s la primera vez (FFmpeg en el NAS).
- Herramientas instaladas: cmdline-tools de Android (el nuevo `android` CLI, siempre con `--no-metrics`), NDK 30, imagen x86_64 de Android 15 y el emulador `dupper`.
**7d hecha (2026-12-05).** Acciones en el teléfono: poner o cambiar nombre, unir, ocultar, olvidar, y seleccionar caras (mantener pulsado) para «No es esta persona» o moverlas. Duplicados: grupos del último escaneo del PC, «marcar copias exactas», cuarentena dentro del NAS e historial con deshacer y vaciar. Guardar en la galería (álbum Dupper) y compartir con otra app, con un plugin propio en Kotlin (`MediaPlugin.kt`, MediaStore y menú de compartir); la app pide Android 10+. Probado en el emulador: una foto del NAS a la galería en 0.4 s. Nombrar y cuarentena no se probaron sobre la biblioteca real (los cubre el test de integración).
**7e hecha (2026-12-05).** Pestaña «Teléfono»: fotos y videos del teléfono por mes (MediaStore, con permiso de Android), abrir en la app del sistema, y duplicados del propio teléfono: copias exactas (mismo tamaño y luego mismo SHA-256) y fotos parecidas (hash de diferencia de 64 bits, ≤ 5 bits distintos), con «marcar copias exactas» y papelera de Android (confirmación del sistema, recuperable 30 días; Android 11+). Por usar URIs `content://`, el trabajo con los archivos del teléfono va en el plugin de Kotlin y no en los crates de Rust. Probado en el emulador con imágenes sintéticas: 1 grupo exacto y 1 parecido correctos, y la copia acabó en la papelera conservando la original.
**7f hecha (2026-12-05).** APK firmado para el teléfono (arm64, 16 MB; clave en `%LOCALAPPDATA%\Dupper\android`, fuera del repo; R8 conserva el plugin de Kotlin), versión 0.7.0 en escritorio, servidor y teléfono, e instalador del PC actualizado.

### Cómo se usa

1. **PC**: instalar `target\release\bundle\msi\Dupper_0.7.0_x64_es-ES.msi`. El PC ya está emparejado con el NAS y usa su biblioteca (Ajustes › Biblioteca en el NAS).
2. **Teléfono**: instalar `Descargas\Dupper-0.7.0.apk` (permitir apps de origen desconocido). En el PC, Ajustes › Biblioteca en el NAS › Emparejar un teléfono › Pedir código; en el teléfono, escribir el código (las direcciones de casa y de Tailscale vienen puestas).
3. **Analizar lo nuevo**: desde el PC (Personas › Buscar caras, Buscar › Preparar, Escanear); los resultados van al NAS y el teléfono los ve al momento.

### Cómo se actualiza

- Servidor: `$env:DUPPER_PORTAINER_TOKEN = '…'; scripts/deploy-nas.ps1` (compila la imagen, la sube por Portainer y recrea el contenedor `dupper` conservando sus datos).
- Teléfono: `cd mobile; npx tauri android build --apk --target aarch64` (con `NDK_HOME` apuntando al NDK 30).
- PC: `scripts/fetch-ffmpeg.ps1` y luego `npm run tauri build` en `app/`.
## 6. Qué hace falta

- **NAS**: Container Manager instalado y una carpeta para los datos del contenedor (por ejemplo `docker/dupper`). Para instalar y actualizar: subir la imagen por Container Manager o acceso SSH (lo vemos al empezar la 7a).
- **PC**: ya están el SDK de Android, Java 17 y adb. Faltan el NDK de Android y los targets de Rust (`aarch64-linux-android`, `x86_64-linux-android`), para la 7c. También el target `x86_64-unknown-linux-musl` (o una compilación en Docker) para el servidor.
- **Teléfono**: depuración USB activada y Tailscale.

## 7. Riesgos

- **CPU del NAS (J4125, sin AVX/AVX2)**: ONNX Runtime podría ir lento o no arrancar con el modelo cuantizado. Se mide primero en la 7a. Plan B: la búsqueda por texto la atiende el PC cuando está encendido, y con el PC apagado queda solo «más como esta» y la navegación.
- **Agrupar en el NAS**: los personajes (32 k huellas de 768 valores) tardarán minutos en el J4125. Corre en segundo plano y no bloquea la navegación. Alternativa: lo calcula el PC y sube el resultado.
- **Tauri Mobile**: MediaStore y la papelera necesitan un plugin en Kotlin. Plan B: esa pantalla en nativo.
- **Seguridad**: HTTPS con huella fijada, token por dispositivo, sin puertos al internet público (solo red de casa y Tailscale).
- **Velocidad desde fuera**: los videos en streaming dependen de la subida de tu internet de casa. Más adelante el servidor podría bajar la calidad al vuelo.
- **Actualizaciones del DSM** podrían reiniciar el contenedor: se configura para que arranque solo.
