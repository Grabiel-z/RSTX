use std::borrow::Cow;
use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext, AssetSource, Bounds, QuitMode, SharedString, TaskExt, WindowBounds,
    WindowOptions, px, size,
};
use gpui_platform::application;
use ide_toolchain::DataDirectories;

use crate::ide::RustIde;

struct ThemeAssets;

impl AssetSource for ThemeAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let stripped = path.strip_prefix("icons/").unwrap_or(path);
        let name = stripped.strip_suffix(".svg").unwrap_or(stripped);
        let name = match name {
            "folder-src" => "src",
            "folder-tests" => "tests",
            "folder-git" => "git",
            other => other,
        };
        Ok(ide_theme::icon(name).map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        if path == "icons" {
            Ok([
                "file.svg",
                "folder.svg",
                "folder-git.svg",
                "folder-src.svg",
                "folder-tests.svg",
                "lock.svg",
                "rust.svg",
                "toml.svg",
            ]
            .into_iter()
            .map(SharedString::from)
            .collect())
        } else {
            Ok(Vec::new())
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CliArgs {
    pub(crate) root: Option<PathBuf>,
    pub(crate) open_file: Option<PathBuf>,
    pub(crate) restore_session: bool,
    pub(crate) version: bool,
    pub(crate) help: bool,
}

pub(crate) fn parse_cli_args<I>(args: I) -> CliArgs
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    let mut parsed = CliArgs {
        root: None,
        open_file: None,
        restore_session: true,
        version: false,
        help: false,
    };
    for arg in args {
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "--version" | "-V" => parsed.version = true,
            "--help" | "-h" => parsed.help = true,
            _ if text.starts_with('-') => {}
            _ => {
                if parsed.root.is_none() && parsed.open_file.is_none() {
                    let path = PathBuf::from(&arg);
                    parsed.restore_session = false;
                    if path.is_dir() || path.extension().is_none() {
                        parsed.root = Some(path);
                    } else {
                        parsed.open_file = Some(path);
                    }
                }
            }
        }
    }
    parsed
}

pub(crate) fn cli_help_text() -> String {
    format!(
        "RSTX (Rust Text) {}\n\nUso:\n  rstx                 Abre el último workspace restaurando la sesión (Hot Exit)\n  rstx .               Abre el directorio actual como workspace\n  rstx archivo.rs      Abre un archivo en su workspace\n  rstx --version       Muestra la versión\n  rstx --help          Muestra esta ayuda\n\nConfiguración: ~/.config/rustlangide/config.toml\nSesión:        ~/.local/share/rustlangide/session.json\n",
        env!("CARGO_PKG_VERSION")
    )
}

pub fn run() {
    let cli = parse_cli_args(std::env::args_os().skip(1));
    if cli.version {
        println!("rstx {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if cli.help {
        println!("{}", cli_help_text());
        return;
    }
    let toolchain = match DataDirectories::initialize() {
        Ok(toolchain) => toolchain,
        Err(error) => {
            eprintln!("Could not initialize IDE data directories: {error}");
            return;
        }
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let open_file = cli.open_file.map(|file| {
        if file.is_absolute() {
            file
        } else {
            cwd.join(file)
        }
    });
    let root_candidate = if let Some(root) = cli.root {
        if root.is_absolute() {
            root
        } else {
            cwd.join(root)
        }
    } else if let Some(file) = &open_file {
        file.parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| cwd.clone())
    } else {
        cwd.clone()
    };
    let root = std::fs::canonicalize(&root_candidate).unwrap_or(root_candidate);
    let open_file = open_file.map(|file| std::fs::canonicalize(&file).unwrap_or(file));
    let restore_session = cli.restore_session;
    application()
        .with_assets(ThemeAssets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            if let Err(error) = cx
                .text_system()
                .add_fonts(vec![Cow::Borrowed(ide_theme::EDITOR_MONO_FONT)])
            {
                eprintln!("Could not register embedded editor font: {error}");
            }
            let bounds = Bounds::centered(None, size(px(1180.), px(760.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                move |_, cx| {
                    cx.new(|cx| {
                        RustIde::new(
                            root.clone(),
                            toolchain.clone(),
                            restore_session,
                            open_file.clone(),
                            cx,
                        )
                    })
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
