# RSTX *(Rust Text)* 1.0.0

**RSTX** *(Rust Text)* es un IDE nativo y ligero para Rust construido con GPUI. Tiene un directorio de datos propio y no lee carpetas de extensiones de VS Code.

## Funcionalidades implementadas

- Barra de menús nativa estilo Sublime Text construida solo con elementos `div()` de GPUI: **Archivo**, **Edición**, **Selección**, **Buscar**, **Ver**, **Ir**, **Herramientas**, **Proyecto**, **Preferencias** y **Ayuda**. La barra tiene una zona de arrastre `WindowControlArea::Drag`, controles propios para minimizar, maximizar y cerrar con propagación detenida, menús desplegables con etiquetas a la izquierda y atajos en gris alineados a la derecha, separadores finos, marcas de verificación, submenús «Abrir reciente» y «Fuente», y se cierran con un clic fuera o con `Esc`.
- Cada entrada del menú ejecuta una acción real: diálogos nativos `rfd` para abrir archivos o carpetas y Guardar como, hasta 12 archivos o carpetas recientes guardados en `<data_dir>/recent.json` con opción de borrar elementos, Guardar/Guardar todo/Cerrar/Revertir/Salir, deshacer/rehacer/portapapeles/comentar/formatear/autocompletado, selección, buscar/reemplazar/buscar en archivos, alternar vistas y pantalla completa, Ir a cualquier cosa/Definición/Referencia/Línea/llave coincidente, Cargo Ejecutar/Verificar/Probar/Clippy, Iniciar depuración y Guardar todo al compilar, cambio de proyecto y actualización de carpeta, tamaño de fuente y preferencias, y ventanas de ayuda para estado de la cadena de herramientas/indexación, atajos de teclado y Acerca de RSTX.
- Preferencias guardadas en `<data_dir>/settings.json` (tamaño de fuente, formatear al guardar, sugerencias en línea y guardar todo al compilar); al guardar `settings.json` en el editor se recargan esos valores en vivo. El formato al guardar usa el LSP de Rust con respaldo a `rustfmt` cuando está activado, y **Preferencias → Fuente** permite aumentar, reducir y restablecer el tamaño (`Ctrl+=`, `Ctrl+-`, `Ctrl+0`). La configuración principal vive además en `~/.config/rstx/config.toml` con recarga en vivo (ver más abajo).
- Explorador de carpetas raíz en la ruta de la línea de comandos o el directorio actual. Respeta `.gitignore`, omite `target/`, ordena las rutas de forma natural (`ejercicio_1.rs` … `ejercicio_10.rs`) y se puede ocultar o mostrar con el discreto botón `☰` de la barra de estado o con `Ctrl+B`.
- Editor con pestañas, búferes Ropey, análisis sintáctico con Tree-sitter para Rust y TOML, actualizaciones sintácticas incrementales, colores de Better Comments, números de línea, selección con el ratón, portapapeles, deshacer/rehacer y guardado. Un botón `+` junto a las pestañas crea un documento nuevo sin título.
- Detección al abrir archivos: los archivos binarios (bytes nulos o UTF-8 inválido en los primeros 8 KB o en el contenido completo) se muestran en una pestaña ligera con el aviso traducido «Archivo binario — vista previa no disponible»; los archivos de más de 5 MiB o con alguna línea de más de 10.000 caracteres se abren en **Modo Archivo Grande**, que desactiva Tree-sitter, ajuste de línea, sugerencias en línea, consulta al pasar el puntero y envío a rust-analyzer para esa pestaña, mantiene edición Ropey, desplazamiento con `uniform_list`, búsqueda y guardado, y muestra el indicador «Archivo grande» en la barra de estado.
- Paleta One Dark Pro y recursos SVG de Material Icon Theme embebidos en tiempo de compilación.
- Datos de la app en la ubicación `ProjectDirs` del sistema operativo, con subdirectorios `bin/`, `cache/` y `themes/`.
- Instalación en segundo plano de versiones oficiales de rust-analyzer y CodeLLDB, preparación con `.part`, permisos ejecutables en Unix, extracción selectiva de VSIX y acción de reintento cuando falta alguna herramienta.
- Acciones de Cargo Ejecutar, Probar, Verificar, Clippy y Formatear con panel inferior de salida y problemas, y salida en vivo línea por línea.
- rust-analyzer inicia directamente en modo stdio (sin el argumento no compatible `--stdio`), recibe URI de archivo reales y raíces de espacio de trabajo, y procesa notificaciones de apertura, cambio y guardado de documentos. El autocompletado se activa con caracteres de identificador, `.`, `:` y `Ctrl+Space`; su ventana aparece junto al cursor y muestra tipos y detalles de cada elemento. Los marcadores de posición de fragmentos se seleccionan y recorren con `Tab` / `Shift+Tab`. La consulta al pasar el puntero se pide al mover el ratón, F12 navega a definiciones, Shift+F12 (o Ir → Ir a referencia) consulta `textDocument/references`, Ctrl+. pide correcciones rápidas y los diagnósticos publicados se muestran en línea. Las sugerencias en línea aparecen en su columna LSP exacta (por ejemplo `let resultado: i32 = ...`) en lugar del final de la línea y se pueden activar o desactivar desde Preferencias. Una prueba de integración con servidor real se ejecuta contra `/home/grabiel/rust-learning/intro_lab` cuando `RUST_ANALYZER_PATH` apunta a un binario rust-analyzer funcional (si no, lo busca en `PATH` y se omite si no hay ninguno usable).
- Los ayudantes de transporte JSON-RPC por stdio de LSP también cubren referencias, consulta al pasar el puntero, definición, sugerencias en línea, correcciones rápidas y apagado.
- Selección de versiones VSIX de CodeLLDB y extracción selectiva para la plataforma anfitriona compatible. La app puede compilar e iniciar bajo DAP, alternar puntos de interrupción en el margen, continuar, avanzar paso a paso, entrar, salir y detener.
- Atribución de líneas de Git en la línea pulsada, apertura rápida difusa (`Ctrl+P`), búsqueda de texto en el espacio de trabajo (`Ctrl+Shift+F`, limitada a 3000 resultados y omitiendo archivos de más de 2 MiB) y autocompletado de rutas relativas del proyecto dentro de cadenas Rust entre comillas, que respeta `.gitignore` y omite `target/`.
- Ejecutar y Probar apuntan automáticamente al `src/bin/<nombre>.rs` activo; Depurar compila ese binario en concreto. La barra de herramientas y las acciones de ventana usan iconos SVG compactos embebidos.
- Consulta de la última versión estable en crates.io al abrir Cargo.toml, con caché local de metadatos e indicadores de estado por dependencia.
- Validación sintáctica con Taplo embebido y formato TOML al guardar. La consulta de versiones de dependencias cubre tablas normales, de desarrollo, de compilación, del espacio de trabajo y específicas por objetivo, con caché de un día y respaldo sin conexión cuando la caché está obsoleta.

### Edición avanzada estilo Sublime Text

- **Multi-cursor real** en `ide-editor` con fusión de cursores superpuestos: `Ctrl+D` selecciona la palabra bajo el cursor o agrega la siguiente coincidencia, `Alt+Click` agrega o quita un cursor y `Esc` vuelve a un solo cursor. Escribir, borrar, pegar y copiar/pegar afectan a todos los cursores y los cambios se sincronizan con el LSP mediante `didChange` incremental.
- **Code Folding con Tree-sitter**: pliega funciones, `impl`, `struct`, `enum`, `match`, bloques `use` y bloques multilínea. Los controles `▾` / `▸` del gutter pliegan y despliegan directamente en la lista virtualizada `uniform_list`.
- **Auto-pares** para `()`, `{}`, `[]`, `""` y `''` con salto sobre el cierre existente y envoltorio cuando hay selección activa. Incluye `Alt+↑` / `Alt+↓` para mover líneas, `Ctrl+Shift+D` para duplicar línea o selección y `Ctrl+/` para comentar o descomentar con `//`.
- **Minimap lateral opcional** a la derecha del editor que refleja el documento y el viewport actual, con navegación por clic y arrastre. Se activa o desactiva en **Ver → Minimap** o en `config.toml`.

### Productividad LSP y Git

- **Code Actions / Quick Fixes** (`Ctrl+.`): consulta `textDocument/codeAction`, muestra un menú flotante anclado al cursor y aplica el `WorkspaceEdit` real (auto-import, rellenar `match`, correcciones de Clippy).
- **Rename Symbol** (`F2`): usa `textDocument/prepareRename` y `textDocument/rename` con un campo flotante, y aplica el `WorkspaceEdit` de forma atómica en los búferes abiertos y en disco (con reversión si falla algún archivo).
- **Format on Save** para archivos `.rs`: usa `textDocument/formatting` del LSP con respaldo a `rustfmt`, controlado por `format_on_save` (activado por defecto) en `config.toml` y en **Preferencias**.
- **Git Gutter** calculado en segundo plano contra `HEAD` al abrir y guardar: indicadores discretos junto al número de línea (verde añadido, azul modificado, rojo eliminado) con `git2::Repository::diff_blobs` y parseo de hunks.

### Navegación, paneles y terminal integrada

- **Split View** (`Ctrl+\` o **Ver → Dividir editor**): divide el editor en dos paneles lado a lado con pestañas, foco visible y scroll independiente. El panel enfocado se intercambia con un clic.
- **Terminal integrada** colapsable en el panel inferior (``Ctrl+` `` o **Ver → Terminal integrada**) usando `portable-pty` con el shell del usuario (`$SHELL`), iniciada en el directorio del workspace. Admite entrada de teclado, scrollback, limpieza básica de secuencias ANSI y redimensionado al cambiar el tamaño de la ventana.
- **Command Palette** (`Ctrl+Shift+P`) con búsqueda fuzzy sobre todas las acciones del IDE y sus atajos (`command_shortcut`), incluidas las nuevas acciones de vistas, LSP, preferencias y configuración.
- **Goto Symbol** (`Ctrl+R`) mediante `textDocument/documentSymbol` de rust-analyzer, con respaldo de símbolos Tree-sitter (`outline_symbols` en `ide-editor`) cuando el LSP no está disponible.
- **Hot Exit**: al cerrar RSTX guarda en `~/.local/share/rstx/session.json` las pestañas abiertas, el estado del split, los cursores con su cursor principal, las posiciones de scroll y los borradores sin guardar. Al abrir `rstx` sin argumentos restaura todo automáticamente.

### Configuración en vivo, CLI y empaquetado Linux

- **`~/.config/rstx/config.toml`**: se crea con valores por defecto al primer arranque y se recarga en vivo sin reiniciar (vigilancia por `mtime` cada 600 ms y recarga inmediata al guardar el archivo desde RSTX). Campos: `font_family`, `font_size`, `tab_size`, `language`, `theme`, `format_on_save`, `show_minimap` y `word_wrap`. La acción **Preferencias → Abrir config.toml** (también en la Command Palette) lo abre en el editor.
- **Binario `rstx`** con CLI: `rstx` (restaura la sesión), `rstx .` (abre el directorio actual), `rstx archivo.rs` (abre el archivo en su workspace), `rstx --version` y `rstx --help`.
- **Empaquetado Linux** en `packaging/linux/`: lanzador `rstx.desktop`, icono vectorial `rstx.svg` y scripts `install.sh` / `uninstall.sh`. `install.sh` compila en `--release` e instala el binario en `~/.local/bin/rstx`, el icono y el lanzador; con `--system` instala en `/usr/local/bin/rstx`. `uninstall.sh` elimina esos archivos.

## Últimos cuatro cambios implementados

1. **Sincronización LSP incremental y cancelación de peticiones** (`8a1c56c`): en `initialize` se comprueba `capabilities.textDocumentSync`; si el servidor admite cambios incrementales (`change = 2`), `textDocument/didChange` envía solo el rango y el texto nuevos con posiciones UTF-16 calculadas desde `BufferChange`, y si no los admite o el cambio no tiene rango se envía el texto completo como respaldo. El `id` de la consulta al pasar el puntero, el autocompletado y las sugerencias en línea se guarda en vuelo para enviar `$/cancelRequest` antes de lanzar otra solicitud del mismo tipo o cuando cambia el documento o la posición. Las pruebas de `ide-lsp` verifican el payload JSON-RPC incremental y la cancelación.
2. **Renderizado de líneas con `StyledText` y caché de líneas** (`9a2f5b0`): cada línea visible se dibuja con un único `gpui::StyledText` y un `Vec<TextRun>` por línea, en lugar de un `div()` por token. Los colores de Tree-sitter, Better Comments, la selección, las sugerencias en línea en su columna exacta, los diagnósticos y Git Blame se aplican en los tramos de texto. El cursor se dibuja como una superposición. Una caché acotada de 256 líneas guarda `SharedString` y `Vec<TextRun>` por `(buffer_version, line_index)` y se invalida al cambiar el búfer, el tema, el tamaño de fuente, la selección o las anotaciones.
3. **Trabajo pesado fuera del hilo de interfaz y guardado atómico** (`9f9cbc4`): los archivos de más de 2.000 líneas o más de 100 KB reparsean Tree-sitter de forma incremental en segundo plano con una instantánea `Rope::clone()` O(1) y una versión del búfer; el `Arc<Tree>` solo se intercambia si la versión sigue vigente y los resultados viejos se descartan. La búsqueda global `Ctrl+Shift+F` usa `ignore::WalkParallel`, respeta `.gitignore`, omite `target/`, `.git/` y archivos de más de 2 MiB, se cancela con un `Arc<AtomicBool>` al cambiar la consulta o cerrar el modal y limita los resultados a 3000. `Save`, `Save As` y `Save All` escriben en `.nombre.rstx.tmp` en el mismo directorio, llaman a `sync_all()` y renombran con `std::fs::rename`; la conversión a texto, Taplo y `rustfmt` se ejecutan fuera del hilo de interfaz.
4. **Detección de archivos binarios y Modo Archivo Grande** (`1aab269`): antes de cargar se inspecciona el tamaño y los primeros 8 KB con `ide_editor::inspect_file`. Los archivos con bytes nulos o UTF-8 inválido devuelven `InspectedFile::Binary` y se muestran en una pestaña ligera con el texto traducido de `binary.preview_unavailable`; no se permite editarlos ni sobrescribirlos al guardar. Los archivos de más de 5 MiB o con una línea de más de 10.000 caracteres se abren con `large_file_mode: true`, sin árbol de Tree-sitter, sin ajuste de línea, sin sugerencias en línea, sin consulta al pasar el puntero y sin `didOpen`/`didChange` hacia rust-analyzer, conservando edición con Ropey, desplazamiento con `uniform_list`, búsqueda y guardado. La barra de estado muestra el indicador traducido `editor.large_file` («Archivo grande» / «Large File»). `crates/ide-editor` incluye pruebas de binarios, archivos de más de 5 MiB y líneas minificadas; `ide-i18n` verifica que `en/ui.json` y `es/ui.json` tengan exactamente las mismas claves.

## Límites actuales de integración

El autocompletado LSP, la consulta al pasar el puntero, la navegación a definiciones con F12, las referencias con Shift+F12, el `workspace/applyEdit` de texto para archivos abiertos y cerrados del espacio de trabajo, las ediciones de texto de correcciones rápidas, los diagnósticos asíncronos en línea y el dibujo de sugerencias en línea en su columna exacta están conectados. Las ediciones de texto y las operaciones de recursos de archivo (crear, renombrar y borrar) se preparan dentro del espacio de trabajo; un lote fallido revierte los cambios previos en disco antes de actualizar los búferes abiertos. Los cambios de recursos actualizan el explorador y actualizan o cierran las pestañas afectadas. El inicio y la compilación DAP, los puntos de interrupción en el margen, los controles de ejecución, el resaltado del marco detenido, la pila de llamadas y las variables locales están conectados. CodeLLDB y rust-analyzer se instalan en segundo plano. La búsqueda global se ejecuta en una tarea en segundo plano con recorrido paralelo cancelable y al pulsar un resultado se abre la línea exacta. El panel de salida tiene vistas de Salida, Problemas y Depuración. Los archivos binarios no se cargan como texto corrupto y los archivos grandes usan el Modo Archivo Grande con funciones pesadas desactivadas. Taplo valida y formatea TOML; el autocompletado semántico y las acciones de código de TOML siguen pendientes. La barra de menús nativa controla las funciones del editor mediante un único despachador de acciones, y los proyectos recientes y las preferencias del usuario viven solo en el directorio de datos propio de la app.

## Atajos

- `Ctrl/Cmd+N`: archivo nuevo sin título
- `Ctrl/Cmd+O`: diálogo para abrir archivo
- `Ctrl/Cmd+S`: guardar
- `Ctrl/Cmd+Shift+S`: guardar como
- `Ctrl/Cmd+W`: cerrar archivo activo
- `Ctrl/Cmd+Q`: salir
- `Ctrl/Cmd+Z`: deshacer
- `Ctrl/Cmd+Shift+Z` / `Ctrl/Cmd+Y`: rehacer
- `Ctrl/Cmd+C`, `X`, `V`, `A`: portapapeles y seleccionar todo
- `Ctrl/Cmd+/`: alternar comentario de línea
- `Ctrl/Cmd+Shift+I`: formatear documento
- `Ctrl/Cmd+L`: ampliar selección a la línea
- `Ctrl/Cmd+D`: seleccionar la palabra o agregar la siguiente coincidencia (multi-cursor); `Esc` vuelve a un solo cursor; `Alt+Click` agrega o quita un cursor
- `Ctrl/Cmd+B`: mostrar u ocultar barra lateral
- `Ctrl/Cmd+J`: mostrar u ocultar panel inferior; ``Ctrl+` ``: abrir o cerrar la terminal integrada
- `Ctrl/Cmd+\`: dividir el editor en dos paneles (Split View)
- `F11`: alternar pantalla completa
- `Ctrl/Cmd+F`: buscar; `Ctrl/Cmd+H`: reemplazar; `F3` / `Shift+F3`: buscar siguiente/anterior
- `Ctrl/Cmd+P`: apertura rápida difusa
- `Ctrl/Cmd+Shift+F`: búsqueda de texto en el espacio de trabajo
- `Ctrl/Cmd+Shift+P`: paleta de comandos con búsqueda fuzzy sobre todas las acciones y atajos
- `Ctrl/Cmd+R`: ir al símbolo (Goto Symbol vía LSP con respaldo Tree-sitter)
- `Ctrl/Cmd+G`: ir a la línea; `Ctrl/Cmd+M`: saltar a la llave coincidente
- `Ctrl/Cmd+Alt+P`: cambiar de proyecto / abrir carpeta
- `Ctrl/Cmd+=` / `+`, `Ctrl/Cmd+-`, `Ctrl/Cmd+0`: aumentar, reducir y restablecer el tamaño de fuente
- `Ctrl/Cmd+.`: pedir correcciones rápidas
- `F2`: renombrar símbolo; `Ctrl/Cmd+.`: correcciones rápidas
- `Alt+↑` / `Alt+↓`: mover la línea o selección arriba/abajo
- `Ctrl/Cmd+Shift+D`: duplicar la línea o la selección
- `Ctrl/Cmd+/`: comentar o descomentar con `//`
- `F12`: ir a definición; `Shift+F12`: ir a referencia
- Auto-pares: `(`, `{`, `[`, `"` y `'` insertan el par, saltan el cierre existente o envuelven la selección
- En la terminal enfocada: escribe y pulsa `Esc` para liberar el foco; `Ctrl+J` alterna el panel
- `Enter` / `Tab` / `Esc` y flechas: navegación de autocompletado y ventanas modales
- Flechas, Inicio/Fin, selección con Shift, clic y arrastre: cursor y selección
- `Ayuda → Atajos de teclado` en la barra de menús abre la referencia completa de atajos (incluidas las etiquetas estilo captura de pantalla que aparecen en cada menú).

## Requisitos y ejecución

Instala las bibliotecas del sistema indicadas en la [guía de instalación de GPUI](https://gpui.rs/docs/installation/). Rust/Cargo debe estar instalado para las acciones de Cargo. Se necesita acceso a la red para instalar rust-analyzer y consultar crates.io; el editor sigue disponible sin conexión. Si falla la instalación inicial, usa **Reintentar descarga** en la barra de estado. El actor LSP reintenta el inicio hasta que rust-analyzer está instalado; el reintento también inicia o actualiza el actor DAP después de descargar CodeLLDB.

El binario principal se llama `rstx`:

```sh
cargo run --release --bin rstx -- /ruta/al/espacio_de_trabajo
cargo run --release --bin rstx -- .
cargo run --release --bin rstx -- src/main.rs
cargo run --release --bin rstx -- --version
cargo run --release --bin rstx -- --help
```

Uso del binario ya compilado (`target/release/rstx`):

```sh
rstx                 # restaura la última sesión (Hot Exit)
rstx .               # abre el directorio actual como workspace
rstx archivo.rs      # abre el archivo en su workspace
rstx --version       # muestra la versión
rstx --help          # muestra la ayuda de la CLI
```

En Linux, Wayland está activado por defecto. Para X11, instala los archivos de desarrollo de `xkbcommon-x11` y ejecuta:

```sh
cargo run --release --bin rstx --features ide-app/x11 -- /ruta/al/espacio_de_trabajo
```

## Configuración en vivo

RSTX crea `~/.config/rstx/config.toml` al primer arranque y lo recarga solo al detectar cambios, sin reiniciar. También puedes abrirlo desde **Preferencias → Abrir config.toml** o desde la Command Palette; al guardarlo en RSTX se aplica de inmediato.

```toml
# RSTX (Rust Text) configuration
font_family = "DejaVu Sans Mono"
font_size = 13.0
tab_size = 4
language = "es"
theme = "one-dark-pro"
format_on_save = true
show_minimap = false
word_wrap = false
```

Campos admitidos:

- `font_family`: familia tipográfica del editor (por defecto la fuente monoespaciada embebida `DejaVu Sans Mono`).
- `font_size`: tamaño de fuente en píxeles (9.0–32.0).
- `tab_size`: número de espacios por tabulación (1–16); se usa al pulsar `Tab`, al formatear con LSP y en la barra de estado.
- `language`: idioma de la interfaz, `"es"` o `"en"`.
- `theme`: tema de la interfaz (actualmente `one-dark-pro`).
- `format_on_save`: formatea automáticamente los `.rs` con LSP/`rustfmt` al guardar.
- `show_minimap`: muestra u oculta el minimap lateral derecho.
- `word_wrap`: activa o desactiva el ajuste de línea.

Los campos ausentes usan sus valores por defecto y un TOML inválido no bloquea el arranque. Los cambios hechos desde los menús o la Command Palette (minimap, ajuste de línea, formatear al guardar, idioma, tamaño de fuente) se escriben de vuelta en `config.toml`.

## Instalación y empaquetado Linux

El directorio `packaging/linux/` contiene `rstx.desktop`, el icono `rstx.svg` y los scripts de instalación y desinstalación.

Instalación para el usuario actual (sin permisos de administrador):

```sh
packaging/linux/install.sh
```

Esto compila `cargo build --release --bin rstx` e instala:

- `~/.local/bin/rstx`
- `~/.local/share/applications/rstx.desktop`
- `~/.local/share/icons/hicolor/scalable/apps/rstx.svg`

Asegúrate de tener `~/.local/bin` en `PATH` para ejecutar `rstx` desde cualquier terminal; el lanzador también aparece en el menú de aplicaciones del escritorio como **RSTX**.

Instalación global en `/usr/local` (pide permisos de administrador si hace falta):

```sh
packaging/linux/install.sh --system
```

Instala en `/usr/local/bin/rstx`, `/usr/local/share/applications/rstx.desktop` y `/usr/local/share/icons/hicolor/scalable/apps/rstx.svg`.

Desinstalación:

```sh
packaging/linux/uninstall.sh            # elimina ~/.local/...
packaging/linux/uninstall.sh --system   # elimina /usr/local/...
```


## Rendimiento y memoria

Optimizaciones aplicadas en `ide-app`, `ide-editor`, `ide-lsp` y el perfil de compilación de versión final:

- **Resaltado por rango visible:** `SyntaxDocument` conserva el árbol completo de Tree-sitter actualizado de forma incremental. `highlight_byte_range` y `highlight_line_range` usan `QueryCursor::set_byte_range` y recortan los spans al rango pedido. El documento no almacena spans de todo el archivo. Los comentarios de bloque, las cadenas literales sin procesar y Better Comments se colorean correctamente aunque crucen el inicio o el fin del área visible.
- **Reparseo de Tree-sitter en segundo plano:** los archivos de más de 2.000 líneas o más de 100 KB se parsean con Tree-sitter en una tarea en segundo plano. El trabajo pesado usa una instantánea `Rope::clone()` (O(1) en Ropey) y una versión del búfer; al terminar, el `Arc<Tree>` se intercambia en el documento solo si esa versión sigue vigente y se descartan los resultados obsoletos. Los archivos pequeños se actualizan de forma síncrona y la lectura inicial también parsea fuera del hilo de interfaz.
- **Búsqueda global paralela y cancelable:** `Ctrl+Shift+F` recorre el espacio de trabajo con `ignore::WalkParallel`, respeta `.gitignore` y omite `target/`, `.git/` y archivos de más de 2 MiB. Un `Arc<AtomicBool>` cancela la búsqueda anterior al cambiar el texto o cerrar el modal antes de lanzar la nueva, y la búsqueda se detiene al alcanzar 3000 resultados.
- **Guardado atómico en disco:** `Save`, `Save As` y `Save All` escriben primero en un archivo temporal `.nombre.rstx.tmp` del mismo directorio, llaman a `sync_all()` y renombran sobre el destino final con `std::fs::rename`. La conversión del búfer a texto, el formato Taplo y `rustfmt` se ejecutan fuera del hilo de interfaz, y los archivos temporales se eliminan si ocurre un error.
- **Modo seguro para archivos grandes o binarios:** `inspect_file` lee el tamaño y los primeros 8 KB antes de cargar. Los binarios (bytes nulos o UTF-8 inválido) usan una pestaña ligera traducida y no se editan ni se guardan. Los archivos de más de 5 MiB o con líneas de más de 10.000 caracteres activan `large_file_mode`: se omite el árbol de Tree-sitter, se desactivan ajuste de línea, sugerencias en línea, hover, Git Blame y `didOpen`/`didChange`, se limpian diagnósticos y anotaciones de esa pestaña y se conserva el búfer Ropey con edición, desplazamiento `uniform_list`, búsqueda y guardado. La barra de estado muestra el indicador traducido `editor.large_file`.
- **Renderizado de líneas con `StyledText`:** cada línea visible se dibuja con un único `StyledText` y un `Vec<TextRun>` que aplica los colores de Tree-sitter, Better Comments, selección, sugerencias en línea, diagnósticos y Git Blame, en lugar de crear un `div()` por cada token. Las sugerencias en línea se insertan en su columna exacta y el cursor se dibuja como una superposición. Una caché acotada de 256 líneas guarda el `SharedString` y los `TextRun` por `(buffer_version, line_index)` y se invalida al cambiar el búfer, el tema, el tamaño de fuente, la selección o las sugerencias y diagnósticos.
- **Caché del área visible:** cada `OpenDocument` guarda `(revision, line_range, spans)` del último rango resaltado. Al renderizar se pide el rango visible con un margen de ±50 líneas y solo se recalcula si cambia la revisión del búfer o si el rango visible sale de la caché.
- **Consulta al pasar el puntero:** se ignora la misma posición `(línea, columna)`, se aplica un retardo de 150 ms y se cachean el Markdown y su traducción. `render()` no vuelve a procesar el contenido.
- **Sugerencias en línea:** retardo de 150 ms para el rango visible con un margen de 20 líneas. Las ventanas repetidas se fusionan y cancelan para evitar peticiones en bucle. Al desactivar la preferencia se limpian las ventanas pendientes.
- **Sincronización incremental:** en `initialize` se verifica `capabilities.textDocumentSync`. Si el servidor admite cambios incrementales (`change = 2`), `textDocument/didChange` envía solo `{ range, text }` con posiciones UTF-16 calculadas desde `BufferChange`; si no los admite o el cambio no tiene rango, se envía el texto completo como respaldo.
- **Cancelación de peticiones:** se guarda el `id` en vuelo de la consulta al pasar el puntero, el autocompletado y las sugerencias en línea. Antes de lanzar una nueva solicitud del mismo tipo, o cuando cambia el documento o la posición, se envía `$/cancelRequest` con el `id` anterior.
- **Cierre y limpieza:** al cerrar una pestaña se envía `textDocument/didClose` a `rust-analyzer` y se liberan el búfer, la sintaxis, los diagnósticos, las sugerencias en línea y las cachés.
- **rust-analyzer:** `initializationOptions` limita la caché LRU a 64 entradas.
- **Perfil de compilación de versión final:** `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"` y `panic = "abort"`.

Las pruebas de `ide-editor` cubren la detección de archivos binarios por bytes nulos o UTF-8 inválido, archivos de más de 5 MiB, líneas minificadas de más de 10.000 caracteres, el guardado atómico sin `.tmp` huérfanos, el parseo en segundo plano, el rango pedido en un archivo grande, el recorte de comentarios multilínea y cadenas literales sin procesar que cruzan el área visible, el multi-cursor con fusión, el code folding Tree-sitter, los auto-pares, las acciones de línea, la restauración de cursores y los símbolos de outline con respaldo Tree-sitter. Las pruebas de `ide-lsp` cubren `WorkspaceEdit`, `prepareRename`, `documentSymbol` y el formato LSP; las de `ide-git` cubren el parseo de hunks y los marcadores del Git Gutter. Las pruebas de `ide-app` cubren la búsqueda global con `.gitignore`, la omisión de archivos grandes, la cancelación, el explorador, el round-trip de Hot Exit (`session.json`), el filtrado fuzzy de la Command Palette y sus atajos, el filtrado de Goto Symbol, la limpieza de ANSI de la terminal, la creación/recarga/round-trip de `config.toml` y el parseo de argumentos CLI (`rstx .`, `rstx archivo.rs`, `--version`, `--help`). Las pruebas de `ide-i18n` verifican que `en/ui.json` y `es/ui.json` tengan exactamente las mismas claves.

## Crates del espacio de trabajo

`ide-app`, `ide-editor`, `ide-lsp`, `ide-dap`, `ide-cargo`, `ide-git`, `ide-theme`, `ide-i18n` e `ide-toolchain` separan la interfaz, la edición, los protocolos, las herramientas, los textos y los recursos.

## Validación

```sh
cargo fmt --all
cargo test --workspace
cargo clippy --workspace -- -D warnings
cargo build --release --bin rstx
rstx --version
rstx --help
```

Para ejecutar la prueba de integración real de autocompletado y consulta al pasar el puntero de rust-analyzer contra el proyecto local `intro_lab`:

```sh
RUST_ANALYZER_PATH="$HOME/.local/share/rustlangide/bin/rust-analyzer" cargo test -p ide-lsp --test real_rust_analyzer
```

Los recursos SVG de Material Icon Theme conservan su licencia MIT en `crates/ide-theme/assets/icons/LICENSE-MATERIAL-ICON-THEME.txt`.

## Licencia

**RSTX** *(Rust Text)* se distribuye bajo la licencia **GNU General Public License v3.0 o posterior (`GPL-3.0-or-later`)**. Consulta el texto completo en [LICENSE](LICENSE).

- **Uso personal y comercial en el trabajo:** gratuito bajo los términos de GNU GPL-3.0-or-later.
- **Licencia comercial / propietarios:** si deseas integrar, redistribuir o empaquetar RSTX dentro de productos cerrados o propietarios sin las obligaciones de copyleft de la GPLv3, contacta con el mantenedor (`Grabiel-z`) para obtener una licencia comercial.

## Contribuciones

Las contribuciones son bienvenidas. Antes de abrir un Pull Request, revisa la guía en [CONTRIBUTING.md](CONTRIBUTING.md) y el acuerdo de licencia para contribuidores en [CLA.md](CLA.md).

## Pendientes conocidos

Esta sección enumera las brechas de implementación conocidas al 22 de diciembre de 2026. Las comprobaciones de compilación y pruebas no equivalen a una prueba manual de todos los flujos gráficos.

### LSP y edición

- [x] Taplo está embebido para validación sintáctica y formato de TOML al guardar. Falta conectarlo como servidor para autocompletado semántico y acciones de código; para Rust se usa `rust-analyzer`.
- [x] Aplicar `workspace/applyEdit` de texto y operaciones de recursos (crear, renombrar, borrar) con reversión en disco; el servidor simulado verifica archivos creados, movidos, eliminados y restauración tras fallo. La interfaz actualiza pestañas y árbol del espacio de trabajo.
- [ ] Extender el plan transaccional para secuencias dependientes del orden (por ejemplo, crear un archivo y editarlo o encadenar varios renombres en un mismo `documentChanges`).
- [x] Los fragmentos de código conservan las paradas de tabulación, seleccionan marcadores de posición y avanzan con `Tab` / `Shift+Tab` hasta `$0`; los rangos usan índices de caracteres para soportar Unicode.
- [x] Mostrar la consulta al pasar el puntero; las peticiones anteriores se descartan cuando el puntero cambia de posición.
- [x] Las sugerencias en línea se solicitan por un comando LSP separado del autocompletado, se actualizan sobre las líneas visibles y se dibujan en su columna LSP exacta (no al final de la línea); **Preferencias → Alternar sugerencias en línea** las habilita o deshabilita.
- [x] `textDocument/references` está implementado en el cliente LSP y conectado a **Ir → Ir a referencia** / `Shift+F12` (abre la primera referencia encontrada).
- [ ] El servidor simulado cubre inicialización, `didOpen`, `didChange`, autocompletado, `workspace/applyEdit` y apagado; la prueba real cubre reinicio, autocompletado recuperado y consulta al pasar el puntero. Aún falta una prueba de solicitudes LSP simultáneas y una prueba de `textDocument/references`; la salida inesperada del servidor tiene una prueba dedicada.

### Interfaz y menús

- [x] Barra de menús nativa de 27 px sobre las pestañas con `div()` de GPUI, los diez menús de Sublime, submenús «Abrir reciente» y «Fuente», atajos en gris, separadores, marcas de verificación y cierre con clic fuera o `Esc`. El espacio libre usa `WindowControlArea::Drag` y los controles `-`, `□`, `×` llaman a `stop_propagation()`.
- [x] Diálogos nativos con `rfd`, recientes persistidos en `<data_dir>/recent.json`, ajustes en `<data_dir>/settings.json`, y ventanas modales de estado de la cadena de herramientas, atajos de teclado y Acerca de RSTX.
- [x] Explorador con orden natural (`ejercicio_1.rs` … `ejercicio_10.rs`), botón `+` para archivo nuevo y botón `☰` en la barra de estado para mostrar u ocultar la barra lateral (`Ctrl+B`).
- [ ] Verificar visualmente e interactuar con todos los menús, submenús, atajos, diálogos nativos y ventanas modales en Wayland y X11. El arranque en Wayland se comprobó sin errores, pero la sesión no permite inspección visual de la ventana.

### Cadena de herramientas y dependencias

- [x] Añadir expiración de un día a la caché de crates.io y cubrir `dev-dependencies`, `build-dependencies`, `workspace.dependencies` y tablas específicas por objetivo; una copia cacheada obsoleta queda disponible sin red.
- [x] Probar descarga interrumpida y limpieza de `.part`, extracción de gzip/VSIX corruptos, permisos ejecutables, rechazo de rutas maliciosas y reversión si falla la activación de CodeLLDB.
- [ ] Añadir prueba HTTP de extremo a extremo para descarga y actualización de una instalación previa ante fallos reales de red.
- [ ] Ampliar la matriz de plataformas de CodeLLDB (incluido Windows ARM64 cuando haya una versión publicada compatible) y probar los nombres de recursos contra versiones publicadas reales.

### Cargo, búsqueda y editor

- [ ] Probar visualmente la salida en vivo, la navegación de problemas, el guardado con rustfmt, la selección, el portapapeles y el desplazamiento en Linux Wayland y X11. La app puede ejecutarse en Wayland; la automatización disponible en esta sesión no expone la ventana para captura o interacción visual.
- [ ] Verificar visualmente en Wayland y X11 el rediseño completo estilo Sublime: barra de menús y controles de ventana, barra de pestañas con botón `+`, altura, cierre de pestañas, panel inferior, etiqueta del explorador y botón de cierre. La fuente DejaVu Sans Mono está embebida.
- [x] Calcular el resaltado de sintaxis solo para el rango visible con una caché del área visible de ±50 líneas, consultas Tree-sitter por rango de bytes y pruebas de recorte de comentarios multilínea y cadenas literales sin procesar.
- [x] Cachear el Markdown de la consulta al pasar el puntero y su traducción con un retardo de 150 ms, aplicar un retardo de 150 ms a las sugerencias en línea y liberar el estado al cerrar pestañas mediante `textDocument/didClose`.
- [x] Enviar `textDocument/didChange` incremental por rango con posiciones UTF-16 y respaldo automático a texto completo, y cancelar peticiones obsoletas con `$/cancelRequest`. Las pruebas unitarias de `ide-lsp` verifican el payload JSON-RPC incremental y el envío de la cancelación.
- [ ] Volver a medir RAM y CPU en un archivo de estrés de ~100,000 líneas después de la caché del área visible. La medición anterior, previa a este cambio, dio ~352 MB de memoria residente para `ide-app` y ~957 MB para `rust-analyzer` tras indexar.
- [x] Limitar búsquedas globales a 3000 resultados y omitir archivos mayores a 2 MiB con recorrido paralelo y cancelación inmediata al cambiar la consulta o cerrar el modal.
- [x] Reparsear archivos grandes de Tree-sitter en segundo plano con instantánea de `Rope`, versión de búfer y descarte de resultados obsoletos.
- [x] Guardar de forma atómica con archivo temporal, `sync_all()` y `rename`, con pruebas de contenido preservado y ausencia de `.tmp` huérfanos.
- [x] Detectar archivos binarios por bytes nulos o UTF-8 inválido y mostrar una pestaña informativa traducida; detectar archivos de más de 5 MiB o líneas de más de 10.000 caracteres y activar el Modo Archivo Grande.
- [x] Probar en `ide-editor` la detección de binarios, archivos de más de 5 MiB y líneas minificadas de más de 10.000 caracteres, y verificar la paridad de claves entre `en/ui.json` y `es/ui.json`.
- [ ] Verificar visualmente en Wayland y X11 la pestaña de archivo binario, el indicador «Archivo grande» y el Modo Archivo Grande.
- [x] Hacer que el autocompletado de rutas respete `.gitignore` y excluya `target/` y `.git/`.
- [ ] Añadir pruebas de integración de interfaz para `workspace/applyEdit`, guardado/formato en disco y acciones de Cargo de extremo a extremo. El cliente LSP ya prueba una solicitud `workspace/applyEdit` que cambia un búfer abierto y un archivo cerrado; hay además una prueba de transacción de varios archivos en disco.

### Edición avanzada, paneles y configuración

- [x] Multi-cursor real con fusión de cursores, `Ctrl+D`, `Alt+Click`, `Esc`, edición/borrado/portapapeles en todos los cursores y sincronización con el LSP.
- [x] Code Folding con Tree-sitter, controles en el gutter y plegado en `uniform_list`; auto-pares con salto y envoltorio, `Alt+↑`/`Alt+↓`, `Ctrl+Shift+D` y `Ctrl+/`; minimap lateral con navegación; pruebas unitarias en `ide-editor`.
- [x] Code Actions/Quick Fixes (`Ctrl+.`) con menú flotante y `WorkspaceEdit`; Rename Symbol (`F2`) atómico; Format on Save LSP con respaldo `rustfmt`; Git Gutter contra `HEAD`; pruebas de `WorkspaceEdit` y hunks.
- [x] Split View, terminal integrada con `portable-pty` y limpieza ANSI, Command Palette fuzzy con atajos, Goto Symbol LSP/Tree-sitter y Hot Exit con borradores, cursores, scroll y split.
- [x] `config.toml` en `~/.config/rstx/` con creación por defecto, apertura en RSTX, recarga en vivo y persistencia desde menús; binario `rstx` con CLI; empaquetado Linux con `.desktop`, icono y scripts de instalación/desinstalación.
- [ ] Verificar visualmente en Wayland y X11 la terminal PTY, el Split View, la Command Palette, Goto Symbol, el minimap, el Git Gutter, el menú flotante de correcciones rápidas, el campo de Rename y la recarga en vivo de `config.toml`. Las pruebas unitarias y la compilación no sustituyen esa comprobación manual.

### Depurador y Git

- [ ] Permitir seleccionar el binario/objetivo, argumentos, variables de entorno y directorio de trabajo del lanzamiento DAP. Actualmente se toma el primer ejecutable publicado por `cargo build` y se usan argumentos vacíos.
- [x] Añadir prueba de protocolo DAP contra un adaptador simulado: tramado, evento detenido/terminado, puntos de interrupción, avance paso a paso y desconexión.
- [ ] Verificar CodeLLDB y la navegación visual de puntos de interrupción y pila en un espacio de trabajo real; la compilación no demuestra que el adaptador funcione con todos los binarios Rust.
- [x] Añadir una prueba de atribución de líneas en un repositorio Git temporal y comprobar autor y resumen de la confirmación.
