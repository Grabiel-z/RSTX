use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use lsp_types::{DocumentChanges, OneOf, Position, ResourceOp, TextEdit, Uri, WorkspaceEdit};
use serde_json::Value;

use crate::uri_path;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkspaceResourceUpdate {
    Created(Uri),
    Renamed { old_uri: Uri, new_uri: Uri },
    Deleted(Uri),
}

/// Structured result of applying a `WorkspaceEdit`.
///
/// Open buffers are never written to disk by this service. Their new contents
/// are returned so the application layer can update editor buffers and notify
/// the language server. Closed files and resource operations are committed
/// atomically with backups and rollback.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceEditOutcome {
    pub open_updates: Vec<(PathBuf, String)>,
    pub disk_updates: Vec<PathBuf>,
    pub resource_updates: Vec<WorkspaceResourceUpdate>,
}

enum WorkspaceStep {
    #[allow(dead_code)]
    ReplaceDisk {
        path: PathBuf,
        text: String,
    },
    Edit {
        path: PathBuf,
        edits: Vec<TextEdit>,
    },
    Resource(ResourceOp),
}

/// Applies a `WorkspaceEdit` through one shared, transactional path.
///
/// `open_documents` maps local paths of currently open editor buffers to their
/// in-memory contents. Paths must stay inside `root`; symlinked resources and
/// path traversal are rejected. Operations in `documentChanges` are applied in
/// order, so a file can be created and then edited, renamed and then edited, or
/// renamed several times in one edit. On failure, no file on disk is left
/// modified and no open-buffer update is returned.
#[allow(clippy::mutable_key_type)]
pub fn apply_workspace_edit(
    root: &Path,
    edit: &WorkspaceEdit,
    open_documents: &HashMap<PathBuf, String>,
) -> Result<WorkspaceEditOutcome> {
    let root = std::fs::canonicalize(root).context("workspace root is unavailable")?;
    let mut steps = Vec::new();
    if let Some(changes) = &edit.changes {
        let sorted = changes.iter().collect::<BTreeMap<_, _>>();
        for (uri, edits) in sorted {
            let path = uri_path(uri).context("workspace edit URI is not a local file")?;
            steps.push(WorkspaceStep::Edit {
                path,
                edits: edits.clone(),
            });
        }
    }
    if let Some(changes) = &edit.document_changes {
        match changes {
            DocumentChanges::Edits(documents) => {
                for document in documents {
                    let path = uri_path(&document.text_document.uri)
                        .context("workspace edit URI is not a local file")?;
                    steps.push(WorkspaceStep::Edit {
                        path,
                        edits: document_edits(document),
                    });
                }
            }
            DocumentChanges::Operations(changes) => {
                for change in changes {
                    match change {
                        lsp_types::DocumentChangeOperation::Edit(document) => {
                            let path = uri_path(&document.text_document.uri)
                                .context("workspace edit URI is not a local file")?;
                            steps.push(WorkspaceStep::Edit {
                                path,
                                edits: document_edits(document),
                            });
                        }
                        lsp_types::DocumentChangeOperation::Op(operation) => {
                            steps.push(WorkspaceStep::Resource(operation.clone()));
                        }
                    }
                }
            }
        }
    }
    let objects = open_documents
        .iter()
        .map(|(path, text)| (path.clone(), text.clone()))
        .collect::<Vec<_>>();
    execute_workspace_steps(&root, &steps, objects)
}

/// Summary of the operations in a `WorkspaceEdit` that require an explicitly
/// trusted workspace: resource operations can create, move or destroy files.
pub fn workspace_edit_trust_requirement(edit: &WorkspaceEdit) -> Option<String> {
    let mut operations = Vec::new();
    if let Some(DocumentChanges::Operations(changes)) = &edit.document_changes {
        for change in changes {
            if let lsp_types::DocumentChangeOperation::Op(operation) = change {
                match operation {
                    ResourceOp::Create(create) => {
                        operations.push(format!("create {}", create.uri.as_str()))
                    }
                    ResourceOp::Rename(rename) => operations.push(format!(
                        "rename {} -> {}",
                        rename.old_uri.as_str(),
                        rename.new_uri.as_str()
                    )),
                    ResourceOp::Delete(delete) => {
                        operations.push(format!("delete {}", delete.uri.as_str()))
                    }
                }
            }
        }
    }
    (!operations.is_empty()).then(|| operations.join(", "))
}

/// Rejects an edit that needs a trusted workspace when trust is missing.
pub(crate) fn ensure_edit_allowed(
    allow_destructive_edits: bool,
    edit: &WorkspaceEdit,
) -> Result<()> {
    if !allow_destructive_edits && let Some(summary) = workspace_edit_trust_requirement(edit) {
        bail!("workspace is not trusted; blocked operation: {summary}");
    }
    Ok(())
}

fn document_edits(document: &lsp_types::TextDocumentEdit) -> Vec<TextEdit> {
    document
        .edits
        .iter()
        .map(|edit| match edit {
            OneOf::Left(edit) => edit.clone(),
            OneOf::Right(edit) => edit.text_edit.clone(),
        })
        .collect()
}

/// Applies ordered text edits using UTF-16 LSP positions.
///
/// Edits are applied from the end of the document to the start so earlier
/// offsets stay valid. Edits at the same position keep the server's order.
pub fn apply_lsp_text_edits(source: &str, edits: &[TextEdit]) -> String {
    let mut edits = edits
        .iter()
        .enumerate()
        .map(|(index, edit)| {
            (
                index,
                lsp_position_to_byte(source, edit.range.start),
                lsp_position_to_byte(source, edit.range.end),
                edit.new_text.as_str(),
            )
        })
        .collect::<Vec<_>>();
    edits.sort_by_key(|(index, start, end, _)| {
        (
            std::cmp::Reverse(*start),
            std::cmp::Reverse(*end),
            std::cmp::Reverse(*index),
        )
    });
    let mut result = source.to_owned();
    for (_, start, end, replacement) in edits {
        result.replace_range(start..end.max(start), replacement);
    }
    result
}

/// Collects all text edits of a `WorkspaceEdit` per local file path.
///
/// Resource operations (create/rename/delete) are intentionally ignored here;
/// callers that need them use the LSP client's transaction path instead.
pub fn workspace_edit_text_edits(edit: &WorkspaceEdit) -> Vec<(PathBuf, Vec<TextEdit>)> {
    let mut edits_by_path = BTreeMap::<PathBuf, Vec<TextEdit>>::new();
    if let Some(changes) = &edit.changes {
        for (uri, edits) in changes {
            if let Some(path) = uri_path(uri) {
                edits_by_path
                    .entry(path)
                    .or_default()
                    .extend(edits.iter().cloned());
            }
        }
    }
    let mut add_document = |document: &lsp_types::TextDocumentEdit| {
        if let Some(path) = uri_path(&document.text_document.uri) {
            edits_by_path
                .entry(path)
                .or_default()
                .extend(document_edits(document));
        }
    };
    if let Some(document_changes) = &edit.document_changes {
        match document_changes {
            DocumentChanges::Edits(documents) => {
                for document in documents {
                    add_document(document);
                }
            }
            DocumentChanges::Operations(operations) => {
                for operation in operations {
                    if let lsp_types::DocumentChangeOperation::Edit(document) = operation {
                        add_document(document);
                    }
                }
            }
        }
    }
    edits_by_path.into_iter().collect()
}

pub fn prepare_rename_placeholder(value: &Value) -> Option<String> {
    if value.is_null() {
        return None;
    }
    let placeholder = value
        .get("placeholder")
        .and_then(Value::as_str)
        .unwrap_or_default();
    Some(placeholder.to_owned())
}

fn lsp_position_to_byte(source: &str, position: Position) -> usize {
    let mut line_start = 0;
    for _ in 0..position.line {
        let Some(newline) = source[line_start..].find('\n') else {
            return source.len();
        };
        line_start += newline + 1;
    }
    let line = source[line_start..]
        .split_once('\n')
        .map_or(&source[line_start..], |(line, _)| line);
    let mut utf16 = 0;
    for (byte, character) in line.char_indices() {
        if utf16 + character.len_utf16() > position.character as usize {
            return line_start + byte;
        }
        utf16 += character.len_utf16();
        if utf16 == position.character as usize {
            return line_start + byte + character.len_utf8();
        }
    }
    line_start + line.len()
}

enum WorkspaceUndo {
    Remove(PathBuf),
    Restore { backup: PathBuf, original: PathBuf },
    RenameBack { from: PathBuf, to: PathBuf },
}

struct StagedWorkspaceParts(Vec<PathBuf>);

impl Drop for StagedWorkspaceParts {
    fn drop(&mut self) {
        for path in &self.0 {
            remove_any_path(path);
        }
    }
}

fn same_file(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

#[allow(clippy::mutable_key_type)]
fn execute_workspace_steps(
    root: &Path,
    steps: &[WorkspaceStep],
    mut open_buffers: Vec<(PathBuf, String)>,
) -> Result<WorkspaceEditOutcome> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_TRANSACTION: AtomicU64 = AtomicU64::new(1);
    let transaction = NEXT_TRANSACTION.fetch_add(1, Ordering::Relaxed);

    let mut staged = StagedWorkspaceParts(Vec::new());
    let mut undo = Vec::new();
    let mut open_changed: Vec<PathBuf> = Vec::new();
    let mut disk_updates: Vec<PathBuf> = Vec::new();
    let mut resource_updates = Vec::new();

    let apply_result = (|| -> Result<()> {
        for step in steps {
            match step {
                WorkspaceStep::ReplaceDisk { path, text } => {
                    validate_workspace_resource_path(root, path, false)?;
                    write_disk_text(path, text, transaction, &mut staged, &mut undo)?;
                    if !disk_updates.contains(path) {
                        disk_updates.push(path.clone());
                    }
                }
                WorkspaceStep::Edit { path, edits } => {
                    validate_workspace_resource_path(root, path, false)?;
                    if let Some(index) = open_buffers
                        .iter()
                        .position(|(open, _)| same_file(open, path))
                    {
                        let updated = apply_lsp_text_edits(&open_buffers[index].1, edits);
                        open_buffers[index].1 = updated;
                        let open_path = open_buffers[index].0.clone();
                        if !open_changed.contains(&open_path) {
                            open_changed.push(open_path);
                        }
                    } else {
                        let source = std::fs::read_to_string(path)?;
                        let updated = apply_lsp_text_edits(&source, edits);
                        write_disk_text(path, &updated, transaction, &mut staged, &mut undo)?;
                        if !disk_updates.contains(path) {
                            disk_updates.push(path.clone());
                        }
                    }
                }
                WorkspaceStep::Resource(operation) => match operation {
                    ResourceOp::Create(create) => {
                        let path =
                            uri_path(&create.uri).context("create URI is not a local file")?;
                        validate_workspace_resource_path(root, &path, true)?;
                        let options = create.options.as_ref();
                        if path.exists()
                            && options.is_some_and(|options| options.ignore_if_exists == Some(true))
                        {
                            continue;
                        }
                        if path.exists()
                            && options.is_none_or(|options| options.overwrite != Some(true))
                        {
                            bail!("create target already exists: {}", path.display())
                        }
                        let part = stage_part(&mut staged, &path, transaction, "create", None)?;
                        if path.exists() {
                            backup_workspace_path(&path, transaction, &mut undo)?;
                        }
                        std::fs::rename(&part, &path)
                            .with_context(|| format!("could not write {}", path.display()))?;
                        undo.push(WorkspaceUndo::Remove(path));
                        resource_updates.push(WorkspaceResourceUpdate::Created(create.uri.clone()));
                    }
                    ResourceOp::Rename(rename) => {
                        let old = uri_path(&rename.old_uri)
                            .context("rename source URI is not a local file")?;
                        let new = uri_path(&rename.new_uri)
                            .context("rename target URI is not a local file")?;
                        validate_workspace_resource_path(root, &old, false)?;
                        validate_workspace_resource_path(root, &new, true)?;
                        let options = rename.options.as_ref();
                        if new.exists()
                            && options.is_some_and(|options| options.ignore_if_exists == Some(true))
                        {
                            continue;
                        }
                        if new.exists()
                            && options.is_none_or(|options| options.overwrite != Some(true))
                        {
                            bail!("rename target already exists: {}", new.display())
                        }
                        let parent = new.parent().context("workspace resource has no parent")?;
                        if !parent.is_dir() {
                            bail!(
                                "workspace resource parent does not exist: {}",
                                parent.display()
                            )
                        }
                        let old_canonical =
                            std::fs::canonicalize(&old).unwrap_or_else(|_| old.clone());
                        if new.exists() {
                            backup_workspace_path(&new, transaction, &mut undo)?;
                        }
                        std::fs::rename(&old, &new)
                            .with_context(|| format!("could not rename {}", old.display()))?;
                        undo.push(WorkspaceUndo::RenameBack {
                            from: new.clone(),
                            to: old.clone(),
                        });
                        let remap = |path: &Path| -> Option<PathBuf> {
                            if let Ok(relative) = path.strip_prefix(&old) {
                                return Some(new.join(relative));
                            }
                            let canonical = std::fs::canonicalize(path).ok()?;
                            let relative = canonical.strip_prefix(&old_canonical).ok()?;
                            Some(new.join(relative))
                        };
                        for (path, _) in &mut open_buffers {
                            if let Some(remapped) = remap(path) {
                                *path = remapped;
                            }
                        }
                        for path in &mut open_changed {
                            if let Some(remapped) = remap(path) {
                                *path = remapped;
                            }
                        }
                        for path in &mut disk_updates {
                            if let Some(remapped) = remap(path) {
                                *path = remapped;
                            }
                        }
                        resource_updates.push(WorkspaceResourceUpdate::Renamed {
                            old_uri: rename.old_uri.clone(),
                            new_uri: rename.new_uri.clone(),
                        });
                    }
                    ResourceOp::Delete(delete) => {
                        let path =
                            uri_path(&delete.uri).context("delete URI is not a local file")?;
                        if !path.exists()
                            && delete
                                .options
                                .as_ref()
                                .is_some_and(|options| options.ignore_if_not_exists == Some(true))
                        {
                            continue;
                        }
                        validate_workspace_resource_path(root, &path, false)?;
                        if path.is_dir()
                            && !delete
                                .options
                                .as_ref()
                                .is_some_and(|options| options.recursive == Some(true))
                        {
                            bail!("directory deletion requires the recursive option");
                        }
                        let canonical =
                            std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                        let backup = unique_backup_path(&path, transaction, undo.len());
                        std::fs::rename(&path, &backup)
                            .with_context(|| format!("could not remove {}", path.display()))?;
                        undo.push(WorkspaceUndo::Restore {
                            backup,
                            original: path.clone(),
                        });
                        let under = |candidate: &Path| {
                            candidate.starts_with(&path)
                                || std::fs::canonicalize(candidate)
                                    .is_ok_and(|resolved| resolved.starts_with(&canonical))
                        };
                        open_buffers.retain(|(open, _)| !under(open));
                        open_changed.retain(|open| !under(open));
                        disk_updates.retain(|updated| !under(updated));
                        resource_updates.push(WorkspaceResourceUpdate::Deleted(delete.uri.clone()));
                    }
                },
            }
        }
        Ok(())
    })();

    if let Err(error) = apply_result {
        rollback_workspace_edit(&mut undo);
        return Err(error);
    }
    for action in &undo {
        if let WorkspaceUndo::Restore { backup, .. } = action {
            remove_any_path(backup);
        }
    }
    let open_updates = open_changed
        .into_iter()
        .filter_map(|path| {
            open_buffers
                .iter()
                .find(|(open, _)| *open == path)
                .map(|(open, text)| (open.clone(), text.clone()))
        })
        .collect();
    Ok(WorkspaceEditOutcome {
        open_updates,
        disk_updates,
        resource_updates,
    })
}

#[cfg(test)]
pub(crate) fn commit_workspace_edit(
    root: &Path,
    text_updates: &[(PathBuf, String)],
    operations: &[ResourceOp],
) -> Result<Vec<WorkspaceResourceUpdate>> {
    let root = std::fs::canonicalize(root).context("workspace root is unavailable")?;
    let mut steps = text_updates
        .iter()
        .map(|(path, text)| WorkspaceStep::ReplaceDisk {
            path: path.clone(),
            text: text.clone(),
        })
        .collect::<Vec<_>>();
    steps.extend(operations.iter().cloned().map(WorkspaceStep::Resource));
    execute_workspace_steps(&root, &steps, Vec::new()).map(|outcome| outcome.resource_updates)
}

fn stage_part(
    staged: &mut StagedWorkspaceParts,
    path: &Path,
    transaction: u64,
    label: &str,
    text: Option<&str>,
) -> Result<PathBuf> {
    use std::io::Write;
    let parent = path.parent().context("workspace resource has no parent")?;
    if !parent.is_dir() {
        bail!(
            "workspace resource parent does not exist: {}",
            parent.display()
        )
    }
    let part = parent.join(format!(
        ".rstx-lsp-{}-{transaction}-{}-{label}.part",
        std::process::id(),
        staged.0.len()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)?;
    staged.0.push(part.clone());
    if let Some(text) = text {
        file.write_all(text.as_bytes())?;
    }
    file.sync_all()?;
    Ok(part)
}

fn write_disk_text(
    path: &Path,
    text: &str,
    transaction: u64,
    staged: &mut StagedWorkspaceParts,
    undo: &mut Vec<WorkspaceUndo>,
) -> Result<()> {
    let part = stage_part(staged, path, transaction, "text", Some(text))?;
    if let Ok(metadata) = std::fs::metadata(path) {
        std::fs::set_permissions(&part, metadata.permissions())?;
    }
    backup_workspace_path(path, transaction, undo)?;
    std::fs::rename(&part, path).with_context(|| format!("could not write {}", path.display()))?;
    undo.push(WorkspaceUndo::Remove(path.to_path_buf()));
    Ok(())
}

fn validate_workspace_resource_path(root: &Path, path: &Path, allow_missing: bool) -> Result<()> {
    let resolved = if path.exists() {
        std::fs::canonicalize(path)?
    } else {
        if !allow_missing {
            bail!("workspace resource does not exist: {}", path.display());
        }
        let parent = path.parent().context("workspace resource has no parent")?;
        std::fs::canonicalize(parent)?
            .join(path.file_name().context("workspace resource has no name")?)
    };
    if !resolved.starts_with(root) {
        bail!("workspace edit targets a resource outside the workspace");
    }
    if path.exists() && std::fs::symlink_metadata(path)?.file_type().is_symlink() {
        bail!("workspace resource operations do not follow symlinks");
    }
    Ok(())
}

fn unique_backup_path(path: &Path, transaction: u64, index: usize) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(
        ".{name}.rstx-lsp-{}-{transaction}-{index}.backup",
        std::process::id()
    ))
}

fn backup_workspace_path(
    path: &Path,
    transaction: u64,
    undo: &mut Vec<WorkspaceUndo>,
) -> Result<()> {
    if path.exists() {
        let backup = unique_backup_path(path, transaction, undo.len());
        std::fs::rename(path, &backup)?;
        undo.push(WorkspaceUndo::Restore {
            backup,
            original: path.to_path_buf(),
        });
    }
    Ok(())
}

fn rollback_workspace_edit(undo: &mut Vec<WorkspaceUndo>) {
    for action in undo.drain(..).rev() {
        match action {
            WorkspaceUndo::Remove(path) => remove_any_path(&path),
            WorkspaceUndo::Restore { backup, original } => {
                let _ = std::fs::rename(backup, original);
            }
            WorkspaceUndo::RenameBack { from, to } => {
                let _ = std::fs::rename(from, to);
            }
        }
    }
}

fn remove_any_path(path: &Path) {
    if path.is_dir() {
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}
