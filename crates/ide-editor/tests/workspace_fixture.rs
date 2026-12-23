use std::{fs, path::Path};

use ide_cargo::{DependencyKind, TargetKind, load_dependency_graph, load_metadata};
use ide_editor::{CrateRoot, ModuleStatus, analyze_workspace, impl_summary_at};

fn write(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create fixture directory");
    }
    fs::write(path, content).expect("write fixture file");
}

fn create_fixture() -> tempfile::TempDir {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = temp.path();
    write(
        root,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"core-lib\", \"app\"]\n",
    );
    write(
        root,
        "core-lib/Cargo.toml",
        "[package]\nname = \"core-lib\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\ndefault = []\n",
    );
    write(
        root,
        "core-lib/src/lib.rs",
        r#"pub mod inline_mod {
    pub fn helper() {}
}

#[path = "custom/placed.rs"]
pub mod placed;
#[cfg(unix)]
pub mod unix_only;
mod nested;
mod missing_file;

pub trait Handler: Send + Clone {
    type Output;
    const NAME: &'static str;

    fn handle(&self) -> Self::Output;

    fn label(&self) -> &'static str {
        "handler"
    }
}

mod private {
    trait CratePrivate {
        fn hidden();
    }
}
"#,
    );
    write(root, "core-lib/src/nested/mod.rs", "pub mod leaf;\n");
    write(root, "core-lib/src/nested/leaf.rs", "pub fn leaf() {}\n");
    write(
        root,
        "core-lib/src/custom/placed.rs",
        "pub struct Placed;\n",
    );
    write(root, "core-lib/src/unix_only.rs", "pub fn unix() {}\n");
    write(
        root,
        "app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.2.0\"\nedition = \"2024\"\n\n[dependencies]\ncore-lib = { path = \"../core-lib\" }\n",
    );
    write(
        root,
        "app/src/main.rs",
        r#"use core_lib::Handler;

#[derive(Clone)]
struct App;

impl Handler for App {
    type Output = u8;
    const NAME: &'static str = "app";

    fn handle(&self) -> u8 {
        1
    }
}

fn main() {
    println!("{}", App.handle());
    println!("{}", App.label());
}
"#,
    );
    let status = std::process::Command::new("cargo")
        .args(["generate-lockfile"])
        .current_dir(root)
        .env("CARGO_TERM_COLOR", "never")
        .status()
        .expect("cargo generate-lockfile runs");
    assert!(status.success(), "fixture lockfile generation succeeds");
    temp
}

#[tokio::test]
async fn workspace_fixture_drives_metadata_modules_traits_and_graph() {
    let temp = create_fixture();
    let root = temp.path();
    let project = load_metadata(root).await.expect("metadata loads");
    assert_eq!(project.packages.len(), 2);
    let core = project.package("core-lib").expect("core-lib package");
    assert_eq!(core.version, "0.1.0");
    assert_eq!(core.edition.as_deref(), Some("2021"));
    assert_eq!(core.targets[0].kind, TargetKind::Lib);
    let app = project.package("app").expect("app package");
    assert_eq!(app.version, "0.2.0");
    assert_eq!(app.edition.as_deref(), Some("2024"));
    assert_eq!(app.targets[0].kind, TargetKind::Bin);
    assert_eq!(app.dependencies.len(), 1);
    assert_eq!(app.dependencies[0].kind, DependencyKind::Normal);
    assert!(app.dependencies[0].is_local());
    assert_eq!(app.dependencies[0].package, "core-lib");

    let graph = load_dependency_graph(root, true)
        .await
        .expect("offline dependency graph loads path dependencies");
    let app_node = graph.node(&app.id).expect("app node");
    let reachable = graph.reachable_dependencies(&app.id, 8, 100);
    assert!(
        reachable
            .iter()
            .any(|entry| entry.package_id == core.id && entry.depth == 1),
        "core-lib is a direct dependency of app: {reachable:?}"
    );
    assert!(app_node.is_local());

    let crates = project
        .packages
        .iter()
        .flat_map(|package| {
            package
                .crate_roots()
                .into_iter()
                .map(move |target| CrateRoot {
                    package: package.name.clone(),
                    crate_name: target.name.clone(),
                    src_path: target.src_path.clone(),
                })
        })
        .collect::<Vec<_>>();
    assert_eq!(crates.len(), 2);
    let analysis = analyze_workspace(root, &crates);
    assert!(!analysis.truncated);
    assert_eq!(analysis.modules.len(), 2);
    let core_root = analysis
        .modules
        .iter()
        .find(|module| module.crate_name == "core_lib")
        .expect("core-lib module root");
    assert_eq!(core_root.status, ModuleStatus::Resolved);
    let names = core_root
        .children
        .iter()
        .map(|module| module.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "inline_mod",
            "placed",
            "unix_only",
            "nested",
            "missing_file",
            "private"
        ]
    );
    let inline = &core_root.children[0];
    assert_eq!(inline.status, ModuleStatus::Inline);
    assert!(inline.inline);
    let placed = &core_root.children[1];
    assert_eq!(placed.status, ModuleStatus::Resolved);
    assert_eq!(
        placed.resolved_file.as_deref(),
        Some(root.join("core-lib/src/custom/placed.rs").as_path())
    );
    let unix_only = &core_root.children[2];
    assert_eq!(unix_only.status, ModuleStatus::Conditional);
    assert_eq!(unix_only.cfg, ["cfg(unix)"]);
    let nested = &core_root.children[3];
    assert_eq!(nested.status, ModuleStatus::Resolved);
    assert_eq!(nested.children.len(), 1);
    assert_eq!(nested.children[0].module_path, "crate::nested::leaf");
    assert_eq!(nested.children[0].status, ModuleStatus::Resolved);
    assert_eq!(core_root.children[4].status, ModuleStatus::Unresolved);

    let handler = analysis
        .traits
        .iter()
        .find(|entry| entry.name == "Handler")
        .expect("Handler trait discovered");
    assert_eq!(handler.package, "core-lib");
    assert_eq!(handler.module_path, "crate");
    assert_eq!(handler.visibility, "pub");
    assert_eq!(handler.supertraits, ["Send", "Clone"]);
    assert_eq!(handler.required_methods, ["handle"]);
    assert_eq!(handler.default_methods, ["label"]);
    assert_eq!(handler.associated_types, ["Output"]);
    assert_eq!(handler.associated_consts, ["NAME"]);
    assert_eq!(handler.file, root.join("core-lib/src/lib.rs"));
    assert!(handler.line > 0);
    let crate_private = analysis
        .traits
        .iter()
        .find(|entry| entry.name == "CratePrivate")
        .expect("private trait discovered");
    assert_eq!(crate_private.module_path, "crate::private");
    assert!(crate_private.visibility.is_empty());

    let app_source = fs::read_to_string(root.join("app/src/main.rs")).expect("app source");
    let impl_line = app_source
        .lines()
        .position(|line| line.starts_with("impl Handler for App"))
        .expect("impl line exists")
        + 1;
    let summary =
        impl_summary_at(&root.join("app/src/main.rs"), impl_line).expect("impl summary extracted");
    assert_eq!(summary.type_name, "App");
    assert_eq!(summary.trait_name.as_deref(), Some("Handler"));
    assert_eq!(summary.methods, ["handle"]);
    assert_eq!(summary.header, "impl Handler for App");
}
