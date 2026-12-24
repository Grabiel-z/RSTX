# RSTX — Rust Text

**The lightweight native IDE for Rust.**

> *Un IDE. Un lenguaje. Sin complicaciones.*

RSTX es un IDE nativo, ligero y especializado exclusivamente en el desarrollo con Rust. Repositorio oficial: <https://github.com/RSTX-Project/RSTX>. Su propósito es ofrecer un entorno enfocado en Rust, sin funcionalidades genéricas, extensiones innecesarias ni soporte para múltiples lenguajes.

El desarrollo de RSTX cuenta con ayuda de herramientas de inteligencia artificial para analizar, diseñar, implementar y documentar el IDE.

No es un editor de código multipropósito ni busca convertirse en un clon de VS Code o RustRover. La prioridad es simplicidad, rendimiento, integración y mantenibilidad.

## Estado del proyecto

- **Fase 0 — Base y arquitectura:** completada.
- **Fase 1 — Rust Intelligence:** completada.
- **Fase 2 — Cargo Center & Test Explorer:** implementada y publicada en `main`.
- **Fase 3 — Rust Workspace Inspector:** implementada y publicada en `main`.
- **Fase actual:** Fases 0–4 implementadas; entregables principales de Fase 5 implementados, con validación integral pendiente.
- **CI:** GitHub Actions ejecuta formato, pruebas, Clippy y build release en cada push a `main`. No hay todavía tags ni releases publicadas.

## Características actuales

### Editor

- Autocompletado.
- Resaltado sintáctico y semántico.
- Multi-cursor.
- Code Folding.
- Auto-pairs.
- Split View.
- Pestañas con posición de scroll por documento y restauración de sesión.
- Hover contextual e Inlay Hints.
- Temas integrados One Dark Pro y One Light, seleccionables mediante `theme` en `config.toml`.
- Atajos unificados entre teclado, menús, paleta de comandos y ayuda.
- Navegación por teclado, roles y nombres accesibles en menús, pestañas y toolbar; los controles muestran atajos en tooltip y estados activos de panel.
- Sesión de pestañas guardada por proyecto y proyectos recientes en el menú Project.
- Minimap con muestreo acotado, cacheado por revisión y tema, y colores adaptados al tema.
- Navegación entre definiciones, referencias e implementaciones.
- Rename Symbol y Quick Fix.
- Auto Import.
- Búsqueda en el proyecto.
- Explorador de proyecto con árbol desplazable, estado expandido y selección visible.
- Hot Exit.

### Rust Intelligence

- Integración con rust-analyzer.
- Workspace Symbols.
- Call Hierarchy.
- Macro Expansion.
- Semantic Highlighting.
- Rust Error Explainer.

### Cargo Center

- Build y Build Release.
- Run.
- Check.
- Test.
- Clippy.
- Format.
- Selección de paquetes, binarios y targets.
- Salida de ejecución y cancelación de operaciones.

### Test Explorer

- Descubrimiento de pruebas.
- Organización por paquetes y targets.
- Ejecución individual y grupal.
- Resultados de pruebas.
- Identificación de pruebas fallidas e ignoradas.
- Reejecución de pruebas fallidas.

### Rust Workspace Inspector

Inspector unificado en el panel inferior, con cinco secciones:

- **Workspace:** resumen del workspace desde Cargo Metadata (nombre, raíz, manifiesto, paquetes, miembros, crates, targets y directorios); árbol expandible de paquetes y targets con detalle por paquete (versión, edición, raíces de crate, dependencias principales y features).
- **Modules:** árbol de módulos construido con Tree-sitter desde las raíces de crate; reconoce `mod`, `pub mod`, módulos inline, `mod.rs`, archivos `nombre.rs`, `#[path]` y condiciones `cfg`/`cfg_attr`. Muestra visibilidad, archivo, ruta de módulo, padre, hijos y estado (resuelto, inline, condicional o sin resolver), con navegación al archivo y a la declaración.
- **Dependencies:** grafo resuelto con `cargo metadata --format-version 1 --locked` (sin `--no-deps`, sin `cargo update` y sin modificar `Cargo.lock`); dependencias directas y transitivas, normales, de desarrollo, de compilación, opcionales, locales y Git, con versión solicitada y resuelta, features declaradas y activas, fuente, ruta local, filtro, modo offline y apertura de la declaración en `Cargo.toml`.
- **Traits:** declaraciones de traits del workspace (visibilidad, supertraits, métodos requeridos y por defecto, tipos y constantes asociados) con búsqueda rápida; las implementaciones se consultan mediante `textDocument/implementation` de rust-analyzer, diferenciando resultados locales y externos.
- **Toolchain:** herramientas detectadas (rustc, Cargo, rustup, rustfmt, Clippy, rust-analyzer y CodeLLDB) con ruta, versión, estado, toolchain y herramientas administradas por RSTX; toolchain del proyecto (`rust-toolchain`/`rust-toolchain.toml`, canal, toolchain activo, host, targets y componentes instalados). Es informativo: no instala, actualiza ni cambia toolchains.

El inspector se abre desde **Project → Workspace Inspector**, la Command Palette (`Project: Workspace Inspector`), el botón `Inspector` de la barra superior o la pestaña **Inspector** del panel. Tiene actualización manual y se recarga al cambiar de workspace o al modificarse los manifiestos.

Limitaciones conocidas del inspector:

- El grafo de dependencias necesita un `Cargo.lock` actualizado; si falta o está desincronizado se muestra el error de Cargo.
- La resolución de módulos es sintáctica (Tree-sitter), no semántica; los módulos con `cfg` se marcan como condicionales y los archivos no localizados como sin resolver. El escaneo tiene límites de tamaño y número de nodos.
- Las implementaciones de traits dependen de rust-analyzer y pueden ser parciales.
- El Toolchain Inspector no instala ni modifica herramientas; solo muestra información y la forma oficial de instalar lo que falta.

### Herramientas integradas

- Terminal.
- Git Gutter y blame.
- Panel Source Control: estado real del índice y del árbol de trabajo, stage/unstage por archivo y global, diff staged/unstaged/commit, descartar con confirmación, commit solo de cambios preparados, ramas y checkout seguro, historial paginado y detalle de commit.
- Depuración profesional mediante CodeLLDB: configuraciones de lanzamiento, breakpoints condicionales/hit/log con estado verificado, control de ejecución, threads, call stack, variables jerárquicas, watches y consola de depuración.


## Roadmap

| Fase | Nombre | Estado |
|---|---|---|
| 0 | Base y arquitectura | Completada |
| 1 | Rust Intelligence | Completada |
| 2 | Cargo Center & Test Explorer | Implementada |
| 3 | Rust Workspace Inspector | Implementada |
| 4 | Professional Debugging & Git | Implementada |
| 5 | Developer Experience | Implementación principal lista; validación integral pendiente |
| 6 | Performance, Distribution & Accessibility | Planificada |

- **Fase 4 — Professional Debugging & Git:** implementada. Depuración profesional mediante CodeLLDB y panel Source Control local.
- **Fase 5 — Developer Experience:** mejorar temas, minimap, atajos, gestión de proyectos y experiencia de uso.
- **Fase 6 — Performance, Distribution & Accessibility:** optimización, distribución, accesibilidad, pruebas prolongadas y preparación de versiones.

Esta rama implementa las funciones principales de la Fase 5. Los temas disponibles se alternan desde **Preferences → Alternar tema de color** o se eligen en el `config.toml` del directorio de configuración de la plataforma (en Linux `~/.config/rustlangide/config.toml`) con `theme = "one-dark-pro"` o `theme = "one-light"`; nombres desconocidos usan One Dark Pro. Las sesiones se guardan por carpeta de proyecto y el menú **Project → Open Recent Projects** permite volver a proyectos abiertos anteriormente. El cierre de fase aún requiere validación integral de hover con rust-analyzer, accesibilidad y rendimiento del minimapa.

## Principios y normas del proyecto

1. **Rust Only:** RSTX está especializado exclusivamente en Rust. No convertirlo en un IDE multipropósito.
2. **Simplicity First:** preferir soluciones simples y mantenibles.
3. **Lightweight:** evitar dependencias, procesos y funcionalidades que no aporten valor real.
4. **Native First:** mantener una experiencia de escritorio nativa mediante GPUI.
5. **Use Existing Tools:** aprovechar Cargo, rust-analyzer, CodeLLDB y herramientas oficiales antes de crear sustitutos propios.
6. **No Overengineering:** no introducir abstracciones, capas o sistemas innecesarios.
7. **No Feature Duplication:** reutilizar las capacidades existentes y evitar implementar dos veces la misma funcionalidad.
8. **Performance Matters:** evitar bloquear la interfaz y gestionar correctamente los procesos y recursos.
9. **Quality First:** todo cambio debe compilar, tener pruebas apropiadas y pasar Clippy.
10. **Honest Documentation:** documentar solamente funcionalidades existentes y comprobadas.

RSTX no busca incorporar por ahora, por decisión intencional del producto:

- Marketplace.
- Extension Host genérico.
- Webviews.
- Notebooks.
- Soporte multipropósito para otros lenguajes.
- Remote Development.
- Integraciones obligatorias de IA.

## Stack tecnológico

- Rust Edition 2024.
- GPUI.
- Tokio.
- Ropey.
- Tree-sitter.
- rust-analyzer.
- Cargo.
- CodeLLDB.
- portable-pty.
- vt100.
- git2.

## Instalación y desarrollo

Requisitos de compilación en Debian/Ubuntu:

```sh
sudo apt-get install -y --no-install-recommends \
  build-essential pkg-config libwebkit2gtk-4.1-dev libxkbcommon-dev \
  libxkbcommon-x11-dev libx11-dev libxcb1-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libwayland-dev libvulkan1 \
  mesa-vulkan-drivers libssl-dev libfontconfig1-dev libfreetype-dev \
  libasound2-dev clang python3
```

Clonar, compilar y ejecutar:

```sh
git clone https://github.com/RSTX-Project/RSTX.git
cd RSTX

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
packaging/linux/uninstall.sh
```

Comprobaciones antes de enviar cambios:

```sh
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release --bin rstx
```

## Contribución

Lee [CONTRIBUTING.md](CONTRIBUTING.md) y firma el [CLA.md](CLA.md) antes de tu Pull Request.

- Mantén el enfoque exclusivo en Rust.
- Respeta la arquitectura modular existente.
- Evita dependencias innecesarias.
- No hagas refactorizaciones ajenas al objetivo del cambio.
- Añade pruebas cuando incorpores funcionalidad.
- Mantén la paridad de traducciones español/inglés.
- Ejecuta `fmt`, tests y Clippy antes de enviar cambios.
- Documenta las funcionalidades nuevas.
- No introduzcas funcionalidades de fases posteriores sin autorización.

## Licencia

RSTX se distribuye bajo **GNU General Public License v3.0 o posterior (`GPL-3.0-or-later`)**. Consulta [LICENSE](LICENSE).

Los recursos SVG de Material Icon Theme conservan su licencia MIT en `crates/ide-theme/assets/icons/LICENSE-MATERIAL-ICON-THEME.txt`.
