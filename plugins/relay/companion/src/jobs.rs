//! Job records, ids, liveness, background workers and cancellation.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::opencode::Tokens;
use crate::state::Store;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Ask,
    Review,
    AdversarialReview,
    Task,
    StopGate,
    Image,
}

/// The CLI that does the work. Records from before Codex support have none and mean opencode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    Opencode,
    Codex,
}

impl Engine {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "opencode" => Some(Self::Opencode),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }

    /// As typed after `--engine` and used in titles.
    pub fn name(self) -> &'static str {
        match self {
            Self::Opencode => "opencode",
            Self::Codex => "codex",
        }
    }

    /// The command that opens `session` in the engine's own interface.
    pub fn continue_command(self, session: &str) -> String {
        match self {
            Self::Opencode => format!("opencode -s {session}"),
            Self::Codex => format!("codex resume {session}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl Status {
    pub fn is_active(self) -> bool {
        matches!(self, Status::Queued | Status::Running)
    }
}

/// What a background worker needs to redo the run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TaskRequest {
    pub engine: Engine,
    pub cwd: PathBuf,
    pub prompt: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub agent: Option<String>,
    pub write: bool,
    pub worktree: bool,
    /// Session (Codex: thread) to continue.
    pub session: Option<String>,
    /// Continue a fork of `session` instead of the session itself.
    pub fork: bool,
    // review jobs
    pub base: Option<String>,
    pub scope: Option<String>,
    pub focus: Option<String>,
    pub redact: bool,
    // Codex only
    pub env: BTreeMap<String, String>,
    /// Seconds a command may give no result (`--command-timeout`).
    pub command_timeout: Option<u64>,
    /// Further folders a write task may change (`--add-dir`).
    pub add_dirs: Vec<PathBuf>,
    pub no_mcp: bool,
    /// Image jobs: pictures to work from, and where the result goes.
    pub images: Vec<PathBuf>,
    pub out: Option<PathBuf>,
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct JobResult {
    /// Markdown shown to the user.
    pub rendered: String,
    /// The model's raw final answer.
    pub raw: String,
    /// Structured review result, when parsed.
    pub parsed: Option<serde_json::Value>,
    pub parse_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    /// First 96 chars of the prompt / target label, whitespace-collapsed.
    pub summary: String,
    pub status: Status,
    #[serde(default)]
    pub phase: Option<String>,
    pub workspace: PathBuf,
    /// Claude Code session that started it (from [`crate::SESSION_ID_ENV`]).
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub engine: Engine,
    /// The engine's session: an opencode session or a Codex thread.
    #[serde(default)]
    pub opencode_session: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Reasoning effort of a Codex run, which always names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default)]
    pub write: bool,
    /// Worktree path and branch for `task --worktree`.
    #[serde(default)]
    pub worktree: Option<WorktreeInfo>,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub log_file: Option<PathBuf>,
    pub created_at: String,
    #[serde(default)]
    pub started_at: Option<String>,
    pub updated_at: String,
    #[serde(default)]
    pub completed_at: Option<String>,
    #[serde(default)]
    pub tokens: Tokens,
    #[serde(default)]
    pub cost: f64,
    #[serde(default)]
    pub touched_files: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<TaskRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<JobResult>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorktreeInfo {
    pub path: PathBuf,
    pub branch: String,
    /// Commit the branch starts from: `HEAD`, or a snapshot of the uncommitted work on top of it.
    #[serde(default)]
    pub base: String,
    /// `base` is a snapshot commit, so the change must be applied as a diff, not merged.
    #[serde(default)]
    pub snapshot: bool,
}

/// `<prefix>-<base36 millis>-<6 base36 random>`, e.g. `task-m3k9x2a1-q8z0ab`.
pub fn new_id(prefix: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let seed = format!(
        "{}-{}-{}",
        now.as_nanos(),
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let hash = Sha256::digest(seed.as_bytes());
    let random = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]) as u64 % 36_u64.pow(6);
    format!(
        "{prefix}-{}-{:0>6}",
        base36(now.as_millis() as u64),
        base36(random)
    )
}

impl Job {
    /// New queued/running record stamped with now and the current Claude session id.
    pub fn new(kind: Kind, title: &str, summary: &str, workspace: &Path) -> Self {
        let now = crate::now_rfc3339();
        let prefix = match kind {
            Kind::Ask => "ask",
            Kind::Review => "review",
            Kind::AdversarialReview => "adversarial-review",
            Kind::Task => "task",
            Kind::StopGate => "stop-gate",
            Kind::Image => "image",
        };
        Self {
            id: new_id(prefix),
            kind,
            title: title.into(),
            summary: summary
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(96)
                .collect(),
            status: Status::Queued,
            phase: None,
            workspace: workspace.to_path_buf(),
            session_id: std::env::var(crate::SESSION_ID_ENV).ok(),
            engine: Engine::default(),
            opencode_session: None,
            model: None,
            effort: None,
            write: false,
            worktree: None,
            pid: None,
            log_file: None,
            created_at: now.clone(),
            started_at: None,
            updated_at: now,
            completed_at: None,
            tokens: Tokens::default(),
            cost: 0.0,
            touched_files: vec![],
            error: None,
            request: None,
            result: None,
        }
    }

    /// Summary copy for state.json (request/result stripped).
    pub fn summary_only(&self) -> Self {
        Self {
            request: None,
            result: None,
            ..self.clone()
        }
    }
}

/// Jobs newest first. Any active job whose pid is gone (or that has no pid and is older than 60 s
/// while queued) is finalised as failed: "worker exited unexpectedly" (persisted, race-free).
pub fn list(store: &Store) -> Vec<Job> {
    sweep_dead(store, crate::process::may_be_ours);
    let mut jobs = store.load().jobs;
    // Newest started first: a job swept or cancelled late must not jump above newer ones.
    jobs.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.id.cmp(&a.id))
    });
    jobs
}

/// Filter to the current Claude session when [`crate::SESSION_ID_ENV`] is set.
pub fn for_current_session(jobs: Vec<Job>) -> Vec<Job> {
    match std::env::var(crate::SESSION_ID_ENV) {
        Ok(id) => jobs
            .into_iter()
            .filter(|j| j.session_id.as_deref() == Some(&id))
            .collect(),
        Err(_) => jobs,
    }
}

/// Resolve a user reference: exact id, else unique id prefix; empty → newest matching `pick`.
pub fn resolve(jobs: &[Job], reference: &str, pick: impl Fn(&Job) -> bool) -> anyhow::Result<Job> {
    if reference.is_empty() {
        return jobs
            .iter()
            .filter(|j| pick(j))
            .max_by(|a, b| a.updated_at.cmp(&b.updated_at))
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("No matching opencode jobs found."));
    }
    if let Some(job) = jobs.iter().find(|j| j.id == reference) {
        return Ok(job.clone());
    }
    let matches: Vec<_> = jobs
        .iter()
        .filter(|j| j.id.starts_with(reference))
        .collect();
    match matches.len() {
        0 => anyhow::bail!("No job found for {reference}. Run /relay:status to list jobs."),
        1 => Ok(matches[0].clone()),
        _ => anyhow::bail!(
            "Ambiguous job {reference}: {}",
            matches
                .iter()
                .map(|j| j.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Spawn `current_exe() task-worker --job-id <id> --cwd <workspace>` detached, record pid + queued
/// status. The worker's env carries the same session id.
///
/// The job file is written BEFORE the spawn (the worker reads it at start-up), and the pid is
/// recorded afterwards through [`Store::update_job`] without touching a status the worker may already
/// have moved to `running`.
pub fn spawn_worker(store: &Store, job: &mut Job) -> anyhow::Result<()> {
    job.status = Status::Queued;
    job.pid = None;
    job.updated_at = crate::now_rfc3339();
    store.write_job_file(job)?;
    store.upsert_job(job)?;

    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    cmd.arg("task-worker")
        .arg("--job-id")
        .arg(&job.id)
        .arg("--cwd")
        .arg(&job.workspace);
    let pid = match crate::process::spawn_detached(&mut cmd) {
        Ok(pid) => pid,
        Err(e) => {
            let _ = store.update_job(&job.id, |j| {
                j.status = Status::Failed;
                j.error = Some(format!("could not start the background worker: {e}"));
                j.completed_at = Some(crate::now_rfc3339());
            });
            return Err(e.into());
        }
    };
    job.pid = Some(pid);
    if let Some(current) = store.update_job(&job.id, |j| {
        record_pid(j, pid);
    })? {
        *job = current;
    }
    Ok(())
}

/// Kill the job's process tree, mark it cancelled (record + summary + log). Error if not active.
pub fn cancel(store: &Store, job: &Job) -> anyhow::Result<Job> {
    let not_running = |status: Status| {
        anyhow::anyhow!(
            "Job {} is not running (status: {}).",
            job.id,
            serde_json::to_value(status)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default()
        )
    };
    if !job.status.is_active() {
        return Err(not_running(job.status));
    }
    // Mark first: a worker that is finishing right now then cannot overwrite the cancellation. The
    // check is repeated under the lock: `job` may be a snapshot from before the worker completed.
    let marked = store.update_job(&job.id, mark_cancelled)?;
    if let Some(current) = &marked {
        if current.status != Status::Cancelled {
            return Err(not_running(current.status));
        }
    }
    let pid = marked.as_ref().and_then(|j| j.pid).or(job.pid);
    match pid {
        Some(pid) if crate::process::looks_like_ours(pid) => {
            crate::process::kill_tree(pid, std::time::Duration::from_secs(3));
        }
        Some(pid) => {
            store.log(
                &job.id,
                &format!("Process {pid} is gone or no longer ours."),
            );
            // The worker died a moment ago; what it started may still be running.
            crate::process::kill_orphaned_group(pid);
        }
        None => {}
    }
    store.log(&job.id, "Cancelled by user.");
    match marked {
        Some(job) => Ok(job),
        // No job file (a summary-only record): change the summary in place, under the lock, only if it
        // still exists. A job pruned meanwhile must not come back as a cancelled ghost.
        None => store
            .update(|state| {
                state.jobs.iter_mut().find(|j| j.id == job.id).map(|j| {
                    mark_cancelled(j);
                    j.clone()
                })
            })?
            .ok_or_else(|| anyhow::anyhow!("Job {} no longer exists.", job.id)),
    }
}

/// Latest finished `task` of the current session with a session id of this engine.
/// Error if a task of this session and engine is still active.
pub fn resume_candidate(jobs: &[Job], engine: Engine) -> anyhow::Result<Option<Job>> {
    let mut jobs = for_current_session(jobs.to_vec());
    jobs.retain(|j| j.engine == engine);
    anyhow::ensure!(
        !jobs
            .iter()
            .any(|j| j.kind == Kind::Task && j.status.is_active()),
        "A task is still active"
    );
    Ok(jobs
        .into_iter()
        .filter(|j| j.kind == Kind::Task && !j.status.is_active() && j.opencode_session.is_some())
        .max_by(|a, b| a.updated_at.cmp(&b.updated_at)))
}

fn base36(mut n: u64) -> String {
    let mut chars = Vec::new();
    loop {
        chars.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % 36) as usize] as char);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    chars.into_iter().rev().collect()
}
// The decisions below are also what `crate::verify` explores: keep them free of I/O.

/// The launcher's note of the worker it started. The worker sets its own pid when it starts; this only
/// fills it in if it has not yet.
pub(crate) fn record_pid(job: &mut Job, pid: u32) {
    if job.pid.is_none() {
        job.pid = Some(pid);
    }
}

/// A worker takes a job over, and only from `queued`: a second worker for the same job (a duplicate
/// spawn, a manual rerun) must not run it again or take over its record.
pub(crate) fn claim(job: &mut Job, pid: u32) {
    if job.status == Status::Queued {
        job.status = Status::Running;
        job.pid = Some(pid);
        job.started_at = Some(crate::now_rfc3339());
    }
}

pub(crate) fn is_claimed_by(job: &Job, pid: u32) -> bool {
    job.status == Status::Running && job.pid == Some(pid)
}

/// Only an active job can be cancelled; a finished one keeps its result.
pub(crate) fn mark_cancelled(job: &mut Job) {
    if job.status.is_active() {
        job.status = Status::Cancelled;
        job.phase = Some("cancelled".into());
        job.error = Some("Cancelled by user.".into());
        job.completed_at = Some(crate::now_rfc3339());
    }
}

/// A cancelled job stays cancelled, whatever a writer that did not know it yet made of it.
pub(crate) fn keep_cancelled(before: &Job, job: &mut Job) {
    if before.status == Status::Cancelled && job.status != Status::Cancelled {
        job.status = Status::Cancelled;
        job.error.clone_from(&before.error);
        job.completed_at.clone_from(&before.completed_at);
    }
}

/// An active job whose worker is gone: its pid is dead or belongs to another program by now, or it has
/// no pid and stayed queued > 60 s.
fn is_stale(job: &Job, is_running: &impl Fn(u32) -> bool) -> bool {
    is_stale_at(job, is_running, time::OffsetDateTime::now_utc())
}

pub(crate) fn is_stale_at(
    job: &Job,
    is_running: &impl Fn(u32) -> bool,
    now: time::OffsetDateTime,
) -> bool {
    if !job.status.is_active() {
        return false;
    }
    match job.pid {
        Some(pid) => !is_running(pid),
        None => {
            job.status == Status::Queued
                && time::OffsetDateTime::parse(
                    &job.created_at,
                    &time::format_description::well_known::Rfc3339,
                )
                .ok()
                .is_some_and(|t| now - t > time::Duration::seconds(60))
        }
    }
}

pub(crate) fn mark_dead(job: &mut Job) {
    job.status = Status::Failed;
    job.error = Some("worker exited unexpectedly".into());
    job.phase = None;
    // The last write the worker made is the best estimate of when it died; the sweep may notice
    // much later.
    job.completed_at = Some(job.updated_at.clone());
}

/// Pure form of the liveness sweep over in-memory summaries (used by tests); returns changed jobs.
#[cfg(test)]
fn finalize_dead(jobs: &mut [Job], is_running: impl Fn(u32) -> bool) -> Vec<Job> {
    let mut changed = Vec::new();
    for job in jobs {
        if is_stale(job, &is_running) {
            mark_dead(job);
            job.updated_at = crate::now_rfc3339();
            changed.push(job.clone());
        }
    }
    changed
}

/// Persisted liveness sweep. Each candidate is re-checked under the state lock against its job file,
/// so a worker that finished between our read and the pid check keeps its real result.
fn sweep_dead(store: &Store, is_running: impl Fn(u32) -> bool) {
    let candidates: Vec<String> = store
        .load()
        .jobs
        .iter()
        .filter(|j| is_stale(j, &is_running))
        .map(|j| j.id.clone())
        .collect();
    for id in candidates {
        let mut orphaned = None;
        let updated = store.update_job(&id, |job| {
            if is_stale(job, &is_running) {
                // A background worker led its own process group: its opencode may have outlived it.
                orphaned = job.pid;
                mark_dead(job);
            }
        });
        if let Some(pgid) = orphaned {
            crate::process::kill_orphaned_group(pgid);
        }
        if let Ok(None) = updated {
            // No job file (pruned or never written): fix the summary alone.
            let _ = store.update(|state| {
                if let Some(job) = state.jobs.iter_mut().find(|j| j.id == id) {
                    if is_stale(job, &is_running) {
                        mark_dead(job);
                        job.updated_at = crate::now_rfc3339();
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dead_worker_and_resolution() {
        let mut job = Job::new(Kind::Task, "x", "hello   world", Path::new("/tmp"));
        job.pid = Some(42);
        let mut jobs = vec![job.clone()];
        assert!(finalize_dead(&mut jobs, |_| true).is_empty());
        assert_eq!(finalize_dead(&mut jobs, |_| false).len(), 1);
        assert_eq!(jobs[0].status, Status::Failed);
        assert_eq!(
            resolve(&jobs, &job.id[..5], |_| true)
                .expect("valid test or invariant")
                .id,
            job.id
        );
        assert!(resolve(&jobs, "missing", |_| true).is_err());
    }

    #[test]
    fn cancel_does_not_overwrite_a_finished_job() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let store = Store {
            workspace: tmp.path().join("ws"),
            dir: tmp.path().join("state"),
            prefs_file: tmp.path().join("config.json"),
        };
        let mut job = Job::new(Kind::Task, "x", "y", &store.workspace);
        job.status = Status::Running;
        store.write_job_file(&job).expect("write");
        store.upsert_job(&job).expect("upsert");
        // The worker completes after the canceller read its (now stale) snapshot.
        store
            .update_job(&job.id, |j| j.status = Status::Completed)
            .expect("complete");
        let err = cancel(&store, &job).expect_err("must refuse");
        assert!(
            err.to_string().contains("not running (status: completed)"),
            "{err}"
        );
        let now = store.read_job_file(&job.id).expect("job");
        assert_eq!(now.status, Status::Completed);
        // An active job is cancelled.
        let mut live = Job::new(Kind::Task, "x", "y", &store.workspace);
        live.status = Status::Queued;
        store.write_job_file(&live).expect("write");
        store.upsert_job(&live).expect("upsert");
        assert_eq!(
            cancel(&store, &live).expect("cancel").status,
            Status::Cancelled
        );
    }
}
