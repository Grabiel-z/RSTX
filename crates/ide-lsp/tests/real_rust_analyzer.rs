use std::{path::PathBuf, time::Duration};

use ide_lsp::{LspClient, Position, file_uri};

fn rust_analyzer() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("RUST_ANALYZER_PATH") {
        return Some(path.into());
    }
    let path = std::env::var_os("PATH")?;
    let mut candidates = std::env::split_paths(&path)
        .map(|directory| directory.join("rust-analyzer"))
        .filter(|path| path.is_file());
    candidates.find(|path| {
        std::process::Command::new(path)
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

#[tokio::test]
async fn real_rust_analyzer_completes_in_a_temporary_project() {
    let Some(server) = rust_analyzer() else {
        eprintln!(
            "skipping real rust-analyzer check: set RUST_ANALYZER_PATH or install rust-analyzer in PATH"
        );
        return;
    };
    let project = tempfile::tempdir().expect("temporary project");
    let project = project.path();
    std::fs::create_dir_all(project.join("src")).expect("project source directory");
    std::fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = 'rstx-real-lsp-check'\nversion = '0.1.0'\nedition = '2021'\n",
    )
    .expect("manifest");
    let path = project.join("src/main.rs");
    let source = "fn main() { let value = String::new(); value. }\n";
    std::fs::write(&path, source).expect("document");
    let uri = file_uri(&path).expect("real file path should form an LSP file URI");
    let mut client = LspClient::spawn(&server, project)
        .await
        .expect("rust-analyzer should initialize against the temporary project");
    client
        .did_open(&uri, "rust", 1, source)
        .await
        .expect("didOpen should succeed");
    let updated_source = format!("{source}// typed change\n");
    client
        .did_change(&uri, 2, &updated_source)
        .await
        .expect("didChange version 2 should succeed");
    let completion_offset =
        source.find("value.").expect("completion target exists") + "value.".len();
    let position = Position::new(0, source[..completion_offset].encode_utf16().count() as u32);
    let has_string_method = |items: &[ide_lsp::CompletionEntry]| {
        items
            .iter()
            .any(|item| item.label.contains("len") || item.label.contains("to_string"))
    };
    let mut items = Vec::new();
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        items = client
            .completion(&uri, position)
            .await
            .expect("completion request should succeed")
            .map(|response| ide_lsp::completion_entries(Some(response)))
            .unwrap_or_default();
        if has_string_method(&items) {
            break;
        }
    }
    assert!(
        has_string_method(&items),
        "expected String methods; got {:?}",
        items.iter().map(|item| &item.label).collect::<Vec<_>>()
    );
    let string_offset = source.find("String").expect("String symbol exists") + 1;
    let hover = client
        .hover(
            &uri,
            Position::new(0, source[..string_offset].encode_utf16().count() as u32),
        )
        .await
        .expect("hover request should succeed");
    assert!(
        ide_lsp::hover_text(hover).is_some(),
        "rust-analyzer should return hover content for String"
    );
    client
        .restart(&server, project)
        .await
        .expect("rust-analyzer should restart cleanly");
    client
        .did_open(&uri, "rust", 1, source)
        .await
        .expect("document should reopen after restart");
    let completion_offset =
        source.find("value.").expect("completion target exists") + "value.".len();
    let position = Position::new(0, source[..completion_offset].encode_utf16().count() as u32);
    let mut restarted_items = Vec::new();
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        restarted_items = client
            .completion(&uri, position)
            .await
            .expect("completion should work after restart")
            .map(|response| ide_lsp::completion_entries(Some(response)))
            .unwrap_or_default();
        if has_string_method(&restarted_items) {
            break;
        }
    }
    assert!(
        has_string_method(&restarted_items),
        "completion should recover after restart; got {:?}",
        restarted_items
            .iter()
            .map(|item| &item.label)
            .collect::<Vec<_>>()
    );
    client
        .shutdown()
        .await
        .expect("rust-analyzer should shut down cleanly");
}

#[tokio::test]
async fn stdio_client_initializes_opens_documents_and_shuts_down() {
    use std::process::Stdio;
    let temp = tempfile::tempdir().expect("temporary project");
    std::fs::write(
        temp.path().join("Cargo.toml"),
        "[package]\nname='fake-lsp-project'\nversion='0.1.0'\n",
    )
    .expect("manifest");
    let document = temp.path().join("src.rs");
    std::fs::write(&document, "fn main() {}\n").expect("document");
    let disk_document = temp.path().join("disk.rs");
    std::fs::write(&disk_document, "fn disk() {}\n").expect("closed document");
    let removed_document = temp.path().join("removed.rs");
    std::fs::write(&removed_document, "fn removed() {}\n").expect("deleted document");
    let uri = file_uri(&document).expect("file URI");
    let disk_uri = file_uri(&disk_document).expect("closed document URI");
    let create_uri = file_uri(&temp.path().join("created.rs")).expect("create URI");
    let renamed_uri = file_uri(&temp.path().join("renamed.rs")).expect("rename URI");
    let removed_uri = file_uri(&removed_document).expect("delete URI");
    let log = temp.path().join("protocol.log");
    let python = std::process::Command::new("python3")
        .arg("--version")
        .output();
    if python.is_err() {
        eprintln!("skipping fake stdio server test: python3 is unavailable");
        return;
    }
    let script = r#"import json, os, sys
log = os.environ["RUSTLANGIDE_FAKE_LSP_LOG"]
uri = os.environ["RUSTLANGIDE_FAKE_LSP_URI"]
disk_uri = os.environ["RUSTLANGIDE_FAKE_LSP_DISK_URI"]
create_uri = os.environ["RUSTLANGIDE_FAKE_LSP_CREATE_URI"]
renamed_uri = os.environ["RUSTLANGIDE_FAKE_LSP_RENAMED_URI"]
removed_uri = os.environ["RUSTLANGIDE_FAKE_LSP_REMOVED_URI"]
def read_message():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit(0)
        if line in (b"\r\n", b"\n"):
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":", 1)[1].strip())
    return json.loads(sys.stdin.buffer.read(length))
while True:
    request = read_message()
    method = request.get("method", "")
    with open(log, "a", encoding="utf-8") as stream:
        stream.write(method + "\n")
    if "id" in request:
        if method == "textDocument/completion":
            apply_edit = {"jsonrpc":"2.0", "id":99, "method":"workspace/applyEdit", "params":{"edit":{"documentChanges":[{"textDocument":{"uri":uri,"version":2},"edits":[{"range":{"start":{"line":0,"character":16},"end":{"line":0,"character":23}},"newText":"updated"}]},{"textDocument":{"uri":disk_uri,"version":None},"edits":[{"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":7}},"newText":"work"}]},{"kind":"create","uri":create_uri},{"kind":"rename","oldUri":disk_uri,"newUri":renamed_uri},{"kind":"delete","uri":removed_uri}]}}}
            payload = json.dumps(apply_edit).encode()
            sys.stdout.buffer.write(f"Content-Length: {len(payload)}\r\n\r\n".encode() + payload)
            sys.stdout.buffer.flush()
            response = read_message()
            with open(log, "a", encoding="utf-8") as stream:
                stream.write("workspace/applyEdit=" + str(response.get("result", {}).get("applied")) + "\n")
        result = {"capabilities": {"completionProvider": {}}} if method == "initialize" else None
        body = json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}).encode()
        sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
        sys.stdout.buffer.flush()
    if method == "exit":
        sys.exit(0)
"#;
    let mut command = tokio::process::Command::new("python3");
    command
        .arg("-u")
        .arg("-c")
        .arg(script)
        .env("RUSTLANGIDE_FAKE_LSP_LOG", &log)
        .env("RUSTLANGIDE_FAKE_LSP_URI", uri.as_str())
        .env("RUSTLANGIDE_FAKE_LSP_DISK_URI", disk_uri.as_str())
        .env("RUSTLANGIDE_FAKE_LSP_CREATE_URI", create_uri.as_str())
        .env("RUSTLANGIDE_FAKE_LSP_RENAMED_URI", renamed_uri.as_str())
        .env("RUSTLANGIDE_FAKE_LSP_REMOVED_URI", removed_uri.as_str())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut client = LspClient::spawn_command(command, temp.path())
        .await
        .expect("fake server should initialize");
    client
        .did_open(&uri, "rust", 1, "fn main() {}\n")
        .await
        .expect("didOpen");
    client
        .did_change(&uri, 2, "fn main() { let changed = true; }\n")
        .await
        .expect("didChange version 2");
    assert!(
        client
            .completion(&uri, Position::new(0, 30))
            .await
            .expect("completion request")
            .is_none()
    );
    let updates = client.take_workspace_updates();
    assert_eq!(
        updates,
        vec![(
            uri.clone(),
            "fn main() { let updated = true; }\n".to_owned()
        )]
    );
    assert!(!disk_document.exists());
    assert_eq!(
        std::fs::read_to_string(temp.path().join("renamed.rs"))
            .expect("renamed file includes text edit"),
        "fn work() {}\n"
    );
    assert!(temp.path().join("created.rs").is_file());
    assert!(!removed_document.exists());
    assert_eq!(
        client.take_workspace_resource_updates(),
        vec![
            ide_lsp::WorkspaceResourceUpdate::Created(create_uri),
            ide_lsp::WorkspaceResourceUpdate::Renamed {
                old_uri: disk_uri,
                new_uri: renamed_uri
            },
            ide_lsp::WorkspaceResourceUpdate::Deleted(removed_uri),
        ]
    );
    client.shutdown().await.expect("shutdown");
    let methods = std::fs::read_to_string(log).expect("protocol log");
    let methods = methods.lines().collect::<Vec<_>>();
    assert_eq!(
        methods,
        [
            "initialize",
            "initialized",
            "textDocument/didOpen",
            "textDocument/didChange",
            "textDocument/completion",
            "workspace/applyEdit=True",
            "shutdown",
            "exit"
        ]
    );
}

#[tokio::test]
async fn stdio_client_reports_an_unexpected_server_exit() {
    use std::process::Stdio;
    let temp = tempfile::tempdir().expect("temporary project");
    std::fs::write(
        temp.path().join("Cargo.toml"),
        "[package]\nname='crashing-lsp-project'\nversion='0.1.0'\n",
    )
    .expect("manifest");
    let document = temp.path().join("src.rs");
    std::fs::write(&document, "fn main() {}\n").expect("document");
    let python = std::process::Command::new("python3")
        .arg("--version")
        .output();
    if python.is_err() {
        eprintln!("skipping fake crash test: python3 is unavailable");
        return;
    }
    let script = r#"import json, sys
def read_message():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit(0)
        if line in (b"\r\n", b"\n"):
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":", 1)[1].strip())
    return json.loads(sys.stdin.buffer.read(length))
while True:
    request = read_message()
    method = request.get("method", "")
    if method == "textDocument/completion":
        sys.exit(0)
    if "id" in request:
        result = {"capabilities": {}} if method == "initialize" else None
        payload = json.dumps({"jsonrpc":"2.0", "id":request["id"], "result":result}).encode()
        sys.stdout.buffer.write(f"Content-Length: {len(payload)}\r\n\r\n".encode() + payload)
        sys.stdout.buffer.flush()
"#;
    let mut command = tokio::process::Command::new("python3");
    command
        .arg("-u")
        .arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut client = LspClient::spawn_command(command, temp.path())
        .await
        .expect("fake server should initialize");
    let uri = file_uri(&document).expect("file URI");
    client
        .did_open(&uri, "rust", 1, "fn main() {}\n")
        .await
        .expect("didOpen");
    let result = client.completion(&uri, Position::new(0, 0)).await;
    assert!(
        result.is_err(),
        "server exit should surface as an LSP error"
    );
}
