//! `task --worktree`: run opencode in an isolated git worktree on a new branch (DESIGN.md §8).

use std::path::Path;

use crate::jobs::WorktreeInfo;

/// `git worktree add -b opencode/<job-id> <state>/worktrees/<job-id> <base>`, where `<base>` is `HEAD`
/// when the working tree is clean, else a snapshot of it (see [`snapshot`]), so opencode works on
/// exactly the files the user sees, uncommitted edits and untracked files included.
pub fn create(repo: &Path, state_dir: &Path, job_id: &str) -> anyhow::Result<WorktreeInfo> {
    let path = state_dir.join("worktrees").join(job_id);
    std::fs::create_dir_all(state_dir.join("worktrees"))?;
    let branch = format!("opencode/{job_id}");
    let (base, snapshot) = snapshot(repo)?;
    crate::git::git(
        repo,
        &[
            "worktree",
            "add",
            "-b",
            &branch,
            &path.to_string_lossy(),
            &base,
        ],
    )?;
    Ok(WorktreeInfo {
        path,
        branch,
        base,
        snapshot,
    })
}

/// The working tree (tracked changes and untracked files not ignored) as a commit, built in a
/// scratch index so the user's index, files and refs are untouched. Returns `(HEAD, false)` when
/// there is nothing uncommitted, else `(snapshot commit, true)`; works on an unborn branch too.
fn snapshot(repo: &Path) -> anyhow::Result<(String, bool)> {
    let head = crate::git::git(repo, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    // In a sparse checkout the files outside the cone are absent on disk, and `add -A` would record
    // them as deleted: start from HEAD there instead.
    if let (true, Some(head)) = (is_sparse(repo), &head) {
        return Ok((head.clone(), false));
    }
    let scratch = tempfile::tempdir()?;
    let index = scratch.path().join("index");
    let env = [("GIT_INDEX_FILE", index.as_os_str())];
    if let Some(head) = &head {
        crate::git::git_env(repo, &["read-tree", head], &env)?;
    }
    crate::git::git_env(repo, &["add", "-A"], &env)?;
    let tree = crate::git::git_env(repo, &["write-tree"], &env)?
        .trim()
        .to_owned();
    if let Some(head) = &head {
        let head_tree = crate::git::git(repo, &["rev-parse", &format!("{head}^{{tree}}")])?;
        if head_tree.trim() == tree {
            return Ok((head.clone(), false));
        }
    }
    let mut args = identity_args(repo);
    args.extend(["commit-tree", tree.as_str()]);
    if let Some(head) = &head {
        args.extend(["-p", head.as_str()]);
    }
    args.extend(["-m", "opencode-companion: snapshot of uncommitted changes"]);
    let commit = crate::git::git(repo, &args)?.trim().to_owned();
    Ok((commit, true))
}

fn is_sparse(repo: &Path) -> bool {
    crate::git::git(repo, &["config", "--bool", "core.sparseCheckout"])
        .is_ok_and(|v| v.trim() == "true")
}

/// POSIX single-quote `v` for a copy-paste shell command; plain safe strings stay as they are.
fn shell_quote(v: &str) -> String {
    let plain = !v.is_empty()
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+=:,@%".contains(c));
    if plain {
        v.to_owned()
    } else {
        format!("'{}'", v.replace('\'', "'\\''"))
    }
}

/// `-c user.name=… -c user.email=…` fallbacks when git has no identity configured for `repo`.
fn identity_args(repo: &Path) -> Vec<&'static str> {
    let mut args = Vec::new();
    let has =
        |key: &str| crate::git::git(repo, &["config", key]).is_ok_and(|v| !v.trim().is_empty());
    if !has("user.name") {
        args.extend(["-c", "user.name=opencode-companion"]);
    }
    if !has("user.email") {
        args.extend(["-c", "user.email=noreply@localhost"]);
    }
    args
}

/// Remove the worktree and its branch (used when opencode changed nothing).
pub fn discard(repo: &Path, info: &WorktreeInfo) -> anyhow::Result<()> {
    crate::git::git(
        repo,
        &[
            "worktree",
            "remove",
            "--force",
            &info.path.to_string_lossy(),
        ],
    )?;
    crate::git::git(repo, &["branch", "-D", &info.branch])?;
    Ok(())
}

/// After the run: `git add -A` + commit `<engine>: <summary>` if anything changed (identity falls back
/// to `opencode-companion <noreply@localhost>` when git has none); returns `git diff --stat` of that commit
/// (empty string when nothing changed).
pub fn commit(info: &WorktreeInfo, engine: &str, summary: &str) -> anyhow::Result<String> {
    let repo = &info.path;
    crate::git::git(repo, &["add", "-A"])?;
    if crate::git::git(repo, &["diff", "--cached", "--name-only"])?
        .trim()
        .is_empty()
    {
        return Ok(String::new());
    }
    let mut args = identity_args(repo);
    let message = format!("{engine}: {summary}");
    args.extend(["commit", "--no-verify", "-m", &message]);
    crate::git::git(repo, &args)?;
    crate::git::git(repo, &["diff", "--stat", "HEAD^", "HEAD"])
}

/// Markdown block telling the user how to take or drop the change. A branch started from HEAD can be
/// merged or cherry-picked; one started from a snapshot of uncommitted work is applied as a diff
/// against that snapshot, so only opencode's edits land in the working tree.
pub fn instructions(repo: &Path, info: &WorktreeInfo, diff_stat: &str) -> String {
    let r = &shell_quote(&repo.to_string_lossy());
    let b = &shell_quote(&info.branch);
    let base = shell_quote(&info.base);
    let wt = shell_quote(&info.path.to_string_lossy());
    let take = if info.snapshot {
        format!(
            "The branch starts from a snapshot of your uncommitted changes.\n\
             Apply only the task's edits to your working tree: `git -C {r} diff --binary {base} {b} | git -C {r} apply`"
        )
    } else {
        format!("Merge: `git -C {r} merge {b}`\nCherry-pick: `git -C {r} cherry-pick {b}`")
    };
    // A sparse checkout is branched from HEAD alone (see `snapshot`): say so when edits were left out.
    let sparse_note = if !info.snapshot
        && is_sparse(repo)
        && crate::git::working_tree_state(repo).is_ok_and(|s| s.is_dirty())
    {
        "\n\nNote: sparse checkout — your uncommitted edits are not in this worktree."
    } else {
        ""
    };
    format!(
        "Branch: `{b}`\n\n```\n{}\n```\n\n{take}\nRemove: `git -C {r} worktree remove --force {wt} && git -C {r} branch -D {b}`{sparse_note}",
        diff_stat.trim()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn repo_with_commit(tmp: &Path) -> anyhow::Result<std::path::PathBuf> {
        let repo = tmp.join("repo");
        std::fs::create_dir(&repo)?;
        crate::git::git(&repo, &["init"])?;
        crate::git::git(&repo, &["config", "user.name", "Test"])?;
        crate::git::git(&repo, &["config", "user.email", "test@example.com"])?;
        std::fs::write(repo.join("a"), "one")?;
        crate::git::git(&repo, &["add", "a"])?;
        crate::git::git(&repo, &["commit", "-m", "initial"])?;
        Ok(repo)
    }

    #[test]
    fn worktree_commit_roundtrip() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let repo = repo_with_commit(tmp.path())?;
        let info = create(&repo, &tmp.path().join("state"), "job1")?;
        assert!(!info.snapshot, "a clean tree starts from HEAD");
        std::fs::write(info.path.join("a"), "two")?;
        assert!(commit(&info, "opencode", "change")?.contains("a"));
        assert!(commit(&info, "opencode", "empty")?.is_empty());
        let text = instructions(&repo, &info, "stat");
        assert!(text.contains("opencode/job1") && text.contains("merge"));
        Ok(())
    }

    #[test]
    fn worktree_sees_uncommitted_work_and_leaves_the_repo_alone() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let repo = repo_with_commit(tmp.path())?;
        std::fs::write(repo.join("a"), "dirty")?;
        std::fs::write(repo.join("new"), "untracked")?;
        std::fs::write(repo.join(".gitignore"), "ignored\n")?;
        std::fs::write(repo.join("ignored"), "secret")?;
        let status_before = crate::git::git(&repo, &["status", "--porcelain"])?;
        let info = create(&repo, &tmp.path().join("state"), "job2")?;
        assert!(info.snapshot);
        assert_eq!(std::fs::read_to_string(info.path.join("a"))?, "dirty");
        assert_eq!(std::fs::read_to_string(info.path.join("new"))?, "untracked");
        assert!(
            !info.path.join("ignored").exists(),
            "ignored files stay out"
        );
        assert_eq!(
            crate::git::git(&repo, &["status", "--porcelain"])?,
            status_before,
            "index and files of the repo are untouched"
        );
        std::fs::write(info.path.join("a"), "dirty fixed")?;
        commit(&info, "codex", "fix")?;
        // Applying the diff from the snapshot brings only opencode's edit.
        let patch = crate::git::git(&repo, &["diff", "--binary", &info.base, &info.branch])?;
        assert!(patch.contains("+dirty fixed") && !patch.contains("untracked"));
        assert!(instructions(&repo, &info, "stat").contains("apply"));
        discard(&repo, &info)?;
        assert!(!info.path.exists());
        assert!(crate::git::git(&repo, &["rev-parse", "--verify", &info.branch]).is_err());
        Ok(())
    }

    #[test]
    fn instructions_quote_paths_and_branch() {
        assert_eq!(shell_quote("/a/b-c_d.e"), "/a/b-c_d.e");
        assert_eq!(shell_quote("/a b/it's"), "'/a b/it'\\''s'");
        let info = WorktreeInfo {
            path: "/s t/wt".into(),
            branch: "opencode/j".into(),
            base: "abc".into(),
            snapshot: false,
        };
        let text = instructions(Path::new("/my repo/it's"), &info, "stat");
        assert!(
            text.contains("git -C '/my repo/it'\\''s' merge opencode/j"),
            "{text}"
        );
        assert!(text.contains("worktree remove --force '/s t/wt'"), "{text}");
    }

    #[test]
    fn sparse_dirty_checkout_is_flagged_in_instructions() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let repo = repo_with_commit(tmp.path())?;
        crate::git::git(&repo, &["config", "core.sparseCheckout", "true"])?;
        std::fs::write(repo.join("a"), "dirty")?;
        let info = create(&repo, &tmp.path().join("state"), "job4")?;
        assert!(!info.snapshot);
        let text = instructions(&repo, &info, "stat");
        assert!(text.contains("Note: sparse checkout"), "{text}");
        std::fs::write(repo.join("a"), "one")?;
        assert!(!instructions(&repo, &info, "stat").contains("sparse"));
        Ok(())
    }

    #[test]
    fn worktree_on_unborn_branch() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let repo = tmp.path().join("repo");
        std::fs::create_dir(&repo)?;
        crate::git::git(&repo, &["init"])?;
        std::fs::write(repo.join("f"), "x")?;
        let info = create(&repo, &tmp.path().join("state"), "job3")?;
        assert!(info.snapshot);
        assert_eq!(std::fs::read_to_string(info.path.join("f"))?, "x");
        Ok(())
    }
}
