use super::*;
use crate::app::{CliArgs, cli_help_text, parse_cli_args};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::AtomicBool};

#[test]
fn hover_markdown_parses_code_rules_and_paragraphs() {
    let source = "```rust\npub fn demo() -> i32 {\n    1\n}\n```\n\n---\n\nReturns `Result` with [docs](https://example.com).\n\n***\n\nSecond paragraph\nwith wrap.";
    assert_eq!(
        parse_hover_markdown(source),
        vec![
            HoverBlock::Code {
                language: "rust".to_owned(),
                code: "pub fn demo() -> i32 {\n    1\n}".to_owned(),
            },
            HoverBlock::Rule,
            HoverBlock::Paragraph("Returns `Result` with [docs](https://example.com).".to_owned()),
            HoverBlock::Rule,
            HoverBlock::Paragraph("Second paragraph with wrap.".to_owned()),
        ]
    );
    assert_eq!(
        parse_hover_markdown("```\nlet x = 1;\n```"),
        vec![HoverBlock::Code {
            language: String::new(),
            code: "let x = 1;".to_owned(),
        }]
    );
}

#[test]
fn hover_markdown_renders_headings_and_strong_text() {
    let blocks = parse_hover_markdown("# Section\n\nUse **bold** and `code`.");
    assert_eq!(
        blocks,
        vec![
            HoverBlock::Heading("Section".to_owned()),
            HoverBlock::Paragraph("Use **bold** and `code`.".to_owned()),
        ]
    );
    assert_eq!(
        parse_hover_inline("Use **bold** text"),
        vec![
            HoverInline::Text("Use ".to_owned()),
            HoverInline::Strong("bold".to_owned()),
            HoverInline::Text(" text".to_owned()),
        ]
    );
}

#[test]
fn semantic_tokens_map_to_editor_spans_and_modifiers() {
    let rope = ropey::Rope::from_str("async fn run<T>(value: i32) {\n    let mut x = foo!();\n}\n");
    let tokens = vec![
        ide_lsp::SemanticToken {
            line: 0,
            start: 9,
            length: 3,
            token_type: "function".to_owned(),
            modifiers: vec!["async".to_owned(), "public".to_owned()],
        },
        ide_lsp::SemanticToken {
            line: 1,
            start: 8,
            length: 3,
            token_type: "variable".to_owned(),
            modifiers: vec!["mutable".to_owned()],
        },
        ide_lsp::SemanticToken {
            line: 1,
            start: 16,
            length: 4,
            token_type: "macro".to_owned(),
            modifiers: Vec::new(),
        },
    ];
    let spans = semantic_spans_from_tokens(&rope, &tokens);
    assert_eq!(spans.len(), 3);
    let source = rope.to_string();
    assert_eq!(&source[spans[0].range.clone()], "run");
    assert_eq!(spans[0].kind, TokenKind::Function);
    assert!(spans[0].modifiers.contains(SemanticModifiers::ASYNC));
    assert!(spans[0].modifiers.contains(SemanticModifiers::PUBLIC));
    assert_eq!(&source[spans[1].range.clone()], "mut");
    assert_eq!(spans[1].kind, TokenKind::Variable);
    assert!(spans[1].modifiers.contains(SemanticModifiers::MUTABLE));
    assert_eq!(&source[spans[2].range.clone()], "foo!");
    assert_eq!(spans[2].kind, TokenKind::Macro);
    assert_eq!(semantic_token_kind("parameter"), TokenKind::Parameter);
    assert_eq!(semantic_token_kind("lifetime"), TokenKind::Lifetime);
    assert_eq!(semantic_token_kind("unknown-role"), TokenKind::Plain);
}

#[test]
fn semantic_spans_merge_over_tree_sitter_and_keep_utf16_columns() {
    let rope = ropey::Rope::from_str("let crab = '🦀'; let value = 1;\n");
    let tokens = vec![ide_lsp::SemanticToken {
        line: 0,
        start: 21,
        length: 5,
        token_type: "variable".to_owned(),
        modifiers: Vec::new(),
    }];
    let spans = semantic_spans_from_tokens(&rope, &tokens);
    assert_eq!(spans.len(), 1);
    assert_eq!(&rope.to_string()[spans[0].range.clone()], "value");
    let base = vec![SyntaxSpan {
        range: 0..5,
        kind: TokenKind::Keyword,
        modifiers: SemanticModifiers::empty(),
    }];
    let merged = ide_editor::merge_syntax_spans(&base, &spans);
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].kind, TokenKind::Keyword);
    assert_eq!(merged[1].kind, TokenKind::Variable);
    assert_eq!(merged[1].range, spans[0].range);
}

#[test]
fn hover_inline_parses_code_links_and_escapes() {
    assert_eq!(
        parse_hover_inline("Use `Result<T>` and [the docs](https://doc.rust-lang.org)."),
        vec![
            HoverInline::Text("Use ".to_owned()),
            HoverInline::Code("Result<T>".to_owned()),
            HoverInline::Text(" and ".to_owned()),
            HoverInline::Link {
                label: "the docs".to_owned(),
                destination: "https://doc.rust-lang.org".to_owned(),
            },
            HoverInline::Text(".".to_owned()),
        ]
    );
    assert_eq!(
        parse_hover_inline(r"literal \`tick\`"),
        vec![HoverInline::Text("literal `tick`".to_owned())]
    );
}

#[test]
fn hover_tokens_preserve_spacing_for_wrapping() {
    assert_eq!(
        split_hover_tokens("Returns the value."),
        vec!["Returns ", "the ", "value."]
    );
    assert_eq!(split_hover_tokens(" of the"), vec![" of ", "the"]);
}

#[test]
fn hover_popup_sits_above_token_and_flips_below_near_top() {
    let geometry =
        |line: usize, scroll_y: f32, editor_width: f32, local_mouse_x: f32| HoverPopupGeometry {
            line,
            line_height: 22.0,
            scroll_y,
            editor_width,
            editor_height: 800.0,
            local_mouse_x,
            popup_width: 520.0,
            popup_height: 120.0,
        };
    let above = hover_popup_placement(geometry(10, 0.0, 1000.0, 300.0));
    assert_eq!(above.left, 300.0);
    assert_eq!(
        above.vertical,
        HoverPopupVertical::Above {
            bottom_offset: 585.0
        }
    );
    let scrolled = hover_popup_placement(geometry(16, -220.0, 1000.0, 300.0));
    assert_eq!(
        scrolled.vertical,
        HoverPopupVertical::Above {
            bottom_offset: 673.0
        }
    );
    let flipped = hover_popup_placement(geometry(0, 0.0, 1000.0, 300.0));
    assert_eq!(
        flipped.vertical,
        HoverPopupVertical::Below { top_offset: 29.0 }
    );
    let right_edge = hover_popup_placement(geometry(10, 0.0, 1000.0, 990.0));
    assert_eq!(right_edge.left, 472.0);
    let left_edge = hover_popup_placement(geometry(10, 0.0, 400.0, -15.0));
    assert_eq!(left_edge.left, 8.0);
}

#[test]
fn fuzzy_quick_open_matches_ordered_subsequence() {
    assert!(fuzzy_match("crates/ide-editor/src/lib.rs", "iesr"));
    assert!(!fuzzy_match("Cargo.toml", "ctz"));
}

#[test]
fn lsp_utf16_columns_map_to_ropey_character_indices() {
    let text = ropey::Rope::from_str("a🦀b\nx");
    assert_eq!(lsp_position_to_char(&text, ide_lsp::Position::new(0, 3)), 2);
    assert_eq!(lsp_position_to_char(&text, ide_lsp::Position::new(1, 1)), 5);
}

#[test]
fn byte_offsets_map_to_utf16_lsp_columns() {
    let source = "🦀x\ny";
    assert_eq!(
        byte_offset_position(source, 4),
        ide_lsp::Position::new(0, 2)
    );
    assert_eq!(
        byte_offset_position(source, source.len()),
        ide_lsp::Position::new(1, 1)
    );
}

#[test]
fn source_bin_paths_select_the_matching_cargo_target() {
    let root = Path::new("/workspace");
    assert_eq!(
        selected_bin(root, Path::new("/workspace/src/bin/ejercicio_20.rs")),
        Some("ejercicio_20".to_owned())
    );
    assert_eq!(
        selected_bin(root, Path::new("/workspace/src/main.rs")),
        None
    );
}

#[test]
fn program_arguments_split_without_shell_expansion() {
    assert_eq!(
        split_program_arguments("--port 8080 --host localhost"),
        vec!["--port", "8080", "--host", "localhost"]
    );
    assert_eq!(
        split_program_arguments("--name \"hello world\" 'two words'"),
        vec!["--name", "hello world", "two words"]
    );
    assert_eq!(split_program_arguments("   "), Vec::<String>::new());
    assert_eq!(
        split_program_arguments("$(rm -rf /) ; echo hi"),
        vec!["$(rm", "-rf", "/)", ";", "echo", "hi"]
    );
}

#[test]
fn cargo_center_and_test_explorer_commands_are_in_the_palette_and_menus() {
    let commands = [
        (
            IdeCommand::CargoCenter,
            "Cargo: Open Cargo Center",
            "cargo.center",
        ),
        (IdeCommand::CargoBuild, "Cargo: Build", "cargo.build"),
        (
            IdeCommand::CargoBuildRelease,
            "Cargo: Build Release",
            "cargo.build_release",
        ),
        (
            IdeCommand::CargoCancel,
            "Cargo: Cancel Operation",
            "cargo.cancel",
        ),
        (
            IdeCommand::TestExplorer,
            "Tests: Open Test Explorer",
            "tests.open",
        ),
        (IdeCommand::TestRunAll, "Tests: Run All", "tests.run_all"),
        (
            IdeCommand::TestRunFailed,
            "Tests: Rerun Failed",
            "tests.rerun_failed",
        ),
    ];
    for (command, label, action_id) in commands {
        assert_eq!(command.palette_label(), Some(label));
        assert_eq!(command.action_id(), action_id);
        assert_eq!(IdeCommand::from_palette_label(label), Some(command));
        assert_eq!(IdeCommand::from_action_id(action_id), Some(command));
        assert!(COMMANDS.contains(&label));
        assert!(IdeCommand::PALETTE.contains(&command));
        assert!(IdeCommand::ALL.contains(&command));
    }
}

#[test]
fn workspace_text_edits_apply_in_utf16_coordinates() {
    let source = "a🦀b\nold\n";
    let edits = vec![
        ide_lsp::TextEdit {
            range: ide_lsp::Range::new(ide_lsp::Position::new(0, 3), ide_lsp::Position::new(0, 4)),
            new_text: "c".to_owned(),
        },
        ide_lsp::TextEdit {
            range: ide_lsp::Range::new(ide_lsp::Position::new(1, 0), ide_lsp::Position::new(1, 3)),
            new_text: "new".to_owned(),
        },
    ];
    assert_eq!(apply_text_edits(source, &edits), "a🦀c\nnew\n");
}

#[test]
fn disk_workspace_edits_update_multiple_files_and_leave_inputs_unchanged_on_prepare_failure() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rstx-workspace-edit-{nonce}"));
    std::fs::create_dir_all(&root).expect("temporary workspace");
    let first = root.join("a.rs");
    let second = root.join("b.rs");
    std::fs::write(&first, "fn first() {}\n").expect("first file");
    std::fs::write(&second, "fn other() {}\n").expect("second file");
    let edit = |replacement: &str| ide_lsp::TextEdit {
        range: ide_lsp::Range::new(ide_lsp::Position::new(0, 3), ide_lsp::Position::new(0, 8)),
        new_text: replacement.to_owned(),
    };
    let edits = [
        (first.clone(), vec![edit("alpha")]),
        (second.clone(), vec![edit("bravo")]),
    ]
    .into_iter()
    .collect();
    apply_disk_text_edits(&edits).expect("all file edits should commit");
    assert_eq!(
        std::fs::read_to_string(&first).expect("first updated"),
        "fn alpha() {}\n"
    );
    assert_eq!(
        std::fs::read_to_string(&second).expect("second updated"),
        "fn bravo() {}\n"
    );

    std::fs::write(&first, "fn first() {}\n").expect("restore first file");
    let missing = root.join("missing.rs");
    let failing = [
        (first.clone(), vec![edit("alpha")]),
        (missing, vec![edit("bravo")]),
    ]
    .into_iter()
    .collect();
    assert!(apply_disk_text_edits(&failing).is_err());
    assert_eq!(
        std::fs::read_to_string(&first).expect("first unchanged"),
        "fn first() {}\n"
    );
    std::fs::remove_dir_all(root).expect("remove temporary workspace");
}

#[test]
fn dependency_requirement_detects_newer_compatible_versions() {
    assert!(dependency_is_current("^1.2", "1.9.0"));
    assert!(!dependency_is_current("^1.2", "2.0.0"));
    assert!(dependency_is_current("*", "0.1.0"));
}

#[test]
fn command_palette_filters_actions_and_shortcuts_fuzzily() {
    let matches = COMMANDS
        .iter()
        .filter(|command| palette_matches(command, "fmt"))
        .copied()
        .collect::<Vec<_>>();
    assert!(matches.contains(&"Format: rustfmt"));
    assert!(matches.contains(&"Edit: Format Document"));
    let shortcuts = COMMANDS
        .iter()
        .filter(|command| palette_matches(command, "ctrl+shift+d"))
        .copied()
        .collect::<Vec<_>>();
    assert_eq!(shortcuts, vec!["Edit: Duplicate Line"]);
    assert_eq!(command_shortcut("Edit: Rename Symbol"), "F2");
}

#[test]
fn goto_symbol_filters_by_name_and_kind() {
    let symbols = [
        SymbolItem {
            name: "load_config".to_owned(),
            kind: "fn".to_owned(),
            line: 10,
        },
        SymbolItem {
            name: "Config".to_owned(),
            kind: "struct".to_owned(),
            line: 2,
        },
        SymbolItem {
            name: "save_session".to_owned(),
            kind: "fn".to_owned(),
            line: 20,
        },
    ];
    let by_name = symbols
        .iter()
        .filter(|symbol| symbol_matches(symbol, "ldcfg"))
        .map(|symbol| symbol.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(by_name, vec!["load_config"]);
    let by_kind = symbols
        .iter()
        .filter(|symbol| symbol_matches(symbol, "struct"))
        .map(|symbol| symbol.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(by_kind, vec!["Config"]);
    assert!(
        symbols
            .iter()
            .filter(|symbol| symbol_matches(symbol, "ss"))
            .count()
            >= 1
    );
}

#[test]
fn session_round_trip_preserves_tabs_drafts_cursors_scrolls_and_split() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rstx-session-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create session dir");
    let path = dir.join("session.json");
    let session = SessionData {
        tabs: vec![
            SessionTab {
                path: PathBuf::from("/workspace/src/main.rs"),
                draft: Some("fn draft() {}\n".to_owned()),
                cursors: vec![0, 5, 12],
                primary_cursor: 5,
                scroll_line: 7,
            },
            SessionTab {
                path: PathBuf::from("/workspace/src/lib.rs"),
                draft: None,
                cursors: vec![3],
                primary_cursor: 3,
                scroll_line: 42,
            },
        ],
        active: Some(1),
        split_view: true,
        split_active: true,
        split_tab: Some(0),
        scroll_line: 42,
        split_scroll_line: 7,
    };
    save_session_to(&path, &session).expect("save session");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path)
            .expect("session metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "session files must be private");
        let dir_mode = std::fs::metadata(&dir)
            .expect("session dir metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700, "session directories must be private");
    }
    let loaded = load_session_from(&path).expect("load session");
    assert_eq!(loaded, session);
    assert_eq!(loaded.tabs[0].draft.as_deref(), Some("fn draft() {}\n"));
    assert_eq!(loaded.tabs[0].cursors, vec![0, 5, 12]);
    assert!(loaded.split_view && loaded.split_active);
    assert_eq!(loaded.scroll_line, 42);
    assert!(load_session_from(&dir.join("missing.json")).is_none());
    std::fs::remove_dir_all(&dir).expect("remove session dir");
}

#[test]
fn terminal_emulator_renders_colors_cursor_movement_and_screen_clears() {
    let mut emulator = TerminalEmulator::new(20, 4);
    emulator.process(b"\x1b[31mred\x1b[0m\r\nnext");
    let text = emulator.plain_text();
    assert!(text.contains("red"));
    assert!(text.contains("next"));
    let theme = ide_theme::one_dark_pro();
    let rows = emulator.rows(&theme);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].text.trim_end(), "red");
    // Red cell has a non-default foreground color.
    assert_ne!(rows[0].runs[0].fg, gpui::rgb(theme.foreground));
    // Cursor movement and color change overwrite earlier cells.
    let mut cursor = TerminalEmulator::new(10, 2);
    cursor.process(b"abc\x1b[2D\x1b[32mZ");
    assert_eq!(
        cursor.plain_text().lines().next().unwrap_or("").trim_end(),
        "aZc"
    );
    // Clear screen removes previous content.
    cursor.process(b"\x1b[2J\x1b[H");
    assert!(cursor.plain_text().trim().is_empty());
    // Resize changes the reported screen dimensions.
    cursor.resize(30, 6);
    cursor.process(b"resized");
    assert_eq!(cursor.rows(&theme).len(), 6);
    // Scrollback keeps history when output exceeds the visible rows.
    let mut scrolling = TerminalEmulator::new(10, 2);
    for number in 0..10 {
        scrolling.process(format!("line{number}\r\n").as_bytes());
    }
    assert!(scrolling.history_len() > 0);
}

#[test]
fn config_default_is_created_and_round_trips() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rstx-config-{}-{nonce}", std::process::id()));
    let path = dir.join("nested").join("config.toml");
    let created = load_or_create_config(&path);
    assert!(path.exists());
    assert_eq!(created, Config::default());
    assert_eq!(created.font_family, "DejaVu Sans Mono");
    assert_eq!(created.font_size, 13.0);
    assert_eq!(created.tab_size, 4);
    assert!(created.format_on_save);
    assert!(!created.show_minimap);
    assert!(!created.word_wrap);
    let text = std::fs::read_to_string(&path).expect("read default config");
    assert!(text.contains("font_family = \"DejaVu Sans Mono\""));
    let updated = Config {
        font_family: "Fira Code".to_owned(),
        font_size: 16.0,
        tab_size: 2,
        language: Language::En,
        theme: "one-dark-pro".to_owned(),
        format_on_save: false,
        show_minimap: true,
        word_wrap: true,
        inlay_hints: true,
        save_all_on_build: true,
        debug: DebugConfig::default(),
    };
    save_config_to(&path, &updated).expect("save config");
    assert_eq!(load_or_create_config(&path), updated);
    let partial: Config = toml::from_str("font_size = 18.0\nword_wrap = true\n")
        .expect("partial config uses defaults");
    assert_eq!(partial.font_size, 18.0);
    assert!(partial.word_wrap);
    assert_eq!(partial.tab_size, 4);
    assert_eq!(partial.language, Language::Es);
    assert!(default_config_text().contains("tab_size = 4"));
    let config_path = config_file_path();
    assert!(config_path.ends_with("config.toml"));
    assert!(
        config_path
            .to_string_lossy()
            .to_lowercase()
            .contains("rustlangide"),
        "configuration lives under the unified application directory: {}",
        config_path.display()
    );
    let invalid = dir.join("invalid.toml");
    std::fs::write(&invalid, "font_size = [broken").expect("write invalid config");
    assert_eq!(load_or_create_config(&invalid), Config::default());
    std::fs::remove_dir_all(&dir).expect("remove config dir");
}

#[test]
fn cli_arguments_parse_workspace_file_version_and_help() {
    let empty = parse_cli_args(Vec::<OsString>::new());
    assert_eq!(
        empty,
        CliArgs {
            root: None,
            open_file: None,
            restore_session: true,
            version: false,
            help: false,
        }
    );
    let workspace = parse_cli_args([OsString::from(".")]);
    assert_eq!(workspace.root, Some(PathBuf::from(".")));
    assert!(workspace.open_file.is_none());
    assert!(!workspace.restore_session);
    let file = parse_cli_args([OsString::from("archivo.rs")]);
    assert_eq!(file.open_file, Some(PathBuf::from("archivo.rs")));
    assert!(file.root.is_none());
    assert!(!file.restore_session);
    let version = parse_cli_args([OsString::from("--version")]);
    assert!(version.version && !version.help && version.restore_session);
    let help = parse_cli_args([OsString::from("--help")]);
    assert!(help.help && !help.version);
    let text = cli_help_text();
    assert!(text.contains("rstx archivo.rs"));
    assert!(text.contains("~/.config/rustlangide/config.toml"));
    assert!(text.contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn path_completion_detects_string_literal_and_lists_project_paths() {
    assert_eq!(
        string_path_prefix("include_str!(\"src/ma"),
        Some((14, "src/ma".to_owned()))
    );
    let prefix = "include_str!(\"src/ma";
    let start = string_path_prefix(prefix).expect("string path prefix").0;
    assert_eq!(
        format!("{}src/main.rs", char_slice(prefix, 0..start)),
        "include_str!(\"src/main.rs"
    );
    assert_eq!(string_path_prefix("let x = 7;"), None);
    let root = std::env::temp_dir().join(format!("rustlangide-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("create source dir");
    std::fs::write(root.join("src/main.rs"), "").expect("create source file");
    std::fs::write(root.join("src/manifest.txt"), "").expect("create matching file");
    std::fs::write(root.join("src/blocked.txt"), "").expect("create ignored file");
    std::fs::write(root.join(".gitignore"), "src/blocked.txt\ntarget/\n")
        .expect("write ignore rules");
    let matches = complete_project_paths(&root, &root.join("src/main.rs"), "ma", 0);
    assert!(matches.contains(&"manifest.txt".to_owned()));
    let ignored = complete_project_paths(&root, &root.join("src/main.rs"), "bl", 0);
    assert!(ignored.is_empty());
    std::fs::remove_dir_all(root).expect("remove temporary directory");
}

#[test]
fn global_search_respects_ignore_rules_and_skips_large_files() {
    let root = std::env::temp_dir().join(format!("rustlangide-search-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("target")).expect("target directory");
    std::fs::write(root.join(".gitignore"), "ignored.rs\ntarget/\n").expect("ignore rules");
    std::fs::write(root.join("small.rs"), "needle here\n").expect("small file");
    std::fs::write(root.join("ignored.rs"), "needle hidden\n").expect("ignored file");
    std::fs::write(root.join("target/generated.rs"), "needle generated\n").expect("generated file");
    std::fs::write(
        root.join("large.rs"),
        format!("{}needle\n", "x".repeat(2 * 1024 * 1024)),
    )
    .expect("large file");
    let results = search_workspace(&root, "needle", Arc::new(AtomicBool::new(false)));
    assert_eq!(results.len(), 1);
    assert!(results[0].0.ends_with("small.rs"));
    std::fs::remove_dir_all(root).expect("remove temporary workspace");
}

#[test]
fn global_search_stops_when_cancelled() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "rustlangide-search-cancel-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("create search directory");
    std::fs::write(root.join("small.rs"), "needle here\n").expect("write searchable file");
    let cancel = Arc::new(AtomicBool::new(true));
    let results = search_workspace(&root, "needle", cancel);
    assert!(results.is_empty());
    std::fs::remove_dir_all(root).expect("remove temporary workspace");
}

#[test]
fn explorer_respects_gitignore_and_prunes_target() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("rustlangide-scan-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(root.join("src")).expect("create source directory");
    std::fs::create_dir_all(root.join("target/debug")).expect("create target directory");
    std::fs::write(root.join(".gitignore"), "ignored.rs\n").expect("write ignore rules");
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write source");
    std::fs::write(root.join("ignored.rs"), "ignored").expect("write ignored source");
    std::fs::write(root.join("target/debug/generated.rs"), "generated")
        .expect("write target source");
    std::fs::write(root.join("src/lib.rs"), "pub fn visible_search_term() {}\n")
        .expect("write searchable source");

    let entries = scan_workspace(&root).expect("scan workspace");
    let relative = entries
        .iter()
        .map(|entry| entry.relative.to_string_lossy().to_string())
        .collect::<Vec<_>>();
    assert!(relative.contains(&"src/main.rs".to_owned()));
    assert!(!relative.contains(&"ignored.rs".to_owned()));
    assert!(!relative.iter().any(|path| path.starts_with("target/")));
    let results = search_workspace(
        &root,
        "visible_search_term",
        Arc::new(AtomicBool::new(false)),
    );
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].1, 1);
    std::fs::remove_dir_all(root).expect("remove test workspace");
}

#[test]
fn ide_commands_have_unique_ids_and_resolve_from_ids_and_palette() {
    let mut ids = std::collections::HashSet::new();
    let mut labels = std::collections::HashSet::new();
    for command in IdeCommand::ALL {
        assert!(
            ids.insert(command.action_id()),
            "duplicate command id {}",
            command.action_id()
        );
        assert_eq!(
            IdeCommand::from_action_id(command.action_id()),
            Some(*command)
        );
        if let Some(label) = command.palette_label() {
            assert!(labels.insert(label), "duplicate palette label {label}");
            assert_eq!(IdeCommand::from_palette_label(label), Some(*command));
        }
    }
    assert_eq!(ids.len(), IdeCommand::ALL.len());
    assert_eq!(
        IdeCommand::from_action_id("file.save"),
        Some(IdeCommand::Save)
    );
    assert_eq!(
        IdeCommand::from_action_id("edit.rename"),
        Some(IdeCommand::RenameSymbol)
    );
    assert_eq!(IdeCommand::from_action_id("does.not.exist"), None);
    for command in IdeCommand::PALETTE {
        assert!(command.palette_label().is_some());
        assert!(IdeCommand::ALL.contains(command));
    }
    assert_eq!(COMMANDS.len(), IdeCommand::PALETTE.len());
    for label in COMMANDS {
        assert!(
            IdeCommand::from_palette_label(label).is_some(),
            "palette command {label} has no IdeCommand"
        );
    }
}

#[test]
fn command_shortcuts_and_keyboard_help_stay_associated() {
    assert_eq!(IdeCommand::Save.shortcut(), "Ctrl+S");
    assert_eq!(IdeCommand::OpenCommandPalette.shortcut(), "Ctrl+Shift+P");
    assert_eq!(command_shortcut("Edit: Rename Symbol"), "F2");
    assert_eq!(command_shortcut("File: Save"), "Ctrl+S");
    let mut shortcuts = std::collections::HashSet::new();
    let mut labels = std::collections::HashSet::new();
    let help = KEYBOARD_SHORTCUTS
        .iter()
        .map(|shortcut| {
            assert!(
                shortcuts.insert(shortcut.keys),
                "duplicate shortcut {}",
                shortcut.keys
            );
            assert!(
                labels.insert(shortcut.label),
                "duplicate help label {}",
                shortcut.label
            );
            assert!(!shortcut.keys.is_empty() && !shortcut.label.is_empty());
            shortcut.keys
        })
        .collect::<std::collections::HashSet<_>>();
    for command in IdeCommand::PALETTE {
        let shortcut = command.shortcut();
        if !shortcut.is_empty() {
            assert!(
                help.contains(shortcut.as_str()),
                "shortcut {shortcut} for {:?} is missing from keyboard help",
                command
            );
        }
    }
}

#[test]
fn cargo_actions_and_menu_ids_route_to_ide_commands() {
    assert_eq!(
        IdeCommand::from_cargo_action(CargoAction::Run),
        IdeCommand::CargoRun
    );
    assert_eq!(
        IdeCommand::from_cargo_action(CargoAction::Test),
        IdeCommand::CargoTest
    );
    assert_eq!(
        IdeCommand::from_cargo_action(CargoAction::Check),
        IdeCommand::CargoCheck
    );
    assert_eq!(
        IdeCommand::from_cargo_action(CargoAction::Clippy),
        IdeCommand::CargoClippy
    );
    assert_eq!(
        IdeCommand::from_cargo_action(CargoAction::Fmt),
        IdeCommand::FormatRustfmt
    );
    for (id, command) in [
        ("file.new", IdeCommand::NewFile),
        ("file.save", IdeCommand::Save),
        ("edit.undo", IdeCommand::Undo),
        ("view.terminal", IdeCommand::ToggleTerminal),
        ("cargo.run", IdeCommand::CargoRun),
        ("debug.stop", IdeCommand::DebugStop),
        ("prefs.settings", IdeCommand::OpenSettings),
    ] {
        assert_eq!(IdeCommand::from_action_id(id), Some(command));
    }
}

#[test]
fn legacy_settings_json_migrates_once_without_overwriting_config_toml() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rstx-migrate-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create migration dir");
    let config_path = dir.join("config.toml");
    let legacy_path = dir.join("settings.json");
    std::fs::write(
        &legacy_path,
        r#"{"font_size": 16.0, "format_on_save": false, "inlay_hints": false, "save_all_on_build": false, "language": "en"}"#,
    )
    .expect("write legacy settings");
    migrate_legacy_preferences(&config_path, &legacy_path);
    let migrated = load_or_create_config(&config_path);
    assert_eq!(migrated.font_size, 16.0);
    assert!(!migrated.format_on_save);
    assert!(!migrated.inlay_hints);
    assert!(!migrated.save_all_on_build);
    assert_eq!(migrated.language, Language::En);
    assert!(legacy_path.exists(), "legacy file must be preserved");

    let custom = Config {
        font_size: 21.0,
        theme: "custom".to_owned(),
        ..Config::default()
    };
    save_config_to(&config_path, &custom).expect("write custom config");
    let replacement = dir.join("other-settings.json");
    std::fs::write(&replacement, r#"{"font_size": 9.0}"#).expect("write second legacy file");
    migrate_legacy_preferences(&config_path, &replacement);
    let loaded = load_or_create_config(&config_path);
    assert_eq!(loaded.font_size, 21.0);
    assert_eq!(loaded.theme, "custom");

    std::fs::remove_dir_all(&dir).expect("remove migration dir");
}

#[test]
fn legacy_state_is_copied_to_unified_directories_without_deleting_originals() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rstx-paths-{}-{nonce}", std::process::id()));
    let legacy_data = root.join("legacy-data");
    let legacy_config = root.join("legacy-config").join("config.toml");
    let data = root.join("data");
    let config = root.join("config").join("config.toml");
    std::fs::create_dir_all(legacy_data.join("sessions")).expect("legacy sessions");
    std::fs::create_dir_all(legacy_config.parent().expect("config parent")).expect("legacy config");
    std::fs::write(legacy_data.join("session.json"), "{\"tabs\":[]}").expect("legacy session");
    std::fs::write(legacy_data.join("sessions/abc.json"), "{}").expect("legacy project session");
    std::fs::write(legacy_data.join("recent.json"), "[\"/tmp/a\"]").expect("legacy recent");
    std::fs::write(&legacy_config, "font_size = 15.0\n").expect("legacy config");

    migrate_legacy_paths_from(&legacy_data, &legacy_config, &data, &config);
    assert_eq!(
        std::fs::read_to_string(data.join("session.json")).expect("migrated session"),
        "{\"tabs\":[]}"
    );
    assert_eq!(
        std::fs::read_to_string(data.join("sessions/abc.json")).expect("migrated project session"),
        "{}"
    );
    assert_eq!(
        std::fs::read_to_string(&config).expect("migrated config"),
        "font_size = 15.0\n"
    );
    assert_eq!(
        std::fs::read_to_string(data.join("recent.json")).expect("migrated recent"),
        "[\"/tmp/a\"]"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(data.join("session.json"))
            .expect("migrated session metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "migrated session files must be private");
    }
    assert!(
        legacy_data.join("session.json").exists() && legacy_config.exists(),
        "legacy data must be preserved"
    );

    // Existing destinations always win.
    std::fs::write(data.join("session.json"), "newer").expect("new session");
    std::fs::write(&config, "font_size = 20.0\n").expect("new config");
    migrate_legacy_paths_from(&legacy_data, &legacy_config, &data, &config);
    assert_eq!(
        std::fs::read_to_string(data.join("session.json")).expect("kept session"),
        "newer"
    );
    assert_eq!(
        std::fs::read_to_string(&config).expect("kept config"),
        "font_size = 20.0\n"
    );
    std::fs::remove_dir_all(&root).expect("remove migration root");
}

#[test]
fn corrupt_or_invalid_config_falls_back_without_losing_the_user_file() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rstx-corrupt-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create config dir");
    let corrupt_path = dir.join("config.toml");
    let corrupt = "this is not valid toml = [";
    std::fs::write(&corrupt_path, corrupt).expect("write corrupt config");
    assert_eq!(load_or_create_config(&corrupt_path), Config::default());
    assert_eq!(
        std::fs::read_to_string(&corrupt_path).expect("corrupt file readable"),
        corrupt,
        "corrupt config must not be overwritten"
    );

    let clamp_path = dir.join("clamped.toml");
    std::fs::write(
        &clamp_path,
        "font_family = \"\"\nfont_size = 400.0\ntab_size = 0\ntheme = \"\"\nunknown_field = true\n",
    )
    .expect("write out-of-range config");
    let clamped = load_or_create_config(&clamp_path);
    assert_eq!(clamped.font_family, DEFAULT_FONT_FAMILY);
    assert_eq!(clamped.font_size, 32.0);
    assert_eq!(clamped.tab_size, 1);
    assert_eq!(clamped.theme, Config::default().theme);
    std::fs::remove_dir_all(&dir).expect("remove config dir");
}

#[test]
fn config_round_trip_is_a_single_source_of_truth() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rstx-roundtrip-{}-{nonce}", std::process::id()));
    let path = dir.join("config.toml");
    let config = Config {
        font_family: "Fira Code".to_owned(),
        font_size: 15.0,
        tab_size: 2,
        language: Language::En,
        theme: "one-dark-pro".to_owned(),
        format_on_save: false,
        show_minimap: true,
        word_wrap: true,
        inlay_hints: false,
        save_all_on_build: false,
        debug: DebugConfig::default(),
    };
    save_config_to(&path, &config).expect("save config");
    assert_eq!(load_or_create_config(&path), config);
    assert!(!dir.join("settings.json").exists());
    assert!(!dir.join("session.json").exists());
    std::fs::remove_dir_all(&dir).expect("remove config dir");
}

#[test]
fn every_menu_action_id_routes_to_an_ide_command() {
    let source = include_str!("ui/menu.rs");
    let prefixes = [
        "file.",
        "edit.",
        "selection.",
        "find.",
        "view.",
        "goto.",
        "tools.",
        "project.",
        "prefs.",
        "cargo.",
        "debug.",
        "git.",
        "help.",
        "format.",
        "lsp.",
    ];
    let mut checked = 0;
    for line in source.lines() {
        for literal in line.split('"').skip(1).step_by(2) {
            if matches!(
                literal,
                "file.open_recent"
                    | "project.open_recent"
                    | "prefs.font"
                    | "prefs.font.larger"
                    | "prefs.font.smaller"
                    | "prefs.font.reset"
                    | "prefs.language"
            ) {
                continue;
            }
            let is_action = prefixes.iter().any(|prefix| literal.starts_with(prefix))
                && !literal.contains(' ')
                && literal
                    .chars()
                    .all(|ch| ch.is_ascii_lowercase() || ch == '.' || ch == '_');
            if is_action {
                assert!(
                    IdeCommand::from_action_id(literal).is_some(),
                    "menu action id {literal} is not routed through IdeCommand"
                );
                checked += 1;
            }
        }
    }
    assert!(
        checked >= 30,
        "expected to check all menu actions, found {checked}"
    );
}

#[test]
fn terminal_session_streams_raw_bytes_and_closes_child() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rstx-pty-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create pty working dir");
    let (mut session, mut receiver) =
        TerminalSession::spawn(&dir, "/bin/sh", 80, 24).expect("spawn pty session");
    session.write(b"printf 'RSTX_PTY_OK\\n'\n");
    let (sender, output) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Some(chunk) = receiver.blocking_recv() {
            if sender.send(chunk).is_err() {
                break;
            }
        }
    });
    let deadline = std::time::Duration::from_secs(5);
    let mut collected = Vec::new();
    loop {
        match output.recv_timeout(deadline) {
            Ok(chunk) => {
                collected.extend_from_slice(&chunk);
                if String::from_utf8_lossy(&collected).contains("RSTX_PTY_OK") {
                    break;
                }
            }
            Err(_) => panic!(
                "terminal output timed out: {:?}",
                String::from_utf8_lossy(&collected)
            ),
        }
    }
    session.resize(100, 30);
    assert_eq!(session.size(), (100, 30));
    session.close();
    std::fs::remove_dir_all(&dir).expect("remove pty working dir");
}

#[test]
fn legacy_migration_fills_new_keys_without_overwriting_existing_config() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rstx-merge-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create merge dir");
    let config_path = dir.join("config.toml");
    let legacy_path = dir.join("settings.json");
    // Old format: config.toml never stored inlay_hints or save_all_on_build.
    std::fs::write(
        &config_path,
        "font_family = \"Fira Code\"\nfont_size = 15.0\ntab_size = 2\nlanguage = \"en\"\ntheme = \"custom\"\nformat_on_save = false\nshow_minimap = true\nword_wrap = true\n",
    )
    .expect("write old config");
    std::fs::write(
        &legacy_path,
        r#"{"font_size": 20.0, "format_on_save": true, "inlay_hints": false, "save_all_on_build": false, "language": "es"}"#,
    )
    .expect("write legacy settings");
    migrate_legacy_preferences(&config_path, &legacy_path);
    let migrated = load_or_create_config(&config_path);
    assert_eq!(migrated.font_family, "Fira Code");
    assert_eq!(migrated.font_size, 15.0, "existing config value must win");
    assert!(!migrated.format_on_save);
    assert_eq!(migrated.language, Language::En);
    assert_eq!(migrated.theme, "custom");
    assert!(
        !migrated.inlay_hints,
        "missing key must come from settings.json"
    );
    assert!(!migrated.save_all_on_build);
    assert_eq!(
        migrated.tab_size, 2,
        "unrelated config values must be preserved"
    );
    std::fs::remove_dir_all(&dir).expect("remove merge dir");
}

#[test]
fn legacy_settings_are_located_under_the_application_data_root() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rstx-legacy-root-{}-{nonce}", std::process::id()));
    let legacy_root = dir.join("rustlangide");
    std::fs::create_dir_all(&legacy_root).expect("create legacy root");
    let config_path = dir.join("config.toml");
    std::fs::write(
        legacy_root.join("settings.json"),
        r#"{"font_size": 18.0, "inlay_hints": false, "language": "en"}"#,
    )
    .expect("write legacy root settings");
    migrate_legacy_preferences(&config_path, &legacy_root.join("settings.json"));
    let migrated = load_or_create_config(&config_path);
    assert_eq!(migrated.font_size, 18.0);
    assert!(!migrated.inlay_hints);
    assert_eq!(migrated.language, Language::En);
    std::fs::remove_dir_all(&dir).expect("remove legacy root dir");
}

#[cfg(target_os = "linux")]
#[test]
fn terminal_session_reaps_child_that_ignores_hangup() {
    use std::os::unix::fs::PermissionsExt;

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rstx-reap-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create reap dir");
    let script = dir.join("stubborn.sh");
    std::fs::write(&script, "#!/bin/sh\ntrap '' HUP\nread line\n").expect("write script");
    let mut permissions = std::fs::metadata(&script)
        .expect("script metadata")
        .permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&script, permissions).expect("make script executable");
    let (mut session, _receiver) =
        TerminalSession::spawn(&dir, script.to_str().expect("script path is UTF-8"), 80, 24)
            .expect("spawn stubborn shell");
    // Give the shell time to install its SIGHUP trap and block on read.
    std::thread::sleep(std::time::Duration::from_millis(150));
    let pid = session.process_id().expect("child pid");
    assert!(
        Path::new(&format!("/proc/{pid}")).exists(),
        "child must be running before close"
    );
    session.close();
    let mut reaped = false;
    for _ in 0..20 {
        if !Path::new(&format!("/proc/{pid}")).exists() {
            reaped = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(reaped, "closed terminal child must be killed and reaped");
    std::fs::remove_dir_all(&dir).expect("remove reap dir");
}

#[test]
fn debug_lifecycle_gates_execution_controls() {
    use DebugLifecycle::*;
    let cases = [
        (Idle, true, false, false, false, false, false),
        (Building, false, false, false, false, true, false),
        (Starting, false, false, false, false, true, false),
        (Running, false, false, true, false, true, true),
        (Stopped, false, true, false, true, true, true),
        (Terminating, false, false, false, false, true, false),
        (Terminated, true, false, false, false, false, true),
        (Failed, true, false, false, false, false, true),
    ];
    for (lifecycle, start, cont, pause, step, stop, restart) in cases {
        assert_eq!(lifecycle.can_start(), start, "{lifecycle:?} start");
        assert_eq!(lifecycle.can_continue(), cont, "{lifecycle:?} continue");
        assert_eq!(lifecycle.can_pause(), pause, "{lifecycle:?} pause");
        assert_eq!(lifecycle.can_step(), step, "{lifecycle:?} step");
        assert_eq!(lifecycle.can_stop(), stop, "{lifecycle:?} stop");
        assert_eq!(lifecycle.can_restart(), restart, "{lifecycle:?} restart");
        assert_eq!(
            lifecycle.is_active(),
            !matches!(lifecycle, Idle | Terminated | Failed)
        );
        assert!(!lifecycle.label_key().is_empty());
    }
    let i18n_en = I18n::new(Language::En);
    let i18n_es = I18n::new(Language::Es);
    for lifecycle in [
        Idle,
        Building,
        Starting,
        Running,
        Stopped,
        Terminating,
        Terminated,
        Failed,
    ] {
        let key = lifecycle.label_key();
        assert_ne!(i18n_en.t(key), key, "missing English label {key}");
        assert_ne!(i18n_es.t(key), key, "missing Spanish label {key}");
    }
}

#[test]
fn debugger_state_applies_protocol_updates_and_bounds_console() {
    let path = PathBuf::from("/tmp/project/src/main.rs");
    let mut state = DebuggerState::new();
    assert!(state.toggle_breakpoint(&path, 8));
    assert!(state.toggle_breakpoint(&path, 12));
    assert_eq!(state.all_breakpoint_rows().len(), 2);
    {
        let point = state.breakpoint_mut(&path, 12).expect("breakpoint");
        point.condition = " x > 2 ".to_owned();
        point.hit_condition = " 5 ".to_owned();
        point.log_message = "value={x}".to_owned();
    }
    let specs = state.specs_for_path(&path);
    assert_eq!(specs.len(), 2);
    assert_eq!(
        specs[1].condition.as_deref(),
        Some("x > 2"),
        "specs should trim conditions"
    );
    assert_eq!(specs[1].hit_condition.as_deref(), Some("5"));
    assert_eq!(specs[1].log_message.as_deref(), Some("value={x}"));
    state.apply_breakpoint_results(
        &path,
        &[
            ide_dap::BreakpointResult {
                id: Some(11),
                verified: true,
                line: Some(8),
                message: None,
            },
            ide_dap::BreakpointResult {
                id: Some(12),
                verified: false,
                line: Some(12),
                message: Some("pending".to_owned()),
            },
        ],
    );
    assert_eq!(state.breakpoint(&path, 8).unwrap().verified, Some(true));
    assert_eq!(
        state.breakpoint(&path, 12).unwrap().message.as_deref(),
        Some("pending")
    );
    state.apply_breakpoint_changed(12, true, None);
    assert_eq!(state.breakpoint(&path, 12).unwrap().verified, Some(true));
    state.breakpoint_mut(&path, 12).unwrap().enabled = false;
    assert!(!state.breakpoint(&path, 12).unwrap().enabled);
    assert_eq!(state.specs_for_path(&path).len(), 1);
    state.breakpoint_mut(&path, 12).unwrap().enabled = true;

    state.apply_update(DebugUpdate::Lifecycle {
        lifecycle: DebugLifecycle::Building,
        message: Some("building".to_owned()),
    });
    state.apply_update(DebugUpdate::Capabilities(ide_dap::DapCapabilities {
        supports_conditional_breakpoints: true,
        supports_log_points: true,
        ..Default::default()
    }));
    state.apply_update(DebugUpdate::Lifecycle {
        lifecycle: DebugLifecycle::Stopped,
        message: None,
    });
    state.apply_update(DebugUpdate::Threads {
        threads: vec![ide_dap::ThreadInfo {
            id: 7,
            name: "main".to_owned(),
        }],
        selected: Some(7),
    });
    state.apply_update(DebugUpdate::Frames {
        thread_id: 7,
        frames: vec![ide_dap::StackFrame {
            id: 70,
            name: "demo".to_owned(),
            source: Some(ide_dap::Source {
                name: Some("main.rs".to_owned()),
                path: Some(path.clone()),
            }),
            line: 8,
            column: 1,
        }],
        selected_frame: Some(70),
    });
    let locals_reference = 700;
    state.apply_update(DebugUpdate::SelectedFrame {
        frame_id: Some(70),
        scopes: vec![
            ide_dap::Scope {
                name: "Locals".to_owned(),
                variables_reference: locals_reference,
                expensive: false,
            },
            ide_dap::Scope {
                name: "Registers".to_owned(),
                variables_reference: 701,
                expensive: true,
            },
        ],
        initial: vec![(
            locals_reference,
            Ok(vec![
                ide_dap::Variable {
                    name: "a".to_owned(),
                    value: "40".to_owned(),
                    ty: Some("i32".to_owned()),
                    variables_reference: 0,
                },
                ide_dap::Variable {
                    name: "point".to_owned(),
                    value: "Point".to_owned(),
                    ty: Some("Point".to_owned()),
                    variables_reference: 702,
                },
            ]),
        )],
        location: Some((path.clone(), 8)),
    });
    assert_eq!(state.execution_location, Some((path.clone(), 8)));
    assert_eq!(state.selected_frame, Some(70));
    assert_eq!(state.variables.len(), 2);
    assert!(state.variables[0].expanded);
    assert!(state.variables[1].expandable());
    assert_eq!(state.variables[0].error, None);
    state.apply_update(DebugUpdate::Variables {
        reference: 702,
        result: Ok(vec![ide_dap::Variable {
            name: "x".to_owned(),
            value: "40".to_owned(),
            ty: Some("i32".to_owned()),
            variables_reference: 0,
        }]),
    });
    let point = find_node_mut(&mut state.variables, 702).expect("point node");
    assert!(point.expanded);
    assert_eq!(point.children.len(), 1);
    assert_eq!(point.children[0].name, "x");

    state.watches.push(WatchState {
        expression: "a + b".to_owned(),
        ..Default::default()
    });
    state.apply_update(DebugUpdate::Watches(vec![(
        "a + b".to_owned(),
        Ok(ide_dap::EvaluateResult {
            result: "42".to_owned(),
            ty: Some("i32".to_owned()),
            variables_reference: 0,
        }),
    )]));
    assert_eq!(state.watches[0].result.as_deref(), Some("42"));

    state.apply_update(DebugUpdate::Evaluate {
        expression: "a + b".to_owned(),
        context: ide_dap::EvaluateContext::Repl,
        result: Ok(ide_dap::EvaluateResult {
            result: "42".to_owned(),
            ty: None,
            variables_reference: 0,
        }),
    });
    state.apply_update(DebugUpdate::Evaluate {
        expression: "a + b".to_owned(),
        context: ide_dap::EvaluateContext::Repl,
        result: Err("evaluation failed".to_owned()),
    });
    assert!(state.console.iter().any(|line| line.text == "42"));
    assert!(
        state
            .console
            .iter()
            .any(|line| line.kind == ConsoleKind::Error && line.text == "evaluation failed")
    );

    for index in 0..(MAX_CONSOLE_LINES + 50) {
        state.push_console(ConsoleKind::Output, format!("line {index}"));
    }
    assert_eq!(state.console.len(), MAX_CONSOLE_LINES);
    assert_eq!(state.console.front().unwrap().text, "line 50");
    for index in 0..(MAX_CONSOLE_HISTORY + 20) {
        state.push_history(format!("expr {index}"));
    }
    assert_eq!(state.console_history.len(), MAX_CONSOLE_HISTORY);
    assert_eq!(
        state.history_previous().as_deref(),
        Some("expr 119"),
        "history starts at the newest entry"
    );
    assert_eq!(state.history_previous().as_deref(), Some("expr 118"));
    assert_eq!(state.history_next().as_deref(), Some("expr 119"));

    state.apply_update(DebugUpdate::Lifecycle {
        lifecycle: DebugLifecycle::Failed,
        message: Some("adapter closed".to_owned()),
    });
    assert_eq!(state.lifecycle, DebugLifecycle::Failed);
    assert!(state.frames.is_empty());
    assert!(state.variables.is_empty());
    assert!(state.watches[0].result.is_none());
}

#[test]
fn project_breakpoints_persist_and_reset_transient_verification() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rstx-breakpoints-{nonce}"));
    std::fs::create_dir_all(root.join("src")).expect("create workspace");
    let path = root.join("src/main.rs");
    std::fs::write(&path, "fn main() {}\n").expect("write source");
    let mut breakpoints = std::collections::BTreeMap::new();
    let mut lines = std::collections::BTreeMap::new();
    lines.insert(
        8,
        Breakpoint {
            condition: "x > 2".to_owned(),
            hit_condition: "3".to_owned(),
            log_message: "x={x}".to_owned(),
            enabled: true,
            verified: Some(true),
            message: Some("verified".to_owned()),
            dap_id: Some(4),
        },
    );
    breakpoints.insert(path.clone(), lines);
    save_project_breakpoints(&root, &breakpoints);
    let file = root.join(".rstx/breakpoints.json");
    assert!(file.exists(), "breakpoints file should be written");
    let raw = std::fs::read_to_string(&file).expect("read breakpoints");
    assert!(raw.contains("src/main.rs"));
    assert!(raw.contains("x > 2"));
    let loaded = load_project_breakpoints(&root);
    let loaded = loaded.get(&path).expect("path loaded");
    let loaded = loaded.get(&8).expect("line loaded");
    assert_eq!(loaded.condition, "x > 2");
    assert_eq!(loaded.hit_condition, "3");
    assert_eq!(loaded.log_message, "x={x}");
    assert!(loaded.enabled);
    assert_eq!(loaded.verified, None);
    assert_eq!(loaded.message, None);
    save_project_breakpoints(&root, &std::collections::BTreeMap::new());
    assert!(load_project_breakpoints(&root).is_empty());
    std::fs::remove_dir_all(&root).expect("remove workspace");
}

#[test]
fn debug_config_fields_round_trip_through_config_toml() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rstx-debug-config-{nonce}"));
    let path = dir.join("config.toml");
    let config = Config {
        debug: DebugConfig {
            package: "probe".to_owned(),
            binary: "probe-bin".to_owned(),
            program_args: "--flag \"two words\"".to_owned(),
            cargo_args: "--features debug-probe".to_owned(),
            cwd: "fixtures".to_owned(),
            env: "RUST_LOG=debug;RSTX_PROBE=1".to_owned(),
            inherit_env: false,
            stop_on_entry: true,
            profile: "release".to_owned(),
        },
        ..Config::default()
    };
    save_config_to(&path, &config).expect("save config");
    let loaded = load_or_create_config(&path);
    assert_eq!(loaded, config);
    let text = std::fs::read_to_string(&path).expect("read config");
    assert!(text.contains("[debug]"));
    assert!(text.contains("inherit_env = false"));
    std::fs::remove_dir_all(&dir).expect("remove config dir");
}

#[test]
fn git_state_branch_labels_and_stale_selection() {
    let mut state = GitState {
        status: Some(ide_git::RepoStatus {
            is_repository: true,
            root: PathBuf::from("/tmp/repo"),
            branch: Some("main".to_owned()),
            head: Some("abcdef1234567890".to_owned()),
            detached: false,
            unborn: false,
            files: vec![ide_git::StatusEntry {
                path: PathBuf::from("src/main.rs"),
                renamed_from: None,
                index: ide_git::StatusKind::Unchanged,
                worktree: ide_git::StatusKind::Modified,
            }],
            error: None,
        }),
        ..Default::default()
    };
    assert_eq!(state.branch_label(), "main");
    state.status.as_mut().unwrap().detached = true;
    assert_eq!(state.branch_label(), "HEAD@abcdef1");
    state.selected_file = Some((PathBuf::from("src/main.rs"), false));
    state.diff = Some(GitDiffView {
        title: "main.rs".to_owned(),
        path: Some(PathBuf::from("src/main.rs")),
        text: "+line".to_owned(),
        error: None,
    });
    assert!(state.selected_diff_for(Path::new("src/main.rs"), false));
    assert!(!state.selected_diff_for(Path::new("src/main.rs"), true));
    state.clear_stale_selection();
    assert!(
        state.selected_file.is_some(),
        "existing file selection kept"
    );
    state.clear_file_selection();
    assert!(state.selected_file.is_none());
    assert!(state.diff.is_none());

    let non_repo = ide_git::RepoStatus {
        error: Some("no repo".to_owned()),
        ..Default::default()
    };
    state.status = Some(non_repo);
    assert_eq!(state.branch_label(), "");
}

#[test]
fn debug_and_git_commands_are_routed_and_localized() {
    let commands = [
        (
            IdeCommand::DebugPause,
            "Debug: Pause",
            "debug.pause",
            "debug.pause",
        ),
        (
            IdeCommand::DebugRestart,
            "Debug: Restart",
            "debug.restart",
            "debug.restart",
        ),
        (
            IdeCommand::DebugToggleBreakpoint,
            "Debug: Toggle Breakpoint",
            "debug.toggle_breakpoint",
            "debug.toggle_breakpoint",
        ),
        (
            IdeCommand::GitOpenSourceControl,
            "Git: Open Source Control",
            "git.open",
            "git.open",
        ),
        (
            IdeCommand::GitRefresh,
            "Git: Refresh Status",
            "git.refresh",
            "git.refresh",
        ),
        (
            IdeCommand::GitStageAll,
            "Git: Stage All Changes",
            "git.stage_all",
            "git.stage_all",
        ),
        (
            IdeCommand::GitUnstageAll,
            "Git: Unstage All Changes",
            "git.unstage_all",
            "git.unstage_all",
        ),
        (
            IdeCommand::GitCommit,
            "Git: Commit Staged Changes",
            "git.commit",
            "git.commit",
        ),
        (
            IdeCommand::GitCreateBranch,
            "Git: Create Branch",
            "git.create_branch",
            "git.create_branch",
        ),
    ];
    let en = I18n::new(Language::En);
    let es = I18n::new(Language::Es);
    for (command, label, action_id, i18n_key) in commands {
        assert_eq!(command.palette_label(), Some(label));
        assert_eq!(command.action_id(), action_id);
        assert_eq!(IdeCommand::from_action_id(action_id), Some(command));
        assert!(COMMANDS.contains(&label));
        assert!(IdeCommand::ALL.contains(&command));
        assert_ne!(en.t(i18n_key), i18n_key, "missing English {i18n_key}");
        assert_ne!(es.t(i18n_key), i18n_key, "missing Spanish {i18n_key}");
    }
    let shared_keys = [
        "debug.breakpoint.condition",
        "debug.breakpoint.hit",
        "debug.breakpoint.log",
        "debug.console.empty",
        "debug.watch.add",
        "debug.state",
        "git.changes",
        "git.staged_changes",
        "git.conflicts",
        "git.confirm_delete",
        "git.confirm_discard",
        "git.detached",
        "git.unborn",
        "git.select_file",
        "git.select_commit",
        "panel.source_control",
        "panel.threads",
        "panel.watches",
        "panel.breakpoints",
    ];
    for key in shared_keys {
        assert_ne!(en.t(key), key, "missing English {key}");
        assert_ne!(es.t(key), key, "missing Spanish {key}");
    }
}
