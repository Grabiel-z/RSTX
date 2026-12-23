use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
};

use tree_sitter::{Node, Parser, Tree};

const MAX_MODULE_NODES: usize = 4_000;
const MAX_SCAN_DEPTH: usize = 32;
const MAX_SOURCE_BYTES: u64 = 1_000_000;
const MAX_TRAITS: usize = 2_000;

/// Resolution state of a module declaration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModuleStatus {
    /// External module resolved to an existing file inside the workspace.
    Resolved,
    /// Inline `mod name { ... }` block.
    Inline,
    /// Module has a `cfg` / `cfg_attr` condition and was parsed anyway.
    Conditional,
    /// Module file could not be found or would escape the workspace.
    Unresolved,
}

impl ModuleStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Resolved => "resolved",
            Self::Inline => "inline",
            Self::Conditional => "conditional",
            Self::Unresolved => "unresolved",
        }
    }
}

/// A module declaration found with Tree-sitter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModuleNode {
    pub crate_name: String,
    pub package: String,
    pub name: String,
    pub visibility: String,
    pub module_path: String,
    /// File that contains the declaration (the crate root for the root node).
    pub file: PathBuf,
    /// 1-based line of the declaration (1 for the crate root).
    pub declaration_line: usize,
    /// 0-based UTF-16 column of the declaration `mod` keyword.
    pub declaration_column: u32,
    pub resolved_file: Option<PathBuf>,
    pub inline: bool,
    pub cfg: Vec<String>,
    pub status: ModuleStatus,
    pub children: Vec<ModuleNode>,
}

impl ModuleNode {
    pub fn count(&self) -> usize {
        1 + self.children.iter().map(Self::count).sum::<usize>()
    }
}

/// Trait declaration discovered in the workspace sources.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TraitEntry {
    pub name: String,
    pub package: String,
    pub crate_name: String,
    pub module_path: String,
    pub visibility: String,
    pub file: PathBuf,
    /// 1-based line of the trait declaration.
    pub line: usize,
    /// 0-based UTF-16 column of the trait name (compatible with LSP positions).
    pub column: u32,
    pub supertraits: Vec<String>,
    pub required_methods: Vec<String>,
    pub default_methods: Vec<String>,
    pub associated_types: Vec<String>,
    pub associated_consts: Vec<String>,
}

/// Summary of an `impl` block, extracted from a source file at a location.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImplSummary {
    pub header: String,
    /// Text of the implemented type (the right side of `for`).
    pub type_name: String,
    pub trait_name: Option<String>,
    pub methods: Vec<String>,
}

/// Crate root passed to the analyzer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CrateRoot {
    pub package: String,
    pub crate_name: String,
    pub src_path: PathBuf,
}

/// Result of analyzing every crate root in the workspace.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WorkspaceAnalysis {
    pub modules: Vec<ModuleNode>,
    pub traits: Vec<TraitEntry>,
    pub files_scanned: usize,
    pub truncated: bool,
}

struct ScanContext<'a> {
    workspace_root: &'a Path,
    package: &'a str,
    crate_name: &'a str,
    traits: &'a mut Vec<TraitEntry>,
    module_budget: &'a mut usize,
    files_scanned: &'a mut usize,
    truncated: &'a mut bool,
}

impl ScanContext<'_> {
    fn allocate_module(&mut self) -> bool {
        if *self.module_budget == 0 {
            *self.truncated = true;
            return false;
        }
        *self.module_budget -= 1;
        true
    }

    fn push_trait(&mut self, entry: TraitEntry) {
        if self.traits.len() >= MAX_TRAITS {
            *self.truncated = true;
            return;
        }
        self.traits.push(entry);
    }
}

fn rust_parser() -> Option<Parser> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .ok()?;
    Some(parser)
}

fn parse_rust(parser: &mut Parser, source: &str) -> Option<Tree> {
    parser.parse(source, None)
}

fn node_text<'a>(node: &Node, source: &'a str) -> &'a str {
    source.get(node.byte_range()).unwrap_or_default()
}

fn utf16_column(source: &str, row: usize, byte_column: usize) -> u32 {
    let line = source.split('\n').nth(row).unwrap_or_default();
    let prefix = line.split_at(byte_column.min(line.len())).0;
    prefix.encode_utf16().count() as u32
}

fn read_source(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_SOURCE_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Canonical containment check shared by module resolution.
fn is_inside_root(root: &Path, candidate: &Path) -> bool {
    let Ok(root) = fs::canonicalize(root) else {
        return false;
    };
    let Ok(resolved) = fs::canonicalize(candidate) else {
        return false;
    };
    resolved.starts_with(&root)
}

fn normalize_relative(base: &Path, relative: &Path) -> Option<PathBuf> {
    if relative.is_absolute() {
        return None;
    }
    let mut normalized = PathBuf::new();
    for component in base.components().chain(relative.components()) {
        match component {
            Component::ParentDir => {
                if !normalized.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    Some(normalized)
}

struct AttributeInfo {
    path: Option<String>,
    conditions: Vec<String>,
}

fn extract_path_value(attribute: &str) -> Option<String> {
    let mut search = attribute;
    while let Some(index) = search.find("path") {
        let boundary_before = index == 0
            || !search[..index]
                .chars()
                .next_back()
                .is_some_and(|character| character.is_alphanumeric() || character == '_');
        let rest = search[index + "path".len()..].trim_start();
        if boundary_before && let Some(rest) = rest.strip_prefix('=') {
            let rest = rest.trim_start();
            if let Some(quote) = rest.chars().next()
                && (quote == '"' || quote == '\'')
            {
                let value = rest[1..].split(quote).next().unwrap_or_default();
                if !value.is_empty() {
                    return Some(value.to_owned());
                }
            }
        }
        search = &search[index + "path".len()..];
    }
    None
}

fn attribute_info(attribute: &str) -> AttributeInfo {
    let mut path = None;
    let mut conditions = Vec::new();
    let trimmed = attribute
        .trim()
        .trim_start_matches("#")
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim();
    if trimmed.starts_with("cfg(")
        || trimmed.starts_with("cfg (")
        || trimmed.starts_with("cfg_attr(")
    {
        conditions.push(trimmed.to_owned());
    }
    if trimmed.starts_with("path") || trimmed.starts_with("cfg_attr(") {
        path = extract_path_value(trimmed);
    }
    AttributeInfo { path, conditions }
}

fn attribute_items(source: &str, item: &Node) -> AttributeInfo {
    let mut info = AttributeInfo {
        path: None,
        conditions: Vec::new(),
    };
    let mut previous = item.prev_named_sibling();
    let mut attributes = Vec::new();
    while let Some(sibling) = previous {
        if sibling.kind() != "attribute_item" {
            break;
        }
        attributes.push(sibling);
        previous = sibling.prev_named_sibling();
    }
    for attribute in attributes.into_iter().rev() {
        let parsed = attribute_info(node_text(&attribute, source));
        if parsed.path.is_some() {
            info.path = parsed.path;
        }
        info.conditions.extend(parsed.conditions);
    }
    info
}

fn visibility_of(node: &Node, source: &str) -> String {
    let mut cursor = node.walk();
    let visibility = node
        .children(&mut cursor)
        .find(|child| child.kind() == "visibility_modifier")
        .map(|child| node_text(&child, source).trim().to_owned());
    visibility.unwrap_or_default()
}

fn push_unique(target: &mut Vec<String>, value: String) {
    if !value.is_empty() && !target.contains(&value) {
        target.push(value);
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_declarations(
    context: &mut ScanContext<'_>,
    parser: &mut Parser,
    declaration_list: Node,
    source: &str,
    source_file: &Path,
    module_dir: &Path,
    path_base: &Path,
    module_path: &str,
    depth: usize,
    visited: &mut HashSet<PathBuf>,
    output: &mut Vec<ModuleNode>,
) {
    if depth > MAX_SCAN_DEPTH {
        *context.truncated = true;
        return;
    }
    let mut cursor = declaration_list.walk();
    let children = declaration_list
        .named_children(&mut cursor)
        .collect::<Vec<_>>();
    for child in children {
        match child.kind() {
            "trait_item" => {
                if let Some(entry) = parse_trait(context, &child, source, source_file, module_path)
                {
                    context.push_trait(entry);
                }
            }
            "mod_item" => {
                if !context.allocate_module() {
                    continue;
                }
                if let Some(module) = collect_module(
                    context,
                    parser,
                    &child,
                    source,
                    source_file,
                    module_dir,
                    path_base,
                    module_path,
                    depth,
                    visited,
                ) {
                    output.push(module);
                }
            }
            _ => {}
        }
    }
}

fn parse_trait(
    context: &ScanContext<'_>,
    node: &Node,
    source: &str,
    file: &Path,
    module_path: &str,
) -> Option<TraitEntry> {
    let name_node = node.child_by_field_name("name")?;
    let name = node_text(&name_node, source).to_owned();
    let start = name_node.start_position();
    let mut supertraits = Vec::new();
    if let Some(bounds) = node.child_by_field_name("bounds") {
        let mut cursor = bounds.walk();
        for child in bounds.named_children(&mut cursor) {
            let text = node_text(&child, source).trim();
            if text.is_empty() || text.starts_with('\'') {
                continue;
            }
            push_unique(&mut supertraits, text.to_owned());
        }
    }
    let mut required_methods = Vec::new();
    let mut default_methods = Vec::new();
    let mut associated_types = Vec::new();
    let mut associated_consts = Vec::new();
    if let Some(body) = node.child_by_field_name("body") {
        let mut cursor = body.walk();
        for child in body.named_children(&mut cursor) {
            let name = child
                .child_by_field_name("name")
                .map(|name| node_text(&name, source).trim().to_owned());
            match child.kind() {
                "function_signature_item" => {
                    if let Some(name) = name {
                        push_unique(&mut required_methods, name);
                    }
                }
                "function_item" => {
                    if let Some(name) = name {
                        push_unique(&mut default_methods, name);
                    }
                }
                "associated_type" => {
                    if let Some(name) = name {
                        push_unique(&mut associated_types, name);
                    }
                }
                "const_item" => {
                    if let Some(name) = name {
                        push_unique(&mut associated_consts, name);
                    }
                }
                _ => {}
            }
        }
    }
    Some(TraitEntry {
        name,
        package: context.package.to_owned(),
        crate_name: context.crate_name.to_owned(),
        module_path: module_path.to_owned(),
        visibility: visibility_of(node, source),
        file: file.to_path_buf(),
        line: start.row + 1,
        column: utf16_column(source, start.row, start.column),
        supertraits,
        required_methods,
        default_methods,
        associated_types,
        associated_consts,
    })
}

#[allow(clippy::too_many_arguments)]
fn collect_module(
    context: &mut ScanContext<'_>,
    parser: &mut Parser,
    node: &Node,
    source: &str,
    source_file: &Path,
    module_dir: &Path,
    path_base: &Path,
    parent_path: &str,
    depth: usize,
    visited: &mut HashSet<PathBuf>,
) -> Option<ModuleNode> {
    let name_node = node.child_by_field_name("name")?;
    let name = node_text(&name_node, source).trim().to_owned();
    if name.is_empty() {
        return None;
    }
    let start = node.start_position();
    let attributes = attribute_items(source, node);
    let module_path = format!("{parent_path}::{name}");
    let base = ModuleNode {
        crate_name: context.crate_name.to_owned(),
        package: context.package.to_owned(),
        name,
        visibility: visibility_of(node, source),
        module_path: module_path.clone(),
        file: source_file.to_path_buf(),
        declaration_line: start.row + 1,
        declaration_column: utf16_column(source, start.row, start.column),
        resolved_file: None,
        inline: false,
        cfg: attributes.conditions.clone(),
        status: ModuleStatus::Unresolved,
        children: Vec::new(),
    };
    if let Some(body) = node.child_by_field_name("body") {
        let child_dir = module_dir.join(&base.name);
        let mut children = Vec::new();
        collect_declarations(
            context,
            parser,
            body,
            source,
            source_file,
            &child_dir,
            &child_dir,
            &module_path,
            depth + 1,
            visited,
            &mut children,
        );
        return Some(ModuleNode {
            inline: true,
            resolved_file: Some(source_file.to_path_buf()),
            status: if base.cfg.is_empty() {
                ModuleStatus::Inline
            } else {
                ModuleStatus::Conditional
            },
            children,
            ..base
        });
    }
    let resolved = resolve_module_file(
        context.workspace_root,
        &base.name,
        module_dir,
        path_base,
        attributes.path.as_deref(),
    );
    let Some(resolved) = resolved else {
        return Some(base);
    };
    let canonical = fs::canonicalize(&resolved).unwrap_or_else(|_| resolved.clone());
    let child_dir = if resolved.file_name().is_some_and(|name| name == "mod.rs") {
        resolved
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| module_dir.to_path_buf())
    } else {
        resolved
            .parent()
            .map(|parent| {
                parent.join(
                    resolved
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .as_ref(),
                )
            })
            .unwrap_or_else(|| module_dir.join(&base.name))
    };
    let mut children = Vec::new();
    if visited.insert(canonical)
        && let Some(child_source) = read_source(&resolved)
    {
        *context.files_scanned += 1;
        if let Some(tree) = parse_rust(parser, &child_source) {
            let path_base = resolved.parent().map(Path::to_path_buf).unwrap_or_default();
            collect_declarations(
                context,
                parser,
                tree.root_node(),
                &child_source,
                &resolved,
                &child_dir,
                &path_base,
                &module_path,
                depth + 1,
                visited,
                &mut children,
            );
        }
    }
    let status = if !base.cfg.is_empty() {
        ModuleStatus::Conditional
    } else {
        ModuleStatus::Resolved
    };
    Some(ModuleNode {
        resolved_file: Some(resolved),
        status,
        children,
        ..base
    })
}

fn resolve_module_file(
    workspace_root: &Path,
    name: &str,
    module_dir: &Path,
    path_base: &Path,
    explicit_path: Option<&str>,
) -> Option<PathBuf> {
    if let Some(explicit) = explicit_path {
        let candidate = normalize_relative(path_base, Path::new(explicit))?;
        if !candidate.is_file() || !is_inside_root(workspace_root, &candidate) {
            return None;
        }
        return Some(candidate);
    }
    let candidates = [
        module_dir.join(format!("{name}.rs")),
        module_dir.join(name).join("mod.rs"),
    ];
    candidates
        .into_iter()
        .find(|candidate| candidate.is_file() && is_inside_root(workspace_root, candidate))
}

/// Scans every crate root and builds module trees and trait declarations.
///
/// Only files referenced from crate roots are read. `target/`, `.git/` and
/// files outside `workspace_root` are never visited.
pub fn analyze_workspace(workspace_root: &Path, crates: &[CrateRoot]) -> WorkspaceAnalysis {
    let mut analysis = WorkspaceAnalysis::default();
    let Some(mut parser) = rust_parser() else {
        return analysis;
    };
    let mut module_budget = MAX_MODULE_NODES;
    for crate_root in crates {
        if !is_inside_root(workspace_root, &crate_root.src_path) {
            continue;
        }
        let Some(source) = read_source(&crate_root.src_path) else {
            continue;
        };
        let Some(tree) = parse_rust(&mut parser, &source) else {
            continue;
        };
        analysis.files_scanned += 1;
        let Some(src_dir) = crate_root.src_path.parent() else {
            continue;
        };
        let mut children = Vec::new();
        let mut visited = HashSet::new();
        let canonical =
            fs::canonicalize(&crate_root.src_path).unwrap_or_else(|_| crate_root.src_path.clone());
        visited.insert(canonical);
        let root_path = "crate".to_owned();
        {
            let mut context = ScanContext {
                workspace_root,
                package: &crate_root.package,
                crate_name: &crate_root.crate_name,
                traits: &mut analysis.traits,
                module_budget: &mut module_budget,
                files_scanned: &mut analysis.files_scanned,
                truncated: &mut analysis.truncated,
            };
            collect_declarations(
                &mut context,
                &mut parser,
                tree.root_node(),
                &source,
                &crate_root.src_path,
                src_dir,
                src_dir,
                &root_path,
                0,
                &mut visited,
                &mut children,
            );
        }
        analysis.modules.push(ModuleNode {
            crate_name: crate_root.crate_name.clone(),
            package: crate_root.package.clone(),
            name: crate_root.crate_name.clone(),
            visibility: "pub".to_owned(),
            module_path: root_path,
            file: crate_root.src_path.clone(),
            declaration_line: 1,
            declaration_column: 0,
            resolved_file: Some(crate_root.src_path.clone()),
            inline: false,
            cfg: Vec::new(),
            status: ModuleStatus::Resolved,
            children,
        });
    }
    analysis
}

/// Extracts the `impl` block that contains `line` (1-based) from a file.
pub fn impl_summary_at(path: &Path, line: usize) -> Option<ImplSummary> {
    let source = read_source(path)?;
    let mut parser = rust_parser()?;
    let tree = parse_rust(&mut parser, &source)?;
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.kind() == "impl_item" {
            let start = node.start_position().row + 1;
            let end = node.end_position().row + 1;
            if line >= start && line <= end {
                let header = node_text(&node, &source)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .trim_end_matches('{')
                    .trim()
                    .to_owned();
                let type_name = node
                    .child_by_field_name("type")
                    .map(|node| node_text(&node, &source).trim().to_owned())
                    .unwrap_or_default();
                let trait_name = node
                    .child_by_field_name("trait")
                    .map(|node| node_text(&node, &source).trim().to_owned());
                let mut methods = Vec::new();
                if let Some(body) = node.child_by_field_name("body") {
                    let mut cursor = body.walk();
                    for child in body.named_children(&mut cursor) {
                        if child.kind() == "function_item"
                            && let Some(name) = child.child_by_field_name("name")
                        {
                            push_unique(&mut methods, node_text(&name, &source).trim().to_owned());
                        }
                    }
                }
                return Some(ImplSummary {
                    header,
                    type_name,
                    trait_name,
                    methods,
                });
            }
            continue;
        }
        let mut cursor = node.walk();
        stack.extend(node.named_children(&mut cursor));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, content: &str) -> PathBuf {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create fixture directory");
        }
        fs::write(&path, content).expect("write fixture file");
        path
    }

    fn crate_root(root: &Path, package: &str, src: &str) -> CrateRoot {
        CrateRoot {
            package: package.to_owned(),
            crate_name: package.to_owned(),
            src_path: root.join(src),
        }
    }

    #[test]
    fn resolves_external_inline_nested_mod_rs_and_path_modules() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        write(
            root,
            "pkg/src/lib.rs",
            r#"pub mod app;
mod inline_holder {
    pub mod inner;
    #[cfg(test)]
    mod tests {
        #[test]
        fn works() {}
    }
}
#[path = "custom/place.rs"]
mod relocated;
mod missing;
"#,
        );
        write(
            root,
            "pkg/src/app.rs",
            "pub mod commands;\nmod state { pub fn x() {} }\n",
        );
        write(root, "pkg/src/app/commands.rs", "pub fn run() {}\n");
        write(root, "pkg/src/app/state.rs", "pub fn ignored() {}\n");
        write(
            root,
            "pkg/src/inline_holder/inner.rs",
            "pub fn inner() {}\n",
        );
        write(root, "pkg/src/custom/place.rs", "pub struct Relocated;\n");
        let analysis = analyze_workspace(root, &[crate_root(root, "pkg", "pkg/src/lib.rs")]);
        assert_eq!(analysis.modules.len(), 1);
        let root_module = &analysis.modules[0];
        assert_eq!(root_module.module_path, "crate");
        assert_eq!(root_module.status, ModuleStatus::Resolved);
        let names = root_module
            .children
            .iter()
            .map(|module| module.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["app", "inline_holder", "relocated", "missing"]);

        let app = &root_module.children[0];
        assert_eq!(app.status, ModuleStatus::Resolved);
        assert_eq!(app.visibility, "pub");
        assert_eq!(app.module_path, "crate::app");
        assert_eq!(app.declaration_line, 1);
        assert_eq!(
            app.resolved_file.as_deref(),
            Some(root.join("pkg/src/app.rs").as_path())
        );
        assert_eq!(app.children.len(), 2);
        assert_eq!(app.children[0].module_path, "crate::app::commands");
        assert_eq!(app.children[0].status, ModuleStatus::Resolved);
        assert_eq!(
            app.children[0].resolved_file.as_deref(),
            Some(root.join("pkg/src/app/commands.rs").as_path())
        );
        let inline_state = &app.children[1];
        assert_eq!(inline_state.name, "state");
        assert!(inline_state.inline);
        assert_eq!(inline_state.status, ModuleStatus::Inline);
        assert_eq!(inline_state.module_path, "crate::app::state");

        let holder = &root_module.children[1];
        assert!(holder.inline);
        assert_eq!(holder.declaration_column, 0);
        assert_eq!(holder.children[0].name, "inner");
        assert_eq!(
            holder.children[0].resolved_file.as_deref(),
            Some(root.join("pkg/src/inline_holder/inner.rs").as_path())
        );
        let tests = &holder.children[1];
        assert_eq!(tests.status, ModuleStatus::Conditional);
        assert_eq!(tests.cfg, ["cfg(test)"]);
        assert!(tests.inline);

        let relocated = &root_module.children[2];
        assert_eq!(relocated.status, ModuleStatus::Resolved);
        assert_eq!(
            relocated.resolved_file.as_deref(),
            Some(root.join("pkg/src/custom/place.rs").as_path())
        );
        let missing = &root_module.children[3];
        assert_eq!(missing.status, ModuleStatus::Unresolved);
        assert_eq!(missing.resolved_file, None);
        assert!(missing.children.is_empty());
        assert_eq!(root_module.count(), 9);
    }

    #[test]
    fn mod_rs_and_deep_nested_modules_follow_rust_2018_rules() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        write(root, "pkg/src/main.rs", "mod network;\nmod deep;\n");
        write(
            root,
            "pkg/src/network/mod.rs",
            "pub mod client;\npub mod server;\n",
        );
        write(root, "pkg/src/network/client.rs", "");
        write(root, "pkg/src/network/server.rs", "");
        write(root, "pkg/src/deep.rs", "mod level { mod leaf; }\n");
        write(root, "pkg/src/deep/level/leaf.rs", "pub fn leaf() {}\n");
        let analysis = analyze_workspace(root, &[crate_root(root, "pkg", "pkg/src/main.rs")]);
        let root_module = &analysis.modules[0];
        let network = &root_module.children[0];
        assert_eq!(network.status, ModuleStatus::Resolved);
        assert_eq!(
            network.resolved_file.as_deref(),
            Some(root.join("pkg/src/network/mod.rs").as_path())
        );
        let network_children = network
            .children
            .iter()
            .map(|module| module.module_path.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            network_children,
            ["crate::network::client", "crate::network::server"]
        );
        let deep = &root_module.children[1];
        let level = &deep.children[0];
        assert!(level.inline);
        assert_eq!(level.children[0].name, "leaf");
        assert_eq!(
            level.children[0].resolved_file.as_deref(),
            Some(root.join("pkg/src/deep/level/leaf.rs").as_path())
        );
    }

    #[test]
    fn rejects_paths_that_escape_the_workspace() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path().join("workspace");
        let outside = temp.path().join("outside.rs");
        fs::create_dir_all(&root).expect("workspace dir");
        fs::write(&outside, "pub fn secret() {}\n").expect("outside file");
        write(
            &root,
            "pkg/src/lib.rs",
            "#[path = \"../../../outside.rs\"]\nmod escape;\n#[path = \"/etc/passwd\"]\nmod absolute;\n",
        );
        let analysis = analyze_workspace(&root, &[crate_root(&root, "pkg", "pkg/src/lib.rs")]);
        let root_module = &analysis.modules[0];
        assert_eq!(root_module.children.len(), 2);
        for module in &root_module.children {
            assert_eq!(module.status, ModuleStatus::Unresolved);
            assert_eq!(module.resolved_file, None);
        }
        assert_eq!(analysis.files_scanned, 1);
    }

    #[test]
    fn detects_cfg_conditions_and_cfg_attr_attributes() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        write(
            root,
            "pkg/src/lib.rs",
            "#[cfg(feature = \"extra\")]\n#[cfg_attr(unix, path = \"unix.rs\")]\nmod platform;\n#[cfg(unix)]\npub mod unix_only;\n",
        );
        write(root, "pkg/src/unix.rs", "");
        write(root, "pkg/src/unix_only.rs", "");
        let analysis = analyze_workspace(root, &[crate_root(root, "pkg", "pkg/src/lib.rs")]);
        let platform = &analysis.modules[0].children[0];
        assert_eq!(
            platform.cfg,
            [
                "cfg(feature = \"extra\")",
                "cfg_attr(unix, path = \"unix.rs\")"
            ]
        );
        assert_eq!(platform.status, ModuleStatus::Conditional);
        assert_eq!(
            platform.resolved_file.as_deref(),
            Some(root.join("pkg/src/unix.rs").as_path())
        );
        assert_eq!(analysis.modules[0].children[1].cfg, ["cfg(unix)"]);
        assert_eq!(
            analysis.modules[0].children[1].status,
            ModuleStatus::Conditional
        );
    }

    #[test]
    fn discovers_traits_with_supertraits_methods_and_associated_items() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        write(
            root,
            "pkg/src/lib.rs",
            r#"pub mod shapes;

use std::fmt;

pub trait Shape: fmt::Debug + Clone {
    type Output;
    const SIDES: u32;

    fn area(&self) -> f64;
    fn name(&self) -> &'static str {
        "shape"
    }
}

mod hidden {
    trait Private: Send {
        fn hidden_method();
    }
}
"#,
        );
        write(
            root,
            "pkg/src/shapes.rs",
            "pub trait Draw {\n    fn draw(&self);\n}\n",
        );
        let analysis = analyze_workspace(root, &[crate_root(root, "pkg", "pkg/src/lib.rs")]);
        assert_eq!(analysis.traits.len(), 3);
        let shape = analysis
            .traits
            .iter()
            .find(|entry| entry.name == "Shape")
            .expect("Shape trait");
        assert_eq!(shape.module_path, "crate");
        assert_eq!(shape.visibility, "pub");
        assert_eq!(shape.supertraits, ["fmt::Debug", "Clone"]);
        assert_eq!(shape.required_methods, ["area"]);
        assert_eq!(shape.default_methods, ["name"]);
        assert_eq!(shape.associated_types, ["Output"]);
        assert_eq!(shape.associated_consts, ["SIDES"]);
        assert_eq!(shape.line, 5);
        assert_eq!(shape.column, 10);
        assert_eq!(shape.file, root.join("pkg/src/lib.rs"));
        let draw = analysis
            .traits
            .iter()
            .find(|entry| entry.name == "Draw")
            .expect("Draw trait");
        assert_eq!(draw.module_path, "crate::shapes");
        assert_eq!(draw.file, root.join("pkg/src/shapes.rs"));
        assert_eq!(draw.line, 1);
        let private = analysis
            .traits
            .iter()
            .find(|entry| entry.name == "Private")
            .expect("Private trait");
        assert_eq!(private.module_path, "crate::hidden");
        assert_eq!(private.visibility, "");
        assert_eq!(private.supertraits, ["Send"]);
        assert_eq!(private.required_methods, ["hidden_method"]);
    }

    #[test]
    fn summarizes_impl_block_at_location() {
        let temp = tempfile::tempdir().expect("temp dir");
        let path = write(
            temp.path(),
            "lib.rs",
            r#"struct Circle;

impl Shape for Circle {
    fn area(&self) -> f64 {
        1.0
    }

    fn name(&self) -> &'static str {
        "circle"
    }
}

impl Circle {
    fn new() -> Self {
        Self
    }
}
"#,
        );
        let summary = impl_summary_at(&path, 3).expect("impl found");
        assert_eq!(summary.type_name, "Circle");
        assert_eq!(summary.trait_name.as_deref(), Some("Shape"));
        assert_eq!(summary.methods, ["area", "name"]);
        assert_eq!(summary.header, "impl Shape for Circle");
        let inherent = impl_summary_at(&path, 14).expect("inherent impl found");
        assert_eq!(inherent.trait_name, None);
        assert_eq!(inherent.methods, ["new"]);
        assert_eq!(impl_summary_at(&path, 1), None);
        assert_eq!(impl_summary_at(&temp.path().join("missing.rs"), 1), None);
    }

    #[test]
    fn tolerates_syntax_errors_and_missing_files() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        write(root, "pkg/src/lib.rs", "mod broken;\nmod fine;\nfn oops( {");
        write(root, "pkg/src/fine.rs", "pub trait Fine {}");
        let analysis = analyze_workspace(root, &[crate_root(root, "pkg", "pkg/src/lib.rs")]);
        assert_eq!(analysis.modules.len(), 1);
        assert!(
            analysis.modules[0]
                .children
                .iter()
                .any(|module| module.name == "fine" && module.status == ModuleStatus::Resolved)
        );
        assert_eq!(analysis.traits.len(), 1);
        assert_eq!(analysis.traits[0].name, "Fine");
        let empty = analyze_workspace(root, &[]);
        assert!(empty.modules.is_empty());
        assert!(empty.traits.is_empty());
        let outside = analyze_workspace(&temp.path().join("nope"), &[]);
        assert!(outside.modules.is_empty());
    }
}
