use super::*;
use std::path::Path;

#[test]
fn rope_buffer_inserts_and_deletes_unicode_safely() {
    let mut buffer = EditorBuffer::new("a🦀b");
    buffer.move_cursor(2, false);
    buffer.replace_selection("!");
    assert_eq!(buffer.to_string(), "a🦀!b");
    buffer.replace(1..2, "");
    assert_eq!(buffer.to_string(), "a!b");
}

#[test]
fn undo_redo_restores_text_and_cursor_state() {
    let mut buffer = EditorBuffer::new("abc");
    buffer.move_cursor(3, false);
    buffer.replace_selection("d");
    assert_eq!(buffer.to_string(), "abcd");
    assert!(buffer.undo());
    assert_eq!(buffer.to_string(), "abc");
    assert!(buffer.redo());
    assert_eq!(buffer.to_string(), "abcd");
}

#[test]
fn save_is_atomic_and_leaves_no_temp_files() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("rustlangide-atomic-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create test directory");
    let path = dir.join("demo.rs");
    std::fs::write(&path, "fn old() {}\n").expect("write initial file");
    let mut buffer = EditorBuffer::new("fn new() {}\n");
    buffer.replace(0..0, "// top\n");
    buffer.save(&path).expect("save file");
    assert_eq!(
        std::fs::read_to_string(&path).expect("read saved file"),
        buffer.to_string()
    );
    assert!(!buffer.is_modified());
    let leftovers = std::fs::read_dir(&dir)
        .expect("read test directory")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect::<Vec<_>>();
    assert!(leftovers.is_empty(), "orphan temp files: {leftovers:?}");
    std::fs::remove_dir_all(dir).expect("remove test directory");
}

#[test]
fn background_parse_job_matches_sync_incremental_update() {
    let before = "fn alpha() {}\n";
    let after = "fn bravo() {}\n";
    let change = super::BufferChange {
        start_char: 3,
        old_end_char: 8,
        new_end_char: 8,
    };
    let old_rope = ropey::Rope::from_str(before);
    let new_rope = ropey::Rope::from_str(after);
    let edit = super::input_edit_for_change(&old_rope, &new_rope, &change);
    let syntax = SyntaxDocument::new(SourceLanguage::Rust, before).expect("Rust grammar");
    assert!(!super::should_parse_in_background(&old_rope));
    assert!(super::should_parse_in_background(&ropey::Rope::from_str(
        &"line\n".repeat(2_001)
    )));
    assert!(super::should_parse_in_background(&ropey::Rope::from_str(
        &"x".repeat(100 * 1024 + 1)
    )));
    let job = syntax
        .prepare_background_parse(vec![edit], new_rope.clone())
        .expect("background parse job");
    let tree = job.run().expect("background tree");
    let mut background = SyntaxDocument::new(SourceLanguage::Rust, before).expect("Rust grammar");
    background.replace_tree(tree);
    let mut synchronous = SyntaxDocument::new(SourceLanguage::Rust, before).expect("Rust grammar");
    synchronous.update_rope(&old_rope, &new_rope, &change);
    assert_eq!(background.spans(after), synchronous.spans(after));
    assert!(
        background.spans(after).iter().any(|span| {
            span.kind == TokenKind::Function && &after[span.range.clone()] == "bravo"
        })
    );
}

#[test]
fn detects_binary_files_from_prefix_or_invalid_utf8() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("rustlangide-binary-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create test directory");
    let nul_path = dir.join("nul.bin");
    std::fs::write(&nul_path, b"abc\0def").expect("write nul file");
    assert_eq!(
        inspect_file(&nul_path).expect("inspect nul file"),
        InspectedFile::Binary
    );
    let invalid_path = dir.join("invalid.bin");
    std::fs::write(&invalid_path, [0xff, 0xfe, 0xfd]).expect("write invalid utf8 file");
    assert_eq!(
        inspect_file(&invalid_path).expect("inspect invalid file"),
        InspectedFile::Binary
    );
    assert!(is_binary_prefix(b"hello\0world"));
    assert!(!is_binary_prefix("hola🦀".as_bytes()));
    assert!(!is_binary_prefix(&[b'a', 0xc3]));
    std::fs::remove_dir_all(dir).expect("remove test directory");
}

#[test]
fn detects_large_files_and_minified_lines() {
    use std::io::Write;

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("rustlangide-large-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create test directory");
    let long_line = "x".repeat(LARGE_LINE_CHARS + 1);
    assert!(large_file_mode(10, &long_line));
    assert!(!large_file_mode(10, &"x".repeat(LARGE_LINE_CHARS)));
    assert!(large_file_mode(LARGE_FILE_BYTES + 1, "small"));
    assert!(!large_file_mode(LARGE_FILE_BYTES, "small"));
    let minified_path = dir.join("minified.js");
    std::fs::write(&minified_path, &long_line).expect("write minified file");
    assert_eq!(
        inspect_file(&minified_path).expect("inspect minified file"),
        InspectedFile::Text {
            text: long_line,
            large_file_mode: true,
        }
    );
    let large_path = dir.join("large.txt");
    let mut file = std::fs::File::create(&large_path).expect("create large file");
    let chunk = vec![b'a'; 64 * 1024];
    let mut remaining = LARGE_FILE_BYTES + 1;
    while remaining > 0 {
        let take = remaining.min(chunk.len() as u64) as usize;
        file.write_all(&chunk[..take]).expect("write large file");
        remaining -= take as u64;
    }
    drop(file);
    match inspect_file(&large_path).expect("inspect large file") {
        InspectedFile::Text {
            large_file_mode, ..
        } => assert!(large_file_mode),
        InspectedFile::Binary => panic!("large text file was classified as binary"),
    }
    let small_path = dir.join("small.rs");
    std::fs::write(&small_path, "fn main() {}\n").expect("write small file");
    assert_eq!(
        inspect_file(&small_path).expect("inspect small file"),
        InspectedFile::Text {
            text: "fn main() {}\n".to_owned(),
            large_file_mode: false,
        }
    );
    std::fs::remove_dir_all(dir).expect("remove test directory");
}

#[test]
fn save_persists_buffer_and_clears_modified_state() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "rustlangide-editor-{}-{}.rs",
        std::process::id(),
        nonce
    ));
    let mut buffer = EditorBuffer::new("fn saved() {}\n");
    buffer.replace(0..0, "// written\n");
    assert!(buffer.is_modified());
    buffer.save(&path).expect("save file");
    assert_eq!(
        std::fs::read_to_string(&path).expect("read file"),
        buffer.to_string()
    );
    assert!(!buffer.is_modified());
    std::fs::remove_file(path).expect("remove test file");
}

#[test]
fn cursor_moves_by_line_without_losing_column() {
    let mut buffer = EditorBuffer::new("abc\nx\n1234");
    buffer.move_cursor(2, false);
    buffer.move_vertical(true, false);
    assert_eq!(buffer.cursor(), 5);
    buffer.move_vertical(true, false);
    assert_eq!(buffer.cursor(), 7);
    buffer.move_line_edge(false, false);
    assert_eq!(buffer.cursor(), 6);
    buffer.move_line_edge(true, false);
    assert_eq!(buffer.cursor(), 10);
}

#[test]
fn detects_better_comment_markers() {
    let source =
        "//! docs\n/// item\n// TODO: work\n// FIXME: bug\n// ? check\n// * note\n// plain";
    let syntax = SyntaxDocument::new(SourceLanguage::Rust, source).expect("Rust grammar");
    let kinds = syntax
        .spans(source)
        .into_iter()
        .map(|span| span.kind)
        .collect::<Vec<_>>();
    assert_eq!(
        kinds,
        vec![
            TokenKind::DocComment,
            TokenKind::DocComment,
            TokenKind::Todo,
            TokenKind::Fixme,
            TokenKind::Question,
            TokenKind::Emphasis,
            TokenKind::Comment,
        ]
    );
}

#[test]
fn incremental_edit_updates_syntax_tree() {
    let before = "fn alpha() {}";
    let after = "fn bravo() {}";
    let mut syntax = SyntaxDocument::new(SourceLanguage::Rust, before).expect("Rust grammar");
    syntax.update(
        before,
        after,
        &super::BufferChange {
            start_char: 3,
            old_end_char: 8,
            new_end_char: 8,
        },
    );
    assert!(
        syntax.spans(after).iter().any(|span| {
            span.kind == TokenKind::Function && &after[span.range.clone()] == "bravo"
        })
    );
}

#[test]
fn spans_in_range_matches_full_spans_sorted() {
    let source = "fn alpha() -> i32 {\n    let value = 42;\n    // TODO: demo\n    value\n}\n\nfn beta() {\n    println!(\"hi\");\n}\n";
    let syntax = SyntaxDocument::new(SourceLanguage::Rust, source).expect("Rust grammar");
    let all = syntax.spans(source);
    assert!(
        all.windows(2)
            .all(|pair| pair[0].range.start < pair[1].range.start)
    );
    let rope = ropey::Rope::from_str(source);
    let start = rope.line_to_byte(1);
    let end = rope.line_to_byte(5);
    let expected = all
        .iter()
        .filter(|span| span.range.start < end && span.range.end > start)
        .cloned()
        .collect::<Vec<_>>();
    assert!(!expected.is_empty());
    assert_eq!(syntax.spans_in_range(source, start..end), expected);
    assert_eq!(syntax.spans_in_rope_range(&rope, start..end), expected);
}

#[test]
fn highlight_line_range_only_returns_spans_inside_requested_range() {
    let mut source = String::new();
    for index in 0..600 {
        source.push_str(&format!(
                "fn bloque_{index}(x: i64) -> i64 {{\n    let valor = x + {index};\n    println!(\"valor {{}}\", valor);\n    valor\n}}\n\n"
            ));
    }
    let syntax = SyntaxDocument::new(SourceLanguage::Rust, &source).expect("Rust grammar");
    let buffer = EditorBuffer::new(&source);
    let line_range = 450..520;
    let spans = syntax.highlight_line_range(&buffer, line_range.clone());
    let all_spans = syntax.spans(&source);
    let rope = buffer.text();
    let start_byte = rope.line_to_byte(line_range.start);
    let end_byte = rope.line_to_byte(line_range.end);
    assert!(!spans.is_empty());
    assert!(spans.len() < all_spans.len());
    assert!(spans.iter().all(|span| {
        span.range.start >= start_byte
            && span.range.end <= end_byte
            && span.range.start < span.range.end
    }));
    assert!(spans.iter().any(|span| span.kind == TokenKind::Keyword));
}

#[test]
fn multiline_tokens_crossing_viewport_are_clipped_and_colored() {
    let comment_source = "fn antes() {}\n/*\nlinea dos\nlinea tres\n*/\nfn despues() {}\n";
    let comment_syntax =
        SyntaxDocument::new(SourceLanguage::Rust, comment_source).expect("Rust grammar");
    let comment_buffer = EditorBuffer::new(comment_source);
    let comment_rope = comment_buffer.text();
    let start_byte = comment_rope.line_to_byte(2);
    let end_byte = comment_rope.line_to_byte(4);
    let comment_spans = comment_syntax.highlight_line_range(&comment_buffer, 2..4);
    assert!(comment_spans.iter().all(|span| {
        span.range.start >= start_byte
            && span.range.end <= end_byte
            && span.range.start < span.range.end
    }));
    let comment = comment_spans
        .iter()
        .find(|span| span.kind == TokenKind::Comment)
        .expect("block comment span inside viewport");
    assert_eq!(comment.range, start_byte..end_byte);

    let raw_source = "fn antes() {}\nconst TEXTO: &str = r#\"inicio\nlinea dos\nlinea tres\n\"#;\nfn despues() {}\n";
    let raw_syntax = SyntaxDocument::new(SourceLanguage::Rust, raw_source).expect("Rust grammar");
    let raw_buffer = EditorBuffer::new(raw_source);
    let raw_rope = raw_buffer.text();
    let start_byte = raw_rope.line_to_byte(2);
    let end_byte = raw_rope.line_to_byte(4);
    let raw_spans = raw_syntax.highlight_line_range(&raw_buffer, 2..4);
    assert!(raw_spans.iter().all(|span| {
        span.range.start >= start_byte
            && span.range.end <= end_byte
            && span.range.start < span.range.end
    }));
    let string = raw_spans
        .iter()
        .find(|span| span.kind == TokenKind::String)
        .expect("raw string span inside viewport");
    assert_eq!(string.range, start_byte..end_byte);
}

#[test]
fn selects_toml_parser_from_file_extension() {
    assert_eq!(
        SourceLanguage::from_path(Path::new("Cargo.toml")),
        SourceLanguage::Toml
    );
    let source = "[package]\nname = \"rustlangide\"\n";
    let syntax = SyntaxDocument::new(SourceLanguage::Toml, source).expect("TOML grammar");
    assert!(
        syntax
            .spans(source)
            .iter()
            .any(|span| span.kind == TokenKind::String)
    );
}

#[test]
fn taplo_formats_and_reports_toml_syntax_errors() {
    assert_eq!(
        format_toml("[package]\nname='demo'\nversion='0.1.0'"),
        "[package]\nname = 'demo'\nversion = '0.1.0'\n"
    );
    let errors = validate_toml("[package\nname = 'demo'\n");
    assert!(!errors.is_empty());
    assert!(!errors[0].message.is_empty());
}

#[test]
fn multi_cursor_selects_next_matches_edits_and_undoes_together() {
    let mut buffer = EditorBuffer::new("foo bar foo baz foo");
    assert!(buffer.select_word_or_next_occurrence());
    assert_eq!(buffer.selection(), Some(0..3));
    assert!(buffer.select_word_or_next_occurrence());
    assert_eq!(buffer.cursor_count(), 2);
    assert!(buffer.select_word_or_next_occurrence());
    assert_eq!(buffer.cursor_count(), 3);
    assert!(!buffer.select_word_or_next_occurrence());
    assert_eq!(buffer.selected_text().as_deref(), Some("foo\nfoo\nfoo"));
    buffer.replace_selection("qux");
    assert_eq!(buffer.to_string(), "qux bar qux baz qux");
    assert_eq!(buffer.cursor_positions(), vec![3, 11, 19]);
    assert!(buffer.undo());
    assert_eq!(buffer.to_string(), "foo bar foo baz foo");
    assert_eq!(buffer.cursor_count(), 3);
}

#[test]
fn restore_cursors_recreates_multi_cursor_positions() {
    let mut buffer = EditorBuffer::new("alpha beta gamma");
    buffer.restore_cursors(&[12, 0, 5], 5);
    assert_eq!(buffer.cursor_count(), 3);
    assert_eq!(buffer.cursor_positions(), vec![0, 5, 12]);
    assert_eq!(buffer.cursor(), 5);
    buffer.restore_cursors(&[], 4);
    assert_eq!(buffer.cursor_count(), 1);
    assert_eq!(buffer.cursor(), 4);
}

#[test]
fn multi_cursor_merges_duplicate_and_overlapping_cursors() {
    let mut buffer = EditorBuffer::new("alpha beta gamma");
    buffer.add_cursor(2);
    buffer.add_cursor(2);
    assert_eq!(buffer.cursor_count(), 2);
    buffer.toggle_cursor_at(2);
    assert_eq!(buffer.cursor_count(), 1);
    buffer.move_cursor(0, false);
    buffer.move_cursor(5, true);
    buffer.toggle_cursor_at(2);
    assert_eq!(buffer.cursor_count(), 1);
    assert_eq!(buffer.selection(), Some(0..5));
    buffer.move_cursor(10, false);
    buffer.add_cursor(15);
    assert_eq!(buffer.cursor_count(), 2);
    buffer.toggle_cursor_at(15);
    assert_eq!(buffer.cursor_count(), 1);
    buffer.add_cursor(15);
    assert!(buffer.collapse_cursors());
    assert_eq!(buffer.cursor_count(), 1);
    assert_eq!(buffer.cursor(), 10);
}

#[test]
fn multi_cursor_typing_backspace_and_delete_apply_to_all_cursors() {
    let mut buffer = EditorBuffer::new("a b");
    buffer.move_cursor(3, false);
    buffer.add_cursor(1);
    buffer.replace_selection("x");
    assert_eq!(buffer.to_string(), "ax bx");
    assert_eq!(buffer.cursor_positions(), vec![2, 5]);
    buffer.backspace();
    assert_eq!(buffer.to_string(), "a b");
    assert_eq!(buffer.cursor_positions(), vec![1, 3]);
    assert!(buffer.undo());
    assert_eq!(buffer.to_string(), "ax bx");

    let mut delete = EditorBuffer::new("abcd");
    delete.move_cursor(0, false);
    delete.add_cursor(2);
    delete.delete_forward();
    assert_eq!(delete.to_string(), "bd");
    assert_eq!(delete.cursor_positions(), vec![0, 1]);
    delete.replace_selection("!");
    assert_eq!(delete.to_string(), "!b!d");
}

#[test]
fn auto_pairs_insert_skip_backspace_and_wrap_selections() {
    let mut buffer = EditorBuffer::new("");
    buffer.type_character("(");
    assert_eq!(buffer.to_string(), "()");
    assert_eq!(buffer.cursor(), 1);
    buffer.type_character(")");
    assert_eq!(buffer.to_string(), "()");
    assert_eq!(buffer.cursor(), 2);
    buffer.type_character("{");
    assert_eq!(buffer.to_string(), "(){}");
    assert_eq!(buffer.cursor(), 3);
    buffer.backspace();
    assert_eq!(buffer.to_string(), "()");

    let mut quotes = EditorBuffer::new("");
    quotes.type_character("\"");
    assert_eq!(quotes.to_string(), "\"\"");
    quotes.type_character("\"");
    assert_eq!(quotes.to_string(), "\"\"");
    assert_eq!(quotes.cursor(), 2);

    let mut wrapped = EditorBuffer::new("hello");
    wrapped.move_cursor(0, false);
    wrapped.move_cursor(5, true);
    wrapped.type_character("(");
    assert_eq!(wrapped.to_string(), "(hello)");
    assert_eq!(wrapped.selection(), Some(1..6));
    wrapped.type_character("\"");
    assert_eq!(wrapped.to_string(), "(\"hello\")");
    assert_eq!(wrapped.selection(), Some(2..7));
}

#[test]
fn line_actions_move_and_duplicate_lines_and_selections() {
    let mut buffer = EditorBuffer::new("one\ntwo\nthree\n");
    buffer.move_cursor(5, false);
    let change = buffer.move_lines(true).expect("line moves up");
    assert_eq!(buffer.to_string(), "two\none\nthree\n");
    assert_eq!(change.start_char, 0);
    assert_eq!(buffer.cursor(), 1);
    buffer.move_lines(false).expect("line moves down");
    assert_eq!(buffer.to_string(), "one\ntwo\nthree\n");
    assert_eq!(buffer.cursor(), 5);

    let mut duplicate = EditorBuffer::new("abc\ndef");
    duplicate.move_cursor(1, false);
    duplicate
        .duplicate_line_or_selection()
        .expect("duplicate line");
    assert_eq!(duplicate.to_string(), "abc\nabc\ndef");
    assert_eq!(duplicate.cursor(), 5);

    let mut last = EditorBuffer::new("abc");
    last.move_cursor(1, false);
    last.duplicate_line_or_selection()
        .expect("duplicate last line");
    assert_eq!(last.to_string(), "abc\nabc");
    assert_eq!(last.cursor(), 5);

    let mut selection = EditorBuffer::new("hello world");
    selection.move_cursor(0, false);
    selection.move_cursor(5, true);
    selection
        .duplicate_line_or_selection()
        .expect("duplicate selection");
    assert_eq!(selection.to_string(), "hellohello world");
    assert_eq!(selection.selection(), Some(5..10));
}

#[test]
fn toggle_line_comment_comments_and_uncomments_with_cursor_mapping() {
    let mut buffer = EditorBuffer::new("fn main() {\n    let x = 1;\n}");
    buffer.move_cursor(0, false);
    buffer.move_cursor(26, true);
    let change = buffer.toggle_line_comment().expect("comment lines");
    assert_eq!(buffer.to_string(), "// fn main() {\n//     let x = 1;\n}");
    assert_eq!(change.start_char, 0);
    assert_eq!(change.old_end_char, 12);
    assert_eq!(change.new_end_char, 18);
    assert_eq!(buffer.selection(), Some(3..32));
    buffer.toggle_line_comment().expect("uncomment lines");
    assert_eq!(buffer.to_string(), "fn main() {\n    let x = 1;\n}");
    assert_eq!(buffer.selection(), Some(0..26));
    assert!(buffer.undo());
    assert_eq!(buffer.to_string(), "// fn main() {\n//     let x = 1;\n}");
}

#[test]
fn tree_sitter_outline_lists_rust_declarations() {
    let source = "struct Data {\n    value: i32,\n}\n\nimpl Data {\n    fn method(&self) {\n        let _ = self.value;\n    }\n}\n\nfn free() {}\n";
    let syntax = SyntaxDocument::new(SourceLanguage::Rust, source).expect("Rust grammar");
    let symbols = syntax.outline_symbols(source);
    assert!(symbols.contains(&super::OutlineSymbol {
        name: "Data".to_owned(),
        kind: "struct".to_owned(),
        line: 0,
    }));
    assert!(symbols.contains(&super::OutlineSymbol {
        name: "Data".to_owned(),
        kind: "impl".to_owned(),
        line: 4,
    }));
    assert!(symbols.contains(&super::OutlineSymbol {
        name: "method".to_owned(),
        kind: "fn".to_owned(),
        line: 5,
    }));
    assert!(symbols.contains(&super::OutlineSymbol {
        name: "free".to_owned(),
        kind: "fn".to_owned(),
        line: 10,
    }));
}

#[test]
fn tree_sitter_folds_rust_blocks_and_maps_visible_lines() {
    let source = "fn alpha() {\n    let x = 1;\n}\n\nstruct Data {\n    value: i32,\n}\n\nenum Mode {\n    On,\n}\n\nimpl Data {\n    fn method(&self) {\n        match self.value {\n            0 => {},\n            _ => {},\n        }\n    }\n}\n\nuse std::{\n    collections::HashMap,\n    fs,\n};\n";
    let syntax = SyntaxDocument::new(SourceLanguage::Rust, source).expect("Rust grammar");
    let ranges = syntax.fold_ranges();
    assert!(ranges.contains(&super::FoldRange {
        start_line: 0,
        end_line: 2
    }));
    assert!(ranges.contains(&super::FoldRange {
        start_line: 4,
        end_line: 6
    }));
    assert!(ranges.contains(&super::FoldRange {
        start_line: 8,
        end_line: 10
    }));
    assert!(ranges.contains(&super::FoldRange {
        start_line: 12,
        end_line: 19
    }));
    assert!(ranges.contains(&super::FoldRange {
        start_line: 13,
        end_line: 18
    }));
    assert!(ranges.contains(&super::FoldRange {
        start_line: 14,
        end_line: 17
    }));
    assert!(ranges.contains(&super::FoldRange {
        start_line: 21,
        end_line: 24
    }));
    assert!(ranges.iter().all(|range| range.end_line > range.start_line));

    let fold = super::fold_range_for_line(&ranges, 0).expect("fold at function");
    assert_eq!(fold.start_line, 0);
    assert_eq!(fold.end_line, 2);
    let mut folded = std::collections::HashSet::<usize>::new();
    folded.insert(0usize);
    let hidden = super::hidden_line_ranges(&ranges, &folded);
    assert_eq!(hidden, vec![1..3]);
    assert_eq!(super::visible_line_count(6, &hidden), 4);
    let visible = (0..4)
        .map(|index| super::visible_to_actual_line(index, &hidden))
        .collect::<Vec<_>>();
    assert_eq!(visible, vec![0, 3, 4, 5]);
    assert_eq!(super::actual_to_visible_line(0, &hidden), 0);
    assert_eq!(super::actual_to_visible_line(2, &hidden), 0);
    assert_eq!(super::actual_to_visible_line(3, &hidden), 1);
    assert_eq!(super::actual_to_visible_line(5, &hidden), 3);
}

#[test]
fn line_actions_preserve_crlf_terminators_and_text_length() {
    let mut buffer = EditorBuffer::new("one\r\ntwo\r\nthree\r\n");
    buffer.move_cursor(5, false);
    buffer.move_lines(true).expect("line moves up");
    assert_eq!(buffer.to_string(), "two\r\none\r\nthree\r\n");
    buffer.move_lines(false).expect("line moves down");
    assert_eq!(buffer.to_string(), "one\r\ntwo\r\nthree\r\n");

    // The phantom line after a final newline cannot be moved down into.
    let mut single = EditorBuffer::new("a\n");
    single.move_cursor(0, false);
    assert!(single.move_lines(false).is_none());
    assert_eq!(single.to_string(), "a\n");

    let mut duplicate = EditorBuffer::new("abc\r\ndef");
    duplicate.move_cursor(6, false);
    duplicate
        .duplicate_line_or_selection()
        .expect("duplicate last line");
    assert_eq!(duplicate.to_string(), "abc\r\ndef\r\ndef");
}

#[test]
fn toggle_line_comment_preserves_doc_comments_and_skips_commented_lines() {
    let mut buffer = EditorBuffer::new("/// docs\n//! module\n");
    buffer.move_cursor(0, false);
    buffer.move_cursor(buffer.to_string().chars().count(), true);
    buffer.toggle_line_comment().expect("uncomment doc lines");
    assert_eq!(buffer.to_string(), "docs\nmodule\n");

    let mut mixed = EditorBuffer::new("// already\nlet x = 1;\n");
    mixed.move_cursor(0, false);
    mixed.move_cursor(mixed.to_string().chars().count(), true);
    mixed.toggle_line_comment().expect("comment mixed lines");
    assert_eq!(mixed.to_string(), "// already\n// let x = 1;\n");
    mixed.toggle_line_comment().expect("uncomment lines");
    assert_eq!(mixed.to_string(), "already\nlet x = 1;\n");

    let mut separator = EditorBuffer::new("//// section\n");
    separator.move_cursor(0, false);
    separator.toggle_line_comment().expect("toggle separator");
    assert_eq!(separator.to_string(), "// section\n");
    separator.toggle_line_comment().expect("toggle again");
    assert_eq!(separator.to_string(), "section\n");
}

#[test]
fn merge_syntax_spans_prefers_semantics_and_keeps_nested_base_captures() {
    let span = |range: std::ops::Range<usize>, kind| SyntaxSpan {
        range,
        kind,
        modifiers: SemanticModifiers::default(),
    };
    // Nested tree-sitter captures: a function body containing a parameter.
    let base = vec![
        span(0..20, TokenKind::Function),
        span(5..10, TokenKind::Parameter),
    ];
    let semantic = vec![span(0..8, TokenKind::Method)];
    let merged = super::merge_syntax_spans(&base, &semantic);
    // Semantic wins 0..8; the parameter still wins inside 8..10; the parent
    // function still covers 10..20.
    assert_eq!(
        merged,
        vec![
            span(0..8, TokenKind::Method),
            span(8..10, TokenKind::Parameter),
            span(10..20, TokenKind::Function),
        ]
    );
    // Adjacent spans with equal kind and modifiers are coalesced.
    let merged = super::merge_syntax_spans(
        &[
            span(0..4, TokenKind::Keyword),
            span(4..8, TokenKind::Keyword),
        ],
        &[span(2..6, TokenKind::Keyword)],
    );
    assert_eq!(merged, vec![span(0..8, TokenKind::Keyword)]);
}

#[test]
fn horizontal_movement_collapses_selections_to_the_matching_edge() {
    let mut buffer = EditorBuffer::new("abcdef");
    buffer.move_cursor(5, false);
    buffer.move_cursor(2, true);
    buffer.move_horizontal(true, false);
    assert_eq!(buffer.cursor(), 5);
    assert_eq!(buffer.selection(), None);

    buffer.move_cursor(5, false);
    buffer.move_cursor(2, true);
    buffer.move_horizontal(false, false);
    assert_eq!(buffer.cursor(), 2);
    assert_eq!(buffer.selection(), None);
}
