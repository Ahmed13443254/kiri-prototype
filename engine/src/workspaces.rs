// Worktree isolation: git worktree add / remove, used by the Agent tool and by
// EnterWorktree / ExitWorktree.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
    pub repo: PathBuf,
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    crate::exec::shell::apply_safe_env_std(&mut cmd);
    let out = cmd
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .context("git not available")?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn is_repo(dir: &Path) -> bool {
    git(dir, &["rev-parse", "--is-inside-work-tree"])
        .map(|o| o == "true")
        .unwrap_or(false)
}

/// Create a worktree next to the repository, on a fresh branch off HEAD.
pub fn create(repo: &Path, label: &str) -> Result<(Worktree, PathBuf)> {
    if !is_repo(repo) {
        bail!("not_a_git_repository: {}", repo.display());
    }
    let root = git(repo, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(root);
    let safe: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let branch = format!("kiri/{safe}-{}", uuid::Uuid::new_v4().simple());
    let base = crate::session_state::home().join("worktrees");
    std::fs::create_dir_all(&base)?;
    let name = branch.replace('/', "-");
    let path = base.join(name);
    // A branch name is unique per run; the path is the worktree's identity.

    git(&root, &["worktree", "add", "-b", &branch, &path.to_string_lossy(), "HEAD"])?;
    Ok((
        Worktree {
            path: path.clone(),
            branch,
            repo: root,
        },
        path,
    ))
}

pub fn remove(wt: &Worktree) -> Result<()> {
    git(&wt.repo, &["worktree", "remove", "--force", &wt.path.to_string_lossy()])?;
    let _ = git(&wt.repo, &["branch", "-D", &wt.branch]);
    Ok(())
}

pub fn diff(wt: &Worktree) -> Result<String> {
    git(&wt.path, &["add", "-A"])?;
    git(&wt.path, &["diff", "--cached", "--stat"])
}

pub fn list(repo: &Path) -> Result<Vec<String>> {
    let root = git(repo, &["rev-parse", "--show-toplevel"])?;
    let out = git(Path::new(root.trim()), &["worktree", "list"])?;
    Ok(out.lines().map(str::to_string).collect())
}

fn git_with_index(dir: &Path, index_file: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    crate::exec::shell::apply_safe_env_std(&mut cmd);
    let out = cmd
        .env("GIT_INDEX_FILE", index_file)
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .context("git not available")?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Capture a non-destructive shadow Git tree snapshot of `dir` using a temporary
/// `GIT_INDEX_FILE` outside `.git/index`. Returns `None` cleanly if `dir` is
/// not inside a Git repository or `git` is unavailable.
pub fn shadow_snapshot(dir: &Path) -> Option<String> {
    if !is_repo(dir) {
        return None;
    }
    let temp_index = TempFileGuard(
        std::env::temp_dir().join(format!("kiri-shadow-idx-{}", uuid::Uuid::new_v4().simple())),
    );
    let _ = git_with_index(dir, &temp_index.0, &["read-tree", "HEAD"]);
    let add_res = git_with_index(dir, &temp_index.0, &["add", "-A"]);
    let tree_res = if add_res.is_ok() {
        git_with_index(dir, &temp_index.0, &["write-tree"])
    } else {
        Err(anyhow::anyhow!("add failed"))
    };
    tree_res
        .ok()
        .map(|b| String::from_utf8_lossy(&b).trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Compare two shadow tree SHAs and return `(abs_path, pre_turn_bytes_if_existed)`
/// for every file created, modified, or deleted between them.
pub fn shadow_diff_entries(dir: &Path, pre_tree: &str, post_tree: &str) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    if pre_tree == post_tree {
        return Vec::new();
    }
    let Ok(raw) = git(dir, &["diff-tree", "-r", "--name-status", "--no-commit-id", pre_tree, post_tree]) else {
        return Vec::new();
    };
    let root = git(dir, &["rev-parse", "--show-toplevel"])
        .map(PathBuf::from)
        .unwrap_or_else(|_| dir.to_path_buf());
    let mut entries = Vec::new();
    for line in raw.lines() {
        let mut parts = line.splitn(2, '\t');
        let Some(status) = parts.next() else { continue };
        let Some(rel) = parts.next() else { continue };
        let rel = rel.trim();
        if rel.is_empty() {
            continue;
        }
        let abs = root.join(rel);
        if status.starts_with('A') {
            entries.push((abs, None));
        } else {
            let mut cmd = Command::new("git");
            crate::exec::shell::apply_safe_env_std(&mut cmd);
            if let Ok(out) = cmd
                .arg("-C")
                .arg(&root)
                .args(["show", &format!("{pre_tree}:{rel}")])
                .output()
            {
                if out.status.success() {
                    entries.push((abs, Some(out.stdout)));
                }
            }
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadow_snapshot_returns_none_for_non_git_dir() {
        let dir = std::env::temp_dir().join(format!("kiri-nogit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(shadow_snapshot(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shadow_snapshot_captures_changes_without_mutating_real_index() {
        let dir = std::env::temp_dir().join(format!("kiri-shadow-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("app.txt");
        std::fs::write(&file, "before bash\n").unwrap();

        assert!(git(&dir, &["init"]).is_ok());
        let _ = git(&dir, &["config", "user.email", "test@kiri.local"]);
        let _ = git(&dir, &["config", "user.name", "Kiri Test"]);
        assert!(git(&dir, &["add", "app.txt"]).is_ok());
        assert!(git(&dir, &["commit", "-m", "init"]).is_ok());

        // User adds an untracked/unstaged edit before the turn; real .git/index must remain untouched.
        let status_before = git(&dir, &["status", "--porcelain"]).unwrap();
        let pre = shadow_snapshot(&dir).expect("pre shadow tree");

        // Simulate a Bash command mutating an existing file and creating a new file.
        std::fs::write(&file, "after bash\n").unwrap();
        let extra = dir.join("generated.log");
        std::fs::write(&extra, "new file\n").unwrap();

        let post = shadow_snapshot(&dir).expect("post shadow tree");
        assert_ne!(pre, post);

        // Real git index must not have `generated.log` staged!
        let cached = git(&dir, &["diff", "--cached", "--name-only"]).unwrap();
        assert!(!cached.contains("generated.log"), "real .git/index was mutated: {cached}");
        let status_after = git(&dir, &["status", "--porcelain"]).unwrap();
        assert!(!status_before.contains("generated.log"));
        assert!(status_after.contains("?? generated.log"));

        let diffs = shadow_diff_entries(&dir, &pre, &post);
        let app_entry = diffs
            .iter()
            .find(|(p, _)| p.file_name().and_then(|s| s.to_str()) == Some("app.txt"))
            .expect("app.txt pre-image recorded");
        assert_eq!(app_entry.1.as_deref(), Some(b"before bash\n".as_slice()));
        let extra_entry = diffs
            .iter()
            .find(|(p, _)| p.file_name().and_then(|s| s.to_str()) == Some("generated.log"))
            .expect("generated.log creation recorded");
        assert!(extra_entry.1.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
