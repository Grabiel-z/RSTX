#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
SYSTEM=0

usage() {
    cat <<'USAGE'
Uso: packaging/linux/install.sh [--system]

Compila RSTX en modo release e instala:
  - binario rstx
  - icono rstx.svg
  - lanzador rstx.desktop

Sin opciones instala para el usuario actual en ~/.local.
Con --system instala en /usr/local (pide permisos de administrador si hace falta).
USAGE
}

for arg in "$@"; do
    case "$arg" in
        --system) SYSTEM=1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Opción desconocida: $arg" >&2; usage >&2; exit 1 ;;
    esac
done

cd "$REPO_ROOT"
echo "Compilando rstx en modo release..."
cargo build --release --bin rstx

if [ "$SYSTEM" -eq 1 ]; then
    BIN_DIR="/usr/local/bin"
    DESKTOP_DIR="/usr/local/share/applications"
    ICON_DIR="/usr/local/share/icons/hicolor/scalable/apps"
    ELEVATE=0
    if [ "$(id -u)" -ne 0 ]; then
        ELEVATE=1
    fi
else
    BIN_DIR="$HOME/.local/bin"
    DESKTOP_DIR="$HOME/.local/share/applications"
    ICON_DIR="$HOME/.local/share/icons/hicolor/scalable/apps"
    ELEVATE=0
fi

run_install() {
    if [ "$ELEVATE" -eq 1 ]; then
        sudo install "$@"
    else
        install "$@"
    fi
}

run_install -Dm755 target/release/rstx "$BIN_DIR/rstx"
run_install -Dm644 packaging/linux/rstx.desktop "$DESKTOP_DIR/rstx.desktop"
run_install -Dm644 packaging/linux/rstx.svg "$ICON_DIR/rstx.svg"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$DESKTOP_DIR" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    ICON_ROOT="$(dirname "$(dirname "$(dirname "$ICON_DIR")")")"
    if [ "$ELEVATE" -eq 1 ]; then
        sudo gtk-update-icon-cache -f -t "$ICON_ROOT" >/dev/null 2>&1 || true
    else
        gtk-update-icon-cache -f -t "$ICON_ROOT" >/dev/null 2>&1 || true
    fi
fi

echo "RSTX instalado:"
echo "  binario:  $BIN_DIR/rstx"
echo "  icono:    $ICON_DIR/rstx.svg"
echo "  lanzador: $DESKTOP_DIR/rstx.desktop"
if [ "$SYSTEM" -eq 0 ]; then
    case ":$PATH:" in
        *":$HOME/.local/bin:"*) ;;
        *) echo "Aviso: añade ~/.local/bin a tu PATH para ejecutar 'rstx'." ;;
    esac
fi
