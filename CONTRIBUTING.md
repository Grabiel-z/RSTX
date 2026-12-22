# Contribuir a RSTX *(Rust Text)*

¡Gracias por tu interés en contribuir a **RSTX** *(Rust Text)*!

## Cómo abrir Issues y Pull Requests

- **Issues:** antes de abrir un issue nuevo, revisa si ya existe uno similar. Incluye pasos claros para reproducir errores, el sistema operativo (Linux Wayland/X11, Windows, macOS) y la versión de Rust (`rustc --version`).
- **Pull Requests:**
  1. Haz un fork del repositorio y crea una rama descriptiva desde `main`.
  2. Mantén los cambios enfocados y añade pruebas cuando corrijas un error o agregues una funcionalidad.
  3. Ejecuta las comprobaciones obligatorias antes de subir tus cambios.
  4. Abre el Pull Request hacia `main` explicando el motivo y el alcance de los cambios.

## Comandos obligatorios antes de subir código

Todo Pull Request debe pasar sin errores ni advertencias:

```sh
cargo fmt --all
cargo test --workspace
cargo clippy --workspace -- -D warnings
```

## Acuerdo de Licencia para Contribuidores (CLA)

Todo Pull Request requiere aceptar el [Acuerdo de Licencia para Contribuidores (CLA.md)](CLA.md).

Cuando abras tu primer Pull Request, el bot de CLA te pedirá firmar el acuerdo. Tras leer [CLA.md](CLA.md), comenta exactamente la siguiente frase en el Pull Request:

```text
I have read the CLA Document and I hereby sign the CLA
```

Tu firma quedará registrada automáticamente en `signatures/cla.json` y no tendrás que repetir el proceso en futuros Pull Requests.
