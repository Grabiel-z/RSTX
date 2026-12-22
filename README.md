# RustlangIDE 1.0.0

RustlangIDE is a native Rust editor built with GPUI. It has an app-owned data directory and does not read VS Code extension folders.

## Implemented

- Workspace explorer rooted at the CLI path or current directory. It honors `.gitignore` and skips `target/`.
- Tabbed editor with Ropey buffers, Rust/TOML Tree-sitter parsing, incremental syntax updates, Better Comments colors, line numbers, mouse selection, clipboard, undo/redo, and save.
- One Dark Pro palette and Material Icon Theme SVG assets embedded at compile time.
- App data under the OS-specific `ProjectDirs` location, with `bin/`, `cache/`, and `themes/` subdirectories.
- Background provisioning of official rust-analyzer and CodeLLDB releases, `.part` staging, Unix executable permissions, selective VSIX extraction, and a retry action when either tool is unavailable.
- Cargo Run, Test, Check, Clippy and Fmt actions with a bottom output/problems panel and live line-by-line output.
- rust-analyzer starts directly in stdio mode (without the unsupported `--stdio` argument), receives real file URIs and workspace roots, and processes document open/change/save notifications. Completion is triggered by identifier characters, `.`, `:`, and `Ctrl+Space`; its popup is anchored at the caret and shows item kinds and details. Snippet placeholders are selected and navigated with `Tab` / `Shift+Tab`. Hover is requested on pointer movement, F12 navigates to definitions, Ctrl+. requests quick fixes, and published diagnostics render inline. A real-server integration test runs against `/home/grabiel/rust-learning/intro_lab` when `RUST_ANALYZER_PATH` points to a working rust-analyzer binary (otherwise it searches `PATH` and skips if none is usable).
- LSP stdio JSON-RPC transport helpers also cover hover, definition, inlay hints, quick fixes and shutdown.
- CodeLLDB VSIX release selection and selective extraction for the supported host platform. The app can build and launch under DAP, toggle gutter breakpoints, continue, step over/into/out and stop.
- Git blame at the clicked line, fuzzy Quick Open (`Ctrl+P`), workspace text search (`Ctrl+Shift+F`, capped at 3,000 results and skipping files over 2 MiB), and relative project path completion inside quoted Rust strings that respects `.gitignore` and omits `target/`.
- Run and Test target the active `src/bin/<name>.rs` automatically; Debug builds that binary specifically. Toolbar and window actions use compact, embedded SVG icons.
- crates.io stable version lookup on Cargo.toml open, with local metadata cache and per-dependency status markers.
- Embedded Taplo syntax validation and TOML formatting on save. Dependency version lookup covers normal, dev, build, workspace and target-specific tables, with a one-day cache and stale-cache offline fallback.

## Current integration boundaries

LSP completion, pointer hover, F12 definition navigation, text `workspace/applyEdit` for open and closed workspace files, quick-fix text edits, asynchronous inline diagnostics and inlay-hint rendering are connected. Text edits and file resource operations (create, rename and delete) are staged within the workspace; a failed batch rolls back prior disk changes before open buffers are updated. Resource changes refresh the explorer and update or close affected tabs. DAP start/build, gutter breakpoints, execution controls, stopped-frame highlighting, Call Stack and Local Variables are connected. CodeLLDB and rust-analyzer are provisioned in the background. Global search runs in a background task and result clicks open the exact line. The output panel has Output, Problems and Debug views. Taplo validates and formats TOML; semantic TOML completion and code actions remain pending.

## Shortcuts

- `Ctrl/Cmd+S`: save
- `Ctrl/Cmd+Z`: undo
- `Ctrl/Cmd+Shift+Z`: redo
- `Ctrl/Cmd+C`, `X`, `V`, `A`: clipboard and select all
- `Ctrl/Cmd+P`: fuzzy Quick Open
- `Ctrl/Cmd+Shift+F`: workspace text search
- `Ctrl/Cmd+Shift+P`: command palette (Cargo actions, tool retry, LSP restart, panel views, debug controls)
- `Ctrl/Cmd+.`: request quick fixes
- `F12`: go to definition
- `Enter` / `Tab` / `Esc` and arrow keys: completion and modal navigation
- Arrow keys, Home/End, Shift selection, click and drag: cursor and selection

## Requirements and running

Install the system libraries listed in the [GPUI installation guide](https://gpui.rs/docs/installation/). Rust/Cargo must be installed for Cargo actions. Network access is needed to provision rust-analyzer and query crates.io; the editor remains available offline. If first-run provisioning fails, use **Retry download** in the status bar. The LSP actor retries startup until rust-analyzer is installed; retry also starts or refreshes the DAP actor after CodeLLDB is downloaded.

```sh
cargo run --release -p ide-app -- /path/to/workspace
```

On Linux, Wayland is enabled by default. For X11, install `xkbcommon-x11` development files and run:

```sh
cargo run --release -p ide-app --features ide-app/x11 -- /path/to/workspace
```

## Workspace crates

`ide-app`, `ide-editor`, `ide-lsp`, `ide-dap`, `ide-cargo`, `ide-git`, `ide-theme`, and `ide-toolchain` separate UI, editing, protocols, tooling, and assets.

## Validation

```sh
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
- [x] Inlay hints se solicitan por un comando LSP separado del completion y se actualizan sobre las líneas realmente visibles, también al cambiar su contenido.
- [ ] El servidor falso cubre initialize, didOpen, didChange, completion, `workspace/applyEdit` y shutdown; la prueba real cubre reinicio, completion recuperado y hover. Aún falta una prueba de solicitudes LSP simultáneas; la salida inesperada del servidor tiene una prueba dedicada.

### Toolchain y dependencias

- [x] Añadir expiración de un día a la caché de crates.io y cubrir `dev-dependencies`, `build-dependencies`, `workspace.dependencies` y tablas específicas por target; una copia cacheada obsoleta queda disponible sin red.
- [x] Probar descarga interrumpida y limpieza de `.part`, extracción de gzip/VSIX corruptos, permisos ejecutables, rechazo de rutas maliciosas y rollback si falla la activación de CodeLLDB.
- [ ] Añadir prueba HTTP de extremo a extremo para descarga y actualización de una instalación previa ante fallos reales de red.
- [ ] Ampliar la matriz de plataformas de CodeLLDB (incluido Windows ARM64 cuando haya release compatible) y probar los nombres de assets contra releases reales.

### Cargo, búsqueda y editor

- [ ] Probar visualmente el streaming, navegación de problemas, guardado con rustfmt, selección/portapapeles y scroll en Linux Wayland y X11. La app puede ejecutarse en Wayland; la automatización disponible en esta sesión no expone la ventana para captura o interacción visual.
- [ ] Verificar visualmente en Wayland y X11 el rediseño Sublime: barra de pestañas con controles, altura, cierre de pestañas, panel inferior y botón de cierre. La fuente DejaVu Sans Mono está embebida.
- [x] Limitar búsquedas globales a 3,000 resultados y omitir archivos mayores a 2 MiB.
- [x] Hacer que Path Intellisense respete `.gitignore` y excluya `target/` y `.git/`.
- [ ] Añadir pruebas de integración UI para `workspace/applyEdit`, guardado/formato en disco y acciones de Cargo de extremo a extremo. El cliente LSP ya prueba una solicitud `workspace/applyEdit` que cambia un buffer abierto y un archivo cerrado; hay además una prueba de transacción de varios archivos en disco.

### Depurador y Git

- [ ] Permitir seleccionar el binario/target, argumentos, variables de entorno y directorio de trabajo del lanzamiento DAP. Actualmente se toma el primer ejecutable publicado por `cargo build` y se usan argumentos vacíos.
- [x] Añadir prueba de protocolo DAP contra adaptador falso: framing, evento detenido/terminado, breakpoints, stepping y desconexión.
- [ ] Verificar CodeLLDB y la navegación visual de breakpoints/stack en un workspace real; el build no demuestra que el adaptador funcione con todos los binarios Rust.
- [x] Añadir una prueba de blame en un repositorio Git temporal y comprobar autor y resumen del commit.
