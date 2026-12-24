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
async fn oversized_message_length_is_rejected_without_allocating() {
    use std::process::Stdio;
    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipping oversized message test: python3 is unavailable");
        return;
    }
    let temp = tempfile::tempdir().expect("temporary project");
    let script = r#"import sys, time
length = None
while True:
    line = sys.stdin.buffer.readline()
    if not line:
        sys.exit(0)
    if line in (b"\r\n", b"\n"):
        break
    if line.lower().startswith(b"content-length:"):
        length = int(line.split(b":", 1)[1].strip())
sys.stdin.buffer.read(length)
sys.stdout.buffer.write(b"Content-Length: 1000000000000\r\n\r\n")
sys.stdout.buffer.flush()
time.sleep(60)
"#;
    let mut command = tokio::process::Command::new("python3");
    command
        .arg("-u")
        .arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let error = match LspClient::spawn_command(command, temp.path()).await {
        Ok(_) => panic!("an oversized message must be rejected"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("exceeds"), "{error}");
}

#[tokio::test]
async fn oversized_header_is_rejected_without_buffering_it_all() {
    use std::process::Stdio;
    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipping oversized header test: python3 is unavailable");
        return;
    }
    let temp = tempfile::tempdir().expect("temporary project");
    let script = r#"import sys, time
length = None
while True:
    line = sys.stdin.buffer.readline()
    if not line:
        sys.exit(0)
    if line in (b"\r\n", b"\n"):
        break
    if line.lower().startswith(b"content-length:"):
        length = int(line.split(b":", 1)[1].strip())
sys.stdin.buffer.read(length)
sys.stdout.buffer.write(b"X-Pad: " + b"a" * 20000)
sys.stdout.buffer.flush()
time.sleep(60)
"#;
    let mut command = tokio::process::Command::new("python3");
    command
        .arg("-u")
        .arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let error = match LspClient::spawn_command(command, temp.path()).await {
        Ok(_) => panic!("an oversized header must be rejected"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("header exceeded"), "{error}");
}

#[tokio::test]
async fn request_timeout_unblocks_a_hung_server() {
    use std::process::Stdio;
    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipping hung server test: python3 is unavailable");
        return;
    }
    let temp = tempfile::tempdir().expect("temporary project");
    let script = r#"import json, sys, time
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
    if "id" in request:
        if method == "initialize":
            body = json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": {"capabilities": {}}}).encode()
            sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
            sys.stdout.buffer.flush()
        else:
            time.sleep(60)
    if method == "exit":
        sys.exit(0)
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
        .expect("initialize is answered");
    client.set_request_timeout(Duration::from_millis(300));
    let uri = file_uri(&temp.path().join("src.rs")).expect("file URI");
    let started = std::time::Instant::now();
    let error = client
        .hover(&uri, Position::new(0, 0))
        .await
        .expect_err("a hung request must time out");
    assert!(error.to_string().contains("timed out"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5));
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

fn position_of(source: &str, needle: &str, occurrence: usize) -> Position {
    let mut from = 0;
    let mut index = 0;
    loop {
        let found = source[from..]
            .find(needle)
            .unwrap_or_else(|| panic!("missing `{needle}` occurrence {occurrence}"));
        let offset = from + found;
        if index == occurrence {
            let before = &source[..offset];
            let line = before.matches('\n').count() as u32;
            let line_start = before.rfind('\n').map_or(0, |position| position + 1);
            let character = source[line_start..offset].encode_utf16().count() as u32;
            return Position::new(line, character);
        }
        index += 1;
        from = offset + needle.len();
    }
}

#[tokio::test]
async fn real_rust_analyzer_rust_intelligence_features() {
    let Some(server) = rust_analyzer() else {
        eprintln!(
            "skipping real rust-analyzer intelligence check: set RUST_ANALYZER_PATH or install rust-analyzer in PATH"
        );
        return;
    };
    let project = tempfile::tempdir().expect("temporary project");
    let project_path = project.path();
    std::fs::create_dir_all(project_path.join("src")).expect("project source directory");
    std::fs::write(
        project_path.join("Cargo.toml"),
        "[package]\nname = 'rstx-intel-check'\nversion = '0.1.0'\nedition = '2021'\n",
    )
    .expect("manifest");
    let shapes_source = r#"pub trait Shape {
    fn area(&self) -> f64;
}

#[derive(Debug, Clone)]
pub struct Circle {
    pub radius: f64,
}

pub struct Square {
    pub side: f64,
}

impl Shape for Circle {
    fn area(&self) -> f64 {
        3.14 * self.radius * self.radius
    }
}

impl Shape for Square {
    fn area(&self) -> f64 {
        self.side * self.side
    }
}
"#;
    let util_source = r#"#[macro_export]
macro_rules! twice {
    ($value:expr) => {
        $value * 2
    };
}

/// Utility function with documentation.
pub fn utility() -> i32 {
    42
}

pub fn use_twice() -> i32 {
    crate::twice!(21)
}
"#;
    let main_source = r#"mod shapes;
mod util;

use shapes::{Circle, Shape};

/// Adds two numbers.
pub fn add(left: i32, right: i32) -> i32 {
    left + right
}

fn helper() -> i32 {
    add(1, 2)
}

fn helper2() -> i32 {
    add(3, 4)
}

fn main() {
    let circle = Circle { radius: 2.0 };
    let radius = circle.radius;
    let shape: Box<dyn Shape> = Box::new(Circle { radius: 3.0 });
    let area = shape.area();
    let total = helper() + helper2();
    let values = vec![1, 2, 3];
    let name = "RSTX".to_string();
    println!("Hello, {}", name);
    let map = HashMap::new();
    let _ = (area, total, radius, values, map, util::utility());
}
"#;
    let main_path = project_path.join("src/main.rs");
    let shapes_path = project_path.join("src/shapes.rs");
    let util_path = project_path.join("src/util.rs");
    std::fs::write(&main_path, main_source).expect("main document");
    std::fs::write(&shapes_path, shapes_source).expect("shapes document");
    std::fs::write(&util_path, util_source).expect("util document");
    let main_uri = file_uri(&main_path).expect("main URI");
    let shapes_uri = file_uri(&shapes_path).expect("shapes URI");
    let util_uri = file_uri(&util_path).expect("util URI");
    let mut client = LspClient::spawn(&server, project_path)
        .await
        .expect("rust-analyzer should initialize against the temporary project");
    let capabilities = client.capabilities().clone();
    assert!(
        capabilities.semantic_tokens_legend.is_some(),
        "rust-analyzer should advertise a semantic tokens legend"
    );
    client
        .did_open(&main_uri, "rust", 1, main_source)
        .await
        .expect("open main");
    client
        .did_open(&shapes_uri, "rust", 1, shapes_source)
        .await
        .expect("open shapes");
    client
        .did_open(&util_uri, "rust", 1, util_source)
        .await
        .expect("open util");

    // Workspace symbols span several modules and symbol kinds.
    let mut symbols = Vec::new();
    for _ in 0..60 {
        symbols.clear();
        for query in ["add", "Circle", "utility", "Shape"] {
            symbols.extend(
                client
                    .workspace_symbols(query)
                    .await
                    .expect("workspace/symbol should succeed"),
            );
        }
        let has_add = symbols
            .iter()
            .any(|symbol| symbol.name == "add" && symbol.kind == "fn");
        let has_circle = symbols
            .iter()
            .any(|symbol| symbol.name == "Circle" && symbol.kind == "struct");
        let has_utility = symbols
            .iter()
            .any(|symbol| symbol.name == "utility" && symbol.path.ends_with("util.rs"));
        let has_shape = symbols
            .iter()
            .any(|symbol| symbol.name == "Shape" && symbol.kind == "trait");
        if has_add && has_circle && has_utility && has_shape {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        symbols.iter().any(|symbol| symbol.name == "add"),
        "workspace symbols should include add; got {:?}",
        symbols
            .iter()
            .map(|symbol| &symbol.name)
            .collect::<Vec<_>>()
    );
    assert!(
        symbols
            .iter()
            .any(|symbol| symbol.name == "Circle" && symbol.path.ends_with("shapes.rs")),
        "workspace symbols should include Circle from shapes.rs"
    );
    assert!(
        symbols
            .iter()
            .any(|symbol| symbol.name == "utility" && symbol.path.ends_with("util.rs")),
        "workspace symbols should include symbols from other modules"
    );
    let filtered = client
        .workspace_symbols("Circle")
        .await
        .expect("filtered workspace symbols");
    assert!(
        filtered.iter().any(|symbol| symbol.name == "Circle"),
        "workspace symbol query should match Circle"
    );

    // Go to Type Definition: variable -> its struct type.
    let circle_position = position_of(main_source, "circle.radius", 0);
    let mut type_targets = Vec::new();
    for _ in 0..60 {
        type_targets = client
            .type_definition(&main_uri, circle_position)
            .await
            .expect("typeDefinition should succeed");
        if type_targets
            .iter()
            .any(|target| target.path.ends_with("shapes.rs"))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        type_targets
            .iter()
            .any(|target| target.path.ends_with("shapes.rs")),
        "typeDefinition for `circle` should resolve to shapes.rs; got {type_targets:?}"
    );

    // Go to Implementation: trait -> both Circle and Square implementations.
    let trait_position = position_of(shapes_source, "Shape", 0);
    let mut implementations = Vec::new();
    for _ in 0..60 {
        implementations = client
            .implementation(&shapes_uri, trait_position)
            .await
            .expect("implementation should succeed");
        if implementations.len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        implementations.len() >= 2
            && implementations
                .iter()
                .all(|target| target.path.ends_with("shapes.rs")),
        "trait Shape should list both implementations; got {implementations:?}"
    );

    // Call hierarchy: incoming calls to add, outgoing calls from helper.
    let add_position = position_of(main_source, "pub fn add", 0);
    let add_name_position = Position::new(add_position.line, add_position.character + 7);
    let mut add_symbols = Vec::new();
    for _ in 0..60 {
        add_symbols = client
            .prepare_call_hierarchy(&main_uri, add_name_position)
            .await
            .expect("prepareCallHierarchy should succeed");
        if !add_symbols.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let add_symbol = add_symbols.first().expect("add hierarchy item");
    assert_eq!(add_symbol.name, "add");
    let mut incoming = Vec::new();
    for _ in 0..60 {
        incoming = client
            .incoming_calls(add_symbol)
            .await
            .expect("incomingCalls should succeed");
        if incoming.iter().any(|call| call.symbol.name == "helper")
            && incoming.iter().any(|call| call.symbol.name == "helper2")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        incoming.iter().any(|call| call.symbol.name == "helper"),
        "incoming calls of add should include helper; got {:?}",
        incoming
            .iter()
            .map(|call| &call.symbol.name)
            .collect::<Vec<_>>()
    );
    assert!(
        incoming.iter().any(|call| call.symbol.name == "helper2"),
        "incoming calls of add should include helper2"
    );
    let helper_position = position_of(main_source, "fn helper()", 0);
    let helper_name_position = Position::new(helper_position.line, helper_position.character + 3);
    let mut helper_symbols = Vec::new();
    for _ in 0..60 {
        helper_symbols = client
            .prepare_call_hierarchy(&main_uri, helper_name_position)
            .await
            .expect("prepareCallHierarchy for helper");
        if !helper_symbols.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let helper_symbol = helper_symbols.first().expect("helper hierarchy item");
    let mut outgoing = Vec::new();
    for _ in 0..60 {
        outgoing = client
            .outgoing_calls(helper_symbol)
            .await
            .expect("outgoingCalls should succeed");
        if outgoing.iter().any(|call| call.symbol.name == "add") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        outgoing.iter().any(|call| call.symbol.name == "add"),
        "outgoing calls of helper should include add; got {:?}",
        outgoing
            .iter()
            .map(|call| &call.symbol.name)
            .collect::<Vec<_>>()
    );

    // Macro expansion: declarative macro, vec! and println!.
    let twice_position = position_of(util_source, "twice!(21)", 0);
    let mut twice_expansion = None;
    for _ in 0..60 {
        match client.expand_macro(&util_uri, twice_position).await {
            Ok(expansion) if expansion.is_some() => {
                twice_expansion = expansion;
                break;
            }
            Ok(_) => {}
            Err(error) if error.to_string().contains("content modified") => {}
            Err(error) => panic!("expandMacro for twice: {error}"),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let twice_expansion = twice_expansion.expect("twice! should expand");
    assert!(
        twice_expansion.expansion.contains("21 * 2"),
        "twice!(21) should expand to `21 * 2`; got {:?}",
        twice_expansion.expansion
    );
    let println_position = position_of(main_source, "println!", 0);
    let mut println_expansion = None;
    for _ in 0..60 {
        match client.expand_macro(&main_uri, println_position).await {
            Ok(expansion) if expansion.is_some() => {
                println_expansion = expansion;
                break;
            }
            Ok(_) => {}
            Err(error) if error.to_string().contains("content modified") => {}
            Err(error) => panic!("expandMacro for println: {error}"),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let println_expansion = println_expansion.expect("println! should expand");
    assert!(
        println_expansion.expansion.contains("print"),
        "println! expansion should use print internals; got {:?}",
        println_expansion.expansion
    );
    let vec_position = position_of(main_source, "vec![", 0);
    let mut vec_expansion = None;
    for _ in 0..60 {
        match client.expand_macro(&main_uri, vec_position).await {
            Ok(expansion) if expansion.is_some() => {
                vec_expansion = expansion;
                break;
            }
            Ok(_) => {}
            Err(error) if error.to_string().contains("content modified") => {}
            Err(error) => panic!("expandMacro for vec: {error}"),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        vec_expansion.is_some(),
        "vec! should return a macro expansion from rust-analyzer"
    );

    // Semantic tokens: decode with the server legend.
    let mut semantic_tokens = Vec::new();
    for _ in 0..60 {
        semantic_tokens = client
            .semantic_tokens_full(&main_uri)
            .await
            .expect("semanticTokens/full should succeed")
            .unwrap_or_default();
        let has_function = semantic_tokens
            .iter()
            .any(|token| token.token_type == "function");
        let has_macro = semantic_tokens
            .iter()
            .any(|token| token.token_type == "macro");
        if has_function && has_macro {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        !semantic_tokens.is_empty(),
        "rust-analyzer should return semantic tokens"
    );
    assert!(
        semantic_tokens
            .iter()
            .any(|token| token.token_type == "function"),
        "semantic tokens should include functions; got {:?}",
        semantic_tokens
            .iter()
            .map(|token| (&token.token_type, &token.modifiers))
            .collect::<Vec<_>>()
    );
    assert!(
        semantic_tokens
            .iter()
            .any(|token| token.token_type == "macro" || token.token_type == "struct"),
        "semantic tokens should include Rust semantic roles"
    );
    let legend = capabilities
        .semantic_tokens_legend
        .as_ref()
        .expect("legend");
    assert!(
        legend.token_types.iter().any(|kind| kind == "function"),
        "legend should contain the function token type"
    );

    // Auto Import: completion for HashMap carries additionalTextEdits with the use.
    let hash_map_start = position_of(main_source, "HashMap::new", 0);
    let hash_map_position = Position::new(
        hash_map_start.line,
        hash_map_start.character + "HashMap".encode_utf16().count() as u32,
    );
    let mut hash_map_entry = None;
    for _ in 0..60 {
        let items = client
            .completion(&main_uri, hash_map_position)
            .await
            .expect("completion should succeed")
            .map(|response| ide_lsp::completion_entries(Some(response)))
            .unwrap_or_default();
        hash_map_entry = items.into_iter().find(|item| {
            item.insert_text.contains("HashMap")
                && item.additional_text_edits.iter().any(|edit| {
                    edit.new_text.contains("use std::collections::HashMap")
                        || edit.new_text.contains("HashMap")
                })
        });
        if hash_map_entry.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let entry = hash_map_entry.expect("HashMap completion should propose an auto import");
    let insertion = ide_lsp::TextEdit {
        range: ide_lsp::Range::new(hash_map_start, hash_map_position),
        new_text: entry.insert_text.clone(),
    };
    let (updated, insertion_start) =
        ide_lsp::apply_completion_edits(main_source, &insertion, &entry);
    assert!(
        updated.contains("use std::collections::HashMap"),
        "applying HashMap completion should add the use; got:\n{updated}"
    );
    assert!(
        updated.contains("let map = HashMap::new();"),
        "applying HashMap completion should keep the call; got:\n{updated}"
    );
    assert!(
        insertion_start <= updated.chars().count(),
        "completion start offset should be inside the document"
    );

    // Hover still returns docs and inlay hints still work.
    let add_call_position = position_of(main_source, "add(1, 2)", 0);
    let mut hover_text = None;
    for _ in 0..60 {
        let hover = client
            .hover(&main_uri, add_call_position)
            .await
            .expect("hover should succeed");
        hover_text = ide_lsp::hover_text(hover);
        if hover_text
            .as_deref()
            .is_some_and(|text| text.contains("Adds two numbers"))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let hover_text = hover_text.expect("hover on add");
    assert!(
        hover_text.contains("Adds two numbers"),
        "hover should include function docs; got {hover_text}"
    );
    let mut hints = Vec::new();
    for _ in 0..60 {
        hints = client
            .inlay_hints(
                &main_uri,
                Position::new(0, 0),
                Position::new(
                    main_source.lines().count() as u32 - 1,
                    main_source
                        .lines()
                        .last()
                        .map_or(0, |line| line.encode_utf16().count() as u32),
                ),
            )
            .await
            .expect("inlay hints should succeed");
        if !hints.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        !hints.is_empty(),
        "rust-analyzer should still return inlay hints"
    );

    client
        .shutdown()
        .await
        .expect("rust-analyzer should shut down cleanly");
}

#[tokio::test]
async fn completion_resolves_auto_import_edits_with_a_fake_server() {
    use std::process::Stdio;
    let temp = tempfile::tempdir().expect("temporary project");
    std::fs::write(
        temp.path().join("Cargo.toml"),
        "[package]\nname='fake-resolve-project'\nversion='0.1.0'\n",
    )
    .expect("manifest");
    let document = temp.path().join("src.rs");
    std::fs::write(&document, "fn main() {}\n").expect("document");
    let uri = file_uri(&document).expect("file URI");
    let log = temp.path().join("protocol.log");
    let python = std::process::Command::new("python3")
        .arg("--version")
        .output();
    if python.is_err() {
        eprintln!("skipping fake resolve server test: python3 is unavailable");
        return;
    }
    let script = r#"import json, os, sys
log = os.environ["RUSTLANGIDE_FAKE_LSP_LOG"]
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
        if method == "initialize":
            result = {"capabilities": {"completionProvider": {"resolveProvider": True}}}
        elif method == "textDocument/completion":
            result = {"isIncomplete": False, "items": [{
                "label": "HashMap(use std::collections::HashMap)",
                "kind": 22,
                "detail": "HashMap",
                "insertText": "HashMap",
                "data": {"imports": [{"full_import_path": "std::collections::HashMap"}]}
            }]}
        elif method == "completionItem/resolve":
            item = dict(request.get("params") or {})
            item["additionalTextEdits"] = [{
                "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}},
                "newText": "use std::collections::HashMap;\n"
            }]
            result = item
        else:
            result = None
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
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut client = LspClient::spawn_command(command, temp.path())
        .await
        .expect("fake server should initialize");
    client
        .did_open(&uri, "rust", 1, "fn main() {}\n")
        .await
        .expect("didOpen");
    let response = client
        .completion(&uri, Position::new(0, 12))
        .await
        .expect("completion request");
    let entries = ide_lsp::completion_entries(response);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].insert_text, "HashMap");
    assert_eq!(entries[0].additional_text_edits.len(), 1);
    assert_eq!(
        entries[0].additional_text_edits[0].new_text,
        "use std::collections::HashMap;\n"
    );
    client.shutdown().await.expect("shutdown");
    let methods = std::fs::read_to_string(log).expect("protocol log");
    let methods = methods.lines().collect::<Vec<_>>();
    assert!(methods.contains(&"textDocument/completion"));
    assert!(methods.contains(&"completionItem/resolve"));
}

#[tokio::test]
async fn real_rust_analyzer_finds_trait_implementations() {
    let Some(server) = rust_analyzer() else {
        eprintln!(
            "skipping real rust-analyzer implementation check: set RUST_ANALYZER_PATH or install rust-analyzer in PATH"
        );
        return;
    };
    let project = tempfile::tempdir().expect("temporary project");
    let project = project.path();
    std::fs::create_dir_all(project.join("src")).expect("project source directory");
    std::fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = 'rstx-real-trait-check'\nversion = '0.1.0'\nedition = '2021'\n",
    )
    .expect("manifest");
    let path = project.join("src/lib.rs");
    let source = r#"pub trait Greeter {
    fn greet(&self) -> String;
}

#[derive(Clone)]
pub struct English;

impl Greeter for English {
    fn greet(&self) -> String {
        "hi".to_owned()
    }
}
"#;
    std::fs::write(&path, source).expect("document");
    let uri = file_uri(&path).expect("file URI");
    let mut client = LspClient::spawn(&server, project)
        .await
        .expect("rust-analyzer should initialize against the temporary project");
    client
        .did_open(&uri, "rust", 1, source)
        .await
        .expect("didOpen should succeed");
    let trait_line = source
        .lines()
        .position(|line| line.contains("pub trait Greeter"))
        .expect("trait declaration exists");
    let character = source
        .lines()
        .nth(trait_line)
        .and_then(|line| line.find("Greeter"))
        .expect("trait name exists");
    let position = Position::new(trait_line as u32, character as u32);
    let mut targets = Vec::new();
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        targets = client
            .implementation(&uri, position)
            .await
            .expect("implementation request should succeed");
        if !targets.is_empty() {
            break;
        }
    }
    assert!(
        !targets.is_empty(),
        "rust-analyzer should return the Greeter implementation"
    );
    assert!(
        targets
            .iter()
            .any(|target| target.path == path && target.line >= 8),
        "implementation should point inside src/lib.rs; got {targets:?}"
    );
    client.shutdown().await.expect("shutdown");
}
