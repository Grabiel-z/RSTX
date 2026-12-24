use super::*;
use lsp_types::{Position, Uri};
use serde_json::json;
use std::str::FromStr;

#[test]
fn completion_position_uses_lsp_zero_based_coordinates() {
    let uri = Uri::from_str("file:///workspace/src/main.rs").expect("valid URI");
    let value = text_position(&uri, Position::new(2, 4));
    assert_eq!(value["position"]["line"], 2);
    assert_eq!(value["position"]["character"], 4);
    assert_eq!(value["textDocument"]["uri"], uri.as_str());
}

#[test]
fn file_uri_round_trips_local_paths() {
    let path = std::env::temp_dir().join("Rust source.rs");
    let uri = super::file_uri(&path).expect("file URI");
    assert_eq!(super::uri_path(&uri), Some(path));
}

#[test]
fn completion_response_exposes_completion_labels() {
    let response = lsp_types::CompletionResponse::Array(vec![lsp_types::CompletionItem {
        label: "println!".to_owned(),
        ..Default::default()
    }]);
    assert_eq!(super::completion_labels(Some(response)), vec!["println!"]);
}

#[test]
fn completion_response_expands_snippet_defaults() {
    let response = lsp_types::CompletionResponse::Array(vec![lsp_types::CompletionItem {
        label: "fn".to_owned(),
        insert_text: Some("fn ${1:name}() { $0 }".to_owned()),
        insert_text_format: Some(lsp_types::InsertTextFormat::SNIPPET),
        ..Default::default()
    }]);
    assert_eq!(
        super::completion_labels(Some(response)),
        vec!["fn name() {  }"]
    );
}

#[test]
fn completion_entries_keep_ordered_snippet_tabstops() {
    let response = lsp_types::CompletionResponse::Array(vec![lsp_types::CompletionItem {
        label: "function".to_owned(),
        insert_text: Some("fn ${2:méthode}(${1:arg}: i32) { $0 }".to_owned()),
        insert_text_format: Some(lsp_types::InsertTextFormat::SNIPPET),
        ..Default::default()
    }]);
    let entry = super::completion_entries(Some(response))
        .pop()
        .expect("completion entry");
    assert_eq!(entry.insert_text, "fn méthode(arg: i32) {  }");
    assert_eq!(entry.tabstops, [11..14, 3..10, 23..23]);
}

#[test]
fn workspace_text_edits_use_utf16_columns_with_unicode() {
    let source = "a🦀z\n";
    let edit = TextEdit {
        range: Range::new(Position::new(0, 1), Position::new(0, 3)),
        new_text: "x".to_owned(),
    };
    assert_eq!(super::apply_lsp_text_edits(source, &[edit]), "axz\n");
}

#[test]
fn workspace_resource_operations_create_rename_and_delete_files() {
    let root = tempfile::tempdir().expect("workspace");
    let source = root.path().join("old.rs");
    let removed = root.path().join("remove.rs");
    let created = root.path().join("new.rs");
    let renamed = root.path().join("renamed.rs");
    std::fs::write(&source, "fn old() {}\n").expect("source file");
    std::fs::write(&removed, "fn remove() {}\n").expect("remove file");
    let operations = vec![
        lsp_types::ResourceOp::Create(lsp_types::CreateFile {
            uri: super::file_uri(&created).expect("create URI"),
            options: None,
            annotation_id: None,
        }),
        lsp_types::ResourceOp::Rename(lsp_types::RenameFile {
            old_uri: super::file_uri(&source).expect("source URI"),
            new_uri: super::file_uri(&renamed).expect("destination URI"),
            options: None,
            annotation_id: None,
        }),
        lsp_types::ResourceOp::Delete(lsp_types::DeleteFile {
            uri: super::file_uri(&removed).expect("delete URI"),
            options: None,
        }),
    ];
    let updates = super::workspace_edit::commit_workspace_edit(root.path(), &[], &operations)
        .expect("resource operations commit");
    assert!(created.is_file());
    assert_eq!(
        std::fs::read_to_string(&renamed).expect("renamed file"),
        "fn old() {}\n"
    );
    assert!(!source.exists());
    assert!(!removed.exists());
    assert_eq!(updates.len(), 3);
}

#[test]
fn workspace_resource_failure_rolls_back_text_and_prior_file_operations() {
    let root = tempfile::tempdir().expect("workspace");
    let source = root.path().join("source.rs");
    std::fs::write(&source, "fn before() {}\n").expect("source file");
    let uri = super::file_uri(&source).expect("source URI");
    let operations = vec![
        lsp_types::ResourceOp::Delete(lsp_types::DeleteFile {
            uri: uri.clone(),
            options: None,
        }),
        lsp_types::ResourceOp::Delete(lsp_types::DeleteFile { uri, options: None }),
    ];
    let result = super::workspace_edit::commit_workspace_edit(
        root.path(),
        &[(source.clone(), "fn after() {}\n".to_owned())],
        &operations,
    );
    assert!(result.is_err());
    assert_eq!(
        std::fs::read_to_string(source).expect("restored source"),
        "fn before() {}\n"
    );
}

#[test]
fn async_diagnostic_notifications_are_parsed_without_a_request_response() {
    let notification = json!({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": {
            "uri": "file:///tmp/main.rs",
            "diagnostics": [{
                "range": { "start": { "line": 2, "character": 1 }, "end": { "line": 2, "character": 4 } },
                "severity": 1,
                "message": "type mismatch"
            }]
        }
    });
    let mut diagnostics = Vec::new();
    assert!(super::process_diagnostics(&notification, &mut diagnostics));
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].1[0].message, "type mismatch");
    assert_eq!(diagnostics[0].1[0].range.start.line, 2);
}

#[test]
fn server_configuration_requests_receive_one_result_per_item() {
    let workspace = Uri::from_str("file:///workspace").expect("workspace URI");
    let result = super::server_request_result(
        "workspace/configuration",
        &json!({"items":[{"section":"rust-analyzer"}, {}, {"section":"rust-analyzer.check"}]}),
        &workspace,
    );
    assert_eq!(result[0]["check"]["command"], "check");
    assert_eq!(result[0]["procMacro"]["enable"], true);
    assert_eq!(result[1], json!(null));
    assert_eq!(result[2]["command"], "check");
    assert_eq!(
        super::server_request_result("workspace/workspaceFolders", &json!({}), &workspace)[0]["uri"],
        "file:///workspace"
    );
}

#[test]
fn definition_response_converts_to_one_based_editor_line() {
    let uri = Uri::from_str("file:///tmp/lib.rs").expect("file URI");
    let location = lsp_types::Location {
        uri,
        range: lsp_types::Range::new(Position::new(4, 0), Position::new(4, 2)),
    };
    assert_eq!(
        super::definition_path_line(Some(lsp_types::GotoDefinitionResponse::Scalar(location))),
        Some((std::path::PathBuf::from("/tmp/lib.rs"), 5))
    );
}

#[test]
fn initialize_capabilities_detect_incremental_text_sync() {
    assert!(super::server_supports_incremental_sync(&json!({
        "capabilities": { "textDocumentSync": 2 }
    })));
    assert!(super::server_supports_incremental_sync(&json!({
        "capabilities": { "textDocumentSync": { "openClose": true, "change": 2 } }
    })));
    assert!(!super::server_supports_incremental_sync(&json!({
        "capabilities": { "textDocumentSync": 1 }
    })));
    assert!(!super::server_supports_incremental_sync(&json!({
        "capabilities": { "textDocumentSync": { "change": 1 } }
    })));
    assert!(!super::server_supports_incremental_sync(&json!({})));
}

#[test]
fn incremental_did_change_payload_uses_utf16_positions() {
    let source = "a🦀b\nñc";
    let range = super::text_change_range(source, 1, 3);
    assert_eq!(range.start, Position::new(0, 1));
    assert_eq!(range.end, Position::new(0, 4));
    let uri = Uri::from_str("file:///workspace/src/main.rs").expect("valid URI");
    let notification = super::did_change_incremental_notification(&uri, 7, range, "x");
    assert_eq!(notification["jsonrpc"], "2.0");
    assert_eq!(notification["method"], "textDocument/didChange");
    assert_eq!(notification["params"]["textDocument"]["uri"], uri.as_str());
    assert_eq!(notification["params"]["textDocument"]["version"], 7);
    let change = &notification["params"]["contentChanges"][0];
    assert_eq!(change["range"]["start"]["line"], 0);
    assert_eq!(change["range"]["start"]["character"], 1);
    assert_eq!(change["range"]["end"]["line"], 0);
    assert_eq!(change["range"]["end"]["character"], 4);
    assert_eq!(change["text"], "x");
    let second_line = super::text_change_range(source, 4, 5);
    assert_eq!(second_line.start, Position::new(1, 0));
    assert_eq!(second_line.end, Position::new(1, 1));
}

#[test]
fn cancel_request_payload_is_framed_and_uses_json_rpc() {
    let notification = super::cancel_request_notification(42);
    assert_eq!(notification["jsonrpc"], "2.0");
    assert_eq!(notification["method"], "$/cancelRequest");
    assert_eq!(notification["params"]["id"], 42);
    let framed = super::encode_framed_message(&notification).expect("framed message");
    let header_end = framed
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("header terminator");
    let header = std::str::from_utf8(&framed[..header_end]).expect("header text");
    let payload = &framed[header_end + 4..];
    assert_eq!(header, format!("Content-Length: {}", payload.len()));
    let decoded: serde_json::Value = serde_json::from_slice(payload).expect("valid JSON body");
    assert_eq!(decoded, notification);
}

#[test]
fn workspace_edit_collects_changes_and_document_changes_per_file() {
    let first = Uri::from_str("file:///workspace/src/main.rs").expect("valid URI");
    let second = Uri::from_str("file:///workspace/src/lib.rs").expect("valid URI");
    let edit = lsp_types::WorkspaceEdit {
        changes: Some(std::collections::HashMap::from([(
            first.clone(),
            vec![TextEdit {
                range: Range::new(Position::new(0, 0), Position::new(0, 4)),
                new_text: "call".to_owned(),
            }],
        )])),
        document_changes: Some(lsp_types::DocumentChanges::Edits(vec![
            lsp_types::TextDocumentEdit {
                text_document: lsp_types::OptionalVersionedTextDocumentIdentifier {
                    uri: first.clone(),
                    version: None,
                },
                edits: vec![lsp_types::OneOf::Left(TextEdit {
                    range: Range::new(Position::new(1, 0), Position::new(1, 2)),
                    new_text: "ok".to_owned(),
                })],
            },
            lsp_types::TextDocumentEdit {
                text_document: lsp_types::OptionalVersionedTextDocumentIdentifier {
                    uri: second.clone(),
                    version: None,
                },
                edits: vec![lsp_types::OneOf::Right(lsp_types::AnnotatedTextEdit {
                    text_edit: TextEdit {
                        range: Range::new(Position::new(0, 0), Position::new(0, 1)),
                        new_text: "x".to_owned(),
                    },
                    annotation_id: "import".to_owned(),
                })],
            },
        ])),
        ..Default::default()
    };
    let collected = super::workspace_edit_text_edits(&edit);
    assert_eq!(collected.len(), 2);
    let main = collected
        .iter()
        .find(|(path, _)| path.ends_with("main.rs"))
        .expect("main edit");
    assert_eq!(main.1.len(), 2);
    assert_eq!(main.1[0].new_text, "call");
    assert_eq!(main.1[1].new_text, "ok");
    let lib = collected
        .iter()
        .find(|(path, _)| path.ends_with("lib.rs"))
        .expect("lib edit");
    assert_eq!(lib.1.len(), 1);
    assert_eq!(lib.1[0].new_text, "x");
}

#[test]
fn workspace_edit_text_edits_apply_in_reverse_utf16_order() {
    let source = "let x = 1;\nlet x = 2;\n";
    let edits = vec![
        TextEdit {
            range: Range::new(Position::new(0, 4), Position::new(0, 5)),
            new_text: "value".to_owned(),
        },
        TextEdit {
            range: Range::new(Position::new(1, 4), Position::new(1, 5)),
            new_text: "other".to_owned(),
        },
    ];
    assert_eq!(
        super::apply_lsp_text_edits(source, &edits),
        "let value = 1;\nlet other = 2;\n"
    );
}

#[test]
fn document_symbols_support_hierarchical_and_flat_responses() {
    let hierarchical = json!([{
        "name": "Data",
        "kind": 23,
        "range": {"start": {"line": 1, "character": 0}, "end": {"line": 5, "character": 1}},
        "selectionRange": {"start": {"line": 1, "character": 6}, "end": {"line": 1, "character": 10}},
        "children": [{
            "name": "method",
            "kind": 6,
            "range": {"start": {"line": 2, "character": 4}, "end": {"line": 4, "character": 5}},
            "selectionRange": {"start": {"line": 2, "character": 8}, "end": {"line": 2, "character": 14}}
        }]
    }]);
    let symbols = super::document_symbols_from_value(&hierarchical);
    assert_eq!(symbols.len(), 2);
    assert_eq!(symbols[0].name, "Data");
    assert_eq!(symbols[0].kind, "struct");
    assert_eq!(symbols[0].line, 1);
    assert_eq!(symbols[1].name, "method");
    assert_eq!(symbols[1].kind, "method");
    assert_eq!(symbols[1].line, 2);
    assert_eq!(symbols[1].character, 8);

    let flat = json!([{
        "name": "main",
        "kind": 12,
        "location": {
            "uri": "file:///workspace/src/main.rs",
            "range": {"start": {"line": 8, "character": 3}, "end": {"line": 8, "character": 7}}
        }
    }]);
    let symbols = super::document_symbols_from_value(&flat);
    assert_eq!(symbols.len(), 1);
    assert_eq!(symbols[0].name, "main");
    assert_eq!(symbols[0].kind, "fn");
    assert_eq!(symbols[0].line, 8);
    assert_eq!(symbols[0].character, 3);
    assert!(super::document_symbols_from_value(&json!(null)).is_empty());
}

#[test]
fn prepare_rename_placeholder_reads_optional_response() {
    assert_eq!(super::prepare_rename_placeholder(&json!(null)), None);
    assert_eq!(
        super::prepare_rename_placeholder(&json!({"placeholder": "valor"})),
        Some("valor".to_owned())
    );
    assert_eq!(
        super::prepare_rename_placeholder(&json!({})),
        Some(String::new())
    );
}

#[test]
fn hover_markdown_is_exposed_as_popup_text() {
    let hover = lsp_types::Hover {
        contents: lsp_types::HoverContents::Markup(lsp_types::MarkupContent {
            kind: lsp_types::MarkupKind::Markdown,
            value: "`fn main()`".to_owned(),
        }),
        range: None,
    };
    assert_eq!(
        super::hover_text(Some(hover)),
        Some("`fn main()`".to_owned())
    );
}

#[test]
fn apply_workspace_edit_applies_multiple_edits_to_closed_file() {
    let root = tempfile::tempdir().expect("workspace");
    let file = root.path().join("main.rs");
    std::fs::write(&file, "fn main() {\n}\n").expect("source file");
    let edit = WorkspaceEdit {
        change_annotations: None,
        changes: Some(std::collections::HashMap::from([(
            super::file_uri(&file).expect("file URI"),
            vec![
                TextEdit {
                    range: Range::new(Position::new(1, 0), Position::new(1, 0)),
                    new_text: "    let x = 1;\n".to_owned(),
                },
                TextEdit {
                    range: Range::new(Position::new(0, 3), Position::new(0, 7)),
                    new_text: "run".to_owned(),
                },
            ],
        )])),
        document_changes: None,
    };
    let outcome =
        super::apply_workspace_edit(root.path(), &edit, &std::collections::HashMap::new())
            .expect("workspace edit");
    assert!(outcome.open_updates.is_empty());
    assert_eq!(outcome.disk_updates, vec![file.clone()]);
    assert_eq!(
        std::fs::read_to_string(&file).expect("updated file"),
        "fn run() {\n    let x = 1;\n}\n"
    );
}

#[test]
fn apply_workspace_edit_updates_open_buffer_without_writing_disk() {
    let root = tempfile::tempdir().expect("workspace");
    let file = root.path().join("main.rs");
    std::fs::write(&file, "let x = 1;\n").expect("source file");
    let open_documents =
        std::collections::HashMap::from([(file.clone(), "let y = 2;\n".to_owned())]);
    let edit = WorkspaceEdit {
        change_annotations: None,
        changes: Some(std::collections::HashMap::from([(
            super::file_uri(&file).expect("file URI"),
            vec![TextEdit {
                range: Range::new(Position::new(0, 4), Position::new(0, 5)),
                new_text: "z".to_owned(),
            }],
        )])),
        document_changes: None,
    };
    let outcome =
        super::apply_workspace_edit(root.path(), &edit, &open_documents).expect("workspace edit");
    assert_eq!(
        outcome.open_updates,
        vec![(file.clone(), "let z = 2;\n".to_owned())]
    );
    assert!(outcome.disk_updates.is_empty());
    assert_eq!(
        std::fs::read_to_string(&file).expect("unchanged disk file"),
        "let x = 1;\n"
    );
}

#[test]
fn apply_workspace_edit_commits_create_rename_and_delete() {
    let root = tempfile::tempdir().expect("workspace");
    let source = root.path().join("old.rs");
    let removed = root.path().join("remove.rs");
    let created = root.path().join("new.rs");
    let renamed = root.path().join("renamed.rs");
    std::fs::write(&source, "fn old() {}\n").expect("source file");
    std::fs::write(&removed, "fn remove() {}\n").expect("remove file");
    let edit = WorkspaceEdit {
        change_annotations: None,
        changes: None,
        document_changes: Some(DocumentChanges::Operations(vec![
            lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Create(
                lsp_types::CreateFile {
                    uri: super::file_uri(&created).expect("create URI"),
                    options: None,
                    annotation_id: None,
                },
            )),
            lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Rename(
                lsp_types::RenameFile {
                    old_uri: super::file_uri(&source).expect("old URI"),
                    new_uri: super::file_uri(&renamed).expect("new URI"),
                    options: None,
                    annotation_id: None,
                },
            )),
            lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Delete(
                lsp_types::DeleteFile {
                    uri: super::file_uri(&removed).expect("delete URI"),
                    options: None,
                },
            )),
        ])),
    };
    let outcome =
        super::apply_workspace_edit(root.path(), &edit, &std::collections::HashMap::new())
            .expect("workspace edit");
    assert_eq!(outcome.resource_updates.len(), 3);
    assert!(created.is_file());
    assert!(!source.exists());
    assert_eq!(
        std::fs::read_to_string(&renamed).expect("renamed file"),
        "fn old() {}\n"
    );
    assert!(!removed.exists());
}

#[test]
fn apply_workspace_edit_rejects_paths_outside_workspace() {
    let root = tempfile::tempdir().expect("workspace");
    let outside = tempfile::tempdir().expect("outside");
    let outside_file = outside.path().join("secret.rs");
    std::fs::write(&outside_file, "fn secret() {}\n").expect("outside file");
    let edit = WorkspaceEdit {
        change_annotations: None,
        changes: Some(std::collections::HashMap::from([(
            super::file_uri(&outside_file).expect("outside URI"),
            vec![TextEdit {
                range: Range::new(Position::new(0, 0), Position::new(0, 2)),
                new_text: "//".to_owned(),
            }],
        )])),
        document_changes: None,
    };
    let result = super::apply_workspace_edit(root.path(), &edit, &std::collections::HashMap::new());
    assert!(result.is_err());
    assert_eq!(
        std::fs::read_to_string(&outside_file).expect("outside file unchanged"),
        "fn secret() {}\n"
    );
}

#[test]
fn apply_workspace_edit_rejects_conflicting_create_targets() {
    let root = tempfile::tempdir().expect("workspace");
    let existing = root.path().join("existing.rs");
    std::fs::write(&existing, "fn keep() {}\n").expect("existing file");
    let edit = WorkspaceEdit {
        change_annotations: None,
        changes: None,
        document_changes: Some(DocumentChanges::Operations(vec![
            lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Create(
                lsp_types::CreateFile {
                    uri: super::file_uri(&existing).expect("existing URI"),
                    options: None,
                    annotation_id: None,
                },
            )),
        ])),
    };
    let result = super::apply_workspace_edit(root.path(), &edit, &std::collections::HashMap::new());
    assert!(result.is_err());
    assert_eq!(
        std::fs::read_to_string(&existing).expect("existing file preserved"),
        "fn keep() {}\n"
    );
}

#[test]
fn apply_workspace_edit_rolls_back_on_mid_operation_failure() {
    let root = tempfile::tempdir().expect("workspace");
    let source = root.path().join("source.rs");
    std::fs::write(&source, "fn before() {}\n").expect("source file");
    let uri = super::file_uri(&source).expect("source URI");
    let edit = WorkspaceEdit {
        change_annotations: None,
        changes: Some(std::collections::HashMap::from([(
            uri.clone(),
            vec![TextEdit {
                range: Range::new(Position::new(0, 3), Position::new(0, 9)),
                new_text: "after".to_owned(),
            }],
        )])),
        document_changes: Some(DocumentChanges::Operations(vec![
            lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Delete(
                lsp_types::DeleteFile {
                    uri: uri.clone(),
                    options: None,
                },
            )),
            lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Delete(
                lsp_types::DeleteFile { uri, options: None },
            )),
        ])),
    };
    let result = super::apply_workspace_edit(root.path(), &edit, &std::collections::HashMap::new());
    assert!(result.is_err());
    assert_eq!(
        std::fs::read_to_string(&source).expect("restored source"),
        "fn before() {}\n"
    );
}

#[cfg(unix)]
#[test]
fn apply_workspace_edit_rejects_symlink_escape_paths() {
    let root = tempfile::tempdir().expect("workspace");
    let outside = tempfile::tempdir().expect("outside");
    let outside_file = outside.path().join("secret.rs");
    std::fs::write(&outside_file, "fn secret() {}\n").expect("outside file");
    let link = root.path().join("escape");
    std::os::unix::fs::symlink(outside.path(), &link).expect("symlink outside dir");
    let target = link.join("secret.rs");
    let uri = super::file_uri(&target).expect("target URI");
    let edit = WorkspaceEdit {
        change_annotations: None,
        changes: Some(std::collections::HashMap::from([(
            uri,
            vec![TextEdit {
                range: Range::new(Position::new(0, 0), Position::new(0, 2)),
                new_text: "//".to_owned(),
            }],
        )])),
        document_changes: None,
    };
    let result = super::apply_workspace_edit(root.path(), &edit, &std::collections::HashMap::new());
    assert!(result.is_err());
    assert_eq!(
        std::fs::read_to_string(&outside_file).expect("outside file unchanged"),
        "fn secret() {}\n"
    );
    // Renaming through the symlink must also be rejected.
    let create = link.join("created.rs");
    let edit = WorkspaceEdit {
        change_annotations: None,
        changes: None,
        document_changes: Some(DocumentChanges::Operations(vec![
            lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Create(
                lsp_types::CreateFile {
                    uri: super::file_uri(&create).expect("create URI"),
                    options: None,
                    annotation_id: None,
                },
            )),
        ])),
    };
    assert!(
        super::apply_workspace_edit(root.path(), &edit, &std::collections::HashMap::new()).is_err()
    );
    assert!(!outside.path().join("created.rs").exists());
}

#[test]
fn apply_workspace_edit_applies_ordered_create_edit_and_chained_renames() {
    let root = tempfile::tempdir().expect("workspace");
    let created = root.path().join("created.rs");
    let first = root.path().join("first.rs");
    let second = root.path().join("second.rs");
    let created_uri = super::file_uri(&created).expect("create URI");
    let first_uri = super::file_uri(&first).expect("first URI");
    let second_uri = super::file_uri(&second).expect("second URI");
    let insert = |uri: &Uri, text: &str| {
        lsp_types::DocumentChangeOperation::Edit(lsp_types::TextDocumentEdit {
            text_document: lsp_types::OptionalVersionedTextDocumentIdentifier {
                uri: uri.clone(),
                version: None,
            },
            edits: vec![OneOf::Left(TextEdit {
                range: Range::new(Position::new(0, 0), Position::new(0, 0)),
                new_text: text.to_owned(),
            })],
        })
    };
    let edit = WorkspaceEdit {
        change_annotations: None,
        changes: None,
        document_changes: Some(DocumentChanges::Operations(vec![
            lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Create(
                lsp_types::CreateFile {
                    uri: created_uri.clone(),
                    options: None,
                    annotation_id: None,
                },
            )),
            insert(&created_uri, "fn created() {}\n"),
            lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Rename(
                lsp_types::RenameFile {
                    old_uri: created_uri.clone(),
                    new_uri: first_uri.clone(),
                    options: None,
                    annotation_id: None,
                },
            )),
            insert(&first_uri, "// first\n"),
            lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Rename(
                lsp_types::RenameFile {
                    old_uri: first_uri,
                    new_uri: second_uri,
                    options: None,
                    annotation_id: None,
                },
            )),
        ])),
    };
    let outcome =
        super::apply_workspace_edit(root.path(), &edit, &std::collections::HashMap::new())
            .expect("ordered workspace edit");
    assert!(!created.exists());
    assert!(!first.exists());
    assert_eq!(
        std::fs::read_to_string(&second).expect("final file"),
        "// first\nfn created() {}\n"
    );
    assert_eq!(outcome.resource_updates.len(), 3);
    assert_eq!(outcome.disk_updates, vec![second]);
}

#[test]
fn apply_workspace_edit_renames_open_buffer_and_applies_following_edit() {
    let root = tempfile::tempdir().expect("workspace");
    let old = root.path().join("old.rs");
    let new = root.path().join("new.rs");
    std::fs::write(&old, "fn old_name() {}\n").expect("source file");
    let old_uri = super::file_uri(&old).expect("old URI");
    let new_uri = super::file_uri(&new).expect("new URI");
    let open_documents =
        std::collections::HashMap::from([(old.clone(), "fn old_name() {}\n".to_owned())]);
    let edit = WorkspaceEdit {
        change_annotations: None,
        changes: None,
        document_changes: Some(DocumentChanges::Operations(vec![
            lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Rename(
                lsp_types::RenameFile {
                    old_uri: old_uri.clone(),
                    new_uri: new_uri.clone(),
                    options: None,
                    annotation_id: None,
                },
            )),
            lsp_types::DocumentChangeOperation::Edit(lsp_types::TextDocumentEdit {
                text_document: lsp_types::OptionalVersionedTextDocumentIdentifier {
                    uri: new_uri.clone(),
                    version: None,
                },
                edits: vec![OneOf::Left(TextEdit {
                    range: Range::new(Position::new(0, 3), Position::new(0, 11)),
                    new_text: "new_name".to_owned(),
                })],
            }),
        ])),
    };
    let outcome = super::apply_workspace_edit(root.path(), &edit, &open_documents)
        .expect("rename and edit open buffer");
    assert_eq!(
        outcome.open_updates,
        vec![(new.clone(), "fn new_name() {}\n".to_owned())]
    );
    assert!(outcome.disk_updates.is_empty());
    assert!(!old.exists());
    assert_eq!(
        std::fs::read_to_string(&new).expect("renamed file keeps disk contents"),
        "fn old_name() {}\n"
    );
    assert_eq!(
        outcome.resource_updates,
        vec![super::WorkspaceResourceUpdate::Renamed { old_uri, new_uri }]
    );
}

#[test]
fn apply_workspace_edit_rolls_back_ordered_sequence_on_failure() {
    let root = tempfile::tempdir().expect("workspace");
    let created = root.path().join("created.rs");
    let created_uri = super::file_uri(&created).expect("create URI");
    let missing_uri = super::file_uri(&root.path().join("missing.rs")).expect("missing URI");
    let edit = WorkspaceEdit {
        change_annotations: None,
        changes: None,
        document_changes: Some(DocumentChanges::Operations(vec![
            lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Create(
                lsp_types::CreateFile {
                    uri: created_uri.clone(),
                    options: None,
                    annotation_id: None,
                },
            )),
            lsp_types::DocumentChangeOperation::Edit(lsp_types::TextDocumentEdit {
                text_document: lsp_types::OptionalVersionedTextDocumentIdentifier {
                    uri: created_uri,
                    version: None,
                },
                edits: vec![OneOf::Left(TextEdit {
                    range: Range::new(Position::new(0, 0), Position::new(0, 0)),
                    new_text: "fn rolled_back() {}\n".to_owned(),
                })],
            }),
            lsp_types::DocumentChangeOperation::Op(lsp_types::ResourceOp::Delete(
                lsp_types::DeleteFile {
                    uri: missing_uri,
                    options: None,
                },
            )),
        ])),
    };
    let result = super::apply_workspace_edit(root.path(), &edit, &std::collections::HashMap::new());
    assert!(result.is_err());
    assert!(!created.exists());
}

#[test]
fn apply_lsp_text_edits_preserves_order_for_insertions_at_same_position() {
    let source = "fn main() {}\n";
    let edits = vec![
        TextEdit {
            range: Range::new(Position::new(0, 0), Position::new(0, 0)),
            new_text: "// one\n".to_owned(),
        },
        TextEdit {
            range: Range::new(Position::new(0, 0), Position::new(0, 0)),
            new_text: "// two\n".to_owned(),
        },
    ];
    assert_eq!(
        super::apply_lsp_text_edits(source, &edits),
        "// one\n// two\nfn main() {}\n"
    );
}

#[test]
fn type_definition_and_implementation_parse_scalar_array_and_links() {
    let scalar = json!({
        "uri": "file:///tmp/lib.rs",
        "range": {"start": {"line": 4, "character": 2}, "end": {"line": 4, "character": 8}}
    });
    assert_eq!(
        super::navigation_targets_from_value(&scalar),
        vec![super::NavigationTarget {
            path: std::path::PathBuf::from("/tmp/lib.rs"),
            line: 5,
            character: 2
        }]
    );
    let link = json!({
        "targetUri": "file:///tmp/other.rs",
        "targetRange": {"start": {"line": 0, "character": 0}, "end": {"line": 3, "character": 1}},
        "targetSelectionRange": {"start": {"line": 1, "character": 7}, "end": {"line": 1, "character": 9}}
    });
    let array = json!([scalar, link]);
    let targets = super::navigation_targets_from_value(&array);
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[1].path, std::path::PathBuf::from("/tmp/other.rs"));
    assert_eq!(targets[1].line, 2);
    assert_eq!(targets[1].character, 7);
    assert!(super::navigation_targets_from_value(&json!(null)).is_empty());
    assert!(super::navigation_targets_from_value(&json!([])).is_empty());
}

#[test]
fn workspace_symbols_parse_flat_and_location_shapes() {
    let response = json!([
        {
            "name": "HashMap",
            "kind": 23,
            "containerName": "std::collections",
            "location": {
                "uri": "file:///workspace/src/main.rs",
                "range": {"start": {"line": 9, "character": 3}, "end": {"line": 9, "character": 10}}
            }
        },
        {
            "name": "run",
            "kind": 12,
            "location": {
                "uri": "file:///workspace/src/lib.rs",
                "range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 6}}
            }
        }
    ]);
    let symbols = super::workspace_symbols_from_value(&response);
    assert_eq!(symbols.len(), 2);
    assert_eq!(symbols[0].name, "HashMap");
    assert_eq!(symbols[0].kind, "struct");
    assert_eq!(symbols[0].container, "std::collections");
    assert_eq!(
        symbols[0].path,
        std::path::PathBuf::from("/workspace/src/main.rs")
    );
    assert_eq!(symbols[0].line, 10);
    assert_eq!(symbols[1].name, "run");
    assert_eq!(symbols[1].kind, "fn");
    assert!(super::workspace_symbols_from_value(&json!(null)).is_empty());
}

#[test]
fn call_hierarchy_parses_prepare_incoming_and_outgoing_responses() {
    let item = json!({
        "name": "helper",
        "kind": 12,
        "detail": "fn helper()",
        "uri": "file:///workspace/src/lib.rs",
        "range": {"start": {"line": 4, "character": 0}, "end": {"line": 6, "character": 1}},
        "selectionRange": {"start": {"line": 4, "character": 3}, "end": {"line": 4, "character": 9}},
        "data": {"id": 7}
    });
    let prepared = super::call_hierarchy_symbols_from_value(&json!([item]));
    assert_eq!(prepared.len(), 1);
    assert_eq!(prepared[0].name, "helper");
    assert_eq!(prepared[0].kind, "fn");
    assert_eq!(prepared[0].detail, "fn helper()");
    assert_eq!(prepared[0].line, 5);
    assert_eq!(prepared[0].character, 3);
    assert_eq!(prepared[0].item["data"]["id"], 7);

    let caller = json!({
        "name": "main",
        "kind": 12,
        "uri": "file:///workspace/src/main.rs",
        "selectionRange": {"start": {"line": 1, "character": 3}, "end": {"line": 1, "character": 7}}
    });
    let incoming = json!([{
        "from": caller,
        "fromRanges": [
            {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 10}},
            {"start": {"line": 3, "character": 4}, "end": {"line": 3, "character": 10}}
        ]
    }]);
    let calls = super::call_hierarchy_calls_from_value(&incoming);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].symbol.name, "main");
    assert_eq!(calls[0].symbol.line, 2);
    assert_eq!(calls[0].call_lines, vec![3, 4]);
    assert!(super::call_hierarchy_calls_from_value(&json!(null)).is_empty());
}

#[test]
fn macro_expansion_requires_name_and_non_empty_expansion() {
    let value = json!({"name": "vec!", "expansion": "alloc::vec::from_elem(1, 2, 3)"});
    let expansion = super::macro_expansion_from_value(&value).expect("expansion");
    assert_eq!(expansion.name, "vec!");
    assert_eq!(expansion.expansion, "alloc::vec::from_elem(1, 2, 3)");
    assert!(super::macro_expansion_from_value(&json!({"name": "x", "expansion": ""})).is_none());
    assert!(super::macro_expansion_from_value(&json!(null)).is_none());
}

#[test]
fn semantic_token_legend_and_relative_data_decode_with_modifiers() {
    let initialize = json!({
        "capabilities": {
            "semanticTokensProvider": {
                "legend": {
                    "tokenTypes": ["variable", "function", "struct", "macro"],
                    "tokenModifiers": ["declaration", "async", "unsafe", "public"]
                },
                "full": true
            },
            "callHierarchyProvider": true,
            "workspaceSymbolProvider": {},
            "typeDefinitionProvider": true,
            "implementationProvider": {"workDoneProgress": false}
        }
    });
    let capabilities = super::server_capabilities_from_initialize(&initialize);
    assert!(capabilities.supports_call_hierarchy);
    assert!(capabilities.supports_workspace_symbols);
    assert!(capabilities.supports_type_definition);
    assert!(capabilities.supports_implementation);
    let legend = capabilities.semantic_tokens_legend.expect("legend");
    assert_eq!(legend.token_types[1], "function");
    let data = [
        1, 4, 5, 0, 0, // line 1, start 4, variable
        0, 8, 4, 1, 0b0110, // same line, start 12, function async+unsafe
        2, 0, 6, 2, 0, // line 3, start 0, struct
        0, 10, 3, 3, 0b1000, // line 3, start 10, macro public
    ];
    let tokens = super::decode_semantic_tokens(&data, &legend);
    assert_eq!(tokens.len(), 4);
    assert_eq!(
        (tokens[0].line, tokens[0].start, tokens[0].length),
        (1, 4, 5)
    );
    assert_eq!(tokens[0].token_type, "variable");
    assert_eq!(tokens[1].token_type, "function");
    assert_eq!(tokens[1].modifiers, vec!["async", "unsafe"]);
    assert_eq!((tokens[2].line, tokens[2].start), (3, 0));
    assert_eq!(tokens[3].modifiers, vec!["public"]);
    // Unknown token types and malformed trailing data are ignored.
    let tokens = super::decode_semantic_tokens(&[0, 0, 1, 99, 0, 0, 0], &legend);
    assert!(tokens.is_empty());
}

#[test]
fn completion_entries_keep_additional_text_edits_for_auto_import() {
    let import = TextEdit {
        range: Range::new(Position::new(0, 0), Position::new(0, 0)),
        new_text: "use std::collections::HashMap;\n\n".to_owned(),
    };
    let response = lsp_types::CompletionResponse::Array(vec![lsp_types::CompletionItem {
        label: "HashMap".to_owned(),
        text_edit: Some(lsp_types::CompletionTextEdit::Edit(TextEdit {
            range: Range::new(Position::new(2, 15), Position::new(2, 22)),
            new_text: "HashMap".to_owned(),
        })),
        additional_text_edits: Some(vec![import.clone()]),
        ..Default::default()
    }]);
    let entry = super::completion_entries(Some(response))
        .pop()
        .expect("entry");
    assert_eq!(entry.insert_text, "HashMap");
    assert_eq!(entry.additional_text_edits, vec![import.clone()]);
    let edit_range = entry.edit_range.expect("text edit range");
    assert_eq!(
        edit_range,
        Range::new(Position::new(2, 15), Position::new(2, 22))
    );

    let uri = Uri::from_str("file:///workspace/src/main.rs").expect("uri");
    let insertion = TextEdit {
        range: edit_range,
        new_text: "HashMap".to_owned(),
    };
    let workspace_edit = super::completion_workspace_edit(&uri, &entry, insertion.clone());
    let edits = &workspace_edit.changes.as_ref().expect("changes")[&uri];
    assert_eq!(edits.len(), 2);
    assert_eq!(edits[0], import);

    let source = "fn main() {\n    let values = HashMap::<String, i32>::new();\n}\n";
    let insertion = TextEdit {
        range: Range::new(Position::new(1, 17), Position::new(1, 24)),
        new_text: "HashMap".to_owned(),
    };
    let (updated, start) = super::apply_completion_edits(source, &insertion, &entry);
    assert_eq!(
        updated,
        "use std::collections::HashMap;\n\nfn main() {\n    let values = HashMap::<String, i32>::new();\n}\n"
    );
    // The import line shifts the insertion start by 32 characters.
    assert_eq!(start, 32 + "fn main() {\n    let values = ".chars().count());
}

#[test]
fn completion_entries_apply_insert_replace_snippets_and_tabstops() {
    let response = lsp_types::CompletionResponse::List(lsp_types::CompletionList {
        is_incomplete: false,
        items: vec![lsp_types::CompletionItem {
            label: "function".to_owned(),
            text_edit: Some(lsp_types::CompletionTextEdit::InsertAndReplace(
                lsp_types::InsertReplaceEdit {
                    new_text: "fn ${1:name}() { $0 }".to_owned(),
                    insert: Range::new(Position::new(0, 0), Position::new(0, 3)),
                    replace: Range::new(Position::new(0, 0), Position::new(0, 6)),
                },
            )),
            insert_text_format: Some(lsp_types::InsertTextFormat::SNIPPET),
            ..Default::default()
        }],
    });
    let entry = super::completion_entries(Some(response))
        .pop()
        .expect("entry");
    assert_eq!(entry.insert_text, "fn name() {  }");
    assert_eq!(entry.tabstops, [3..7, 12..12]);
    assert_eq!(
        entry.edit_range,
        Some(Range::new(Position::new(0, 0), Position::new(0, 6)))
    );
}

#[test]
fn utf16_position_to_char_handles_astral_characters() {
    assert_eq!(
        super::utf16_position_to_char("a🦀b\nxyz", Position::new(0, 3)),
        2
    );
    assert_eq!(
        super::utf16_position_to_char("a🦀b\nxyz", Position::new(1, 2)),
        6
    );
}

#[test]
fn destructive_workspace_edits_require_a_trusted_workspace() {
    use lsp_types::{DocumentChangeOperation, DocumentChanges, ResourceOp};

    let uri = "file:///tmp/workspace/src/main.rs"
        .parse::<Uri>()
        .expect("file URI");
    let text_only = WorkspaceEdit {
        changes: Some(std::collections::HashMap::from([(
            uri.clone(),
            vec![TextEdit::new(
                Range::new(Position::new(0, 0), Position::new(0, 1)),
                "x".to_owned(),
            )],
        )])),
        document_changes: None,
        change_annotations: None,
    };
    assert!(super::workspace_edit_trust_requirement(&text_only).is_none());
    super::ensure_edit_allowed(false, &text_only).expect("plain text edits never need trust");

    let delete = WorkspaceEdit {
        changes: None,
        document_changes: Some(DocumentChanges::Operations(vec![
            DocumentChangeOperation::Op(ResourceOp::Delete(lsp_types::DeleteFile {
                uri: uri.clone(),
                options: None,
            })),
        ])),
        change_annotations: None,
    };
    let summary = super::workspace_edit_trust_requirement(&delete).expect("delete needs trust");
    assert!(summary.contains("delete"), "{summary}");
    let error = super::ensure_edit_allowed(false, &delete)
        .expect_err("untrusted workspaces must block resource operations");
    assert!(error.to_string().contains("not trusted"), "{error}");
    super::ensure_edit_allowed(true, &delete).expect("trusted workspaces allow the edit");

    let rename = WorkspaceEdit {
        changes: None,
        document_changes: Some(DocumentChanges::Operations(vec![
            DocumentChangeOperation::Op(ResourceOp::Rename(lsp_types::RenameFile {
                old_uri: uri.clone(),
                new_uri: "file:///tmp/workspace/src/lib.rs"
                    .parse::<Uri>()
                    .expect("file URI"),
                options: None,
                annotation_id: None,
            })),
        ])),
        change_annotations: None,
    };
    assert!(
        super::workspace_edit_trust_requirement(&rename)
            .expect("rename needs trust")
            .contains("rename")
    );
}
