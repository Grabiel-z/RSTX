#!/usr/bin/env bash
set -euo pipefail

SYSTEM=0

usage() {
    cat <<'USAGE'
Uso: packaging/linux/uninstall.sh [--system]

Elimina el binario, el icono y el lanzador instalados por install.sh.
Con --system elimina la instalación en /usr/local (pide permisos de administrador si hace falta).
USAGE
}

for arg in "$@"; do
    case "$arg" in
        --system) SYSTEM=1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Opción desconocida: $arg" >&2; usage >&2; exit 1 ;;
    esac
done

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

remove_file() {
    local target="$1"
    if [ -e "$target" ]; then
        if [ "$ELEVATE" -eq 1 ]; then
            sudo rm -f "$target"
        else
            rm -f "$target"
        fi
        echo "Eliminado: $target"
    fi
}

remove_file "$BIN_DIR/rstx"
remove_file "$DESKTOP_DIR/rstx.desktop"
remove_file "$ICON_DIR/rstx.svg"

if command -v update-desktop-database >/dev/null 2>&1 && [ -d "$DESKTOP_DIR" ]; then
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
echo "RSTX desinstalado."
