//! Lightweight git status inspection and worktree creation/removal via the `git` CLI.

use crate::paths;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Compact git state for a workspace folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitInfo {
    /// Current branch name, or `"HEAD"` when detached.
    pub branch: String,
    /// True when the working tree has staged, unstaged, or untracked changes.
    pub dirty: bool,
}

fn git_cmd(dir: &Path, args: &[&str]) -> std::io::Result<Output> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.output()
}

fn err_text(out: &Output) -> String {
    let s = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !s.is_empty() {
        s
    } else {
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }
}

/// Inspect branch & dirty status in one git call; `None` if not a git repo or git is missing.
pub fn status(dir: &Path) -> Option<GitInfo> {
    if !dir.is_dir() {
        return None;
    }
    let out = git_cmd(dir, &["status", "--porcelain=v1", "--branch"]).ok()?;
    if !out.status.success() {
        return None;
    }
    parse_porcelain_branch(&String::from_utf8_lossy(&out.stdout))
}

/// Parse `git status --porcelain=v1 --branch` output.
pub fn parse_porcelain_branch(text: &str) -> Option<GitInfo> {
    let mut lines = text.lines();
    let header = lines.next()?.strip_prefix("## ")?;
    let branch = parse_branch_header(header);
    let dirty = lines.any(|l| !l.trim().is_empty());
    Some(GitInfo { branch, dirty })
}

fn parse_branch_header(header: &str) -> String {
    let h = header.trim();
    if let Some(rest) = h.strip_prefix("No commits yet on ").or_else(|| h.strip_prefix("Initial commit on ")) {
        return rest.trim().to_string();
    }
    if h.starts_with("HEAD (") || h == "HEAD" {
        return "HEAD".into();
    }
    h.split("...").next().unwrap_or(h).split_whitespace().next().unwrap_or("HEAD").to_string()
}

/// Canonical top-level directory of the git repo containing `dir`, if any.
pub fn repo_root(dir: &Path) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    let out = git_cmd(dir, &["rev-parse", "--show-toplevel"]).ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if raw.is_empty() {
        return None;
    }
    paths::canonical(Path::new(&raw)).ok().map(PathBuf::from).or_else(|| Some(PathBuf::from(raw)))
}

/// Turn a workspace name into a safe single path/branch segment.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.') {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches(['-', '.']);
    if trimmed.is_empty() { "wt".into() } else { trimmed.to_string() }
}

/// Default sibling worktree folder: `../<repo>.worktrees/<slug>`.
pub fn default_worktree_path(repo_root: &Path, name: &str) -> PathBuf {
    let repo_name = repo_root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("repo");
    let base = repo_root.parent().unwrap_or(repo_root);
    base.join(format!("{repo_name}.worktrees")).join(slugify(name))
}

/// Create a git worktree at `folder` on `branch` (checking out an existing local branch,
/// or creating a new branch from `HEAD`). Returns the canonical folder path.
pub fn create_worktree(repo_root: &Path, folder: &Path, branch: &str) -> Result<String, String> {
    let branch = branch.trim();
    if branch.is_empty() {
        return Err("the branch name can't be empty".into());
    }
    let check = git_cmd(repo_root, &["check-ref-format", "--branch", branch])
        .map_err(|e| format!("failed to run git: {e}"))?;
    if !check.status.success() {
        return Err(format!("invalid branch name \"{branch}\""));
    }
    if folder.exists() {
        return Err(format!("{} already exists", folder.display()));
    }
    if let Some(parent) = folder.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("can't create {}: {e}", parent.display()))?;
    }
    let local_ref = format!("refs/heads/{branch}");
    let exists = git_cmd(repo_root, &["show-ref", "--verify", "--quiet", &local_ref])
        .map(|o| o.status.success())
        .unwrap_or(false);
    let folder_str = folder.to_string_lossy();
    let out = if exists {
        git_cmd(repo_root, &["worktree", "add", &folder_str, branch])
    } else {
        git_cmd(repo_root, &["worktree", "add", "-b", branch, &folder_str, "HEAD"])
    }
    .map_err(|e| format!("failed to run git: {e}"))?;
    if !out.status.success() {
        return Err(format!("git worktree add failed: {}", err_text(&out)));
    }
    paths::canonical(folder).map_err(|e| format!("{}: {e}", folder.display()))
}

/// Verify a worktree is clean and its branch (if still present) is merged into `HEAD`.
pub fn check_removable(repo_root: &Path, folder: &Path, branch: Option<&str>) -> Result<(), String> {
    if folder.is_dir() {
        let out = git_cmd(folder, &["status", "--porcelain=v1"])
            .map_err(|e| format!("failed to check git status: {e}"))?;
        if !out.status.success() {
            return Err(format!("git status failed: {}", err_text(&out)));
        }
        if !String::from_utf8_lossy(&out.stdout).trim().is_empty() {
            return Err("worktree has uncommitted changes — kept on disk (use y to delete workspace only)".into());
        }
    }
    if let Some(b) = branch.map(str::trim).filter(|b| !b.is_empty()) {
        let local_ref = format!("refs/heads/{b}");
        let exists = git_cmd(repo_root, &["show-ref", "--verify", "--quiet", &local_ref])
            .map(|o| o.status.success())
            .unwrap_or(false);
        if exists {
            let merged = git_cmd(repo_root, &["merge-base", "--is-ancestor", &local_ref, "HEAD"])
                .map(|o| o.status.success())
                .unwrap_or(false);
            if !merged {
                return Err(format!("branch \"{b}\" has unmerged commits — kept on disk (use y to delete workspace only)"));
            }
        }
    }
    Ok(())
}

/// Remove a clean git worktree and (if merged) its branch, plus prune an empty `.worktrees` parent dir.
pub fn remove_worktree(repo_root: &Path, folder: &Path, branch: Option<&str>) -> Result<(), String> {
    check_removable(repo_root, folder, branch)?;
    if folder.exists() {
        let folder_str = folder.to_string_lossy();
        let out = git_cmd(repo_root, &["worktree", "remove", &folder_str])
            .map_err(|e| format!("failed to run git: {e}"))?;
        if !out.status.success() {
            return Err(format!("git worktree remove failed: {}", err_text(&out)));
        }
    } else {
        let _ = git_cmd(repo_root, &["worktree", "prune"]);
    }
    if let Some(b) = branch.map(str::trim).filter(|b| !b.is_empty()) {
        // Lowercase `-d` refuses to delete unmerged branches as a second safety net.
        let _ = git_cmd(repo_root, &["branch", "-d", b]);
    }
    if let Some(parent) = folder.parent()
        && parent.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".worktrees"))
    {
        let _ = std::fs::remove_dir(parent);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_branch_and_dirty_state() {
        assert_eq!(
            parse_porcelain_branch("## main...origin/main [ahead 2]\n"),
            Some(GitInfo { branch: "main".into(), dirty: false })
        );
        assert_eq!(
            parse_porcelain_branch("## feat/auth\n M src/lib.rs\n"),
            Some(GitInfo { branch: "feat/auth".into(), dirty: true })
        );
        assert_eq!(
            parse_porcelain_branch("## No commits yet on main\n?? a.txt\n"),
            Some(GitInfo { branch: "main".into(), dirty: true })
        );
        assert_eq!(
            parse_porcelain_branch("## HEAD (no branch)\n"),
            Some(GitInfo { branch: "HEAD".into(), dirty: false })
        );
        assert_eq!(parse_porcelain_branch(""), None);
    }

    #[test]
    fn slugifies_and_builds_default_worktree_path() {
        assert_eq!(slugify("feat/my feature!"), "feat-my-feature");
        assert_eq!(slugify("   "), "wt");
        let p = default_worktree_path(Path::new("/code/shosha"), "api v2");
        assert_eq!(p, PathBuf::from("/code/shosha.worktrees/api-v2"));
    }

    #[test]
    fn create_and_safe_remove_worktree_in_temp_repo() {
        let tmp = std::env::temp_dir().join(format!("hiero-git-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let repo = tmp.join("demo");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |d: &Path, args: &[&str]| {
            let o = git_cmd(d, args).unwrap();
            assert!(o.status.success(), "{args:?}: {}", err_text(&o));
        };
        run(&repo, &["init", "-b", "main"]);
        run(&repo, &["config", "user.email", "test@example.com"]);
        run(&repo, &["config", "user.name", "Test"]);
        std::fs::write(repo.join("README.md"), "hi\n").unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-m", "init"]);

        let root = repo_root(&repo).unwrap();
        let wt_path = default_worktree_path(&root, "feature-a");
        let created = create_worktree(&root, &wt_path, "feature-a").unwrap();
        let created_path = PathBuf::from(&created);
        assert!(created_path.is_dir());
        assert_eq!(status(&created_path), Some(GitInfo { branch: "feature-a".into(), dirty: false }));

        // Dirty worktree is refused.
        std::fs::write(created_path.join("dirty.txt"), "x").unwrap();
        assert_eq!(status(&created_path), Some(GitInfo { branch: "feature-a".into(), dirty: true }));
        assert!(remove_worktree(&root, &created_path, Some("feature-a")).is_err());

        // Unmerged commit is also refused.
        run(&created_path, &["add", "dirty.txt"]);
        run(&created_path, &["commit", "-m", "wip"]);
        assert!(remove_worktree(&root, &created_path, Some("feature-a")).is_err());

        // Once merged into main, clean removal succeeds and cleans up folder + branch + empty .worktrees dir.
        run(&root, &["merge", "--no-ff", "feature-a", "-m", "merge"]);
        remove_worktree(&root, &created_path, Some("feature-a")).unwrap();
        assert!(!created_path.exists());
        assert!(!wt_path.parent().unwrap().exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
