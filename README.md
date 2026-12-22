# RustlangIDE (RSTX) 1.0.0

RustlangIDE (RSTX) is a native Rust editor built with GPUI. It has an app-owned data directory and does not read VS Code extension folders.

## Implemented

- Native Sublime Text–style menu bar built only with GPUI `div()` elements: **File**, **Edit**, **Selection**, **Find**, **View**, **Goto**, **Tools**, **Project**, **Preferences** and **Help**. The bar has a `WindowControlArea::Drag` drag region, custom minimize/maximize/close controls with propagation stopped, dropdowns with left labels and right-aligned gray shortcuts, thin separators, checkmarks, `Open Recent` and `Font` submenus, and closes on outside click or `Esc`.
- Every menu entry runs a real action: native `rfd` dialogs for opening files/folders and Save As, up to 12 recent files/folders persisted in `<data_dir>/recent.json` with Clear Items, Save/Save All/Close/Revert/Quit, undo/redo/clipboard/comment/format/completions, selections, find/replace/find in files, view toggles and full screen, Goto Anything/Definition/Reference/Line/matching bracket, Cargo Run/Check/Test/Clippy, Start Debug and Save All on Build, project switching and folder refresh, font size and preferences toggles, and Help modals for toolchain/indexing status, keyboard shortcuts and About RSTX.
- Preferences stored in `<data_dir>/settings.json` (font size, format on save, inlay hints and save-all-on-build); saving `settings.json` in the editor reloads those values live. Formatting on save uses rustfmt for Rust when enabled, and `Preferences → Font` supports larger/smaller/reset (`Ctrl+=`, `Ctrl+-`, `Ctrl+0`).
- Workspace explorer labeled **FOLDERS**, rooted at the CLI path or current directory. It honors `.gitignore`, skips `target/`, sorts paths naturally (`ejercicio_1.rs` … `ejercicio_10.rs`), and can be hidden/shown with the discreet `☰` status-bar button or `Ctrl+B`.
- Tabbed editor with Ropey buffers, Rust/TOML Tree-sitter parsing, incremental syntax updates, Better Comments colors, line numbers, mouse selection, clipboard, undo/redo, and save. A `+` button next to the tabs creates a new untitled document.
- One Dark Pro palette and Material Icon Theme SVG assets embedded at compile time.
- App data under the OS-specific `ProjectDirs` location, with `bin/`, `cache/`, and `themes/` subdirectories.
- Background provisioning of official rust-analyzer and CodeLLDB releases, `.part` staging, Unix executable permissions, selective VSIX extraction, and a retry action when either tool is unavailable.
- Cargo Run, Test, Check, Clippy and Fmt actions with a bottom output/problems panel and live line-by-line output.
- rust-analyzer starts directly in stdio mode (without the unsupported `--stdio` argument), receives real file URIs and workspace roots, and processes document open/change/save notifications. Completion is triggered by identifier characters, `.`, `:`, and `Ctrl+Space`; its popup is anchored at the caret and shows item kinds and details. Snippet placeholders are selected and navigated with `Tab` / `Shift+Tab`. Hover is requested on pointer movement, F12 navigates to definitions, Shift+F12 (or Goto → Goto Reference) queries `textDocument/references`, Ctrl+. requests quick fixes, and published diagnostics render inline. Inlay hints render inline at their exact LSP column (for example `let resultado: i32 = ...`) instead of at the end of the line, and can be toggled from Preferences. A real-server integration test runs against `/home/grabiel/rust-learning/intro_lab` when `RUST_ANALYZER_PATH` points to a working rust-analyzer binary (otherwise it searches `PATH` and skips if none is usable).
- LSP stdio JSON-RPC transport helpers also cover references, hover, definition, inlay hints, quick fixes and shutdown.
- CodeLLDB VSIX release selection and selective extraction for the supported host platform. The app can build and launch under DAP, toggle gutter breakpoints, continue, step over/into/out and stop.
- Git blame at the clicked line, fuzzy Quick Open (`Ctrl+P`), workspace text search (`Ctrl+Shift+F`, capped at 3,000 results and skipping files over 2 MiB), and relative project path completion inside quoted Rust strings that respects `.gitignore` and omits `target/`.
- Run and Test target the active `src/bin/<name>.rs` automatically; Debug builds that binary specifically. Toolbar and window actions use compact, embedded SVG icons.
- crates.io stable version lookup on Cargo.toml open, with local metadata cache and per-dependency status markers.
- Embedded Taplo syntax validation and TOML formatting on save. Dependency version lookup covers normal, dev, build, workspace and target-specific tables, with a one-day cache and stale-cache offline fallback.

## Current integration boundaries

LSP completion, pointer hover, F12 definition navigation, Shift+F12 references, text `workspace/applyEdit` for open and closed workspace files, quick-fix text edits, asynchronous inline diagnostics and exact-column inlay-hint rendering are connected. Text edits and file resource operations (create, rename and delete) are staged within the workspace; a failed batch rolls back prior disk changes before open buffers are updated. Resource changes refresh the explorer and update or close affected tabs. DAP start/build, gutter breakpoints, execution controls, stopped-frame highlighting, Call Stack and Local Variables are connected. CodeLLDB and rust-analyzer are provisioned in the background. Global search runs in a background task and result clicks open the exact line. The output panel has Output, Problems and Debug views. Taplo validates and formats TOML; semantic TOML completion and code actions remain pending. The native menu bar drives the editor features through a single action dispatcher, and recent projects plus user preferences live only in the app-owned data directory.

## Shortcuts

- `Ctrl/Cmd+N`: new untitled file
- `Ctrl/Cmd+O`: open file dialog
- `Ctrl/Cmd+S`: save
- `Ctrl/Cmd+Shift+S`: save as
- `Ctrl/Cmd+W`: close active file
- `Ctrl/Cmd+Q`: quit
- `Ctrl/Cmd+Z`: undo
- `Ctrl/Cmd+Shift+Z` / `Ctrl/Cmd+Y`: redo
- `Ctrl/Cmd+C`, `X`, `V`, `A`: clipboard and select all
- `Ctrl/Cmd+/`: toggle line comment
- `Ctrl/Cmd+Shift+I`: format document
- `Ctrl/Cmd+L`: expand selection to line
- `Ctrl/Cmd+D`: expand selection to word
- `Ctrl/Cmd+B`: toggle side bar
- `Ctrl/Cmd+J`: toggle bottom panel
- `F11`: toggle full screen
- `Ctrl/Cmd+F`: find; `Ctrl/Cmd+H`: replace; `F3` / `Shift+F3`: find next/previous
- `Ctrl/Cmd+P`: fuzzy Quick Open
- `Ctrl/Cmd+Shift+F`: workspace text search
- `Ctrl/Cmd+Shift+P`: command palette (Cargo actions, tool retry, LSP restart, panel views, debug controls)
- `Ctrl/Cmd+G`: go to line; `Ctrl/Cmd+M`: jump to matching bracket
- `Ctrl/Cmd+Alt+P`: switch project / open folder
- `Ctrl/Cmd+=` / `+`, `Ctrl/Cmd+-`, `Ctrl/Cmd+0`: larger, smaller and reset font size
- `Ctrl/Cmd+.`: request quick fixes
- `F12`: go to definition; `Shift+F12`: go to reference
- `Enter` / `Tab` / `Esc` and arrow keys: completion and modal navigation
- Arrow keys, Home/End, Shift selection, click and drag: cursor and selection
- `Help → Keyboard Shortcuts` in the menu bar opens the full shortcut reference (including screenshot-style shortcut labels shown in each menu).

## Requirements and running

Install the system libraries listed in the [GPUI installation guide](https://gpui.rs/docs/installation/). Rust/Cargo must be installed for Cargo actions. Network access is needed to provision rust-analyzer and query crates.io; the editor remains available offline. If first-run provisioning fails, use **Retry download** in the status bar. The LSP actor retries startup until rust-analyzer is installed; retry also starts or refreshes the DAP actor after CodeLLDB is downloaded.

```sh
cargo run --release -p ide-app -- /path/to/workspace
```

On Linux, Wayland is enabled by default. For X11, install `xkbcommon-x11` development files and run:

```sh
cargo run --release -p ide-app --features ide-app/x11 -- /path/to/workspace
```

## Rendimiento y memoria

Optimizaciones aplicadas en `ide-app`, `ide-editor`, `ide-lsp` y el perfil release:

- **Resaltado por rango visible:** `SyntaxDocument` conserva el árbol completo de Tree-sitter actualizado de forma incremental. `highlight_byte_range` y `highlight_line_range` usan `QueryCursor::set_byte_range` y recortan los spans al rango pedido. El documento no almacena spans de todo el archivo. Los comentarios de bloque, las raw strings y Better Comments se colorean correctamente aunque crucen el inicio o el fin del viewport.
- **Caché de viewport:** cada `OpenDocument` guarda `(revision, line_range, spans)` del último rango resaltado. Al renderizar se pide el rango visible con un margen de ±50 líneas y solo se recalcula si cambia la revisión del buffer o si el rango visible sale de la caché.
- **Hover:** se ignora la misma posición `(línea, columna)`, se aplica un debounce de 150 ms y se cachean el Markdown y su traducción. `render()` no vuelve a parsear el contenido.
- **Inlay hints:** debounce de 150 ms para el rango visible con un margen de 20 líneas. Las ventanas repetidas se fusionan y cancelan para evitar peticiones en bucle. Al desactivar la preferencia se limpian las ventanas pendientes.
- **Cierre y limpieza:** al cerrar una pestaña se envía `textDocument/didClose` a `rust-analyzer` y se liberan el buffer, la sintaxis, los diagnósticos, los inlay hints y las cachés.
- **rust-analyzer:** `initializationOptions` limita la caché LRU a 64 entradas.
- **Perfil release:** `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"` y `panic = "abort"`.

Las pruebas de `ide-editor` cubren el rango pedido en un archivo grande y el recorte de comentarios multilínea y raw strings que cruzan el viewport.

## Workspace crates

`ide-app`, `ide-editor`, `ide-lsp`, `ide-dap`, `ide-cargo`, `ide-git`, `ide-theme`, `ide-i18n` y `ide-toolchain` separan la interfaz, la edición, los protocolos, las herramientas, los textos y los recursos.

## Validation

```sh
cargo fmt --all
cargo test --workspace
cargo clippy --workspace -- -D warnings
cargo build --release
```

To run the real rust-analyzer completion and hover integration test against the local `intro_lab` project:

```sh
RUST_ANALYZER_PATH="$HOME/.local/share/rustlangide/bin/rust-analyzer" cargo test -p ide-lsp --test real_rust_analyzer
```

Material Icon Theme SVG assets retain their MIT license in `crates/ide-theme/assets/icons/LICENSE-MATERIAL-ICON-THEME.txt`.

## Pendientes conocidos

Esta sección enumera las brechas de implementación conocidas al 21 de diciembre de 2026. Las comprobaciones de compilación y tests no equivalen a una prueba manual de todos los flujos gráficos.

### LSP y edición

- [x] Taplo está embebido para validación sintáctica y formato de TOML al guardar. Falta conectarlo como servidor para completion semántico y code actions; para Rust se usa `rust-analyzer`.
- [x] Aplicar `workspace/applyEdit` de texto y operaciones de recursos (crear, renombrar, borrar) con rollback de disco; el servidor falso verifica archivos creados, movidos, eliminados y restauración tras fallo. La UI actualiza pestañas y árbol del workspace.
- [ ] Extender el plan transaccional para secuencias dependientes del orden (por ejemplo, crear un archivo y editarlo o encadenar varios renombres en un mismo `documentChanges`).
- [x] Los snippets conservan los tabstops, seleccionan placeholders y avanzan con `Tab` / `Shift+Tab` hasta `$0`; los rangos usan índices de caracteres para soportar Unicode.
- [x] Mostrar hover al mover el puntero; requests anteriores se descartan cuando el puntero cambia de posición.
- [x] Inlay hints se solicitan por un comando LSP separado del completion, se actualizan sobre las líneas visibles y se dibujan en su columna LSP exacta (no al final de la línea); `Preferences → Toggle Inlay Hints` los habilita o deshabilita.
- [x] `textDocument/references` está implementado en el cliente LSP y conectado a `Goto → Goto Reference` / `Shift+F12` (abre la primera referencia encontrada).
- [ ] El servidor falso cubre initialize, didOpen, didChange, completion, `workspace/applyEdit` y shutdown; la prueba real cubre reinicio, completion recuperado y hover. Aún falta una prueba de solicitudes LSP simultáneas y una prueba de `textDocument/references`; la salida inesperada del servidor tiene una prueba dedicada.

### Interfaz y menús

- [x] Barra de menús nativa de 27 px sobre las pestañas con `div()` de GPUI, los diez menús de Sublime, submenús `Open Recent` / `Font`, atajos en gris, separadores, checks y cierre con clic fuera o `Esc`. El espacio libre usa `WindowControlArea::Drag` y los controles `-`, `□`, `×` llaman a `stop_propagation()`.
- [x] Diálogos nativos con `rfd`, recientes persistidos en `<data_dir>/recent.json`, ajustes en `<data_dir>/settings.json`, y modales de estado de toolchain, atajos de teclado y About RSTX.
- [x] Explorer con etiqueta `FOLDERS`, orden natural (`ejercicio_1.rs` … `ejercicio_10.rs`), botón `+` para nuevo archivo y botón `☰` en la barra de estado para mostrar/ocultar la sidebar (`Ctrl+B`).
- [ ] Verificar visualmente e interactuar con todos los menús, submenús, atajos, diálogos nativos y modales en Wayland y X11. El arranque en Wayland se comprobó sin errores, pero la sesión no permite inspección visual de la ventana.

### Toolchain y dependencias

- [x] Añadir expiración de un día a la caché de crates.io y cubrir `dev-dependencies`, `build-dependencies`, `workspace.dependencies` y tablas específicas por target; una copia cacheada obsoleta queda disponible sin red.
- [x] Probar descarga interrumpida y limpieza de `.part`, extracción de gzip/VSIX corruptos, permisos ejecutables, rechazo de rutas maliciosas y rollback si falla la activación de CodeLLDB.
- [ ] Añadir prueba HTTP de extremo a extremo para descarga y actualización de una instalación previa ante fallos reales de red.
- [ ] Ampliar la matriz de plataformas de CodeLLDB (incluido Windows ARM64 cuando haya release compatible) y probar los nombres de assets contra releases reales.

### Cargo, búsqueda y editor

- [ ] Probar visualmente el streaming, navegación de problemas, guardado con rustfmt, selección/portapapeles y scroll en Linux Wayland y X11. La app puede ejecutarse en Wayland; la automatización disponible en esta sesión no expone la ventana para captura o interacción visual.
- [ ] Verificar visualmente en Wayland y X11 el rediseño Sublime completo: barra de menús y controles de ventana, barra de pestañas con botón `+`, altura, cierre de pestañas, panel inferior, etiqueta `FOLDERS` y botón de cierre. La fuente DejaVu Sans Mono está embebida.
- [x] Calcular el resaltado de sintaxis solo para el rango visible con una caché de viewport de ±50 líneas, consultas Tree-sitter por rango de bytes y pruebas de recorte de comentarios multilínea y raw strings.
- [x] Cachear el Markdown de hover y su traducción con debounce de 150 ms, aplicar debounce de 150 ms a los inlay hints y liberar el estado al cerrar pestañas mediante `textDocument/didClose`.
- [ ] Volver a medir RAM y CPU en un archivo de estrés de ~100,000 líneas después de la caché de viewport. La medición anterior, previa a este cambio, dio ~352 MB RSS para `ide-app` y ~957 MB para `rust-analyzer` tras indexar.
- [x] Limitar búsquedas globales a 3,000 resultados y omitir archivos mayores a 2 MiB.
- [x] Hacer que Path Intellisense respete `.gitignore` y excluya `target/` y `.git/`.
- [ ] Añadir pruebas de integración UI para `workspace/applyEdit`, guardado/formato en disco y acciones de Cargo de extremo a extremo. El cliente LSP ya prueba una solicitud `workspace/applyEdit` que cambia un buffer abierto y un archivo cerrado; hay además una prueba de transacción de varios archivos en disco.

### Depurador y Git

- [ ] Permitir seleccionar el binario/target, argumentos, variables de entorno y directorio de trabajo del lanzamiento DAP. Actualmente se toma el primer ejecutable publicado por `cargo build` y se usan argumentos vacíos.
- [x] Añadir prueba de protocolo DAP contra adaptador falso: framing, evento detenido/terminado, breakpoints, stepping y desconexión.
- [ ] Verificar CodeLLDB y la navegación visual de breakpoints/stack en un workspace real; el build no demuestra que el adaptador funcione con todos los binarios Rust.
- [x] Añadir una prueba de blame en un repositorio Git temporal y comprobar autor y resumen del commit.
