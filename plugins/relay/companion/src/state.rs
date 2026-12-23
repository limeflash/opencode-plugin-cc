//! Per-workspace state: `state.json` (config + job summaries), `jobs/<id>.json`, `jobs/<id>.log`.
//! Every read-modify-write holds an exclusive lock on `state.lock` (std `File::lock`) and writes via
//! temp file + rename.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::jobs::Job;

pub const STATE_VERSION: u32 = 1;
pub const MAX_JOBS: usize = 50;
pub const PLUGIN_DATA_ENV: &str = "CLAUDE_PLUGIN_DATA";

/// Claude Code's data directory for this plugin before it was renamed (`<plugin>-<marketplace>`).
const OLD_DATA_DIR: &str = "opencode-limeflash-opencode";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub stop_review_gate: bool,
    pub default_model: Option<String>,
    pub gate_model: Option<String>,
    pub aliases: BTreeMap<String, String>,
    /// Run read-only jobs with `--pure` (no external opencode plugins).
    pub pure_readonly: bool,
    pub models_cache: Option<ModelsCache>,
    pub codex: CodexPrefs,
}

/// Defaults for Codex runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CodexPrefs {
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Extra environment for Codex and its commands.
    pub env: BTreeMap<String, String>,
    /// Seconds a command may give no result.
    pub command_timeout: Option<u64>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            stop_review_gate: false,
            default_model: None,
            gate_model: None,
            aliases: BTreeMap::new(),
            pure_readonly: true,
            models_cache: None,
            codex: CodexPrefs::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelsCache {
    pub fetched_at: String,
    pub models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub version: u32,
    pub config: Config,
    /// Summaries (Job with `request`/`result` stripped), newest first.
    pub jobs: Vec<Job>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            config: Config::default(),
            jobs: Vec::new(),
        }
    }
}

/// Handle on one workspace's state directory, plus the user-wide preferences file it overlays.
#[derive(Debug, Clone)]
pub struct Store {
    pub workspace: PathBuf,
    pub dir: PathBuf,
    /// `$CLAUDE_PLUGIN_DATA/config.json`: model preferences shared by every workspace.
    pub prefs_file: PathBuf,
}

/// The part of [`Config`] that belongs to the user rather than to one workspace: which model to use
/// and what the names mean do not change with the folder Claude Code runs in.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub default_model: Option<String>,
    pub gate_model: Option<String>,
    pub aliases: BTreeMap<String, String>,
    pub models_cache: Option<ModelsCache>,
    pub codex: CodexPrefs,
}

impl Prefs {
    fn take_from(config: &mut Config) -> Self {
        Self {
            default_model: config.default_model.take(),
            gate_model: config.gate_model.take(),
            aliases: std::mem::take(&mut config.aliases),
            models_cache: config.models_cache.take(),
            codex: std::mem::take(&mut config.codex),
        }
    }
    fn apply_to(self, config: &mut Config) {
        config.default_model = self.default_model;
        config.gate_model = self.gate_model;
        config.aliases = self.aliases;
        config.models_cache = self.models_cache;
        config.codex = self.codex;
    }
}

/// Apply to `current` (the user-wide file as it is now) only what changed from `before` to `after`
/// (what this writer read and what it wants), so another workspace's concurrent edits survive.
/// Aliases and Codex variables merge per name.
fn merge_prefs(mut current: Prefs, before: &Prefs, after: Prefs) -> Prefs {
    if after.default_model != before.default_model {
        current.default_model = after.default_model;
    }
    if after.gate_model != before.gate_model {
        current.gate_model = after.gate_model;
    }
    merge_map(&mut current.aliases, &before.aliases, after.aliases);
    merge_map(&mut current.codex.env, &before.codex.env, after.codex.env);
    if after.codex.model != before.codex.model {
        current.codex.model = after.codex.model;
    }
    if after.codex.effort != before.codex.effort {
        current.codex.effort = after.codex.effort;
    }
    if after.codex.command_timeout != before.codex.command_timeout {
        current.codex.command_timeout = after.codex.command_timeout;
    }
    if after.models_cache != before.models_cache {
        current.models_cache = after.models_cache;
    }
    current
}

fn merge_map(
    current: &mut BTreeMap<String, String>,
    before: &BTreeMap<String, String>,
    after: BTreeMap<String, String>,
) {
    for name in before.keys() {
        if !after.contains_key(name) {
            current.remove(name);
        }
    }
    for (name, value) in after {
        if before.get(&name) != Some(&value) {
            current.insert(name, value);
        }
    }
}

/// `$CLAUDE_PLUGIN_DATA`, fallback `<tmp>/relay-companion`.
pub fn data_root() -> PathBuf {
    std::env::var_os(PLUGIN_DATA_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("relay-companion"))
}

impl Store {
    /// `$CLAUDE_PLUGIN_DATA/state/<slug>-<sha256(realpath)[..16]>`, fallback `<tmp>/relay-companion/state/…`.
    pub fn for_workspace(workspace: &Path) -> Self {
        use sha2::{Digest, Sha256};
        let real = workspace
            .canonicalize()
            .unwrap_or_else(|_| workspace.to_path_buf());
        let base = workspace.file_name().unwrap_or_default().to_string_lossy();
        let slug = regex::Regex::new(r"[^A-Za-z0-9._-]+")
            .expect("valid test or invariant")
            .replace_all(&base, "-");
        let slug = slug.trim_matches('-');
        let slug = if slug.is_empty() { "workspace" } else { slug };
        let hash = hex::encode(Sha256::digest(real.to_string_lossy().as_bytes()));
        let root = data_root();
        Self {
            workspace: real,
            dir: root.join("state").join(format!("{slug}-{}", &hash[..16])),
            prefs_file: root.join("config.json"),
        }
    }

    /// Unreadable or corrupt state → default state (never an error). The model preferences come from
    /// the user-wide file; a workspace file written before they moved there is used until the
    /// user-wide file exists.
    pub fn load(&self) -> State {
        let path = self.dir.join("state.json");
        let mut state: State = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                // Keep the damaged file for inspection before the next write replaces it.
                let _ = quarantine(&path);
                State::default()
            }),
            Err(_) => State::default(),
        };
        if let Some(prefs) = self.load_prefs() {
            prefs.apply_to(&mut state.config);
        }
        state
    }

    /// `None` when the user-wide file is missing or corrupt. A corrupt file is first copied aside
    /// (like `state.json`), so the default model and aliases in it can be recovered before the next
    /// preference change rewrites it.
    fn load_prefs(&self) -> Option<Prefs> {
        let bytes = match std::fs::read(&self.prefs_file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return self.old_prefs(),
            Err(_) => return None,
        };
        match serde_json::from_slice(&bytes) {
            Ok(prefs) => Some(prefs),
            Err(_) => {
                let _ = quarantine(&self.prefs_file);
                None
            }
        }
    }

    /// The preferences of this plugin as installed under its former name, whose data directory is a
    /// neighbour of ours. Used until our own file exists; the first change writes them there.
    fn old_prefs(&self) -> Option<Prefs> {
        let old = self.prefs_file.parent()?.with_file_name(OLD_DATA_DIR);
        serde_json::from_slice(&std::fs::read(old.join("config.json")).ok()?).ok()
    }

    /// Copy the old preferences over now, so that they survive uninstalling the old plugin.
    pub fn adopt_old_prefs(&self) -> anyhow::Result<()> {
        if !self.prefs_file.exists() && self.old_prefs().is_some() {
            self.update(|_| ())?;
        }
        Ok(())
    }

    /// Exclusive lock on the user-wide preferences, shared by every workspace. Always taken after
    /// the workspace lock, never before, so the two cannot deadlock.
    fn lock_prefs(&self) -> anyhow::Result<std::fs::File> {
        let dir = self.prefs_file.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("config.lock"))?;
        lock.lock()?;
        Ok(lock)
    }

    /// Locked read-modify-write. Prunes to [`MAX_JOBS`] newest by `updated_at` (active jobs are never
    /// pruned), deleting the job and log files of dropped jobs, strips `request`/`result` from
    /// summaries, writes atomically.
    pub fn update<T>(&self, f: impl FnOnce(&mut State) -> T) -> anyhow::Result<T> {
        let _lock = self.lock()?;
        self.update_locked(f)
    }

    /// Exclusive advisory lock on `state.lock`, released when the returned file is dropped.
    fn lock(&self) -> anyhow::Result<std::fs::File> {
        std::fs::create_dir_all(self.dir.join("jobs"))?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.dir.join("state.lock"))?;
        lock.lock()?;
        Ok(lock)
    }

    /// Body of [`Store::update`]; the caller must hold [`Store::lock`]. Model preferences are written
    /// to the user-wide file (re-read under its own lock, so a change made meanwhile from another
    /// workspace is kept unless `f` changed the same preferences), the rest to `state.json`.
    fn update_locked<T>(&self, f: impl FnOnce(&mut State) -> T) -> anyhow::Result<T> {
        let mut state = self.load();
        let before = Prefs::take_from(&mut state.config.clone());
        let result = f(&mut state);
        let after = Prefs::take_from(&mut state.config);
        // A legacy workspace file still holding preferences migrates them on its first write.
        let migrate = !self.prefs_file.exists() && after != Prefs::default();
        if after != before || migrate {
            let _prefs_lock = self.lock_prefs()?;
            let current = self.load_prefs().unwrap_or_else(|| before.clone());
            let current = merge_prefs(current, &before, after);
            atomic_write(&self.prefs_file, &serde_json::to_vec_pretty(&current)?)?;
        }
        state.jobs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        let mut kept = 0;
        let mut dropped = Vec::new();
        state.jobs.retain(|job| {
            if job.status.is_active() || kept < MAX_JOBS {
                kept += 1;
                true
            } else {
                dropped.push(job.id.clone());
                false
            }
        });
        for id in dropped {
            let _ = std::fs::remove_file(self.job_file(&id));
            let _ = std::fs::remove_file(self.log_file(&id));
        }
        for job in &mut state.jobs {
            *job = job.summary_only();
        }
        atomic_write(
            &self.dir.join("state.json"),
            &serde_json::to_vec_pretty(&state)?,
        )?;
        Ok(result)
    }

    /// Atomically read-modify-write one job: its full record (`jobs/<id>.json`) and its summary in
    /// `state.json`, under the state lock, so a worker, `cancel` and `status` never overwrite each other.
    ///
    /// A cancelled job stays cancelled: if `f` changes the status of a job that was already
    /// `cancelled`, the status, error and completion time are restored (other fields such as the result
    /// are kept). Returns `None` when the job file does not exist (nothing is written).
    pub fn update_job(&self, id: &str, f: impl FnOnce(&mut Job)) -> anyhow::Result<Option<Job>> {
        let _lock = self.lock()?;
        let Some(mut job) = self.read_job_file(id) else {
            return Ok(None);
        };
        let was_cancelled = job.status == crate::jobs::Status::Cancelled;
        let (error, completed_at) = (job.error.clone(), job.completed_at.clone());
        f(&mut job);
        if was_cancelled && job.status != crate::jobs::Status::Cancelled {
            job.status = crate::jobs::Status::Cancelled;
            job.error = error;
            job.completed_at = completed_at;
        }
        job.updated_at = crate::now_rfc3339();
        self.write_job_file(&job)?;
        let summary = job.summary_only();
        self.update_locked(|state| upsert(state, summary))?;
        Ok(Some(job))
    }

    /// Insert or merge a job summary (by id) and set `updated_at`. A summary already marked
    /// `cancelled` is not moved to another status (see [`Store::update_job`]).
    pub fn upsert_job(&self, job: &Job) -> anyhow::Result<()> {
        let mut summary = job.summary_only();
        summary.updated_at = crate::now_rfc3339();
        self.update(|state| upsert(state, summary))
    }

    pub fn job_file(&self, id: &str) -> PathBuf {
        self.dir.join("jobs").join(format!("{id}.json"))
    }
    pub fn log_file(&self, id: &str) -> PathBuf {
        self.dir.join("jobs").join(format!("{id}.log"))
    }

    /// Full record (with request/result). Atomic write.
    pub fn write_job_file(&self, job: &Job) -> anyhow::Result<()> {
        std::fs::create_dir_all(self.dir.join("jobs"))?;
        atomic_write(&self.job_file(&job.id), &serde_json::to_vec(job)?)
    }
    pub fn read_job_file(&self, id: &str) -> Option<Job> {
        std::fs::read(self.job_file(id))
            .ok()
            .and_then(|s| serde_json::from_slice(&s).ok())
    }

    /// Append `[RFC3339] message` to the job log; errors ignored.
    pub fn log(&self, id: &str, message: &str) {
        use std::io::Write;
        let _ = std::fs::create_dir_all(self.dir.join("jobs"));
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.log_file(id))
        {
            let _ = writeln!(file, "[{}] {}", crate::now_rfc3339(), message);
        }
    }
}

/// `git rev-parse --show-toplevel` from `cwd`, else `cwd` itself.
pub fn workspace_root(cwd: &Path) -> PathBuf {
    crate::git::repo_root(cwd).unwrap_or_else(|_| cwd.to_path_buf())
}

/// Replace the summary with the same id, or add it. Never moves a cancelled summary to another status.
fn upsert(state: &mut State, summary: Job) {
    match state.jobs.iter_mut().find(|j| j.id == summary.id) {
        Some(existing) => {
            let keep_cancelled = existing.status == crate::jobs::Status::Cancelled
                && summary.status != crate::jobs::Status::Cancelled;
            let (status, error, completed_at) = (
                existing.status,
                existing.error.clone(),
                existing.completed_at.clone(),
            );
            *existing = summary;
            if keep_cancelled {
                existing.status = status;
                existing.error = error;
                existing.completed_at = completed_at;
            }
        }
        None => state.jobs.push(summary),
    }
}

/// Write through a temp file and rename, with the data on disk before the rename: a crash leaves
/// the old file or the new one, never an empty one.
fn atomic_write(path: &Path, data: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let tmp = path.with_file_name(format!(
        "{}.tmp-{}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// Copy an unreadable file aside as `<name>.corrupt` (the first copy is kept).
fn quarantine(path: &Path) -> std::io::Result<()> {
    let aside = path.with_file_name(format!(
        "{}.corrupt",
        path.file_name().unwrap_or_default().to_string_lossy()
    ));
    if !aside.exists() {
        std::fs::copy(path, &aside)?;
        eprintln!(
            "relay-companion: {} was unreadable; a copy is kept at {}",
            path.display(),
            aside.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn store_in(root: &Path, name: &str) -> Store {
        Store {
            workspace: root.join(name),
            dir: root.join("state").join(name),
            prefs_file: root.join("config.json"),
        }
    }

    #[test]
    fn settings_of_the_plugin_under_its_old_name_are_kept() {
        let data = tempfile::tempdir().expect("tempdir");
        let old = data.path().join(OLD_DATA_DIR);
        std::fs::create_dir(&old).expect("mkdir");
        let old_file = old.join("config.json");
        std::fs::write(&old_file, r#"{"default_model":"a/b","gate_model":"c/d"}"#).expect("write");
        let store = store_in(&data.path().join("relay-limeflash"), "w");
        assert_eq!(store.load().config.default_model.as_deref(), Some("a/b"));
        store.adopt_old_prefs().expect("adopt");
        std::fs::remove_dir_all(&old).expect("uninstall the old plugin");
        store
            .update(|s| s.config.default_model = Some("x/y".into()))
            .expect("update");
        let config = store.load().config;
        assert_eq!(config.default_model.as_deref(), Some("x/y"));
        assert_eq!(config.gate_model.as_deref(), Some("c/d"));
    }

    #[test]
    fn state_round_trip_and_corruption() {
        let tmp = tempfile::tempdir().expect("valid test or invariant");
        let store = store_in(tmp.path(), "ws");
        store
            .update(|s| s.config.stop_review_gate = true)
            .expect("valid test or invariant");
        assert!(store.load().config.stop_review_gate);
        std::fs::write(store.dir.join("state.json"), b"bad").expect("valid test or invariant");
        assert_eq!(store.load(), State::default());
        assert_eq!(
            std::fs::read(store.dir.join("state.json.corrupt")).expect("kept aside"),
            b"bad"
        );
    }

    #[test]
    fn model_preferences_are_shared_across_workspaces() {
        let tmp = tempfile::tempdir().expect("valid test or invariant");
        let a = store_in(tmp.path(), "a");
        let b = store_in(tmp.path(), "b");
        a.update(|s| {
            s.config.default_model = Some("x/y".into());
            s.config.stop_review_gate = true;
        })
        .expect("valid test or invariant");
        let seen = b.load().config;
        assert_eq!(seen.default_model.as_deref(), Some("x/y"));
        assert!(!seen.stop_review_gate, "the gate stays per workspace");
        // An unrelated change in `b` keeps the preference; a change in `b` is seen by `a`.
        b.update(|s| s.config.aliases.insert("f".into(), "p/q".into()))
            .expect("valid test or invariant");
        let seen = a.load().config;
        assert_eq!(seen.default_model.as_deref(), Some("x/y"));
        assert_eq!(seen.aliases.get("f").map(String::as_str), Some("p/q"));
        let raw =
            std::fs::read_to_string(a.dir.join("state.json")).expect("valid test or invariant");
        assert!(
            !raw.contains("x/y"),
            "preferences are not copied into workspace state"
        );
    }

    #[test]
    fn concurrent_preference_edits_merge() {
        let alias = |pairs: &[(&str, &str)]| Prefs {
            aliases: pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            ..Prefs::default()
        };
        // This writer read {f}, then removed f and added g; meanwhile another added h.
        let before = alias(&[("f", "a/b")]);
        let after = Prefs {
            default_model: Some("x/y".into()),
            ..alias(&[("g", "c/d")])
        };
        let current = Prefs {
            gate_model: Some("gate/m".into()),
            ..alias(&[("f", "a/b"), ("h", "e/f")])
        };
        let merged = merge_prefs(current, &before, after);
        assert_eq!(merged.aliases, alias(&[("g", "c/d"), ("h", "e/f")]).aliases);
        assert_eq!(merged.default_model.as_deref(), Some("x/y"));
        assert_eq!(
            merged.gate_model.as_deref(),
            Some("gate/m"),
            "untouched field kept"
        );
    }

    #[test]
    fn legacy_workspace_preferences_migrate_on_first_write() {
        let tmp = tempfile::tempdir().expect("valid test or invariant");
        let a = store_in(tmp.path(), "a");
        std::fs::create_dir_all(&a.dir).expect("valid test or invariant");
        std::fs::write(
            a.dir.join("state.json"),
            br#"{"config":{"default_model":"old/m"}}"#,
        )
        .expect("valid test or invariant");
        assert_eq!(a.load().config.default_model.as_deref(), Some("old/m"));
        a.update(|s| s.config.gate_model = Some("g/m".into()))
            .expect("valid test or invariant");
        let b = store_in(tmp.path(), "b");
        let seen = b.load().config;
        assert_eq!(seen.default_model.as_deref(), Some("old/m"));
        assert_eq!(seen.gate_model.as_deref(), Some("g/m"));
    }
}
