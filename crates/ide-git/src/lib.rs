use std::path::Path;

use git2::{BlameOptions, Repository};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LineBlame {
    pub author: String,
    pub commit_summary: String,
    pub committed_at: i64,
    pub relative_time: String,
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
    use super::{blame_line, relative_time};

    #[test]
    fn relative_blame_time_uses_compact_units() {
        assert_eq!(relative_time(940, 1000), "1m ago");
        assert_eq!(relative_time(1000, 1000), "0s ago");
        assert_eq!(relative_time(2000, 1000), "0s ago");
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
}
