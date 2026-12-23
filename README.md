# RSTX *(Rust Text)* — Road to 1.0.0

**RSTX** es un IDE nativo y ligero para Rust construido con GPUI. Usa su propio directorio de datos y configuración; no lee carpetas de extensiones de VS Code.

> **Estado: pre-release (`0.1.0-alpha`, serie 0.x).** Este proyecto está en camino a la versión 1.0.0 y **no está listo para uso general**. La serie 0.x es de desarrollo y evaluación: la interfaz, la configuración, los atajos y el formato de sesión pueden cambiar sin aviso, y no hay garantía de estabilidad. La versión 1.0.0 se reserva para cuando la fase de pruebas y la verificación estén completas.

## Índice

- [Arquitectura general](#arquitectura-general)
- [Responsabilidades de los crates](#responsabilidades-de-los-crates)
- [Estructura de directorios](#estructura-de-directorios)
- [Módulos importantes de `ide-app`](#módulos-importantes-de-ide-app)
- [Flujo de comandos](#flujo-de-comandos)
- [Gestión de estado](#gestión-de-estado)
- [Integración LSP y DAP](#integración-lsp-y-dap)
- [Rust Intelligence (Fase 1)](#rust-intelligence-fase-1)
- [Cargo Center y Test Explorer (Fase 2)](#cargo-center-y-test-explorer-fase-2)
- [Aplicación transaccional de WorkspaceEdit](#aplicación-transaccional-de-workspaceedit)
- [Terminal PTY y emulador VT](#terminal-pty-y-emulador-vt)
- [Configuración y persistencia](#configuración-y-persistencia)
- [Instalación y ejecución en Linux](#instalación-y-ejecución-en-linux)
- [Desarrollo, pruebas y compilación](#desarrollo-pruebas-y-compilación)
- [CI y validaciones](#ci-y-validaciones)
- [Atajos de teclado](#atajos-de-teclado)
- [Limitaciones reales conocidas](#limitaciones-reales-conocidas)
- [Contribuir y mantener](#contribuir-y-mantener)
- [Licencia](#licencia)

## Arquitectura general

RSTX separa la interfaz GPUI de los motores de edición, protocolos y herramientas. Los motores no dependen de GPUI y se pueden probar por separado.

```text
rstx (ide-app)
  ├─ app.rs / main.rs        ventana GPUI, recursos y arranque
  └─ ide/
       ├─ commands/          IdeCommand, dispatcher único y teclado
       ├─ editor/            búfer, entrada, vista, overlays y folding
       ├─ workspace/         sesión, pestañas, explorador y archivos
       ├─ integrations/      LSP, DAP, Cargo y Git
       ├─ terminal/          PTY, sesión y emulador VT100
       ├─ config/            config.toml, migración y persistencia
       ├─ state/             dominios de estado de RustIde
       └─ ui/                menús, modales, panel inferior y estado visual
  │
  ├─ ide-editor     Ropey, Tree-sitter, multi-cursor, folding, archivos binarios/grandes
  ├─ ide-lsp        cliente JSON-RPC stdio, diagnósticos, WorkspaceEdit y símbolos
  ├─ ide-dap        cliente DAP y adaptador de depuración
  ├─ ide-cargo      ejecución de Cargo, parseo de salida y selección de binarios
  ├─ ide-git        Git Gutter, blame y parseo de hunks
  ├─ ide-theme      tema One Dark Pro e iconos SVG embebidos
  ├─ ide-i18n       textos en español e inglés
  └─ ide-toolchain  descarga y verificación de rust-analyzer y CodeLLDB
```

El estado de la aplicación vive en `RustIde` (`ide-app`) y se agrupa por dominios en `ide/state/`: `workspace` (`WorkspaceState`), `editor` (`EditorState`), `language` (`LanguageState`), `build` (`BuildState`), `cargo_center` (`CargoCenterState`), `test_explorer` (`TestExplorerState`), `debugger` (`DebuggerState`), `terminal` (`TerminalState`), `git` (`GitState`), `ui` (`UiState`) y `preferences` (`PreferencesState`). Los motores devuelven datos y resultados; la capa `ide/` coordina la interfaz y las tareas asíncronas.

## Responsabilidades de los crates

| Crate | Responsabilidad |
| --- | --- |
| `ide-app` | Binario `rstx`, ventana GPUI, estado de la aplicación, comandos, UI, sesión, configuración y coordinación de integraciones. |
| `ide-editor` | Búfer Ropey, edición multi-cursor, auto-pares, selección, deshacer/rehacer, archivos binarios y Modo Archivo Grande, sintaxis Tree-sitter para Rust y TOML, folding y detección de archivos. |
| `ide-lsp` | Transporte JSON-RPC por stdio, cliente LSP, conversión de posiciones UTF-16, diagnósticos, completado con Auto Import, hover, definición/referencias, typeDefinition, implementation, workspace/symbol, call hierarchy, macro expansion, semantic tokens, correcciones rápidas, rename y aplicación transaccional de `WorkspaceEdit`. |
| `ide-dap` | Protocolo DAP, framing de mensajes, peticiones de depuración y adaptador de prueba. |
| `ide-cargo` | Metadatos reales del workspace (`cargo metadata --format-version 1 --no-deps`), modelos de paquetes/targets, construcción segura de argumentos (`build`, `build --release`, `run`, `check`, `test`, `clippy`, `fmt`), ejecución cancelable con árbol de procesos, descubrimiento de pruebas (`cargo test -- --list` por target y doctests), parseo de resultados de libtest, diagnósticos y selección de binarios. |
| `ide-git` | Parseo de estado, diffs y hunks para Git Gutter y atribución de líneas (blame). |
| `ide-theme` | Tema oscuro, paleta y recursos SVG de iconos embebidos. |
| `ide-i18n` | Catálogos de textos `es`/`en` con las mismas claves. |
| `ide-toolchain` | Localización, descarga, extracción y verificación de herramientas externas (rust-analyzer y CodeLLDB). |

## Estructura de directorios

```text
.
├── Cargo.toml, Cargo.lock, rust-toolchain.toml
├── crates/
│   ├── ide-app/
│   │   └── src/
│   │       ├── main.rs, lib.rs, app.rs
│   │       └── ide/
│   │           ├── commands/{command,dispatcher,keyboard}.rs
│   │           ├── config/{mod,persistence}.rs
│   │           ├── editor/{mod,input,view,overlays,folding}.rs
│   │           ├── integrations/{mod,lsp,explain,debug,cargo,git}.rs
│   │           ├── state/{mod,build,cargo_center,debugger,editor,git,language,preferences,terminal,test_explorer,ui,workspace}.rs
│   │           ├── terminal/{mod,session,emulator}.rs
│   │           ├── ui/{mod,cargo_center,layout,menu,palette,panels,status_bar,test_explorer}.rs
│   │           ├── workspace/{mod,documents,explorer}.rs
│   │           ├── workspace_edit.rs (envoltorio de aplicación)
│   │           └── tests.rs
│   ├── ide-editor/src/ (lib, buffer/{mod,cursor,history}, files/{mod,persistence,inspection}, syntax/{mod,folding}, toml, tests)
│   ├── ide-lsp/ (src/{lib,client,completion,conversion,diagnostics,protocol,semantic,transport,workspace_edit,tests}, tests/real_rust_analyzer.rs)
│   ├── ide-cargo/ (src/{lib,metadata,command,test_runner}, tests/real_cargo.rs)
│   ├── ide-dap/, ide-git/, ide-theme/, ide-i18n/, ide-toolchain/
├── packaging/linux/{install.sh,uninstall.sh,rstx.desktop,rstx.svg}
├── .github/workflows/{ci.yml,cla.yml}
├── CONTRIBUTING.md, CLA.md, LICENSE
└── README.md
```

## Módulos importantes de `ide-app`

- `app.rs` / `main.rs`: punto de entrada CLI (`rstx`, `rstx .`, `rstx archivo.rs`, `--version`, `--help`), creación de la ventana GPUI, carga de recursos, arranque de toolchain, LSP y escaneo inicial. Al cerrar, `Drop` cierra la terminal y guarda la sesión.
- `ide/commands/`: `IdeCommand` define las acciones; `dispatcher.rs` es el único punto que las ejecuta; `keyboard.rs` mantiene la lista de atajos. Las entradas de menú y la Command Palette resuelven el mismo ID de comando.
- `ide/editor/`: entrada de teclado y ratón, edición, selección, cursores múltiples, autocompletado, hover, diagnósticos, folding, vista de pestañas y Split View.
- `ide/workspace/`: apertura de archivos, explorador, pestañas, restauración de sesión, apertura rápida, búsqueda global y cambios de recursos en pestañas abiertas.
- `ide/integrations/`: actores y tareas de LSP, DAP, Cargo y Git. Las tareas dejan de enviarse o se cancelan cuando cambia el documento o la consulta.
- `ide/terminal/`: crea el PTY de forma perezosa, reenvía bytes al emulador VT100 y garantiza el cierre y reaping del proceso hijo.
- `ide/config/`: valores por defecto, lectura/escritura de `config.toml`, migración desde `settings.json` y recarga en vivo por sondeo de mtime.
- `ide/state/`: define los dominios de estado (`WorkspaceState`, `EditorState`, `LanguageState`, `BuildState`, `CargoCenterState`, `TestExplorerState`, `DebuggerState`, `TerminalState`, `GitState`, `UiState` y `PreferencesState`) que `RustIde` reúne.
- `ide/ui/`: barra de menús integrada en la ventana, modales, Command Palette, Goto Symbol, panel inferior (incluidos Cargo Center y Test Explorer) y barra de estado.

## Flujo de comandos

1. La entrada de teclado o un clic en un menú produce un `IdeCommand` o su ID.
2. El dispatcher único busca el comando y lo ejecuta sobre `RustIde`.
3. El comando modifica el estado del dominio correspondiente o lanza una tarea asíncrona (LSP, Git, Cargo, DAP, búsqueda, disco).
4. Los resultados vuelven al hilo de interfaz mediante notificaciones/estado y se solicita repintado.
5. La Command Palette y los menús consultan la misma definición de comandos y atajos.

## Gestión de estado

- `RustIde` es el propietario del estado. Los submódulos de `ide/state/` agrupan los campos y operaciones; no hay estado global mutable de la interfaz.
- Los búferes abiertos, pestañas, cursores, borradores, scroll, Split View y diagnóstico viven en el estado del editor/workspace.
- La terminal mantiene su sesión PTY y su emulador independientes del búfer del editor.
- Las tareas pesadas se ejecutan fuera del hilo de UI. La sintaxis de archivos grandes se actualiza de forma incremental y solo se intercambia si la versión del búfer sigue vigente.
- Al cerrar una pestaña se liberan búfer, árbol sintáctico, diagnósticos y cachés asociadas.

## Integración LSP y DAP

- **LSP:** `ide-lsp` habla JSON-RPC por stdio y soporta inicialización, apertura/cambio/cierre de documentos, sincronización incremental cuando el servidor la admite, completado, hover, definición, referencias, símbolos, sugerencias en línea, diagnósticos, correcciones rápidas, `prepareRename`/rename y `workspace/applyEdit`. Las peticiones obsoletas se cancelan con `$/cancelRequest`.
- **Fase 1:** el mismo actor LSP reenvía `textDocument/typeDefinition`, `textDocument/implementation`, `workspace/symbol`, `textDocument/prepareCallHierarchy`, `callHierarchy/incomingCalls`, `callHierarchy/outgoingCalls`, `rust-analyzer/expandMacro`, `textDocument/semanticTokens/full` y `completionItem/resolve`. No hay servidores adicionales ni índices paralelos.
- **rust-analyzer:** se localiza o descarga en segundo plano en el directorio de datos de la aplicación y se inicia en modo stdio. La app lo arranca, lo reinicia si es necesario y lo apaga al cerrar.
- **DAP:** `ide-dap` implementa el framing y las peticiones del protocolo; `ide/integrations/debug.rs` coordina el inicio de la compilación, los puntos de interrupción, continuar, avanzar, entrar, salir, detener, pila de llamadas y variables. CodeLLDB se descarga en segundo plano para la plataforma compatible.
- **Errores y recursos:** los fallos de servidor o adaptador se notifican en la interfaz; al salir se cierran los procesos hijos.

## Rust Intelligence (Fase 1)

RSTX delega toda la inteligencia Rust en la instancia única de rust-analyzer del actor LSP. Las peticiones se ejecutan en segundo plano, son cancelables cuando cambia el documento o la consulta y nunca bloquean el hilo de UI.

| Funcionalidad | Comportamiento | Dependencia del servidor |
| --- | --- | --- |
| Go to Type Definition | `textDocument/typeDefinition` sobre variable, expresión o tipo. Con un resultado abre el archivo; con varios muestra un selector navegable. | `typeDefinitionProvider` |
| Go to Implementation | `textDocument/implementation` desde un trait o símbolo; lista todas las implementaciones y permite elegir. | `implementationProvider` |
| Workspace Symbols | `workspace/symbol` con búsqueda fuzzy cancelable en todo el workspace; muestra tipo, contenedor, archivo y línea. El cliente limita la lista a 200 entradas y la vista a 50 filas. | `workspaceSymbolProvider` |
| Call Hierarchy | `prepareCallHierarchy` + `incomingCalls`/`outgoingCalls` bajo demanda; vista compacta con dirección, tipo, archivo y línea. `i`/`o` exploran llamadas del elemento seleccionado (máx. 50 por consulta); no se construye un grafo completo. | `callHierarchyProvider` |
| Macro Expansion | `rust-analyzer/expandMacro` en una vista de solo lectura con resaltado Rust, scroll, copiar y cerrar. No modifica el archivo. | Extensión `rust-analyzer/expandMacro` |
| Semantic Highlighting | `textDocument/semanticTokens/full` con la leyenda real del servidor (`SemanticTokensLegend`), fusionado con Tree-sitter sin solapar. Roles semánticos del tema One Dark Pro; `async`/`mutable` en cursiva, `unsafe` en negrita y `public` en peso medio. | `semanticTokensProvider.full` y leyenda |
| Auto Import | El cliente anuncia `completionItem.resolveSupport` para `additionalTextEdits` y resuelve candidatos con `data.imports`; al aceptar aplica el texto y las ediciones de importación mediante el motor transaccional `WorkspaceEdit`, conservando snippets y tabstops. | `completionProvider.resolveProvider` |
| Rust Error Explainer | `rustc --explain E####` (sin shell, con validación `E` + 4 dígitos, timeout de 5 s, salida limitada a 64 KiB y caché de 16 códigos). Se abre en una vista de solo lectura. | `rustc` en la toolchain activa (`RUSTC` o `PATH`) |
| Hover e Inlay Hints | Hover Markdown con bloques de código, encabezados, texto en negrita, enlaces y código en línea; inlay hints por ventana visible con caché y cancelación. | `hoverProvider` / `inlayHintProvider` |

Comandos nuevos (Command Palette y menús; no se añadieron atajos nuevos para no chocar con los existentes):

- `Goto: Type Definition` (`goto.type_definition`)
- `Goto: Implementation` (`goto.implementation`)
- `Rust: Workspace Symbols` (`rust.workspace_symbols`)
- `Rust: Expand Macro` (`rust.expand_macro`)
- `Rust: Call Hierarchy` (`rust.call_hierarchy`)
- `Rust: Incoming Calls` (`rust.incoming_calls`)
- `Rust: Outgoing Calls` (`rust.outgoing_calls`)
- `Rust: Explain Error` (`rust.explain_error`)

Interacción en overlays:

- **Workspace Symbols:** escribe para filtrar, `↑/↓`, `Enter` para abrir, `Esc` para cerrar.
- **Selector de navegación:** `↑/↓`, `Enter`, `Esc`.
- **Call Hierarchy:** `↑/↓`, `Enter` abre la llamada seleccionada, `i`/`o` consulta llamadas entrantes/salientes, `Esc` cierra. También hay botones de ratón.
- **Expand Macro y Explain Error:** scroll, botón Copiar (macro), `Ctrl/Cmd+C` para copiar, botón Cerrar, `Esc` o `Ctrl/Cmd+W` para volver al editor.
- **Explain Error desde Problems:** botón `Explicar`/`Explain` junto a los diagnósticos con código `E####`; también desde el cursor con el comando de paleta.

Límites y dependencias reales:

- La expansión de macros y los tokens semánticos requieren el soporte correspondiente de la versión de rust-analyzer; si no hay leyenda semántica se conserva Tree-sitter sin errores.
- Workspace Symbols devuelve los resultados que rust-analyzer indexa para la consulta enviada (una consulta vacía devuelve solo módulos/crates; al escribir aparecen funciones, structs, enums, traits, métodos y constantes).
- El Error Explainer usa `rustc` de la toolchain activa; no necesita red ni IA y no aplica correcciones automáticas.
- Las cachés nuevas están acotadas: 16 explicaciones, 50 llamadas por consulta, 200 símbolos de workspace y 50 000 tokens semánticos por documento.

## Cargo Center y Test Explorer (Fase 2)

Cargo Center y Test Explorer comparten los metadatos reales de Cargo y un único ejecutor centralizado en `ide/integrations/cargo.rs`. Solo puede haber una operación de Cargo o ejecución de pruebas activa a la vez: si se intenta lanzar otra, RSTX lo informa en la barra de estado sin sobrescribir resultados. Las tareas corren en Tokio fuera del hilo de GPUI y la cancelación mata el grupo de procesos completo (Cargo, `rustc` y el binario de pruebas).

### Cargo Center

- **Abrir:** botón `Cargo` de la barra superior, pestaña `CARGO CENTER` del panel inferior, menú `Tools → Cargo Center` o Command Palette `Cargo: Open Cargo Center`.
- **Reconocimiento:** ejecuta `cargo metadata --format-version 1 --no-deps` en segundo plano y muestra el workspace, sus paquetes y todos los targets (library, binary, example, integration test, bench) con selección jerárquica. Si el manifiesto falla o no existe, muestra el error sin bloquear la interfaz. El reconocimiento se repite al cambiar de workspace, al refrescar y cuando cambia el `mtime` de los `Cargo.toml` conocidos.
- **Selección:** clic en `Workspace` para todo el workspace, en un paquete para ese paquete, o en un target concreto (por ejemplo `bin cli`) para aislarlo. El botón `Release` alterna el perfil; acciones como `Build Release` siempre usan release.
- **Operaciones:** `Build`, `Build Release`, `Run`, `Check`, `Test`, `Clippy` y `Format` (también en Command Palette como `Cargo: Build`, `Cargo: Build Release`, etc.). `Run` solo acepta targets `bin` o `example`; si se selecciona una library o un test, RSTX informa de la selección inválida sin ejecutar nada.
- **Argumentos:** el campo `Program arguments` acepta argumentos del programa (no de Cargo), con comillas simples o dobles para agrupar palabras. Solo se añaden tras `--` en `cargo run`; nunca se invoca un shell.
- **Salida:** muestra el comando ejecutado, salida estándar/error en streaming, estado (`Running`, `Completed`, `Failed`, `Cancelled`), código de salida, tiempo transcurrido y diagnósticos clicables que abren el archivo y la línea. La salida se limita a 2 000 líneas. Los botones `Refresh` y `Cancel` están en la cabecera del panel.
- **Errores de compilación:** se reutilizan los diagnósticos JSON de Cargo y el panel `PROBLEMS` existente; no se duplica el sistema de diagnósticos de rust-analyzer.

### Test Explorer

- **Abrir:** botón `Tests` de la barra superior, pestaña `TEST EXPLORER`, menú `Tools → Test Explorer` o Command Palette `Tests: Open Test Explorer`.
- **Descubrimiento:** ejecuta `cargo test --no-run -p <paquete>` y después `cargo test --list` por cada target testable del paquete (`--lib`, `--bin`, `--test`, `--example`, `--bench`) y `cargo test --doc -- --list` para doctests. No ejecuta la suite completa para listar pruebas; cada paquete se compila y lista por separado. La lista se guarda en memoria de sesión y no se redescubre cada vez que se abre el panel; `Refresh` fuerza un descubrimiento nuevo.
- **Organización:** árbol `Paquete → Target → módulos (::) → prueba`. Cada paquete y target tiene un botón `▶` para ejecutar su grupo; las pruebas individuales tienen `▶` para ejecutarse solas. El filtro de texto y los grupos colapsables están en el panel.
- **Estados:** `Not run`, `Running`, `Passed`, `Failed` e `Ignored`, confirmados solo por eventos reales de libtest. Al iniciar una ejecución se limpian los resultados anteriores y el resumen muestra total, aprobadas, fallidas, ignoradas y duración de la ejecución actual.
- **Ejecución individual:** usa `cargo test -p <paquete> <selector de target> -- --exact <nombre>`; los doctests usan `cargo test --doc -p <paquete> -- <nombre>` porque rustdoc no admite `--exact`. Así no se ejecutan pruebas de otros paquetes ni coincidencias parciales.
- **Grupos:** `Package`, `Target`, `Run All` (workspace con `--no-fail-fast`) y `Rerun Failed`, que ejecuta solo las pruebas fallidas de la última ejecución con sus identificadores reales de paquete, target y nombre.
- **Detalles:** al seleccionar una prueba se muestra nombre, paquete, target, estado, duración, ubicación si se identifica (botón `Open` para ir al archivo/línea), y salida de fallo o errores de compilación. Los fallos se marcan en rojo y el resumen superior indica el estado de la última ejecución.
- **Cancelación:** `Cancel` detiene Cargo y el proceso de pruebas; las pruebas sin resultado confirmado vuelven a `Not run` y la ejecución se marca `Cancelled`.

Comandos nuevos (sin atajos nuevos para no chocar con los existentes):

- `Cargo: Open Cargo Center` (`cargo.center`)
- `Cargo: Build` (`cargo.build`)
- `Cargo: Build Release` (`cargo.build_release`)
- `Cargo: Cancel Operation` (`cargo.cancel`)
- `Tests: Open Test Explorer` (`tests.open`)
- `Tests: Run All` (`tests.run_all`)
- `Tests: Rerun Failed` (`tests.rerun_failed`)

## Aplicación transaccional de WorkspaceEdit

`ide_lsp::apply_workspace_edit` aplica un `WorkspaceEdit` en orden:

1. Valida que las rutas de recursos estén dentro de la raíz del workspace.
2. Prepara los cambios de disco en archivos temporales y guarda copias de respaldo.
3. Ejecuta la secuencia ordenada: creación de archivos, edición de archivos abiertos o cerrados, cadenas de renombrado y ediciones posteriores al renombrado.
4. Mantiene sincronizados los búferes abiertos: un renombrado mueve el contenido sin dejar actualizaciones obsoletas; las ediciones siguientes se aplican al búfer renombrado.
5. Si cualquier paso falla, revierte los cambios ya aplicados y restaura los archivos anteriores.
6. Devuelve actualizaciones de texto para búferes abiertos y operaciones de recursos para que la app actualice pestañas y explorador.

La app aplica primero las actualizaciones de recursos y después las de texto para evitar rutas obsoletas. Las pruebas cubren secuencias crear→editar, cadenas de renombrado, renombrado con edición posterior, rollback y orden de inserciones en la misma posición.

## Terminal PTY y emulador VT

- La terminal se abre de forma perezosa al mostrar el panel y usa `portable-pty`.
- Un hilo lector reenvía la salida del PTY al emulador `vt100` y despierta la interfaz.
- La entrada de teclado se envía a la sesión cuando la terminal tiene el foco; `Esc` libera el foco y `Ctrl+`` alterna el panel.
- El emulador procesa colores ANSI, movimiento de cursor, borrado de pantalla, scroll y redimensionado.
- Al cerrar la pestaña, la app o el proceso, `TerminalSession` termina el hijo y espera su reaping (incluido el caso de procesos que ignoran el cierre). Las pruebas verifican streaming de bytes y reaping del hijo.

## Configuración y persistencia

- **Configuración principal:** `~/.config/rstx/config.toml`. Se crea con valores por defecto y se recarga en vivo cuando cambia el archivo. Incluye tamaño de fuente, preferencias del editor, etc.
- **Migración:** si existe el antiguo `settings.json` en el directorio de datos de la app, se migran una sola vez las claves nuevas sin sobrescribir valores ya presentes en `config.toml`. Un archivo corrupto no se destruye: se usa el respaldo en memoria.
- **Sesión / Hot Exit:** `~/.local/share/rstx/session.json` guarda pestañas abiertas, borradores sin guardar, cursores, pestaña activa, Split View y posiciones de scroll. Al arrancar se restauran los borradores y cursores. El Split View se restaura solo si hay al menos dos pestañas (necesita un segundo panel).
- **Recientes:** hasta 12 archivos o carpetas recientes en el directorio de datos de la app.
- **Guardado:** escritura atómica con archivo temporal en el mismo directorio, `sync_all()` y `rename`. Los archivos binarios no se sobrescriben como texto.

## Instalación y ejecución en Linux

Requisitos de compilación en Debian/Ubuntu (los mismos que usa CI):

```sh
sudo apt-get install -y --no-install-recommends \
  build-essential pkg-config libwebkit2gtk-4.1-dev libxkbcommon-dev \
  libxkbcommon-x11-dev libx11-dev libxcb1-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libwayland-dev libvulkan1 \
  mesa-vulkan-drivers libssl-dev libfontconfig1-dev libfreetype-dev \
  libasound2-dev clang python3
```

Compilar y ejecutar:

```sh
cargo build --release --bin rstx
./target/release/rstx                 # restaura la última sesión
./target/release/rstx .               # abre el directorio actual
./target/release/rstx ruta/archivo.rs # abre un archivo en su workspace
./target/release/rstx --version
./target/release/rstx --help
```

Instalación local de usuario (sin root):

```sh
packaging/linux/install.sh
# instala ~/.local/bin/rstx, lanzador .desktop e icono SVG
packaging/linux/uninstall.sh
```

Instalación en el sistema (usa `sudo` para escribir en `/usr/local`):

```sh
packaging/linux/install.sh --system
packaging/linux/uninstall.sh --system
```

Nota de compilación X11: si el sistema tiene `libxkbcommon-x11.so.0` pero falta el enlace de desarrollo `libxkbcommon-x11.so`, instala `libxkbcommon-x11-dev` o compila con la feature `x11`. Wayland es la plataforma prioritaria; la feature `x11` se usa para probar en X11/XWayland.

## Desarrollo, pruebas y compilación

```sh
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release --bin rstx
cargo run --release --bin rstx -- --version
cargo run --release --bin rstx -- --help
```

Prueba de integración con rust-analyzer real: crea un proyecto Cargo temporal, abre documentos, prueba completado, hover, typeDefinition, implementation, workspace/symbol, call hierarchy, expandMacro, semantic tokens, Auto Import y aplica la importación de `HashMap`. También prueba el reinicio y el apagado limpio. Se omite si no hay servidor:

```sh
RUST_ANALYZER_PATH="$HOME/.local/share/rustlangide/bin/rust-analyzer" \
  cargo test -p ide-lsp --test real_rust_analyzer
```

La cobertura de pruebas del workspace incluye:

- `ide-app`: CLI, comandos/menús/atajos, round-trip de configuración, migración, sesión, búsqueda global cancelable, explorador, Command Palette, Goto Symbol, emulador de terminal, streaming y reaping del PTY, y edición de workspace.
- `ide-editor`: Ropey y Unicode, multi-cursor y undo conjunto, auto-pares, acciones de línea, guardado atómico, archivos binarios/grandes, sintaxis incremental, folding, selección TOML.
- `ide-lsp`: WorkspaceEdit ordenado y rollback, rename de búfer abierto, `prepareRename`, símbolos, inserción en la misma posición, typeDefinition/implementation, workspace symbols, call hierarchy, macro expansion, semantic tokens, Auto Import con `additionalTextEdits` y `completionItem/resolve`, protocolo falso de extremo a extremo, cierre inesperado del servidor y rust-analyzer real (proyecto temporal con trait/impls, módulos, macro declarativa, `vec!`, `println!`, `HashMap` sin importar, hover e inlay hints).
- `ide-dap`, `ide-git`, `ide-i18n`: framing y adaptador falso, hunks de Git y paridad de claves de idioma.
- `ide-cargo`: pruebas unitarias de metadata, workspaces multi-paquete, selección de targets, argumentos seguros, listados y resultados de libtest, errores y entradas malformadas; pruebas de integración reales en `tests/real_cargo.rs` con un workspace temporal (librería, binario, dos paquetes, unit tests, integration tests, doctests, prueba aprobada, fallida e ignorada) que ejecutan Cargo de verdad para metadata, descubrimiento, prueba individual, target, paquete, workspace, reejecución de fallidas y cancelación del árbol de procesos.

## CI y validaciones

`.github/workflows/ci.yml` se ejecuta en `push` a `main` y en Pull Requests:

1. Instala dependencias Linux (incluye `libxkbcommon-x11-dev`).
2. Instala Rust estable con `rustfmt` y `clippy`.
3. Ejecuta `cargo fmt --all -- --check`.
4. Ejecuta `cargo test --workspace`.
5. Ejecuta `cargo clippy --workspace --all-targets -- -D warnings`.
6. Ejecuta `cargo build --release --bin rstx`.

El workflow `.github/workflows/cla.yml` gestiona la firma del CLA en Pull Requests.

## Atajos de teclado

- `Ctrl/Cmd+N`, `Ctrl/Cmd+O`, `Ctrl/Cmd+S`, `Ctrl/Cmd+Shift+S`, `Ctrl/Cmd+W`, `Ctrl/Cmd+Q`: archivo nuevo, abrir, guardar, guardar como, cerrar y salir.
- `Ctrl/Cmd+Z`, `Ctrl/Cmd+Shift+Z` / `Ctrl/Cmd+Y`, `Ctrl/Cmd+C/X/V/A`: deshacer, rehacer, portapapeles y seleccionar todo.
- `Ctrl/Cmd+/`: comentar o descomentar; `Ctrl/Cmd+Shift+I`: formatear documento.
- `Ctrl/Cmd+D`: seleccionar siguiente coincidencia (multi-cursor); `Alt+Click`: añadir o quitar cursor; `Esc`: volver a un cursor.
- `Ctrl/Cmd+B`, `Ctrl/Cmd+J`, ``Ctrl+` ``: barra lateral, panel inferior y terminal integrada.
- `Ctrl/Cmd+\`: Split View.
- `F11`: pantalla completa.
- `Ctrl/Cmd+F`, `Ctrl/Cmd+H`, `F3` / `Shift+F3`: buscar, reemplazar, siguiente/anterior.
- `Ctrl/Cmd+P`: apertura rápida; `Ctrl/Cmd+Shift+F`: buscar en archivos; `Ctrl/Cmd+Shift+P`: Command Palette.
- `Ctrl/Cmd+R`: Goto Symbol; `Ctrl/Cmd+G`: ir a línea; `Ctrl/Cmd+M`: llave coincidente.
- `Ctrl/Cmd+Alt+P`: cambiar de proyecto; `Ctrl/Cmd+=`, `Ctrl/Cmd+-`, `Ctrl/Cmd+0`: tamaño de fuente.
- `Ctrl/Cmd+.`: correcciones rápidas; `F2`: renombrar símbolo.
- `Alt+↑/↓`: mover línea o selección; `Ctrl/Cmd+Shift+D`: duplicar línea o selección.
- `F12`: ir a definición; `Shift+F12`: ir a referencia.
- `Enter`, `Tab`, `Esc` y flechas: navegación de autocompletado y modales. En la terminal enfocada, `Esc` libera el foco.
- `Ayuda → Atajos de teclado` muestra la referencia completa en la app.

## Limitaciones reales conocidas

- **Verificación gráfica en Wayland:** en esta máquina Debian GNOME Wayland la app arranca y crea sus procesos hijos (rust-analyzer, proc-macro-srv), pero la captura de pantalla del compositor fue denegada para el proceso de prueba, el portal de captura requiere confirmación interactiva y no hay herramientas Wayland de captura/entrada instaladas. La verificación visual e interactiva se realizó en X11 mediante XWayland.
- **Entrada sintética X11/XIM:** con el servidor de entrada XIM/ibus de esta sesión, la automatización XTest duplicó eventos de teclado (texto y atajos repetidos). Es un artefacto del entorno de automatización; no se verificó con teclado físico real. Los flujos verificados con ratón/menús o con la entrada esperada se indican en el informe de la fase.
- **Compilación X11 local:** requiere `libxkbcommon-x11-dev`; en un Debian sin el enlace de desarrollo se compiló usando un enlace temporal en `LIBRARY_PATH`. CI instala el paquete de desarrollo.
- **TOML:** incluye validación y formato con Taplo; no hay autocompletado semántico ni acciones de código LSP para TOML.
- **DAP:** la depuración real requiere CodeLLDB descargado (red) y un binario compilado; la automatización gráfica de todos los flujos de depuración no se ejecutó en esta fase. El protocolo y el adaptador falso están cubiertos por pruebas.
- **Git Gutter:** el parseo de hunks/marcadores y el blame están implementados y probados; no se verificó visualmente cada marcador de margen en esta fase.
- **Rendimiento y memoria:** no se midió RAM en repositorios grandes ni estrés de larga duración. Las métricas de la Fase 1 se tomaron en un proyecto Cargo pequeño y están documentadas en el informe de entrega; no constituyen un presupuesto de rendimiento.
- **Dependencias del servidor:** Auto Import necesita `completionItem.resolveProvider`; Semantic Highlighting necesita `semanticTokensProvider` con leyenda; Expand Macro necesita la extensión `rust-analyzer/expandMacro`. Si faltan, RSTX informa del error o mantiene el respaldo Tree-sitter.
- **Error Explainer:** requiere `rustc` disponible (`RUSTC` o `PATH`); los códigos distintos de `E####` no se explican y `rustc --explain` solo cubre errores con explicación extendida.
- **Lenguajes:** el análisis sintáctico integrado y el LSP están orientados a Rust (más Tree-sitter/Taplo para TOML); otros lenguajes se abren como texto plano.
- **Cargo Center / Test Explorer:** solo se permite una operación de Cargo o ejecución de pruebas activa a la vez; no hay colas ni ejecuciones concurrentes. El descubrimiento compila los targets de pruebas del paquete (puede tardar en proyectos grandes) y requiere el toolchain de Cargo disponible. libtest no informa duración por prueba individual: la duración mostrada es la del resumen de la ejecución. Los benchmarks no se listan como pruebas. Los doctests individuales usan filtro por nombre porque `--exact` no funciona con rustdoc. No se persisten resultados de pruebas entre sesiones ni hay configuraciones de depuración avanzadas en esta fase.

## Contribuir y mantener

1. Lee [CONTRIBUTING.md](CONTRIBUTING.md) y firma el [CLA.md](CLA.md) antes de un Pull Request.
2. Mantén la separación UI/motores: la lógica nueva debe ir en el crate de motor correspondiente o en un submódulo de dominio de `ide-app`; no añadas estado global.
3. Añade comandos como `IdeCommand` y regístralos en el dispatcher/menú/atajos; no dupliques lógica entre menú y paleta.
4. Añade pruebas unitarias o de integración en el crate afectado y ejecuta formato, tests, Clippy y build release.
5. No incluyas rutas personales, binarios descargados ni secretos en el repositorio.

## Licencia

**RSTX** se distribuye bajo **GNU General Public License v3.0 o posterior (`GPL-3.0-or-later`)**. Consulta [LICENSE](LICENSE). Para uso propietario sin obligaciones de copyleft, contacta con el mantenedor (`Grabiel-z`) para una licencia comercial.

Los recursos SVG de Material Icon Theme conservan su licencia MIT en `crates/ide-theme/assets/icons/LICENSE-MATERIAL-ICON-THEME.txt`.
