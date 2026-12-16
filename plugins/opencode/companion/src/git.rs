//! Review targets and review context — a port of codex-plugin-cc `git.mjs` semantics.
//! Git always runs with an argv, never through a shell.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const MAX_UNTRACKED_BYTES: u64 = 24 * 1024;
pub const MAX_INLINE_FILES: usize = 12;
pub const MAX_INLINE_DIFF_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "kebab-case")]
pub enum Target {
    WorkingTree {
        label: String,
        explicit: bool,
    },
    Branch {
        label: String,
        base_ref: String,
        explicit: bool,
    },
}

impl Target {
    pub fn label(&self) -> &str {
        match self {
            Target::WorkingTree { label, .. } | Target::Branch { label, .. } => label,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WorkingTreeState {
    pub staged: Vec<String>,
    pub unstaged: Vec<String>,
    pub untracked: Vec<String>,
}

impl WorkingTreeState {
    pub fn is_dirty(&self) -> bool {
        !(self.staged.is_empty() && self.unstaged.is_empty() && self.untracked.is_empty())
    }
}

#[derive(Debug, Clone)]
pub struct ReviewContext {
    pub repo_root: PathBuf,
    pub branch: String,
    pub target: Target,
    /// e.g. "Reviewing 1 staged, 2 unstaged, and 0 untracked file(s)."
    pub summary: String,
    /// Markdown sections (`## Git Status`, `## Staged Diff`, … or the summary-only variant).
    pub content: String,
    pub changed_files: Vec<String>,
    pub inline_diff: bool,
    /// Text for `{{REVIEW_COLLECTION_GUIDANCE}}`.
    pub guidance: String,
}

/// Run git with args in `cwd`; Err with stderr on non-zero exit. Missing git → clear error.
/// Output is made machine-stable regardless of the user's config: no path quoting, no colour,
/// no pager, no external diff drivers or textconv filters (`--no-ext-diff` is passed per command).
pub fn git(cwd: &Path, args: &[&str]) -> anyhow::Result<String> {
    git_env(cwd, args, &[])
}

/// Variables that point git at a repository other than the one around `cwd` (set by a bare-repo
/// dotfiles setup, or inherited from a git hook). The companion always means the repository it runs
/// in, so they are removed from every git call; [`git_env`]'s own variables are applied afterwards.
pub const LOCATING_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
];

/// [`git`] with extra environment variables (e.g. `GIT_INDEX_FILE` for a scratch index).
pub fn git_env(
    cwd: &Path,
    args: &[&str],
    env: &[(&str, &std::ffi::OsStr)],
) -> anyhow::Result<String> {
    let mut cmd = std::process::Command::new("git");
    cmd.current_dir(cwd)
        .args(["-c", "core.quotepath=off", "-c", "color.ui=never"])
        .arg("--no-pager")
        .args(args)
        .stdin(std::process::Stdio::null());
    for key in LOCATING_ENV {
        cmd.env_remove(key);
    }
    let out = cmd
        .env("GIT_TERMINAL_PROMPT", "0")
        .envs(env.iter().copied())
        .output()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                anyhow::anyhow!("git is not installed. Install Git and retry.")
            }
            _ => anyhow::anyhow!("Unable to run git: {e}"),
        })?;
    anyhow::ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
/// Repo top level, or Err when outside a repository.
pub fn repo_root(cwd: &Path) -> anyhow::Result<PathBuf> {
    Ok(PathBuf::from(
        git(cwd, &["rev-parse", "--show-toplevel"])
            .map_err(|_| anyhow::anyhow!("This command must run inside a Git repository."))?
            .trim(),
    ))
}
fn lines(s: &str) -> Vec<String> {
    s.lines()
        .filter(|x| !x.is_empty())
        .map(str::to_owned)
        .collect()
}
pub fn working_tree_state(repo: &Path) -> anyhow::Result<WorkingTreeState> {
    Ok(WorkingTreeState {
        staged: lines(&git(
            repo,
            &["diff", "--no-ext-diff", "--cached", "--name-only"],
        )?),
        unstaged: lines(&git(repo, &["diff", "--no-ext-diff", "--name-only"])?),
        untracked: lines(&git(repo, &["ls-files", "--others", "--exclude-standard"])?),
    })
}
pub fn default_branch(repo: &Path) -> anyhow::Result<String> {
    if let Ok(s) = git(repo, &["symbolic-ref", "refs/remotes/origin/HEAD"]) {
        if let Some(x) = s.trim().strip_prefix("refs/remotes/origin/") {
            return Ok(x.to_owned());
        }
    }
    for name in ["main", "master", "trunk"] {
        for (prefix, result) in [
            ("refs/heads/", name.to_owned()),
            ("refs/remotes/origin/", format!("origin/{name}")),
        ] {
            if git(
                repo,
                &[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("{prefix}{name}"),
                ],
            )
            .is_ok()
            {
                return Ok(result);
            }
        }
    }
    anyhow::bail!("Unable to detect the repository default branch. Pass --base <ref> or use --scope working-tree.")
}
pub fn resolve_target(
    repo: &Path,
    base: Option<&str>,
    scope: Option<&str>,
) -> anyhow::Result<Target> {
    repo_root(repo)?;
    if let Some(base) = base.filter(|s| !s.is_empty()) {
        return Ok(Target::Branch {
            label: format!("branch diff against {base}"),
            base_ref: base.into(),
            explicit: true,
        });
    }
    let scope = scope.unwrap_or("auto");
    if scope == "working-tree" || (scope == "auto" && working_tree_state(repo)?.is_dirty()) {
        return Ok(Target::WorkingTree {
            label: "working tree diff".into(),
            explicit: scope != "auto",
        });
    }
    anyhow::ensure!(scope == "auto" || scope == "branch", "Unsupported review scope \"{scope}\". Use one of: auto, working-tree, branch, or pass --base <ref>.");
    let base_ref = default_branch(repo)?;
    Ok(Target::Branch {
        label: format!("branch diff against {base_ref}"),
        base_ref,
        explicit: scope == "branch",
    })
}
fn section(title: &str, body: &str) -> String {
    format!(
        "## {title}\n\n{}\n\n",
        if body.trim().is_empty() {
            "(none)"
        } else {
            body.trim()
        }
    )
}
pub fn collect_context(repo: &Path, target: &Target) -> anyhow::Result<ReviewContext> {
    let root = repo_root(repo)?;
    let branch = git(&root, &["branch", "--show-current"])?.trim().to_owned();
    let branch = if branch.is_empty() {
        "HEAD".to_owned()
    } else {
        branch
    };
    // `--binary` is left out on purpose: base85 patches of binary files are noise to a reviewer
    // ("Binary files a/x and b/x differ" is what it needs).
    let (summary, changed_files, prefix, diff, stat) = match target {
        Target::WorkingTree { .. } => {
            let state = working_tree_state(&root)?;
            let mut files = [
                state.staged.clone(),
                state.unstaged.clone(),
                state.untracked.clone(),
            ]
            .concat();
            files.sort();
            files.dedup();
            let staged = git(
                &root,
                &["diff", "--cached", "--no-ext-diff", "--submodule=diff"],
            )?;
            let unstaged = git(&root, &["diff", "--no-ext-diff", "--submodule=diff"])?;
            let prefix = section(
                "Git Status",
                &git(&root, &["status", "--short", "--untracked-files=all"])?,
            );
            let diff = format!(
                "{}{}{}",
                section("Staged Diff", &staged),
                section("Unstaged Diff", &unstaged),
                section("Untracked Files", &untracked_files(&root, &state.untracked))
            );
            let stat = format!(
                "{}{}",
                section(
                    "Staged Diff Stat",
                    &git(&root, &["diff", "--cached", "--no-ext-diff", "--stat"])?
                ),
                section(
                    "Unstaged Diff Stat",
                    &git(&root, &["diff", "--no-ext-diff", "--stat"])?
                )
            );
            (
                format!(
                    "Reviewing {} staged, {} unstaged, and {} untracked file(s).",
                    state.staged.len(),
                    state.unstaged.len(),
                    state.untracked.len()
                ),
                files,
                prefix,
                diff,
                stat,
            )
        }
        Target::Branch { base_ref, .. } => {
            let merge = git(&root, &["merge-base", "HEAD", base_ref]).map_err(|e| {
                anyhow::anyhow!(
                    "Cannot compare with `{base_ref}`: {e}. Check the ref exists (git fetch?) or pass another --base."
                )
            })?;
            let merge = merge.trim();
            let range = format!("{merge}..HEAD");
            let files = lines(&git(
                &root,
                &["diff", "--no-ext-diff", "--name-only", &range],
            )?);
            let stat = section(
                "Diff Stat",
                &git(&root, &["diff", "--no-ext-diff", "--stat", &range])?,
            );
            let prefix = section(
                "Commit Log",
                &git(&root, &["log", "--oneline", "--decorate", &range])?,
            );
            let diff = section(
                "Branch Diff",
                &git(
                    &root,
                    &["diff", "--no-ext-diff", "--submodule=diff", &range],
                )?,
            );
            (
                format!("Reviewing branch {branch} against {base_ref} from merge-base {merge}."),
                files,
                prefix,
                diff,
                stat,
            )
        }
    };
    let inline_diff =
        changed_files.len() <= MAX_INLINE_FILES && diff.len() <= MAX_INLINE_DIFF_BYTES;
    let guidance = if inline_diff {
        "Use the repository context below as primary evidence."
    } else {
        "The change is too large to inline. The context below lists the changed files: open them with \
         your read tool (and grep/glob around them) before you judge. Shell and git are not available."
    }
    .to_owned();
    let content = if inline_diff {
        format!("{prefix}{stat}{diff}")
    } else {
        format!(
            "{prefix}{stat}{}",
            section("Changed Files", &changed_files.join("\n"))
        )
    };
    Ok(ReviewContext {
        repo_root: root,
        branch,
        target: target.clone(),
        summary,
        content,
        changed_files,
        inline_diff,
        guidance,
    })
}

/// `### path` + fenced text for each untracked file that is small text; a skip note otherwise.
/// Size is checked from metadata before reading, so a huge untracked file is never loaded.
fn untracked_files(root: &Path, files: &[String]) -> String {
    let mut out = String::new();
    for file in files {
        let path = root.join(file);
        let body = match std::fs::symlink_metadata(&path) {
            Err(_) => "(skipped: unreadable file)".to_owned(),
            Ok(m) if m.file_type().is_symlink() => "(skipped: symlink)".to_owned(),
            Ok(m) if m.is_dir() => "(skipped: directory)".to_owned(),
            Ok(m) if m.len() > MAX_UNTRACKED_BYTES => format!(
                "(skipped: {} bytes exceeds {} byte limit)",
                m.len(),
                MAX_UNTRACKED_BYTES
            ),
            Ok(_) => match std::fs::read(&path) {
                Ok(bytes) if !bytes.contains(&0) => match String::from_utf8(bytes) {
                    Ok(text) => format!("```\n{}\n```", text.trim_end()),
                    Err(_) => "(skipped: binary file)".to_owned(),
                },
                Ok(_) => "(skipped: binary file)".to_owned(),
                Err(_) => "(skipped: unreadable file)".to_owned(),
            },
        };
        out.push_str(&format!("### {file}\n{body}\n\n"));
    }
    out
}
/// Per-file state of a work tree, from [`fingerprint`]: path → digest, plus [`HEAD_KEY`].
pub type Snapshot = std::collections::BTreeMap<String, String>;

/// Key of the `HEAD` commit in a [`Snapshot`], so a commit made during a run also counts.
pub const HEAD_KEY: &str = "HEAD";

/// Snapshot of everything a read-only run must not change: `HEAD`, and for every staged, unstaged or
/// untracked path, a digest of which of those lists it is in and of its bytes on disk. Comparing two
/// snapshots with [`changed_paths`] names exactly the files that changed in between, not every file
/// that was already dirty. Unreadable paths (deleted files, sockets, broken symlinks, permission errors)
/// contribute the error kind instead. Ignored files are not covered.
pub fn fingerprint(repo: &Path) -> anyhow::Result<Snapshot> {
    use sha2::{Digest, Sha256};
    let state = working_tree_state(repo)?;
    let mut snapshot = Snapshot::new();
    let head = git(repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).unwrap_or_default();
    snapshot.insert(HEAD_KEY.to_owned(), head.trim().to_owned());
    let lists = [
        ("staged", &state.staged),
        ("unstaged", &state.unstaged),
        ("untracked", &state.untracked),
    ];
    let mut paths: Vec<&String> = lists.iter().flat_map(|(_, list)| list.iter()).collect();
    paths.sort();
    paths.dedup();
    for path in paths {
        let mut h = Sha256::new();
        for (name, list) in &lists {
            if list.contains(path) {
                h.update(name.as_bytes());
                h.update([0]);
            }
        }
        hash_entry(&repo.join(path), &mut h);
        snapshot.insert(path.clone(), hex::encode(h.finalize()));
    }
    Ok(snapshot)
}

/// Feed one path's state into `h` without following it anywhere surprising: a regular file's bytes
/// (streamed), a symlink's target path, and only the kind of anything else (a FIFO would block a read,
/// a link to `/dev/zero` would never end). Errors contribute their kind.
fn hash_entry(path: &Path, h: &mut sha2::Sha256) {
    use sha2::Digest;
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => return h.update(format!("unreadable:{:?}", e.kind())),
    };
    let kind = meta.file_type();
    if kind.is_symlink() {
        h.update(b"symlink:");
        let target = std::fs::read_link(path).unwrap_or_default();
        h.update(target.to_string_lossy().as_bytes());
    } else if kind.is_file() {
        let streamed = std::fs::File::open(path).and_then(|mut f| {
            use std::io::Read;
            let mut buf = [0u8; 64 * 1024];
            loop {
                match f.read(&mut buf)? {
                    0 => return Ok(()),
                    n => h.update(&buf[..n]),
                }
            }
        });
        if let Err(e) = streamed {
            h.update(format!("unreadable:{:?}", e.kind()));
        }
    } else {
        h.update(format!("special:{kind:?}"));
    }
}

/// Paths whose state differs between two snapshots (appeared, disappeared or changed), sorted; a new
/// commit shows as [`HEAD_KEY`].
pub fn changed_paths(before: &Snapshot, after: &Snapshot) -> Vec<String> {
    let mut keys: Vec<&String> = before.keys().chain(after.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter(|k| before.get(*k) != after.get(*k))
        .cloned()
        .collect()
}
pub fn status_paths(repo: &Path) -> anyhow::Result<Vec<String>> {
    let state = working_tree_state(repo)?;
    let mut paths = [state.staged, state.unstaged, state.untracked].concat();
    paths.sort();
    paths.dedup();
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repo on branch `main` with one commit of `file` = "original".
    fn repo() -> anyhow::Result<tempfile::TempDir> {
        let tmp = tempfile::tempdir()?;
        let repo = tmp.path();
        git(repo, &["init", "-q", "-b", "main"])?;
        git(repo, &["config", "user.name", "Test"])?;
        git(repo, &["config", "user.email", "test@example.com"])?;
        std::fs::write(repo.join("file"), "original\n")?;
        git(repo, &["add", "file"])?;
        git(repo, &["commit", "-q", "-m", "initial"])?;
        Ok(tmp)
    }

    #[test]
    fn dirty_tree_context_and_fingerprint() -> anyhow::Result<()> {
        let tmp = repo()?;
        let repo = tmp.path();
        let before = fingerprint(repo)?;
        assert_eq!(before, fingerprint(repo)?, "fingerprint must be stable");
        std::fs::write(repo.join("file"), "changed\n")?;
        let target = resolve_target(repo, None, None)?;
        assert!(matches!(
            target,
            Target::WorkingTree {
                explicit: false,
                ..
            }
        ));
        let ctx = collect_context(repo, &target)?;
        assert!(ctx.inline_diff);
        assert!(ctx.content.contains("+changed"));
        assert!(ctx.content.contains("## Unstaged Diff Stat"));
        assert_eq!(ctx.changed_files, vec!["file"]);
        assert_eq!(
            ctx.summary,
            "Reviewing 0 staged, 1 unstaged, and 0 untracked file(s)."
        );
        let after = fingerprint(repo)?;
        assert_eq!(changed_paths(&before, &after), vec!["file"]);
        // Only what changed since the snapshot is named, not what was already dirty.
        std::fs::write(repo.join("other"), "new\n")?;
        assert_eq!(changed_paths(&after, &fingerprint(repo)?), vec!["other"]);
        git(repo, &["add", "-A"])?;
        git(
            repo,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "x",
            ],
        )?;
        let committed = changed_paths(&after, &fingerprint(repo)?);
        assert!(committed.contains(&HEAD_KEY.to_owned()), "{committed:?}");
        // An untracked link to an endless device is hashed as a link, never read.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/dev/zero", repo.join("zero"))?;
            let snap = fingerprint(repo)?;
            assert!(snap.contains_key("zero"));
        }
        Ok(())
    }

    #[test]
    fn untracked_files_count_and_are_inlined_safely() -> anyhow::Result<()> {
        let tmp = repo()?;
        let repo = tmp.path();
        let before = fingerprint(repo)?;
        std::fs::write(repo.join("new.txt"), "hello\n")?;
        std::fs::write(repo.join("blob.bin"), [0u8, 1, 2, 3])?;
        std::fs::write(
            repo.join("big.txt"),
            "x".repeat(MAX_UNTRACKED_BYTES as usize + 1),
        )?;
        std::fs::write(repo.join("тест файл.txt"), "привет\n")?;
        assert_ne!(before, fingerprint(repo)?, "new untracked file must count");

        let ctx = collect_context(repo, &resolve_target(repo, None, None)?)?;
        assert!(ctx.content.contains("### new.txt\n```\nhello\n```"));
        assert!(ctx.content.contains("### blob.bin\n(skipped: binary file)"));
        assert!(ctx.content.contains("### big.txt\n(skipped: 24577 bytes"));
        // core.quotepath=off keeps non-ASCII names readable.
        assert!(ctx.content.contains("### тест файл.txt"));
        assert!(ctx.changed_files.contains(&"тест файл.txt".to_owned()));
        Ok(())
    }

    #[test]
    fn unborn_branch_fingerprint_works() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let repo = tmp.path();
        git(repo, &["init", "-q"])?;
        let empty = fingerprint(repo)?;
        std::fs::write(repo.join("a"), "1")?;
        let with_file = fingerprint(repo)?;
        assert_ne!(empty, with_file);
        git(repo, &["add", "a"])?;
        assert_ne!(with_file, fingerprint(repo)?, "staging must change it");
        Ok(())
    }

    #[test]
    fn branch_target_against_default_branch() -> anyhow::Result<()> {
        let tmp = repo()?;
        let repo = tmp.path();
        git(repo, &["checkout", "-q", "-b", "feature"])?;
        std::fs::write(repo.join("feature.rs"), "fn f() {}\n")?;
        git(repo, &["add", "feature.rs"])?;
        git(repo, &["commit", "-q", "-m", "add feature"])?;

        // Clean tree → auto picks the branch diff against the detected default branch.
        let target = resolve_target(repo, None, None)?;
        match &target {
            Target::Branch {
                base_ref, explicit, ..
            } => {
                assert_eq!(base_ref, "main");
                assert!(!explicit);
            }
            other => panic!("expected branch target, got {other:?}"),
        }
        let ctx = collect_context(repo, &target)?;
        assert_eq!(ctx.changed_files, vec!["feature.rs"]);
        assert!(ctx.content.contains("add feature"));
        assert!(ctx.content.contains("+fn f() {}"));
        assert_eq!(ctx.branch, "feature");

        let explicit = resolve_target(repo, Some("main"), Some("working-tree"))?;
        assert!(matches!(explicit, Target::Branch { explicit: true, .. }));
        let wt = resolve_target(repo, None, Some("working-tree"))?;
        assert!(matches!(wt, Target::WorkingTree { explicit: true, .. }));
        assert!(resolve_target(repo, None, Some("staged")).is_err());
        Ok(())
    }

    #[test]
    fn bad_base_ref_names_the_ref() -> anyhow::Result<()> {
        let tmp = repo()?;
        let target = resolve_target(tmp.path(), Some("no-such-branch"), None)?;
        let err = collect_context(tmp.path(), &target)
            .expect_err("bad base must fail")
            .to_string();
        assert!(err.contains("no-such-branch"), "{err}");
        Ok(())
    }

    #[test]
    fn large_change_switches_to_summary_mode() -> anyhow::Result<()> {
        let tmp = repo()?;
        let repo = tmp.path();
        for i in 0..=MAX_INLINE_FILES {
            std::fs::write(repo.join(format!("f{i}.txt")), format!("line {i}\n"))?;
        }
        let ctx = collect_context(repo, &resolve_target(repo, None, None)?)?;
        assert!(!ctx.inline_diff);
        assert!(ctx.content.contains("## Changed Files"));
        assert!(ctx.content.contains("f12.txt"));
        assert!(
            !ctx.content.contains("line 12"),
            "file bodies must not be inlined"
        );
        assert!(ctx.guidance.contains("read tool"));
        Ok(())
    }

    #[test]
    fn outside_a_repo_is_a_clear_error() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let err = repo_root(tmp.path()).expect_err("not a repo").to_string();
        assert_eq!(err, "This command must run inside a Git repository.");
    }
}
