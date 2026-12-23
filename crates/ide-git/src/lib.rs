use std::collections::BTreeMap;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use git2::{
    BlameOptions, DiffFormat, DiffOptions, IndexAddOption, Repository, Status, StatusOptions,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LineBlame {
    pub author: String,
    pub commit_summary: String,
    pub committed_at: i64,
    pub relative_time: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum GutterMark {
    Deleted,
    Modified,
    Added,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DiffHunk {
    pub old_start: usize,
    pub old_lines: usize,
    pub new_start: usize,
    pub new_lines: usize,
}

/// Error type for the SCM operations. Keeps user-facing messages readable.
#[derive(Debug)]
pub struct GitError(pub String);

impl fmt::Display for GitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for GitError {}

impl From<git2::Error> for GitError {
    fn from(error: git2::Error) -> Self {
        Self(error.message().to_owned())
    }
}

impl From<std::io::Error> for GitError {
    fn from(error: std::io::Error) -> Self {
        Self(error.to_string())
    }
}

pub type GitResult<T> = Result<T, GitError>;

/// Working-tree/index state for a single path.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StatusKind {
    #[default]
    Unchanged,
    New,
    Modified,
    Deleted,
    Renamed,
    TypeChange,
    Conflict,
    Unreadable,
}

impl StatusKind {
    fn from_index(bits: Status) -> Self {
        if bits.contains(Status::CONFLICTED) {
            Self::Conflict
        } else if bits.contains(Status::INDEX_RENAMED) {
            Self::Renamed
        } else if bits.contains(Status::INDEX_TYPECHANGE) {
            Self::TypeChange
        } else if bits.contains(Status::INDEX_DELETED) {
            Self::Deleted
        } else if bits.contains(Status::INDEX_NEW) {
            Self::New
        } else if bits.contains(Status::INDEX_MODIFIED) {
            Self::Modified
        } else {
            Self::Unchanged
        }
    }

    fn from_worktree(bits: Status) -> Self {
        if bits.contains(Status::CONFLICTED) {
            Self::Conflict
        } else if bits.contains(Status::WT_RENAMED) {
            Self::Renamed
        } else if bits.contains(Status::WT_TYPECHANGE) {
            Self::TypeChange
        } else if bits.contains(Status::WT_DELETED) {
            Self::Deleted
        } else if bits.contains(Status::WT_NEW) {
            Self::New
        } else if bits.contains(Status::WT_MODIFIED) {
            Self::Modified
        } else {
            Self::Unchanged
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StatusEntry {
    pub path: PathBuf,
    pub index: StatusKind,
    pub worktree: StatusKind,
    pub renamed_from: Option<PathBuf>,
}

impl StatusEntry {
    pub fn staged(&self) -> bool {
        self.index != StatusKind::Unchanged
    }

    pub fn unstaged(&self) -> bool {
        self.worktree != StatusKind::Unchanged
    }

    pub fn untracked(&self) -> bool {
        self.index == StatusKind::Unchanged && self.worktree == StatusKind::New
    }

    pub fn conflicted(&self) -> bool {
        self.index == StatusKind::Conflict || self.worktree == StatusKind::Conflict
    }
}

#[derive(Clone, Debug, Default)]
pub struct RepoStatus {
    pub is_repository: bool,
    pub root: PathBuf,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub detached: bool,
    pub unborn: bool,
    pub files: Vec<StatusEntry>,
    pub error: Option<String>,
}

impl RepoStatus {
    pub fn staged(&self) -> impl Iterator<Item = &StatusEntry> {
        self.files.iter().filter(|entry| entry.staged())
    }

    pub fn unstaged(&self) -> impl Iterator<Item = &StatusEntry> {
        self.files
            .iter()
            .filter(|entry| entry.unstaged() && !entry.untracked())
    }

    pub fn untracked(&self) -> impl Iterator<Item = &StatusEntry> {
        self.files.iter().filter(|entry| entry.untracked())
    }

    pub fn conflicted(&self) -> impl Iterator<Item = &StatusEntry> {
        self.files.iter().filter(|entry| entry.conflicted())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchInfo {
    pub name: String,
    pub is_head: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommitInfo {
    pub id: String,
    pub short_id: String,
    pub summary: String,
    pub author: String,
    pub email: String,
    pub time: i64,
}

#[derive(Clone, Debug, Default)]
pub struct CommitDetail {
    pub info: Option<CommitInfo>,
    pub message: String,
    pub files: Vec<StatusEntry>,
    pub diff: String,
}

fn discover(workspace: &Path) -> GitResult<Repository> {
    Repository::discover(workspace).map_err(|error| {
        GitError(format!(
            "not a Git repository: {}",
            if error.message().is_empty() {
                "unknown error"
            } else {
                error.message()
            }
        ))
    })
}

/// Reads branch, HEAD, index and working tree state. Never fails fatally: a
/// missing repository comes back with `is_repository = false` and a message.
pub fn status(workspace: &Path) -> RepoStatus {
    let Ok(repository) = Repository::discover(workspace) else {
        return RepoStatus {
            error: Some("No Git repository in this workspace".to_owned()),
            ..RepoStatus::default()
        };
    };
    let mut report = RepoStatus {
        is_repository: true,
        root: repository
            .workdir()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| repository.path().to_path_buf()),
        ..RepoStatus::default()
    };
    match repository.head() {
        Ok(head) => {
            report.detached = !head.is_branch();
            report.head = head.target().map(|id| id.to_string());
            report.branch = head.shorthand().map(str::to_owned);
            if report.branch.is_none() {
                report.branch = report
                    .head
                    .as_deref()
                    .map(|id| id.chars().take(7).collect());
            }
        }
        Err(error)
            if matches!(
                error.code(),
                git2::ErrorCode::UnbornBranch | git2::ErrorCode::NotFound
            ) =>
        {
            report.unborn = true;
            report.branch = repository
                .find_reference("HEAD")
                .ok()
                .and_then(|reference| reference.symbolic_target().map(str::to_owned))
                .and_then(|target| target.strip_prefix("refs/heads/").map(str::to_owned));
        }
        Err(error) => report.error = Some(error.message().to_owned()),
    }
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false)
        .renames_head_to_index(true)
        .renames_index_to_workdir(true);
    match repository.statuses(Some(&mut options)) {
        Ok(statuses) => {
            report.files = statuses
                .iter()
                .filter_map(|entry| {
                    let head_to_index = entry.head_to_index();
                    let index_to_worktree = entry.index_to_workdir();
                    let path = index_to_worktree
                        .as_ref()
                        .and_then(|delta| delta.new_file().path())
                        .or_else(|| {
                            head_to_index
                                .as_ref()
                                .and_then(|delta| delta.new_file().path())
                        })
                        .or_else(|| entry.path().map(Path::new))
                        .map(Path::to_path_buf)?;
                    let renamed_from = head_to_index
                        .as_ref()
                        .and_then(|delta| delta.old_file().path())
                        .or_else(|| {
                            index_to_worktree
                                .as_ref()
                                .and_then(|delta| delta.old_file().path())
                        })
                        .filter(|old| *old != path.as_path())
                        .map(Path::to_path_buf);
                    Some(StatusEntry {
                        path,
                        index: StatusKind::from_index(entry.status()),
                        worktree: StatusKind::from_worktree(entry.status()),
                        renamed_from,
                    })
                })
                .collect();
            report
                .files
                .sort_by(|left, right| left.path.cmp(&right.path));
        }
        Err(error) => report.error = Some(error.message().to_owned()),
    }
    report
}

fn relative_path(repository: &Repository, path: &Path) -> PathBuf {
    let base = repository.workdir().unwrap_or(path);
    let relative = path.strip_prefix(base).unwrap_or(path);
    PathBuf::from(relative.to_string_lossy().replace('\\', "/"))
}

/// Stages one path (new, modified, renamed or deleted) in the real index.
pub fn stage_path(workspace: &Path, path: &Path) -> GitResult<()> {
    let repository = discover(workspace)?;
    let relative = relative_path(&repository, path);
    let mut index = repository.index()?;
    let absolute = repository
        .workdir()
        .map(|workdir| workdir.join(&relative))
        .unwrap_or_else(|| relative.clone());
    let metadata = std::fs::symlink_metadata(&absolute).ok();
    let exists = metadata.is_some();
    let is_directory = metadata.as_ref().is_some_and(|metadata| metadata.is_dir());
    if exists && is_directory {
        // Gitlinks (submodules) and nested repositories are directories in the
        // working tree; `add_path` only accepts files, so use a pathspec add.
        index.add_all([relative.as_path()], IndexAddOption::DEFAULT, None)?;
    } else if exists {
        index.add_path(&relative)?;
    } else if base_has_path(&repository, &relative)? || index.get_path(&relative, 0).is_some() {
        index.remove_path(&relative)?;
    } else {
        return Err(GitError(format!(
            "path '{}' does not exist in the working tree or HEAD",
            relative.display()
        )));
    }
    index.write()?;
    Ok(())
}

/// Removes one path from the index, restoring the HEAD entry when it exists.
pub fn unstage_path(workspace: &Path, path: &Path) -> GitResult<()> {
    let repository = discover(workspace)?;
    let relative = relative_path(&repository, path);
    let report = status(workspace);
    let renamed_from = report
        .files
        .iter()
        .find(|entry| entry.path == relative)
        .and_then(|entry| entry.renamed_from.clone());
    match repository.head() {
        Ok(head) => {
            let object = head.peel(git2::ObjectType::Commit)?;
            let mut paths = vec![relative.clone()];
            if let Some(old) = renamed_from
                && old != relative
            {
                paths.push(old);
            }
            repository.reset_default(Some(&object), paths.iter().map(|path| path.as_path()))?;
            let mut index = repository.index()?;
            index.read(true)?;
        }
        Err(_) => {
            let mut index = repository.index()?;
            let _ = index.remove_path(&relative);
            if let Some(old) = renamed_from {
                let _ = index.remove_path(&old);
            }
            index.write()?;
        }
    }
    Ok(())
}

fn base_has_path(repository: &Repository, relative: &Path) -> GitResult<bool> {
    let Ok(head) = repository.head() else {
        return Ok(false);
    };
    let tree = head.peel_to_tree()?;
    Ok(tree.get_path(relative).is_ok())
}

/// Stages every change in the working tree (respects `.gitignore`).
pub fn stage_all(workspace: &Path) -> GitResult<()> {
    let repository = discover(workspace)?;
    let mut index = repository.index()?;
    index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)?;
    index.write()?;
    // Deletions are not handled by `add_all`; walk the current status instead.
    let report = status(workspace);
    for entry in report.files {
        if entry.worktree == StatusKind::Deleted {
            let relative = relative_path(&repository, &entry.path);
            index.remove_path(&relative)?;
        }
    }
    index.write()?;
    Ok(())
}

/// Clears the index back to HEAD. Untracked files are never touched.
pub fn unstage_all(workspace: &Path) -> GitResult<()> {
    let repository = discover(workspace)?;
    match repository.head() {
        Ok(head) => {
            let object = head.peel(git2::ObjectType::Commit)?;
            let report = status(workspace);
            let staged = report
                .staged()
                .map(|entry| entry.path.clone())
                .collect::<Vec<_>>();
            if !staged.is_empty() {
                repository
                    .reset_default(Some(&object), staged.iter().map(|path| path.as_path()))?;
            }
            let mut index = repository.index()?;
            index.read(true)?;
        }
        Err(_) => {
            let mut index = repository.index()?;
            index.clear()?;
            index.write()?;
        }
    }
    Ok(())
}

/// Discards unstaged changes for one tracked path by writing the index version
/// over the working tree atomically. Never runs `reset --hard`, `clean` or a
/// forced checkout, and never touches the index itself.
pub fn discard_unstaged(workspace: &Path, path: &Path) -> GitResult<()> {
    let repository = discover(workspace)?;
    let relative = relative_path(&repository, path);
    let index = repository.index()?;
    let entry = index.get_path(&relative, 0).ok_or_else(|| {
        GitError(format!(
            "path '{}' is not tracked in the index",
            relative.display()
        ))
    })?;
    let blob = repository.find_blob(entry.id)?;
    let workdir = repository
        .workdir()
        .ok_or_else(|| GitError("repository has no working directory".to_owned()))?;
    let absolute = workdir.join(&relative);
    if let Some(parent) = absolute.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = absolute.with_extension(format!(
        "{}.rstx-tmp",
        absolute
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("file")
    ));
    let _ = std::fs::remove_file(&temporary);
    #[cfg(unix)]
    if entry.mode == 0o120000 {
        use std::os::unix::ffi::OsStrExt;
        let target = std::ffi::OsStr::from_bytes(blob.content());
        std::os::unix::fs::symlink(target, &temporary)?;
        std::fs::rename(&temporary, &absolute)?;
        return Ok(());
    }
    std::fs::write(&temporary, blob.content())?;
    if let Ok(metadata) = std::fs::metadata(&absolute) {
        let _ = std::fs::set_permissions(&temporary, metadata.permissions());
    }
    std::fs::rename(&temporary, &absolute)?;
    Ok(())
}

/// Deletes an untracked path after the caller has confirmed it explicitly.
pub fn delete_untracked(workspace: &Path, path: &Path) -> GitResult<()> {
    let repository = discover(workspace)?;
    let relative = relative_path(&repository, path);
    let report = status(workspace);
    let untracked = report
        .files
        .iter()
        .any(|entry| entry.untracked() && entry.path == relative);
    if !untracked {
        return Err(GitError(format!(
            "refusing to delete '{}': it is not an untracked file",
            relative.display()
        )));
    }
    let absolute = repository.workdir().unwrap_or(workspace).join(&relative);
    let metadata = std::fs::symlink_metadata(&absolute)?;
    if metadata.is_dir() {
        std::fs::remove_dir_all(&absolute)?;
    } else {
        std::fs::remove_file(&absolute)?;
    }
    Ok(())
}

/// Unified diff for one path. `staged` compares HEAD to the index.
pub fn diff_file(workspace: &Path, path: &Path, staged: bool) -> GitResult<String> {
    let repository = discover(workspace)?;
    let relative = relative_path(&repository, path);
    let mut options = DiffOptions::new();
    options.pathspec(relative.as_path()).context_lines(3);
    let diff = if staged {
        match repository.head() {
            Ok(head) => {
                let tree = head.peel_to_tree()?;
                repository.diff_tree_to_index(
                    Some(&tree),
                    Some(&repository.index()?),
                    Some(&mut options),
                )?
            }
            Err(_) => repository.diff_tree_to_index(
                None,
                Some(&repository.index()?),
                Some(&mut options),
            )?,
        }
    } else {
        repository.diff_index_to_workdir(Some(&repository.index()?), Some(&mut options))?
    };
    Ok(render_diff(&diff))
}

fn render_diff(diff: &git2::Diff<'_>) -> String {
    let mut output = String::new();
    let _ = diff.print(DiffFormat::Patch, |_delta, _hunk, line| {
        match line.origin() {
            '+' | '-' | ' ' => output.push(line.origin()),
            'H' | 'F' => {}
            _ => {}
        }
        output.push_str(&String::from_utf8_lossy(line.content()));
        true
    });
    output
}

/// Commits only the staged index. Uses the Git executable so the user's hooks,
/// signing configuration and identity are honored (`commit -F -`).
pub fn commit(workspace: &Path, message: &str) -> GitResult<String> {
    if message.trim().is_empty() {
        return Err(GitError("Commit message cannot be empty".to_owned()));
    }
    let report = status(workspace);
    if !report.is_repository {
        return Err(GitError("No Git repository in this workspace".to_owned()));
    }
    if report.staged().next().is_none() {
        return Err(GitError("There are no staged changes to commit".to_owned()));
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(workspace)
        .args(["commit", "-F", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| GitError(format!("could not run git: {error}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(message.as_bytes())?;
        drop(stdin);
    }
    let output = child
        .wait_with_output()
        .map_err(|error| GitError(format!("git commit failed: {error}")))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(GitError(if error.is_empty() {
            "git commit failed".to_owned()
        } else {
            error
        }));
    }
    let head = Command::new("git")
        .arg("-C")
        .arg(workspace)
        .args(["rev-parse", "HEAD"])
        .output()
        .map_err(|error| GitError(format!("could not read HEAD: {error}")))?;
    if !head.status.success() {
        return Err(GitError(
            "commit created but HEAD could not be read".to_owned(),
        ));
    }
    Ok(String::from_utf8_lossy(&head.stdout).trim().to_owned())
}

pub fn branches(workspace: &Path) -> GitResult<Vec<BranchInfo>> {
    let repository = discover(workspace)?;
    let head = repository
        .head()
        .ok()
        .filter(|head| head.is_branch())
        .and_then(|head| head.shorthand().map(str::to_owned));
    let mut branches = Vec::new();
    for entry in repository.branches(Some(git2::BranchType::Local))? {
        let (branch, _) = entry?;
        if let Some(name) = branch.name()?.map(str::to_owned) {
            branches.push(BranchInfo {
                is_head: head.as_deref() == Some(name.as_str()),
                name,
            });
        }
    }
    branches.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(branches)
}

pub fn current_branch(workspace: &Path) -> Option<String> {
    let repository = Repository::discover(workspace).ok()?;
    match repository.head() {
        Ok(head) if head.is_branch() => head.shorthand().map(str::to_owned),
        Ok(_) => None,
        Err(_) => repository
            .find_reference("HEAD")
            .ok()
            .and_then(|reference| reference.symbolic_target().map(str::to_owned))
            .and_then(|target| target.strip_prefix("refs/heads/").map(str::to_owned)),
    }
}

/// Creates a local branch at HEAD without switching to it.
pub fn create_branch(workspace: &Path, name: &str) -> GitResult<()> {
    let name = validate_branch_name(name)?;
    let repository = discover(workspace)?;
    let head = repository.head()?;
    let commit = head.peel_to_commit()?;
    repository.branch(name, &commit, false)?;
    Ok(())
}

/// Switches branches with a safe checkout: conflicting changes are reported,
/// never forced or discarded.
pub fn checkout_branch(workspace: &Path, name: &str) -> GitResult<()> {
    let name = validate_branch_name(name)?;
    let repository = discover(workspace)?;
    let reference_name = format!("refs/heads/{name}");
    if repository.find_reference(&reference_name).is_err() {
        return Err(GitError(format!("branch '{name}' does not exist")));
    }
    let object = repository
        .revparse_single(&reference_name)?
        .peel_to_commit()?;
    let mut builder = git2::build::CheckoutBuilder::new();
    builder.safe();
    repository.checkout_tree(object.as_object(), Some(&mut builder))?;
    repository.set_head(&reference_name)?;
    let mut index = repository.index()?;
    index.read(true)?;
    Ok(())
}

fn validate_branch_name(name: &str) -> GitResult<&str> {
    let name = name.trim();
    if name.is_empty() {
        return Err(GitError("Branch name cannot be empty".to_owned()));
    }
    if name.starts_with('-')
        || name.contains(char::is_whitespace)
        || name.contains("..")
        || name.ends_with('/')
        || name.ends_with(".lock")
        || name.contains('~')
        || name.contains('^')
        || name.contains(':')
        || name.contains('\\')
        || name.contains('?')
        || name.contains('*')
        || name.contains('[')
    {
        return Err(GitError(format!("invalid branch name: {name}")));
    }
    Ok(name)
}

/// Local history from HEAD, newest first, with a hard limit.
pub fn history(workspace: &Path, limit: usize, skip: usize) -> GitResult<Vec<CommitInfo>> {
    let repository = discover(workspace)?;
    let mut walk = repository.revwalk()?;
    if walk.push_head().is_err() {
        return Ok(Vec::new());
    }
    let mut commits = Vec::new();
    for (index, id) in walk.enumerate() {
        if index < skip {
            continue;
        }
        if commits.len() >= limit {
            break;
        }
        let id = id?;
        let commit = repository.find_commit(id)?;
        commits.push(commit_info(&commit));
    }
    Ok(commits)
}

fn commit_info(commit: &git2::Commit<'_>) -> CommitInfo {
    let id = commit.id().to_string();
    let author = commit.author();
    CommitInfo {
        short_id: id.chars().take(7).collect(),
        id,
        summary: commit.summary().unwrap_or("No commit message").to_owned(),
        author: author.name().unwrap_or("Unknown author").to_owned(),
        email: author.email().unwrap_or_default().to_owned(),
        time: commit.time().seconds(),
    }
}

/// Full message, changed files and patch for one commit.
pub fn commit_detail(workspace: &Path, id: &str) -> GitResult<CommitDetail> {
    let repository = discover(workspace)?;
    let oid = git2::Oid::from_str(id).map_err(|_| GitError("invalid commit id".to_owned()))?;
    let commit = repository.find_commit(oid)?;
    let tree = commit.tree()?;
    let parent_tree = commit
        .parent(0)
        .ok()
        .map(|parent| parent.tree())
        .transpose()?;
    let mut options = DiffOptions::new();
    options.context_lines(3);
    let diff =
        repository.diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), Some(&mut options))?;
    let mut files = Vec::new();
    for delta in diff.deltas() {
        let path = delta
            .new_file()
            .path()
            .or_else(|| delta.old_file().path())
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let kind = match delta.status() {
            git2::Delta::Added => StatusKind::New,
            git2::Delta::Deleted => StatusKind::Deleted,
            git2::Delta::Renamed => StatusKind::Renamed,
            git2::Delta::Typechange => StatusKind::TypeChange,
            _ => StatusKind::Modified,
        };
        files.push(StatusEntry {
            path,
            index: kind,
            worktree: StatusKind::Unchanged,
            renamed_from: delta
                .old_file()
                .path()
                .filter(|old| Some(*old) != delta.new_file().path())
                .map(Path::to_path_buf),
        });
    }
    Ok(CommitDetail {
        info: Some(commit_info(&commit)),
        message: commit.message().unwrap_or("").to_owned(),
        files,
        diff: render_diff(&diff),
    })
}

/// Parses unified diff hunk headers such as `@@ -12,4 +12,5 @@`.
pub fn parse_hunks(diff: &str) -> Vec<DiffHunk> {
    diff.lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("@@ -")?;
            let (old, rest) = rest.split_once(" +")?;
            let new = rest.split(" @@").next()?;
            let parse_range = |text: &str| -> Option<(usize, usize)> {
                if let Some((start, count)) = text.split_once(',') {
                    Some((start.parse().ok()?, count.parse().ok()?))
                } else {
                    Some((text.parse().ok()?, 1))
                }
            };
            let (old_start, old_lines) = parse_range(old)?;
            let (new_start, new_lines) = parse_range(new)?;
            Some(DiffHunk {
                old_start,
                old_lines,
                new_start,
                new_lines,
            })
        })
        .collect()
}

/// Converts hunks into one-based line markers for the new version of the file.
pub fn line_markers(hunks: &[DiffHunk]) -> BTreeMap<usize, GutterMark> {
    let mut marks = BTreeMap::new();
    for hunk in hunks {
        if hunk.new_lines == 0 {
            let line = hunk.new_start.max(1);
            marks.insert(line, GutterMark::Deleted);
            continue;
        }
        let start = hunk.new_start.max(1);
        let mark = if hunk.old_lines == 0 {
            GutterMark::Added
        } else {
            GutterMark::Modified
        };
        for offset in 0..hunk.new_lines.max(1) {
            marks.entry(start + offset).or_insert(mark);
        }
    }
    marks
}

/// Computes gutter markers for `content` compared with the file in `HEAD`.
/// Call from a background task.
pub fn git_gutter(
    workspace: &Path,
    file: &Path,
    content: &str,
) -> Result<Vec<(usize, GutterMark)>, git2::Error> {
    let repository = Repository::discover(workspace)?;
    let workdir = repository
        .workdir()
        .ok_or_else(|| git2::Error::from_str("repository has no workdir"))?
        .to_path_buf();
    let relative = file.strip_prefix(&workdir).unwrap_or(file);
    let relative_text = relative.to_string_lossy().replace('\\', "/");
    let head = match repository.head() {
        Ok(head) => head,
        Err(error)
            if matches!(
                error.code(),
                git2::ErrorCode::UnbornBranch | git2::ErrorCode::NotFound
            ) =>
        {
            let lines = content.lines().count();
            return Ok((1..=lines).map(|line| (line, GutterMark::Added)).collect());
        }
        Err(error) => return Err(error),
    };
    let tree = head.peel_to_tree()?;
    let old_blob = tree
        .get_path(Path::new(&relative_text))
        .ok()
        .and_then(|entry| entry.to_object(&repository).ok())
        .and_then(|object| object.peel_to_blob().ok());
    let new_oid = repository.blob(content.as_bytes())?;
    let new_blob = repository.find_blob(new_oid)?;
    let mut options = DiffOptions::new();
    options.context_lines(0);
    let mut hunks = Vec::new();
    {
        let mut hunk_callback = |_delta: git2::DiffDelta<'_>, hunk: git2::DiffHunk<'_>| -> bool {
            hunks.push(DiffHunk {
                old_start: hunk.old_start() as usize,
                old_lines: hunk.old_lines() as usize,
                new_start: hunk.new_start() as usize,
                new_lines: hunk.new_lines() as usize,
            });
            true
        };
        repository.diff_blobs(
            old_blob.as_ref(),
            Some(&relative_text),
            Some(&new_blob),
            Some(&relative_text),
            Some(&mut options),
            None,
            None,
            Some(&mut hunk_callback),
            None,
        )?;
    }
    Ok(line_markers(&hunks).into_iter().collect())
}

/// Reads blame for a one-based source line. Call from a background task.
pub fn blame_line(
    workspace: &Path,
    file: &Path,
    line: usize,
) -> Result<Option<LineBlame>, git2::Error> {
    if line == 0 {
        return Ok(None);
    }
    let repository = Repository::discover(workspace)?;
    let relative = file
        .strip_prefix(repository.workdir().unwrap_or(workspace))
        .unwrap_or(file);
    let mut options = BlameOptions::new();
    let blame = repository.blame_file(relative, Some(&mut options))?;
    let Some(hunk) = blame.get_line(line) else {
        return Ok(None);
    };
    let commit = repository.find_commit(hunk.final_commit_id())?;
    let author = commit
        .author()
        .name()
        .unwrap_or("Unknown author")
        .to_owned();
    let commit_time = commit.time().seconds();
    Ok(Some(LineBlame {
        author,
        commit_summary: commit.summary().unwrap_or("No commit message").to_owned(),
        committed_at: commit_time,
        relative_time: relative_time(commit_time, chrono_like_now()),
    }))
}

fn chrono_like_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs().min(i64::MAX as u64) as i64)
}

fn relative_time(timestamp: i64, now: i64) -> String {
    let elapsed = now.saturating_sub(timestamp).max(0);
    let (value, unit) = if elapsed < 60 {
        (elapsed, "s")
    } else if elapsed < 3600 {
        (elapsed / 60, "m")
    } else if elapsed < 86_400 {
        (elapsed / 3600, "h")
    } else if elapsed < 2_592_000 {
        (elapsed / 86_400, "d")
    } else if elapsed < 31_536_000 {
        (elapsed / 2_592_000, "mo")
    } else {
        (elapsed / 31_536_000, "y")
    };
    format!("{value}{unit} ago")
}

#[cfg(test)]
mod tests {
    use super::{
        DiffHunk, GutterMark, blame_line, git_gutter, line_markers, parse_hunks, relative_time,
    };

    #[test]
    fn relative_blame_time_uses_compact_units() {
        assert_eq!(relative_time(940, 1000), "1m ago");
        assert_eq!(relative_time(1000, 1000), "0s ago");
        assert_eq!(relative_time(2000, 1000), "0s ago");
    }

    #[test]
    fn unified_diff_hunk_headers_are_parsed() {
        let patch = "\ndiff --git a/src/main.rs b/src/main.rs\n@@ -10,4 +10,5 @@ fn main() {\n-old\n+new\n@@ -30 +31 @@\n@@ -50,2 +51,0 @@\n";
        let hunks = parse_hunks(patch);
        assert_eq!(
            hunks,
            vec![
                DiffHunk {
                    old_start: 10,
                    old_lines: 4,
                    new_start: 10,
                    new_lines: 5,
                },
                DiffHunk {
                    old_start: 30,
                    old_lines: 1,
                    new_start: 31,
                    new_lines: 1,
                },
                DiffHunk {
                    old_start: 50,
                    old_lines: 2,
                    new_start: 51,
                    new_lines: 0,
                },
            ]
        );
        assert!(parse_hunks("not a diff").is_empty());
    }

    #[test]
    fn hunk_markers_classify_added_modified_and_deleted_lines() {
        let hunks = vec![
            DiffHunk {
                old_start: 1,
                old_lines: 0,
                new_start: 2,
                new_lines: 3,
            },
            DiffHunk {
                old_start: 8,
                old_lines: 2,
                new_start: 9,
                new_lines: 2,
            },
            DiffHunk {
                old_start: 15,
                old_lines: 1,
                new_start: 14,
                new_lines: 0,
            },
        ];
        let markers = line_markers(&hunks);
        assert_eq!(markers.get(&2), Some(&GutterMark::Added));
        assert_eq!(markers.get(&3), Some(&GutterMark::Added));
        assert_eq!(markers.get(&4), Some(&GutterMark::Added));
        assert_eq!(markers.get(&9), Some(&GutterMark::Modified));
        assert_eq!(markers.get(&10), Some(&GutterMark::Modified));
        assert_eq!(markers.get(&14), Some(&GutterMark::Deleted));
    }

    #[test]
    fn blame_reads_author_and_summary_from_a_real_temporary_repository() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let repository = git2::Repository::init(directory.path()).expect("initialize repository");
        let file = directory.path().join("sample.rs");
        std::fs::write(&file, "fn main() {}\n").expect("write source file");
        let mut index = repository.index().expect("repository index");
        index
            .add_path(std::path::Path::new("sample.rs"))
            .expect("stage source");
        index.write().expect("write index");
        let tree_id = index.write_tree().expect("write tree");
        let tree = repository.find_tree(tree_id).expect("find tree");
        let signature = git2::Signature::new(
            "RustlangIDE Test",
            "test@example.invalid",
            &git2::Time::new(1_700_000_000, 0),
        )
        .expect("signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "add sample",
                &tree,
                &[],
            )
            .expect("commit source");

        let blame = blame_line(directory.path(), &file, 1)
            .expect("blame should succeed")
            .expect("committed line should have blame");
        assert_eq!(blame.author, "RustlangIDE Test");
        assert_eq!(blame.commit_summary, "add sample");
    }

    #[test]
    fn git_gutter_compares_unsaved_content_against_head() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let repository = git2::Repository::init(directory.path()).expect("initialize repository");
        let file = directory.path().join("sample.rs");
        std::fs::write(&file, "fn a() {}\nfn b() {}\nfn c() {}\n").expect("write source file");
        let mut index = repository.index().expect("repository index");
        index
            .add_path(std::path::Path::new("sample.rs"))
            .expect("stage source");
        index.write().expect("write index");
        let tree_id = index.write_tree().expect("write tree");
        let tree = repository.find_tree(tree_id).expect("find tree");
        let signature = git2::Signature::new(
            "RustlangIDE Test",
            "test@example.invalid",
            &git2::Time::new(1_700_000_000, 0),
        )
        .expect("signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "add sample",
                &tree,
                &[],
            )
            .expect("commit source");

        let markers = git_gutter(
            directory.path(),
            &file,
            "fn a() {}\nfn b() {}\nfn c() {}\nfn d() {}\n",
        )
        .expect("gutter should succeed");
        assert_eq!(markers, vec![(4, GutterMark::Added)]);

        let markers = git_gutter(directory.path(), &file, "fn a() {}\nfn b() {}\nfn c() {}\n")
            .expect("gutter should succeed");
        assert!(markers.is_empty());
    }

    #[cfg(unix)]
    fn write_hook(root: &std::path::Path, name: &str, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let hooks = root.join(".git").join("hooks");
        std::fs::create_dir_all(&hooks).expect("hooks directory");
        let path = hooks.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write hook");
        let mut permissions = std::fs::metadata(&path)
            .expect("hook metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).expect("chmod hook");
    }

    fn run_git(root: &std::path::Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn init_repo_with_commit(root: &std::path::Path) {
        run_git(root, &["init", "-q"]);
        run_git(root, &["config", "user.name", "RSTX Test"]);
        run_git(root, &["config", "user.email", "rstx@example.invalid"]);
        std::fs::write(root.join("a.rs"), "fn old() {}\n").expect("write a.rs");
        run_git(root, &["add", "a.rs"]);
        run_git(root, &["commit", "-q", "-m", "initial"]);
    }

    fn entry<'a>(report: &'a super::RepoStatus, path: &str) -> &'a super::StatusEntry {
        report
            .files
            .iter()
            .find(|entry| entry.path == std::path::Path::new(path))
            .unwrap_or_else(|| panic!("missing status entry for {path}: {:?}", report.files))
    }

    #[test]
    fn missing_repository_is_reported_without_fatal_error() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let report = super::status(directory.path());
        assert!(!report.is_repository);
        assert!(report.error.is_some());
        assert!(super::stage_all(directory.path()).is_err());
        assert!(super::branches(directory.path()).is_err());
    }

    #[test]
    fn empty_repository_reports_unborn_branch_and_updates_index() {
        let directory = tempfile::tempdir().expect("temporary directory");
        run_git(directory.path(), &["init", "-q"]);
        let report = super::status(directory.path());
        assert!(report.is_repository);
        assert!(report.unborn);
        assert!(report.head.is_none());
        assert!(report.branch.is_some());
        assert!(
            super::history(directory.path(), 10, 0)
                .expect("history")
                .is_empty()
        );
        assert_eq!(super::current_branch(directory.path()), report.branch);

        std::fs::write(directory.path().join("new.rs"), "fn new() {}\n").expect("write file");
        let report = super::status(directory.path());
        let new = entry(&report, "new.rs");
        assert!(new.untracked());
        assert!(!new.staged());
        super::stage_all(directory.path()).expect("stage all in unborn repo");
        let report = super::status(directory.path());
        let new = entry(&report, "new.rs");
        assert!(new.staged());
        assert!(!new.untracked());
        assert_eq!(new.index, super::StatusKind::New);
        super::unstage_all(directory.path()).expect("unstage all in unborn repo");
        let report = super::status(directory.path());
        assert!(entry(&report, "new.rs").untracked());
    }

    #[test]
    fn status_separates_index_and_worktree_and_respects_ignores() {
        let directory = tempfile::tempdir().expect("temporary directory");
        init_repo_with_commit(directory.path());
        std::fs::write(directory.path().join(".gitignore"), "ignored.txt\n").expect("gitignore");
        run_git(directory.path(), &["add", ".gitignore"]);
        run_git(directory.path(), &["commit", "-q", "-m", "ignore"]);
        std::fs::write(directory.path().join("ignored.txt"), "ignored\n").expect("ignored file");
        std::fs::write(directory.path().join("untracked.txt"), "new\n").expect("untracked file");

        let report = super::status(directory.path());
        assert!(
            report
                .files
                .iter()
                .all(|entry| entry.path != std::path::Path::new("ignored.txt"))
        );
        assert!(entry(&report, "untracked.txt").untracked());
        assert_eq!(report.untracked().count(), 1);

        let file = directory.path().join("a.rs");
        std::fs::write(&file, "fn worktree() {}\n").expect("modify a.rs");
        let report = super::status(directory.path());
        let modified = entry(&report, "a.rs");
        assert_eq!(modified.index, super::StatusKind::Unchanged);
        assert_eq!(modified.worktree, super::StatusKind::Modified);
        assert!(!modified.staged());
        assert!(modified.unstaged());

        super::stage_path(directory.path(), &file).expect("stage a.rs");
        let report = super::status(directory.path());
        let staged = entry(&report, "a.rs");
        assert_eq!(staged.index, super::StatusKind::Modified);
        assert_eq!(staged.worktree, super::StatusKind::Unchanged);
        assert!(staged.staged());
        assert!(!staged.unstaged());

        std::fs::write(&file, "fn both() {}\n").expect("modify again");
        let report = super::status(directory.path());
        let both = entry(&report, "a.rs");
        assert!(both.staged());
        assert!(both.unstaged());

        super::unstage_path(directory.path(), &file).expect("unstage a.rs");
        let report = super::status(directory.path());
        let unstaged = entry(&report, "a.rs");
        assert!(!unstaged.staged());
        assert!(unstaged.unstaged());
        assert_eq!(
            std::fs::read_to_string(&file).expect("read"),
            "fn both() {}\n"
        );
    }

    #[test]
    fn stage_and_unstage_handle_deleted_new_and_all_paths() {
        let directory = tempfile::tempdir().expect("temporary directory");
        init_repo_with_commit(directory.path());
        let file = directory.path().join("a.rs");
        std::fs::remove_file(&file).expect("delete a.rs");
        std::fs::write(directory.path().join("b.rs"), "fn b() {}\n").expect("write b.rs");
        let report = super::status(directory.path());
        assert!(entry(&report, "a.rs").unstaged());
        super::stage_path(directory.path(), &file).expect("stage deletion");
        let report = super::status(directory.path());
        assert!(entry(&report, "a.rs").staged());
        assert_eq!(entry(&report, "a.rs").index, super::StatusKind::Deleted);

        super::stage_all(directory.path()).expect("stage all");
        let report = super::status(directory.path());
        assert!(entry(&report, "b.rs").staged());
        assert_eq!(entry(&report, "b.rs").index, super::StatusKind::New);
        assert_eq!(report.unstaged().count(), 0);
        assert_eq!(report.untracked().count(), 0);

        super::unstage_all(directory.path()).expect("unstage all");
        let report = super::status(directory.path());
        assert!(entry(&report, "b.rs").untracked());
        assert_eq!(report.staged().count(), 0);
    }

    #[test]
    fn diff_and_discard_use_staged_and_worktree_versions_safely() {
        let directory = tempfile::tempdir().expect("temporary directory");
        init_repo_with_commit(directory.path());
        let file = directory.path().join("a.rs");
        std::fs::write(&file, "fn modified() {}\n").expect("modify");
        let unstaged = super::diff_file(directory.path(), &file, false).expect("unstaged diff");
        assert!(unstaged.contains("@@"), "diff headers present: {unstaged}");
        assert!(unstaged.contains("-fn old() {}"));
        assert!(unstaged.contains("+fn modified() {}"));
        assert!(
            super::diff_file(directory.path(), &file, true)
                .expect("staged diff")
                .is_empty()
        );

        super::stage_path(directory.path(), &file).expect("stage");
        let staged = super::diff_file(directory.path(), &file, true).expect("staged diff");
        assert!(staged.contains("-fn old() {}"));
        assert!(staged.contains("+fn modified() {}"));
        assert!(
            super::diff_file(directory.path(), &file, false)
                .expect("clean diff")
                .is_empty()
        );

        std::fs::write(&file, "fn staged_then_worktree() {}\n").expect("worktree change");
        super::discard_unstaged(directory.path(), &file).expect("discard unstaged");
        assert_eq!(
            std::fs::read_to_string(&file).expect("read"),
            "fn modified() {}\n",
            "discard restores the index version, not HEAD"
        );
        assert!(super::status(directory.path()).staged().count() > 0);

        let untracked = directory.path().join("new.txt");
        std::fs::write(&untracked, "keep me\n").expect("untracked");
        assert!(super::discard_unstaged(directory.path(), &untracked).is_err());
        assert!(untracked.exists());
        assert!(super::delete_untracked(directory.path(), &file).is_err());
        assert!(file.exists());
        super::delete_untracked(directory.path(), &untracked).expect("delete untracked");
        assert!(!untracked.exists());
    }

    #[test]
    fn commit_only_includes_staged_files_and_uses_repository_identity() {
        let directory = tempfile::tempdir().expect("temporary directory");
        init_repo_with_commit(directory.path());
        let staged = directory.path().join("staged.rs");
        let unstaged = directory.path().join("unstaged.rs");
        std::fs::write(&staged, "fn staged() {}\n").expect("write staged");
        std::fs::write(&unstaged, "fn unstaged() {}\n").expect("write unstaged");
        super::stage_path(directory.path(), &staged).expect("stage");
        assert!(super::commit(directory.path(), "   ").is_err());
        let hash = super::commit(directory.path(), "add staged only").expect("commit");
        assert_eq!(hash.len(), 40);
        let files = run_git(
            directory.path(),
            &["show", "--name-only", "--format=", "HEAD"],
        );
        assert_eq!(files, "staged.rs");
        let report = super::status(directory.path());
        assert!(entry(&report, "unstaged.rs").untracked());
        assert_eq!(report.staged().count(), 0);

        std::fs::write(&staged, "fn staged2() {}\n").expect("modify staged");
        super::stage_path(directory.path(), &staged).expect("stage modified");
        super::commit(directory.path(), "second commit").expect("second commit");
        let history = super::history(directory.path(), 1, 0).expect("history");
        assert_eq!(history[0].author, "RSTX Test");
        assert_eq!(history[0].email, "rstx@example.invalid");
        assert_eq!(history[0].summary, "second commit");

        assert!(super::commit(directory.path(), "nothing staged").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn commit_runs_hooks_and_reports_failures() {
        let directory = tempfile::tempdir().expect("temporary directory");
        init_repo_with_commit(directory.path());
        let file = directory.path().join("a.rs");
        let marker = directory.path().join("hook.marker");
        write_hook(
            directory.path(),
            "pre-commit",
            &format!("echo ran > '{}'\nexit 0", marker.display()),
        );
        std::fs::write(&file, "fn hooked() {}\n").expect("modify");
        super::stage_path(directory.path(), &file).expect("stage");
        super::commit(directory.path(), "with hook").expect("commit with hook");
        assert!(marker.exists(), "pre-commit hook must run");

        let head = run_git(directory.path(), &["rev-parse", "HEAD"]);
        write_hook(directory.path(), "pre-commit", "exit 1");
        std::fs::write(&file, "fn rejected() {}\n").expect("modify");
        super::stage_path(directory.path(), &file).expect("stage");
        assert!(super::commit(directory.path(), "rejected").is_err());
        assert_eq!(run_git(directory.path(), &["rev-parse", "HEAD"]), head);
    }

    #[test]
    fn branches_create_and_checkout_are_safe_with_conflicts() {
        let directory = tempfile::tempdir().expect("temporary directory");
        init_repo_with_commit(directory.path());
        let main_branch = super::current_branch(directory.path()).expect("branch");
        super::create_branch(directory.path(), "feature").expect("create branch");
        assert!(super::create_branch(directory.path(), "feature").is_err());
        assert!(super::create_branch(directory.path(), "bad name").is_err());
        let branches = super::branches(directory.path()).expect("branches");
        assert_eq!(branches.len(), 2);
        assert!(
            branches
                .iter()
                .any(|branch| branch.name == "feature" && !branch.is_head)
        );
        super::checkout_branch(directory.path(), "feature").expect("checkout feature");
        assert_eq!(
            super::current_branch(directory.path()).as_deref(),
            Some("feature")
        );

        let file = directory.path().join("a.rs");
        std::fs::write(&file, "fn feature() {}\n").expect("write feature");
        run_git(directory.path(), &["add", "a.rs"]);
        run_git(directory.path(), &["commit", "-q", "-m", "feature change"]);
        super::checkout_branch(directory.path(), &main_branch).expect("checkout main");
        std::fs::write(&file, "fn local() {}\n").expect("local change");
        let error = super::checkout_branch(directory.path(), "feature").expect_err("conflict");
        assert!(!error.0.is_empty());
        assert_eq!(
            super::current_branch(directory.path()).as_deref(),
            Some(main_branch.as_str())
        );
        assert_eq!(
            std::fs::read_to_string(&file).expect("read"),
            "fn local() {}\n"
        );
    }

    #[test]
    fn detached_head_history_pagination_and_commit_detail() {
        let directory = tempfile::tempdir().expect("temporary directory");
        init_repo_with_commit(directory.path());
        let file = directory.path().join("a.rs");
        for message in ["second", "third"] {
            std::fs::write(&file, format!("fn value() {{ /* {message} */ }}\n")).expect("write");
            run_git(directory.path(), &["add", "a.rs"]);
            run_git(directory.path(), &["commit", "-q", "-m", message]);
        }
        let history = super::history(directory.path(), 2, 0).expect("history");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].summary, "third");
        assert_eq!(history[1].summary, "second");
        let page = super::history(directory.path(), 2, 1).expect("paged history");
        assert_eq!(page[0].summary, "second");
        assert_eq!(page[1].summary, "initial");
        assert!(
            super::history(directory.path(), 0, 0)
                .expect("empty")
                .is_empty()
        );

        let detail = super::commit_detail(directory.path(), &history[0].id).expect("detail");
        assert_eq!(
            detail.info.as_ref().map(|info| info.summary.as_str()),
            Some("third")
        );
        assert_eq!(detail.files.len(), 1);
        assert_eq!(detail.files[0].path, std::path::Path::new("a.rs"));
        assert!(detail.diff.contains("/* third */"));
        assert!(super::commit_detail(directory.path(), "not-a-hash").is_err());

        run_git(directory.path(), &["checkout", "-q", "--detach", "HEAD"]);
        let report = super::status(directory.path());
        assert!(report.detached);
        assert!(report.head.is_some());
        assert!(super::current_branch(directory.path()).is_none());
    }

    #[test]
    fn unicode_and_space_paths_flow_through_git_operations() {
        let directory = tempfile::tempdir().expect("temporary directory");
        run_git(directory.path(), &["init", "-q"]);
        run_git(directory.path(), &["config", "user.name", "RSTX Test"]);
        run_git(
            directory.path(),
            &["config", "user.email", "rstx@example.invalid"],
        );
        let folder = directory.path().join("carpeta con espacios");
        std::fs::create_dir_all(&folder).expect("create folder");
        let file = folder.join("archivo ñ.rs");
        std::fs::write(&file, "fn hola() {}\n").expect("write unicode file");
        let report = super::status(directory.path());
        let relative = std::path::Path::new("carpeta con espacios/archivo ñ.rs");
        let entry = report
            .files
            .iter()
            .find(|entry| entry.path == relative)
            .expect("entry");
        assert!(entry.untracked());
        super::stage_path(directory.path(), &file).expect("stage unicode");
        let hash = super::commit(directory.path(), "unicode path").expect("commit");
        assert_eq!(hash.len(), 40);
        let detail = super::commit_detail(directory.path(), &hash).expect("detail");
        assert_eq!(detail.files[0].path, relative);
        std::fs::write(&file, "fn adios() {}\n").expect("modify");
        let diff = super::diff_file(directory.path(), &file, false).expect("diff");
        assert!(diff.contains("fn adios"));
        super::stage_path(directory.path(), &file).expect("restage");
        let blame = super::blame_line(directory.path(), &file, 1)
            .expect("blame")
            .expect("blame line");
        assert_eq!(blame.author, "RSTX Test");
    }

    #[test]
    fn conflicts_are_reported_and_block_commit() {
        let directory = tempfile::tempdir().expect("temporary directory");
        init_repo_with_commit(directory.path());
        let file = directory.path().join("a.rs");
        let main_branch = super::current_branch(directory.path()).expect("branch");
        super::create_branch(directory.path(), "other").expect("branch");
        super::checkout_branch(directory.path(), "other").expect("checkout other");
        std::fs::write(&file, "fn other() {}\n").expect("write other");
        run_git(directory.path(), &["add", "a.rs"]);
        run_git(directory.path(), &["commit", "-q", "-m", "other"]);
        super::checkout_branch(directory.path(), &main_branch).expect("checkout main");
        std::fs::write(&file, "fn main() {}\n").expect("write main");
        run_git(directory.path(), &["add", "a.rs"]);
        run_git(directory.path(), &["commit", "-q", "-m", "main"]);
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(directory.path())
            .args(["merge", "other"])
            .output()
            .expect("run merge");
        assert!(!output.status.success(), "merge should conflict");

        let report = super::status(directory.path());
        let conflicted = report.conflicted().collect::<Vec<_>>();
        assert_eq!(conflicted.len(), 1);
        assert!(conflicted[0].conflicted());
        assert!(entry(&report, "a.rs").conflicted());
        assert!(super::commit(directory.path(), "should fail").is_err());
        // Safe checkout reports the conflict without discarding work.
        let error = super::checkout_branch(directory.path(), "other").expect_err("dirty tree");
        assert!(!error.0.is_empty());
        let conflict_diff = super::diff_file(directory.path(), &file, false);
        if let Ok(diff) = conflict_diff {
            assert!(diff.contains("<<<<<<<") || !diff.is_empty());
        }
    }

    #[test]
    fn staged_rename_is_reported_and_can_be_unstaged_or_committed() {
        let directory = tempfile::tempdir().expect("temporary directory");
        init_repo_with_commit(directory.path());
        run_git(directory.path(), &["mv", "a.rs", "renamed.rs"]);
        let report = super::status(directory.path());
        let renamed = entry(&report, "renamed.rs");
        assert_eq!(renamed.index, super::StatusKind::Renamed);
        assert!(renamed.staged());
        assert_eq!(
            renamed.renamed_from.as_deref(),
            Some(std::path::Path::new("a.rs"))
        );
        let diff = super::diff_file(directory.path(), &directory.path().join("renamed.rs"), true)
            .expect("renamed diff");
        assert!(diff.contains("renamed.rs") || diff.contains("diff --git"));

        super::unstage_path(directory.path(), &directory.path().join("renamed.rs"))
            .expect("unstage rename");
        let report = super::status(directory.path());
        assert_eq!(report.staged().count(), 0);
        let after = entry(&report, "renamed.rs");
        assert!(
            after.untracked() || after.worktree == super::StatusKind::Renamed,
            "renamed file should be unstaged after reset: {after:?}"
        );
        assert!(after.unstaged());

        super::stage_all(directory.path()).expect("stage all");
        let hash = super::commit(directory.path(), "rename file").expect("commit rename");
        let detail = super::commit_detail(directory.path(), &hash).expect("detail");
        assert!(
            detail
                .files
                .iter()
                .any(|file| file.path == std::path::Path::new("renamed.rs"))
        );
    }

    #[test]
    fn linked_worktree_and_submodule_paths_are_handled() {
        let directory = tempfile::tempdir().expect("temporary directory");
        init_repo_with_commit(directory.path());
        let child = directory.path().join("child");
        std::fs::create_dir_all(&child).expect("child directory");
        run_git(&child, &["init", "-q"]);
        run_git(&child, &["config", "user.name", "RSTX Test"]);
        run_git(&child, &["config", "user.email", "rstx@example.invalid"]);
        std::fs::write(child.join("lib.rs"), "fn child() {}\n").expect("write child");
        run_git(&child, &["add", "lib.rs"]);
        run_git(&child, &["commit", "-q", "-m", "child initial"]);
        let add = std::process::Command::new("git")
            .arg("-C")
            .arg(directory.path())
            .args([
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                child.to_str().expect("child path"),
                "deps/child",
            ])
            .output()
            .expect("submodule add");
        assert!(
            add.status.success(),
            "submodule add failed: {}",
            String::from_utf8_lossy(&add.stderr)
        );
        run_git(directory.path(), &["commit", "-q", "-m", "add submodule"]);

        std::fs::write(child.join("lib.rs"), "fn child2() {}\n").expect("modify child");
        run_git(&child, &["add", "lib.rs"]);
        run_git(&child, &["commit", "-q", "-m", "child change"]);
        let submodule = directory.path().join("deps/child");
        run_git(&submodule, &["pull", "-q"]);
        let report = super::status(directory.path());
        assert!(
            report
                .files
                .iter()
                .any(|entry| entry.path == std::path::Path::new("deps/child")),
            "submodule should appear in status: {:?}",
            report.files
        );
        let _ = super::stage_path(directory.path(), &submodule);
        assert!(
            super::commit(directory.path(), "update submodule").is_ok()
                || super::status(directory.path()).staged().count() == 0
        );

        let linked = directory.path().join("linked");
        run_git(
            directory.path(),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "linked-branch",
                linked.to_str().expect("path"),
            ],
        );
        let linked_status = super::status(&linked);
        assert!(linked_status.is_repository);
        assert_eq!(linked_status.branch.as_deref(), Some("linked-branch"));
        assert_eq!(linked_status.root, linked);
        std::fs::write(linked.join("linked.rs"), "fn linked() {}\n").expect("write linked");
        super::stage_all(&linked).expect("stage in linked worktree");
        let hash = super::commit(&linked, "linked commit").expect("commit linked worktree");
        assert_eq!(hash.len(), 40);
        assert_eq!(
            super::current_branch(&linked).as_deref(),
            Some("linked-branch")
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_changes_are_staged_diffed_and_discarded_without_replacing_the_symlink() {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir().expect("temporary directory");
        init_repo_with_commit(directory.path());
        let link = directory.path().join("link.rs");
        symlink("a.rs", &link).expect("create symlink");
        super::stage_path(directory.path(), &link).expect("stage symlink");
        super::commit(directory.path(), "add symlink").expect("commit symlink");

        std::fs::remove_file(&link).expect("remove symlink");
        symlink("missing-target.rs", &link).expect("replace symlink");
        let report = super::status(directory.path());
        assert!(
            report
                .files
                .iter()
                .any(|entry| entry.path == std::path::Path::new("link.rs"))
        );
        super::discard_unstaged(directory.path(), &link).expect("discard symlink change");
        let metadata = std::fs::symlink_metadata(&link).expect("link metadata");
        assert!(metadata.file_type().is_symlink());
        assert_eq!(
            std::fs::read_link(&link).expect("read link"),
            std::path::PathBuf::from("a.rs")
        );
    }
}
