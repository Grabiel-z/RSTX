# RustlangIDE 1.0.0

RustlangIDE is a native Rust editor built with GPUI. It has an app-owned data directory and does not read VS Code extension folders.

## Implemented

- Workspace explorer rooted at the CLI path or current directory. It honors `.gitignore` and skips `target/`.
- Tabbed editor with Ropey buffers, Rust/TOML Tree-sitter parsing, incremental syntax updates, Better Comments colors, line numbers, mouse selection, clipboard, undo/redo, and save.
- One Dark Pro palette and Material Icon Theme SVG assets embedded at compile time.
- App data under the OS-specific `ProjectDirs` location, with `bin/`, `cache/`, and `themes/` subdirectories.
- Background provisioning of official rust-analyzer and CodeLLDB releases, `.part` staging, Unix executable permissions, selective VSIX extraction, and a retry action when either tool is unavailable.
- Cargo Run, Test, Check, Clippy and Fmt actions with a bottom output/problems panel and live line-by-line output.
- rust-analyzer starts in a Tokio runtime in the background, receives document open/change/save notifications, and provides a keyboard navigable completion list with snippet expansion, click hover, F12 definition navigation, Ctrl+. quick fixes for text edits across open and on-disk documents, and rendered inlay hints. Published diagnostics are consumed asynchronously. LSP can be restarted from the command palette.
- LSP stdio JSON-RPC transport helpers also cover hover, definition, inlay hints, quick fixes and shutdown.
- CodeLLDB VSIX release selection and selective extraction for the supported host platform. The app can build and launch under DAP, toggle gutter breakpoints, continue, step over/into/out and stop.
- Git blame at the clicked line, fuzzy Quick Open (`Ctrl+P`), workspace text search (`Ctrl+Shift+F`), and relative project path completion inside quoted Rust strings.
- crates.io stable version lookup on Cargo.toml open, with local metadata cache and per-dependency status markers.

## Current integration boundaries

LSP completion, click hover, F12 definition navigation, text WorkspaceEdit application, asynchronous inline diagnostics and inlay-hint rendering are connected. WorkspaceEdit resource operations (create, rename, delete) and atomic rollback are pending. DAP start/build, gutter breakpoints, execution controls, stopped-frame highlighting, Call Stack and Local Variables are connected. CodeLLDB and rust-analyzer are provisioned in the background. Global search runs in a background task and result clicks open the exact line. The output panel has Output, Problems and Debug views. Taplo is not integrated, so TOML language features depend on rust-analyzer's TOML support.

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

Install the system libraries listed in the [GPUI installation guide](https://gpui.rs/docs/installation/). Rust/Cargo must be installed for Cargo actions. Network access is needed to provision rust-analyzer and query crates.io; the editor remains available offline. If first-run provisioning fails, use **Retry download** in the status bar; restart RustlangIDE after a successful retry to activate tools that were unavailable during startup.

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

Material Icon Theme SVG assets retain their MIT license in `crates/ide-theme/assets/icons/LICENSE-MATERIAL-ICON-THEME.txt`.

## Pendientes conocidos

Esta sección enumera las brechas de implementación conocidas al 21 de diciembre de 2026. Las comprobaciones de compilación y tests no equivalen a una prueba manual de todos los flujos gráficos.

### LSP y edición

- [ ] Integrar Taplo (crate o servidor gestionado) para validación, formato, completado y diagnósticos específicos de TOML. `rust-analyzer` es el único servidor actualmente iniciado.
- [ ] Si el aprovisionamiento falla durante el arranque, la acción de reintento descarga los binarios, pero los servicios no se inician en la sesión actual. Hace falta reiniciar RustlangIDE.
- [ ] Completar los mensajes cliente/servidor LSP: configuración responde con valores nulos; `workspace/applyEdit` se rechaza, y no se aplican operaciones de recursos (crear, renombrar o borrar archivos) de `WorkspaceEdit`.
- [ ] Mejorar snippets: se sustituyen placeholders por sus valores predeterminados, pero no existe navegación entre tabstops ni selección de placeholders.
- [ ] Mostrar hover al mover el puntero; actualmente se solicita al hacer clic en una línea.
- [ ] Actualizar inlay hints y diagnósticos sin depender de que haya una petición de completado para refrescar la vista completa y el rango visible.
- [ ] Añadir pruebas de integración de stdio contra un servidor LSP falso, incluidas reinicialización, solicitudes simultáneas, cierre inesperado y respuesta a solicitudes del servidor.
- [ ] Soportar operaciones de recursos LSP (crear, renombrar y borrar archivos) y rollback atómico para `WorkspaceEdit` en varios archivos.

### Toolchain y dependencias

- [ ] Arrancar/reiniciar automáticamente LSP y DAP tras una descarga exitosa en la acción de reintento, sin reiniciar la aplicación. El runtime Tokio de los actores ya está conectado.
- [ ] Añadir expiración/actualización a la caché de crates.io y cubrir dependencias de `dev-dependencies`, `build-dependencies`, `workspace.dependencies` y tablas específicas por target. La lectura actual se limita a `[dependencies]` del manifiesto abierto y la caché no expira.
- [ ] Cubrir descargas/extracción con pruebas de integración: archivos parciales, respuesta interrumpida, archivo corrupto, permisos, sustitución de instalación y rutas maliciosas dentro del VSIX.
- [ ] Ampliar la matriz de plataformas de CodeLLDB (incluido Windows ARM64 cuando haya release compatible) y probar los nombres de assets contra releases reales.

### Cargo, búsqueda y editor

- [ ] Probar visualmente el streaming, navegación de problemas, guardado con rustfmt, selección/portapapeles y scroll en Linux Wayland y X11; las verificaciones actuales son tests y compilación.
- [ ] Verificar visualmente en Wayland y X11 el rediseño Sublime: barra de pestañas con controles, altura y fallback tipográfico, cierre de pestañas, panel inferior y botón de cierre. El código aplica JetBrains Mono a 13 px y 22 px de línea; GPUI usa su fallback del sistema cuando no está instalada.
- [ ] Cancelar o limitar búsquedas globales en archivos grandes; actualmente cada archivo legible se carga completo en memoria.
- [ ] Hacer que Path Intellisense respete reglas de ignore y excluya carpetas generadas como `target/`; actualmente lista entradas directas del directorio correspondiente.
- [ ] Añadir pruebas para parseo de dependencias y ubicaciones, búsqueda global con `.gitignore`, `WorkspaceEdit` de varios archivos, guardado/formato y acciones de Cargo de extremo a extremo.

### Depurador y Git

- [ ] Permitir seleccionar el binario/target, argumentos, variables de entorno y directorio de trabajo del lanzamiento DAP. Actualmente se toma el primer ejecutable publicado por `cargo build` y se usan argumentos vacíos.
- [ ] Añadir pruebas de protocolo DAP contra un adaptador falso: framing, eventos, breakpoints, stepping, terminación y desconexión. La prueba actual de DAP solo valida argumentos JSON.
- [ ] Verificar CodeLLDB y la navegación visual de breakpoints/stack en un workspace real; el build no demuestra que el adaptador funcione con todos los binarios Rust.
- [ ] Añadir una prueba de blame en un repositorio Git temporal y comprobar autores/commits con fechas reales.
