use std::collections::BTreeMap;
use std::path::Path;

use git2::{BlameOptions, DiffOptions, Repository};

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
        let patch = "\
diff --git a/src/main.rs b/src/main.rs
@@ -10,4 +10,5 @@ fn main() {
-old
+new
@@ -30 +31 @@
@@ -50,2 +51,0 @@
";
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
}
