//! Subcommand dispatch (DESIGN.md §3).

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

use crate::args::{self, Parsed, Spec, UsageError};
use crate::codex;
use crate::exit;
use crate::git;
use crate::jobs::{self, Engine, Job, JobResult, Kind, Status, TaskRequest};
use crate::model::{self, Resolution};
use crate::opencode::{self, Progress, RunOutcome, RunSpec, Tokens};
use crate::permissions::Profile;
use crate::render;
use crate::review::{self, Flavor, RunFacts};
use crate::secrets::{self, Redacted};
use crate::state::{self, Store};
use crate::worktree;

const SUBCOMMANDS: &[&str] = &[
    "setup",
    "ask",
    "review",
    "adversarial-review",
    "task",
    "task-worker",
    "task-resume-candidate",
    "image",
    "status",
    "result",
    "cancel",
    "transfer",
    "models",
    "hook",
];

fn usage_for(sub: &str) -> &'static str {
    match sub {
        "setup" => "setup [--enable-review-gate|--disable-review-gate] [--default-model M] [--gate-model M] [--alias name=provider/model]... [--unalias name]... [--codex-model M] [--codex-effort E] [--codex-env NAME=VALUE]... [--codex-unset-env NAME]... [--codex-command-timeout SECS] [--json] [--cwd DIR]",
        "ask" => "ask [--engine opencode|codex] [--model M] [--effort E] [--file PATH]... [--no-redact] [--json] [--cwd DIR] <prompt>",
        "review" => "review [--engine opencode|codex] [--base REF] [--scope auto|working-tree|branch] [--model M] [--effort E] [--background] [--fail-on-findings] [--no-redact] [--json] [--cwd DIR]",
        "adversarial-review" => "adversarial-review [--engine opencode|codex] [--base REF] [--scope auto|working-tree|branch] [--model M] [--effort E] [--background] [--fail-on-findings] [--no-redact] [--json] [--cwd DIR] [focus text...]",
        "task" => "task [--engine opencode|codex] [--write|--read-only] [--worktree] [--resume-last|--resume|--session ID|--fresh] [--fork] [--model M] [--effort E] [--agent A] [--env NAME=VALUE]... [--command-timeout SECS] [--add-dir DIR]... [--no-mcp] [--background] [--prompt-file F|-] [--no-redact] [--json] [--cwd DIR] [prompt...]",
        "task-worker" => "task-worker --job-id ID [--cwd DIR]",
        "task-resume-candidate" => "task-resume-candidate [--engine opencode|codex] [--cwd DIR]",
        "image" => "image [--out FILE] [--force] [--image FILE]... [--model M] [--effort E] [--background] [--no-redact] [--json] [--cwd DIR] <what to draw>",
        "status" => "status [job-id] [--all] [--wait] [--timeout-ms N] [--json] [--cwd DIR]",
        "result" => "result [job-id] [--json] [--cwd DIR]",
        "cancel" => "cancel [job-id] [--json] [--cwd DIR]",
        "transfer" => "transfer [--source CLAUDE-JSONL] [--json] [--cwd DIR]",
        "models" => "models [filter] [--json] [--cwd DIR]",
        "hook" => "hook session-start|session-end|stop",
        _ => "",
    }
}

fn print_all_usage(to_stderr: bool) {
    let mut text = String::from("usage: relay-companion <subcommand> [options]\n\n");
    for sub in SUBCOMMANDS {
        text.push_str(&format!("  {}\n", usage_for(sub)));
    }
    if to_stderr {
        eprint!("{text}");
    } else {
        print!("{text}");
    }
}

fn spec_for(sub: &str) -> Spec {
    match sub {
        "ask" => Spec {
            values: &["cwd", "engine", "model", "effort"],
            multi: &["file"],
            flags: &["json", "no-redact", "wait"],
            short: &[('C', "cwd"), ('m', "model"), ('f', "file")],
            free_text_after_first_positional: true,
        },
        "review" | "adversarial-review" => Spec {
            values: &["cwd", "engine", "base", "scope", "model", "effort"],
            multi: &[],
            flags: &[
                "json",
                "background",
                "wait",
                "no-redact",
                "fail-on-findings",
            ],
            short: &[('C', "cwd"), ('m', "model")],
            free_text_after_first_positional: sub == "adversarial-review",
        },
        "task" => Spec {
            values: &[
                "cwd",
                "engine",
                "model",
                "effort",
                "agent",
                "session",
                "prompt-file",
                "command-timeout",
            ],
            multi: &["env", "add-dir"],
            flags: &[
                "json",
                "write",
                "read-only",
                "worktree",
                "resume-last",
                "resume",
                "fresh",
                "fork",
                "background",
                "wait",
                "no-redact",
                "no-mcp",
            ],
            short: &[('C', "cwd"), ('m', "model")],
            free_text_after_first_positional: true,
        },
        "image" => Spec {
            values: &["cwd", "out", "model", "effort"],
            multi: &["image"],
            flags: &["json", "force", "background", "wait", "no-redact"],
            short: &[('C', "cwd"), ('m', "model"), ('o', "out"), ('i', "image")],
            free_text_after_first_positional: true,
        },
        "task-resume-candidate" => Spec {
            values: &["cwd", "engine"],
            multi: &[],
            flags: &["json"],
            short: &[('C', "cwd")],
            free_text_after_first_positional: false,
        },
        "task-worker" => Spec {
            values: &["cwd", "job-id"],
            multi: &[],
            flags: &["json"],
            short: &[('C', "cwd")],
            free_text_after_first_positional: false,
        },
        "transfer" => Spec {
            values: &["cwd", "source"],
            multi: &[],
            flags: &["json"],
            short: &[('C', "cwd")],
            free_text_after_first_positional: false,
        },
        "status" => Spec {
            values: &["cwd", "timeout-ms"],
            multi: &[],
            flags: &["json", "all", "wait"],
            short: &[('C', "cwd")],
            free_text_after_first_positional: false,
        },
        "setup" => Spec {
            values: &[
                "cwd",
                "default-model",
                "gate-model",
                "codex-model",
                "codex-effort",
                "codex-command-timeout",
            ],
            multi: &["alias", "unalias", "codex-env", "codex-unset-env"],
            flags: &["json", "enable-review-gate", "disable-review-gate"],
            short: &[('C', "cwd")],
            free_text_after_first_positional: false,
        },
        _ => Spec {
            values: &["cwd"],
            multi: &[],
            flags: &["json"],
            short: &[('C', "cwd")],
            free_text_after_first_positional: false,
        },
    }
}

fn usage<T>(msg: impl Into<String>) -> Result<T> {
    Err(UsageError(msg.into()).into())
}

/// Entry point; returns the exit code.
pub fn run(argv: Vec<OsString>) -> i32 {
    let Some(first) = argv.first() else {
        print_all_usage(false);
        return exit::OK;
    };
    let sub = first.to_string_lossy().into_owned();
    let rest = &argv[1..];
    if sub == crate::codex::HOST_COMMAND {
        return crate::codex::host(rest);
    }
    if matches!(sub.as_str(), "help" | "--help" | "-h") {
        print_all_usage(false);
        return exit::OK;
    }
    // Only among the leading options: after the first word that is not an option, `--help` is part
    // of a prompt (`task explain --help handling`).
    if rest
        .iter()
        .take_while(|a| a.to_string_lossy().starts_with('-') && *a != "--")
        .any(|a| a == "--help")
    {
        if SUBCOMMANDS.contains(&sub.as_str()) {
            println!("usage: relay-companion {}", usage_for(&sub));
        } else {
            print_all_usage(false);
        }
        return exit::OK;
    }
    let result = match sub.as_str() {
        "ask" => cmd_ask(rest),
        "review" => cmd_review(rest, false),
        "adversarial-review" => cmd_review(rest, true),
        "task" => cmd_task(rest),
        "task-worker" => cmd_worker(rest),
        "image" => cmd_image(rest),
        "task-resume-candidate" => cmd_resume_candidate(rest),
        "status" => cmd_status(rest),
        "result" => cmd_result(rest),
        "cancel" => cmd_cancel(rest),
        "transfer" => cmd_transfer(rest),
        "models" => cmd_models(rest),
        "setup" => cmd_setup(rest),
        "hook" => match rest.first() {
            Some(event) => Ok(crate::hook::run(&event.to_string_lossy())),
            None => usage("hook needs an event"),
        },
        other => {
            eprintln!("error: unknown subcommand {other}");
            print_all_usage(true);
            return exit::USAGE;
        }
    };
    match result {
        Ok(code) => code,
        Err(e) => report_error(&sub, &e),
    }
}

fn report_error(sub: &str, e: &anyhow::Error) -> i32 {
    if let Some(u) = e.downcast_ref::<UsageError>() {
        eprintln!("error: {u}\nusage: {}", usage_for(sub));
        return exit::USAGE;
    }
    // Only a failure to start opencode itself, not any missing file (a deleted cwd, a bad TMPDIR).
    if e.chain()
        .any(|c| c.downcast_ref::<crate::opencode::Missing>().is_some())
    {
        eprintln!("opencode is not installed. Run /relay:setup.");
        return exit::OPENCODE_MISSING;
    }
    if e.chain()
        .any(|c| c.downcast_ref::<codex::Missing>().is_some())
    {
        eprintln!(
            "Codex CLI is not installed. Install it with `npm i -g @openai/codex`, then sign in with `codex login`."
        );
        return exit::OPENCODE_MISSING;
    }
    eprintln!("error: {e:#}");
    exit::FAILURE
}

// ---------------------------------------------------------------------------------------------
// shared context and job tracking

struct Ctx {
    cwd: PathBuf,
    json: bool,
    store: Store,
}

fn ctx(p: &Parsed) -> Result<Ctx> {
    let current = std::env::current_dir()?;
    let cwd = match p.value("cwd") {
        Some(c) => {
            let c = PathBuf::from(c);
            if c.is_absolute() {
                c
            } else {
                current.join(c)
            }
        }
        None => current,
    };
    if !cwd.is_dir() {
        bail!("Directory not found: {}", cwd.display());
    }
    let workspace = state::workspace_root(&cwd);
    Ok(Ctx {
        json: p.flag("json"),
        store: Store::for_workspace(&workspace),
        cwd,
    })
}

fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_default()
    );
}

/// What an executor hands back to be stored on the job.
pub struct Done {
    pub status: Status,
    pub error: Option<String>,
    pub result: JobResult,
    pub tokens: Tokens,
    pub cost: f64,
    pub touched: Vec<String>,
    pub session: Option<String>,
    pub model: Option<String>,
    pub needs_attention: bool,
}

/// Totals over one or more runs of the same job.
#[derive(Default)]
struct Acc {
    engine: Engine,
    tokens: Tokens,
    cost: f64,
    touched: Vec<String>,
    session: Option<String>,
}

impl Acc {
    fn new(engine: Engine) -> Self {
        Self {
            engine,
            ..Default::default()
        }
    }

    fn add(&mut self, o: &RunOutcome) {
        if self.engine == Engine::Codex && o.tokens != Tokens::default() {
            // Codex counts the whole thread: a second run in it already includes the first.
            self.tokens = Tokens::default();
        }
        self.tokens.total += o.tokens.total;
        self.tokens.input += o.tokens.input;
        self.tokens.output += o.tokens.output;
        self.tokens.reasoning += o.tokens.reasoning;
        self.tokens.cache_read += o.tokens.cache_read;
        self.tokens.cache_write += o.tokens.cache_write;
        self.cost += o.cost;
        for f in &o.touched_files {
            if !self.touched.contains(f) {
                self.touched.push(f.clone());
            }
        }
        if self.session.is_none() {
            self.session.clone_from(&o.session_id);
        }
    }
}

/// A job record kept up to date while opencode runs (foreground and background alike).
pub struct Tracker {
    pub store: Store,
    pub job: Job,
    echo: bool,
}

/// Forces progress lines onto stderr even when it is not a terminal (debugging).
pub const PROGRESS_ENV: &str = "RELAY_COMPANION_PROGRESS";

/// Whether to echo progress to stderr: only for a person at a terminal. Claude Code reads a command's
/// stderr into its context, where a line per tool call would only repeat what the final answer and the
/// job log already hold.
fn progress_wanted(requested: bool) -> bool {
    use std::io::IsTerminal;
    requested
        && (std::io::stderr().is_terminal()
            || [PROGRESS_ENV, "OPENCODE_COMPANION_PROGRESS"]
                .iter()
                .any(|name| std::env::var_os(name).is_some_and(|v| v == "1")))
}

impl Tracker {
    /// New job, created `running` with this process as owner.
    pub fn begin(
        store: &Store,
        kind: Kind,
        title: &str,
        summary: &str,
        request: Option<TaskRequest>,
        echo: bool,
    ) -> Result<Self> {
        let mut job = Job::new(kind, title, summary, &store.workspace);
        job.write = request.as_ref().is_some_and(|r| r.write);
        job.model = request.as_ref().and_then(|r| r.model.clone());
        job.engine = request.as_ref().map(|r| r.engine).unwrap_or_default();
        job.request = request;
        job.log_file = Some(store.log_file(&job.id));
        Self::start(store, job, progress_wanted(echo), true)
    }

    /// Take over a queued job (background worker).
    pub fn adopt(store: &Store, job: Job, echo: bool) -> Result<Self> {
        Self::start(store, job, echo, false)
    }

    fn start(store: &Store, job: Job, echo: bool, is_new: bool) -> Result<Self> {
        let now = crate::now_rfc3339();
        let log_file = store.log_file(&job.id);
        let job = if is_new {
            let mut job = job;
            job.status = Status::Running;
            job.pid = Some(std::process::id());
            job.started_at = Some(now.clone());
            job.updated_at = now;
            job.log_file = Some(log_file);
            store.write_job_file(&job)?;
            store.upsert_job(&job)?;
            job
        } else {
            let me = std::process::id();
            let job = store
                .update_job(&job.id, |j| {
                    jobs::claim(j, me);
                    if j.log_file.is_none() {
                        j.log_file = Some(log_file);
                    }
                })?
                .ok_or_else(|| anyhow!("No job file for {}", job.id))?;
            if !jobs::is_claimed_by(&job, me) && job.status != Status::Cancelled {
                bail!(
                    "Job {} is {:?}, not queued: not running it again",
                    job.id,
                    job.status
                );
            }
            job
        };
        store.log(&job.id, "started");
        Ok(Self {
            store: store.clone(),
            job,
            echo,
        })
    }

    /// Apply a change to this job's record under the state lock and refresh the in-memory copy.
    pub fn apply(&mut self, f: impl FnOnce(&mut Job)) {
        if let Ok(Some(job)) = self.store.update_job(&self.job.id, f) {
            self.job = job;
        }
    }

    pub fn log(&self, message: &str) {
        self.store.log(&self.job.id, message);
        if self.echo {
            eprintln!("[{}] {message}", self.job.engine.name());
        }
    }

    pub fn set_phase(&mut self, phase: &str) {
        if self.job.phase.as_deref() != Some(phase) {
            let phase = phase.to_owned();
            self.apply(|j| j.phase = Some(phase));
        }
    }

    pub fn progress(&mut self, p: &Progress) {
        let line = p
            .log_line()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        // Tool summaries quote commands and paths; the log is kept on disk. Redacted before the cut,
        // which could leave a fragment no rule recognises, and with the `tool: ` label off, so rules
        // anchored at the start of a line see the command itself.
        let mut line = match line.split_once(": ") {
            Some((label, rest)) if !label.contains(' ') => {
                format!("{label}: {}", secrets::redact(rest).text)
            }
            _ => secrets::redact(&line).text,
        };
        if line.chars().count() > 200 {
            line = line.chars().take(200).collect::<String>() + "…";
        }
        self.log(&line);
        let current = self.job.phase.clone();
        match p {
            Progress::Tool(t) => self.set_phase(&t.tool.clone()),
            Progress::Text { .. } => self.set_phase("answering"),
            Progress::ProviderRetry { .. } => self.set_phase("provider-retry"),
            Progress::Preparing(_) => self.set_phase("preparing-sandbox"),
            Progress::Started { session_id } => {
                let s = session_id.clone();
                self.apply(|j| {
                    j.opencode_session = Some(s);
                    if current.as_deref() != Some("running") {
                        j.phase = Some("running".into());
                    }
                });
            }
            Progress::StepFinished { tokens, cost, .. } => {
                let (tokens, cost) = (*tokens, *cost);
                self.apply(|j| {
                    j.tokens.total += tokens;
                    j.cost += cost;
                });
            }
            _ => {}
        }
    }

    pub fn finish(mut self, done: Done) -> Result<Job> {
        let now = crate::now_rfc3339();
        self.apply(|j| {
            j.status = done.status;
            j.error = done.error;
            j.result = Some(done.result);
            j.tokens = done.tokens;
            j.cost = done.cost;
            j.touched_files = done.touched;
            if done.session.is_some() {
                j.opencode_session = done.session;
            }
            if done.model.is_some() {
                j.model = done.model;
            }
            j.phase = None;
            j.completed_at = Some(now);
        });
        self.store.log(
            &self.job.id,
            match self.job.status {
                Status::Completed => "completed",
                Status::Cancelled => "cancelled",
                _ => "failed",
            },
        );
        Ok(self.job)
    }

    pub fn fail(mut self, message: &str) -> Result<Job> {
        let now = crate::now_rfc3339();
        let msg = message.to_owned();
        self.apply(|j| {
            j.status = Status::Failed;
            j.error = Some(msg);
            j.phase = None;
            j.completed_at = Some(now);
        });
        self.store.log(&self.job.id, &format!("failed: {message}"));
        Ok(self.job)
    }
}

/// Finalise a tracker from an executor result. `Err` keeps the original error for exit-code mapping.
pub fn conclude(t: Tracker, r: Result<Done>) -> Result<(Job, bool)> {
    match r {
        Ok(done) => {
            let attention = done.needs_attention;
            Ok((t.finish(done)?, attention))
        }
        Err(e) => {
            let _ = t.fail(&format!("{e:#}"));
            Err(e)
        }
    }
}

/// Cancel a job and its whole process tree.
pub fn cancel_tree(store: &Store, job: &Job) -> Result<Job> {
    jobs::cancel(store, job)
}

// ---------------------------------------------------------------------------------------------
// helpers shared by executors

fn merge_redactions(into: &mut Redacted, r: &Redacted) {
    for (kind, n) in &r.hits {
        if let Some(e) = into.hits.iter_mut().find(|(k, _)| k == kind) {
            e.1 += n;
        } else {
            into.hits.push((kind.clone(), *n));
        }
    }
}

fn redact_into(text: &str, enabled: bool, acc: &mut Redacted) -> String {
    if !enabled {
        return text.to_owned();
    }
    let r = secrets::redact(text);
    merge_redactions(acc, &r);
    r.text
}

fn resolve_model(requested: Option<&str>, store: &Store) -> Result<Option<String>> {
    Ok(match model::resolve(requested, store)? {
        Resolution::Model(m) => Some(m),
        Resolution::Default => None,
    })
}

/// The engine, model and effort of a run, checked and written to the job record.
///
/// opencode: the model resolves through aliases and may be left to opencode, the effort is passed as
/// given. Codex: both always have a value, and nothing falls back to another model.
fn settle_model(t: &mut Tracker, req: &TaskRequest) -> Result<(Option<String>, Option<String>)> {
    if req.engine == Engine::Opencode {
        let model = resolve_model(req.model.as_deref(), &t.store)?;
        let resolved = model.clone();
        t.apply(|j| j.model = resolved);
        return Ok((model, req.effort.clone()));
    }
    let prefs = t.store.load().config.codex;
    let model = req
        .model
        .clone()
        .or(prefs.model)
        .unwrap_or_else(|| codex::DEFAULT_MODEL.into());
    let effort = req
        .effort
        .clone()
        .or(prefs.effort)
        .unwrap_or_else(|| codex::DEFAULT_EFFORT.into());
    let (m, e) = (model.clone(), effort.clone());
    t.apply(|j| {
        j.model = Some(m);
        j.effort = Some(e);
    });
    Ok((Some(model), Some(effort)))
}

fn run_engine(
    t: &mut Tracker,
    req: &TaskRequest,
    spec: &RunSpec,
    images: &[PathBuf],
) -> Result<RunOutcome> {
    t.set_phase("running");
    if req.engine == Engine::Opencode {
        return opencode::run(spec, &mut |p| t.progress(p));
    }
    let prefs = t.store.load().config.codex;
    let mut env = prefs.env;
    env.extend(req.env.clone());
    let opts = codex::Options {
        env,
        command_timeout: req
            .command_timeout
            .or(prefs.command_timeout)
            .map_or(codex::COMMAND_TIMEOUT, Duration::from_secs),
        add_dirs: req.add_dirs.clone(),
        no_mcp: req.no_mcp,
        images: images.to_vec(),
        state_dir: t.store.dir.clone(),
    };
    codex::run(spec, &opts, &mut |p| t.progress(p))
}

/// `--engine`, and the model and effort checked for it.
fn engine_args(p: &Parsed) -> Result<Engine> {
    let engine = match p.value("engine") {
        None => Engine::default(),
        Some(name) => Engine::parse(name).ok_or_else(|| {
            UsageError(format!("invalid --engine {name} (use opencode or codex)"))
        })?,
    };
    if engine == Engine::Codex {
        check_codex_model(p.value("model"), p.value("effort"))?;
    }
    Ok(engine)
}

/// Codex takes the effort inside a TOML string, and both go on a command line: plain names only.
fn check_codex_model(model: Option<&str>, effort: Option<&str>) -> Result<()> {
    let plain = |s: &str| {
        s.starts_with(|c: char| c.is_ascii_alphanumeric())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_./:".contains(c))
    };
    if let Some(m) = model.filter(|m| !plain(m)) {
        return usage(format!("invalid Codex model {m}"));
    }
    if let Some(e) = effort.filter(|e| !e.chars().all(|c| c.is_ascii_lowercase()) || e.is_empty()) {
        return usage(format!(
            "invalid Codex effort {e} (for example low, medium or high)"
        ));
    }
    Ok(())
}

fn seconds(p: &Parsed, name: &str) -> Result<Option<u64>> {
    match p.value(name) {
        None => Ok(None),
        Some(v) => match v.parse::<u64>() {
            Ok(n) if n > 0 => Ok(Some(n)),
            _ => usage(format!("invalid --{name} {v} (seconds, more than 0)")),
        },
    }
}

/// What a read-only run left behind in the repository.
enum Guard {
    /// opencode reported writing files (its tools are denied writes, so this means they got through):
    /// the run fails.
    Violation(String),
    /// Files changed while opencode ran, but opencode reported no write: most likely the user or
    /// another tool editing meanwhile. Reported, not failed.
    Note(String),
}

impl Guard {
    /// Apply to a finished run: a violation fails it, a note is appended to its output.
    fn apply(guard: Option<Self>, rendered: &mut String) -> (Status, Option<String>) {
        match guard {
            Some(Guard::Violation(w)) => {
                eprintln!("{w}");
                (Status::Failed, Some(w))
            }
            Some(Guard::Note(n)) => {
                eprintln!("{n}");
                rendered.push_str("\n\n");
                rendered.push_str(&n);
                (Status::Completed, None)
            }
            None => (Status::Completed, None),
        }
    }
}

/// Compare the repository with its snapshot from before a read-only run. `touched` are the files
/// opencode's own write/edit/patch tools reported as written.
fn violation(
    root: &Path,
    before: &Option<git::Snapshot>,
    touched: &[String],
    engine: Engine,
) -> Option<Guard> {
    let before = before.as_ref()?;
    let after = git::fingerprint(root).ok()?;
    let changed = git::changed_paths(before, &after);
    if !touched.is_empty() {
        let mut files: Vec<String> = touched.to_vec();
        files.extend(
            changed
                .iter()
                .filter(|p| !touched.iter().any(|t| Path::new(t).ends_with(p.as_str())))
                .cloned(),
        );
        return Some(Guard::Violation(format!(
            "WARNING: the read-only run changed files: {}",
            files.join(", ")
        )));
    }
    let name = engine.name();
    (!changed.is_empty()).then(|| {
        Guard::Note(format!(
            "Note: these files changed while {name} ran, but {name} reported no writes (most \
             likely edits made meanwhile): {}",
            changed.join(", ")
        ))
    })
}

fn done_from(
    status: Status,
    error: Option<String>,
    result: JobResult,
    acc: Acc,
    model: Option<String>,
) -> Done {
    Done {
        status,
        error,
        result,
        tokens: acc.tokens,
        cost: acc.cost,
        touched: acc.touched,
        session: acc.session,
        model,
        needs_attention: false,
    }
}

// ---------------------------------------------------------------------------------------------
// ask

fn cmd_ask(rest: &[OsString]) -> Result<i32> {
    let p = args::parse(rest, &spec_for("ask"))?;
    let c = ctx(&p)?;
    let prompt = p.text();
    if prompt.trim().is_empty() {
        return usage("ask needs a prompt");
    }
    let engine = engine_args(&p)?;
    let req = TaskRequest {
        engine,
        cwd: c.cwd.clone(),
        prompt: prompt.clone(),
        model: p.value("model").map(str::to_owned),
        effort: p.value("effort").map(str::to_owned),
        redact: !p.flag("no-redact"),
        ..Default::default()
    };
    let mut t = Tracker::begin(
        &c.store,
        Kind::Ask,
        &format!("{} ask", engine.name()),
        &prompt,
        Some(req.clone()),
        !c.json,
    )?;
    let r = exec_ask(&mut t, &req, p.all("file"));
    let (job, _) = conclude(t, r)?;
    let answer = job
        .result
        .as_ref()
        .map(|r| r.raw.clone())
        .unwrap_or_default();
    if c.json {
        print_json(&json!({
            "answer": answer,
            "model": job.model,
            "session": job.opencode_session,
            "tokens": job.tokens.total,
            "cost": job.cost,
        }));
    } else {
        println!("{answer}\n");
        println!("{}", render::footer(&job));
    }
    Ok(exit::OK)
}

fn exec_ask(t: &mut Tracker, req: &TaskRequest, files: &[String]) -> Result<Done> {
    let config = t.store.load().config;
    let tmp = tempfile::TempDir::new()?;
    let mut red = Redacted::default();
    let mut names = Vec::new();
    for f in files {
        let given = PathBuf::from(f);
        let src = if given.is_absolute() {
            given
        } else {
            req.cwd.join(given)
        };
        if !src.exists() {
            bail!("File not found: {f}");
        }
        if !src.is_file() {
            bail!("Not a file: {f}");
        }
        let base = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".into());
        let mut name = base.clone();
        let mut n = 1;
        while tmp.path().join(&name).exists() {
            name = format!("{n}-{base}");
            n += 1;
        }
        let dest = tmp.path().join(&name);
        match std::fs::read_to_string(&src) {
            Ok(text) if req.redact => {
                let r = secrets::redact(&text);
                merge_redactions(&mut red, &r);
                std::fs::write(&dest, r.text)?;
            }
            // Not text: redaction cannot look inside, so it is not handed over unredacted.
            Err(e) if req.redact && e.kind() == std::io::ErrorKind::InvalidData => bail!(
                "{} is not a text file, so its secrets cannot be redacted. Pass --no-redact to send it as is.",
                src.display()
            ),
            _ => {
                std::fs::copy(&src, &dest)?;
            }
        }
        names.push(name);
    }
    let mut prompt = redact_into(&req.prompt, req.redact, &mut red);
    if !names.is_empty() {
        prompt.push_str(&format!(
            "\n\nFiles provided in the working directory: {}",
            names.join(", ")
        ));
    }
    if let Some(notice) = red.notice() {
        eprintln!("{notice}");
    }
    let (model, effort) = settle_model(t, req)?;
    let spec = RunSpec {
        dir: tmp.path().to_path_buf(),
        prompt,
        model: model.clone(),
        variant: effort,
        agent: None,
        session: None,
        title: Some("opencode ask".into()),
        profile: Profile::ReadOnly,
        pure: config.pure_readonly,
        timeout: None,
        strip_repo_env: true,
        archived: true,
        fork: false,
    };
    let outcome = run_engine(t, req, &spec, &[])?;
    if !outcome.succeeded() {
        bail!("{}", outcome.failure_message());
    }
    let mut acc = Acc::new(req.engine);
    acc.add(&outcome);
    let result = JobResult {
        rendered: outcome.answer.clone(),
        raw: outcome.answer,
        ..Default::default()
    };
    Ok(done_from(Status::Completed, None, result, acc, model))
}

// ---------------------------------------------------------------------------------------------
// reviews

fn cmd_review(rest: &[OsString], adversarial: bool) -> Result<i32> {
    let sub = if adversarial {
        "adversarial-review"
    } else {
        "review"
    };
    let p = args::parse(rest, &spec_for(sub))?;
    let c = ctx(&p)?;
    let focus = p.text();
    if !adversarial && !focus.trim().is_empty() {
        return usage(
            "review takes no focus text; use /relay:adversarial-review <focus> to steer a review",
        );
    }
    if let Some(scope) = p.value("scope") {
        if !["auto", "working-tree", "branch"].contains(&scope) {
            return usage(format!(
                "invalid --scope {scope} (use auto, working-tree or branch)"
            ));
        }
    }
    let engine = engine_args(&p)?;
    let req = TaskRequest {
        engine,
        cwd: c.cwd.clone(),
        model: p.value("model").map(str::to_owned),
        effort: p.value("effort").map(str::to_owned),
        base: p.value("base").map(str::to_owned),
        scope: p.value("scope").map(str::to_owned),
        focus: (!focus.trim().is_empty()).then_some(focus.clone()),
        redact: !p.flag("no-redact"),
        ..Default::default()
    };
    let (kind, title) = if adversarial {
        (Kind::AdversarialReview, "adversarial review")
    } else {
        (Kind::Review, "review")
    };
    let title = &format!("{} {title}", engine.name());
    let summary = if focus.trim().is_empty() {
        "review of local git changes".to_owned()
    } else {
        focus
    };
    if p.flag("background") {
        return background(&c, kind, title, &summary, req);
    }
    let mut t = Tracker::begin(&c.store, kind, title, &summary, Some(req.clone()), !c.json)?;
    let r = execute(&mut t, &req);
    let (job, attention) = conclude(t, r)?;
    Ok(present(&c, &job, p.flag("fail-on-findings") && attention))
}

fn exec_review(t: &mut Tracker, flavor: Flavor, req: &TaskRequest) -> Result<Done> {
    let config = t.store.load().config;
    let root = git::repo_root(&req.cwd)?;
    let target = git::resolve_target(&root, req.base.as_deref(), req.scope.as_deref())?;
    let mut ctx = git::collect_context(&root, &target)?;
    let mut red = Redacted::default();
    ctx.content = redact_into(&ctx.content, req.redact, &mut red);
    let focus = req
        .focus
        .as_deref()
        .map(|f| redact_into(f, req.redact, &mut red));
    let prompt = review::build_prompt(flavor, &ctx, focus.as_deref());
    let (model, effort) = settle_model(t, req)?;
    let before = git::fingerprint(&root).ok();
    let mut spec = RunSpec {
        dir: root.clone(),
        prompt,
        model: model.clone(),
        variant: effort,
        agent: None,
        session: None,
        title: Some("opencode review".into()),
        profile: Profile::ReadOnly,
        pure: config.pure_readonly,
        timeout: None,
        strip_repo_env: false,
        archived: true,
        fork: false,
    };
    let mut acc = Acc::new(req.engine);
    let first = run_engine(t, req, &spec, &[])?;
    if !first.succeeded() {
        bail!("{}", first.failure_message());
    }
    acc.add(&first);
    let mut answer = first.answer.clone();
    let mut parsed = review::parse(&answer);
    if let (Err(err), Some(session)) = (&parsed, first.session_id.clone()) {
        t.log("answer was not valid review JSON; asking for one repair");
        spec.session = Some(session);
        spec.prompt = review::repair_prompt(err);
        let second = run_engine(t, req, &spec, &[])?;
        acc.add(&second);
        if second.succeeded() {
            answer = second.answer;
            parsed = review::parse(&answer);
        }
    }
    let guard = violation(&root, &before, &acc.touched, req.engine);
    let facts = RunFacts {
        engine: req.engine,
        model: model.clone(),
        tokens: acc.tokens.total,
        cost: acc.cost,
        opencode_session: acc.session.clone(),
        redaction_notice: red.notice(),
    };
    let label = if matches!(flavor, Flavor::Adversarial) {
        "adversarial review"
    } else {
        "review"
    };
    let mut result = JobResult {
        raw: answer.clone(),
        ..Default::default()
    };
    let mut attention = false;
    match parsed {
        Ok(out) => {
            result.rendered = review::render(label, ctx.target.label(), &out, &facts);
            result.parsed = serde_json::to_value(&out).ok();
            attention = out.verdict == "needs-attention";
        }
        Err(err) => {
            result.rendered =
                review::render_unparsed(label, ctx.target.label(), &answer, &err, &facts);
            result.parse_error = Some(err);
        }
    }
    let (status, error) = Guard::apply(guard, &mut result.rendered);
    let mut done = done_from(status, error, result, acc, model);
    done.needs_attention = attention;
    Ok(done)
}

// ---------------------------------------------------------------------------------------------
// task

fn read_stdin() -> Result<String> {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s)?;
    Ok(s)
}

fn cmd_task(rest: &[OsString]) -> Result<i32> {
    let p = args::parse(rest, &spec_for("task"))?;
    let c = ctx(&p)?;
    let write = p.flag("write");
    // Already the default: accepted so that a caller can say it.
    if write && p.flag("read-only") {
        return usage("--read-only conflicts with --write");
    }
    let worktree_flag = p.flag("worktree");
    if worktree_flag && !write {
        return usage("--worktree requires --write");
    }
    let resume = p.flag("resume-last") || p.flag("resume");
    if p.flag("fresh") && (resume || p.value("session").is_some()) {
        return usage("--fresh conflicts with --resume-last, --resume and --session");
    }
    if resume && p.value("session").is_some() {
        return usage("--session conflicts with --resume-last and --resume");
    }
    let engine = engine_args(&p)?;
    let command_timeout = seconds(&p, "command-timeout")?;
    let mut env = std::collections::BTreeMap::new();
    for text in p.all("env") {
        let (name, value) = codex::parse_env(text).map_err(UsageError)?;
        env.insert(name, value);
    }
    if engine == Engine::Codex && p.value("agent").is_some() {
        return usage("--agent is for opencode only");
    }
    let no_mcp = p.flag("no-mcp");
    let mut add_dirs = Vec::new();
    for dir in p.all("add-dir") {
        add_dirs.push(codex::check_add_dir(&c.cwd.join(dir)).map_err(UsageError)?);
    }
    let codex_only = !env.is_empty() || command_timeout.is_some() || no_mcp || !add_dirs.is_empty();
    if engine == Engine::Opencode && codex_only {
        return usage("--env, --command-timeout, --add-dir and --no-mcp need --engine codex");
    }
    if !write && !add_dirs.is_empty() {
        return usage("--add-dir requires --write");
    }
    if p.flag("fork") && !resume && p.value("session").is_none() {
        return usage("--fork needs --resume-last, --resume or --session");
    }
    let mut prompt = p.text();
    if let Some(file) = p.value("prompt-file") {
        if !prompt.trim().is_empty() {
            return usage("give either prompt text or --prompt-file, not both");
        }
        prompt = if file == "-" {
            read_stdin()?
        } else {
            // Relative to --cwd, like `ask --file`.
            std::fs::read_to_string(c.cwd.join(file))
                .map_err(|e| anyhow!("Cannot read prompt file {file}: {e}"))?
        };
    }
    // stdin is read only on an explicit `--prompt-file -`: Claude Code's Bash tool may leave stdin
    // as an open, silent pipe, and an implicit read would hang the command forever.
    let mut session = p.value("session").map(str::to_owned);
    if engine == Engine::Codex {
        // It goes on codex's command line, where a leading dash would make it an option.
        let plain = |s: &String| {
            s.starts_with(|c: char| c.is_ascii_alphanumeric())
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
        };
        if let Some(s) = session.as_ref().filter(|s| !plain(s)) {
            return usage(format!("invalid Codex session id {s}"));
        }
    }
    if resume {
        let candidate = jobs::resume_candidate(&jobs::list(&c.store), engine)?;
        session = Some(candidate.and_then(|j| j.opencode_session).ok_or_else(|| {
            anyhow!(
                "No previous {} task in this session to resume.",
                engine.name()
            )
        })?);
    }
    if prompt.trim().is_empty() {
        if session.is_some() {
            prompt = "Continue from where you left off.".into();
        } else {
            return usage("task needs a prompt (text, --prompt-file or stdin)");
        }
    }
    let prompt = prompt.trim().to_owned();
    let req = TaskRequest {
        engine,
        env,
        command_timeout,
        add_dirs,
        no_mcp,
        cwd: c.cwd.clone(),
        prompt: prompt.clone(),
        model: p.value("model").map(str::to_owned),
        effort: p.value("effort").map(str::to_owned),
        agent: p.value("agent").map(str::to_owned),
        write,
        worktree: worktree_flag,
        session,
        fork: p.flag("fork"),
        redact: !p.flag("no-redact"),
        ..Default::default()
    };
    let title = &format!("{} task", engine.name());
    if p.flag("background") {
        return background(&c, Kind::Task, title, &prompt, req);
    }
    let mut t = Tracker::begin(
        &c.store,
        Kind::Task,
        title,
        &prompt,
        Some(req.clone()),
        !c.json,
    )?;
    let r = execute(&mut t, &req);
    let (job, _) = conclude(t, r)?;
    Ok(present(&c, &job, false))
}

/// Remove a task's fresh worktree (and branch) after a failure before opencode could work in it, and
/// pass the error on, saying so if the removal failed.
fn drop_worktree(
    t: &mut Tracker,
    wt: Option<&(PathBuf, crate::jobs::WorktreeInfo)>,
    e: anyhow::Error,
) -> anyhow::Error {
    let Some((root, info)) = wt else {
        return e;
    };
    match worktree::discard(root, info) {
        Ok(()) => {
            t.apply(|j| j.worktree = None);
            e
        }
        Err(d) => e.context(format!(
            "the worktree {} could not be removed: {d:#}",
            info.path.display()
        )),
    }
}

fn exec_task(t: &mut Tracker, req: &TaskRequest) -> Result<Done> {
    let config = t.store.load().config;
    let repo = git::repo_root(&req.cwd).ok();
    let mut dir = req.cwd.clone();
    let mut wt = None;
    if req.worktree {
        if !req.write {
            bail!("--worktree requires --write");
        }
        let root = repo
            .clone()
            .ok_or_else(|| anyhow!("--worktree requires a git repository"))?;
        let info = worktree::create(&root, &t.store.dir, &t.job.id)?;
        let wt_info = info.clone();
        t.apply(|j| j.worktree = Some(wt_info));
        dir = info.path.clone();
        wt = Some((root, info));
    }
    let mut red = Redacted::default();
    let prompt = redact_into(&req.prompt, req.redact, &mut red);
    if let Some(notice) = red.notice() {
        t.log(&notice);
    }
    // From here on a failure must not leave the worktree and its branch behind.
    let (model, effort) = match settle_model(t, req) {
        Ok(settled) => settled,
        Err(e) => return Err(drop_worktree(t, wt.as_ref(), e)),
    };
    let profile = if req.write {
        Profile::Write
    } else {
        Profile::ReadOnly
    };
    let guard_root = if profile == Profile::ReadOnly {
        repo.clone()
    } else {
        None
    };
    let before = guard_root.as_ref().and_then(|r| git::fingerprint(r).ok());
    let spec = RunSpec {
        dir,
        prompt,
        model: model.clone(),
        variant: effort,
        agent: req.agent.clone(),
        session: req.session.clone(),
        title: Some("opencode task".into()),
        profile,
        pure: profile == Profile::ReadOnly && config.pure_readonly,
        timeout: None,
        strip_repo_env: false,
        archived: false,
        fork: req.fork,
    };
    let outcome = match run_engine(t, req, &spec, &[]) {
        Ok(outcome) => outcome,
        Err(e) => return Err(drop_worktree(t, wt.as_ref(), e)),
    };
    let mut acc = Acc::new(req.engine);
    acc.add(&outcome);
    let mut body = String::new();
    let engine = req.engine.name();
    if let Some((root, info)) = &wt {
        // The redacted prompt: the commit message stays in git history.
        let summary: String = spec.prompt.chars().take(72).collect();
        match worktree::commit(info, engine, &summary) {
            Ok(stat) if stat.trim().is_empty() => match worktree::discard(root, info) {
                Ok(()) => body.push_str(&format!(
                    "{engine} made no changes; the worktree and its branch were removed.",
                )),
                Err(e) => body.push_str(&format!(
                    "{engine} made no changes. Could not remove the worktree: {e:#}\nWorktree: {} (branch {})",
                    info.path.display(),
                    info.branch
                )),
            },
            Ok(stat) => {
                body.push_str(&worktree::instructions(root, info, &stat));
            }
            Err(e) => body.push_str(&format!(
                "Could not commit the worktree changes: {e:#}\nWorktree: {} (branch {})",
                info.path.display(),
                info.branch
            )),
        }
    }
    if !outcome.succeeded() {
        // Keep the worktree pointer: partial work may already be committed to its branch.
        if body.is_empty() {
            bail!("{}", outcome.failure_message());
        }
        bail!("{}\n\n{body}", outcome.failure_message());
    }
    let mut rendered = outcome.answer.clone();
    if !body.is_empty() {
        rendered.push_str("\n\n");
        rendered.push_str(&body);
    }
    let guard = guard_root
        .as_ref()
        .and_then(|r| violation(r, &before, &outcome.touched_files, req.engine));
    let (status, error) = Guard::apply(guard, &mut rendered);
    let result = JobResult {
        rendered,
        raw: outcome.answer,
        ..Default::default()
    };
    Ok(done_from(status, error, result, acc, model))
}

// ---------------------------------------------------------------------------------------------
// image

/// Where `image` saves without `--out`: in the current folder, named after the job.
fn default_image_name(job_id: &str) -> String {
    format!("{job_id}.png")
}

fn cmd_image(rest: &[OsString]) -> Result<i32> {
    let p = args::parse(rest, &spec_for("image"))?;
    let c = ctx(&p)?;
    let prompt = p.text().trim().to_owned();
    if prompt.is_empty() {
        return usage("image needs a description of the picture");
    }
    check_codex_model(p.value("model"), p.value("effort"))?;
    let images: Vec<PathBuf> = p.all("image").iter().map(|f| c.cwd.join(f)).collect();
    if let Some(missing) = images.iter().find(|f| !f.is_file()) {
        bail!("File not found: {}", missing.display());
    }
    let out = p.value("out").map(|f| c.cwd.join(f));
    let force = p.flag("force");
    if let Some(out) = &out {
        check_image_target(out, force)?;
    }
    let req = TaskRequest {
        engine: Engine::Codex,
        cwd: c.cwd.clone(),
        prompt: prompt.clone(),
        model: p.value("model").map(str::to_owned),
        effort: p.value("effort").map(str::to_owned),
        redact: !p.flag("no-redact"),
        images,
        out,
        force,
        ..Default::default()
    };
    let title = "codex image";
    if p.flag("background") {
        return background(&c, Kind::Image, title, &prompt, req);
    }
    let mut t = Tracker::begin(
        &c.store,
        Kind::Image,
        title,
        &prompt,
        Some(req.clone()),
        !c.json,
    )?;
    let r = execute(&mut t, &req);
    let (job, _) = conclude(t, r)?;
    Ok(present(&c, &job, false))
}

fn check_image_target(out: &Path, force: bool) -> Result<()> {
    if out.is_dir() {
        bail!("{} is a folder; give --out a file name", out.display());
    }
    if out.exists() && !force {
        bail!(
            "{} already exists; pass --force to replace it",
            out.display()
        );
    }
    if !out.parent().is_some_and(Path::is_dir) {
        bail!("The folder for {} does not exist", out.display());
    }
    Ok(())
}

/// One picture from ChatGPT's image tool, through Codex and its sign-in. Codex runs read-only in an
/// empty folder and keeps the picture under its own home, in a folder named after the thread; it is
/// copied from there, so the path never depends on what the model says.
fn exec_image(t: &mut Tracker, req: &TaskRequest) -> Result<Done> {
    let out = req
        .out
        .clone()
        .unwrap_or_else(|| req.cwd.join(default_image_name(&t.job.id)));
    check_image_target(&out, req.force)?;
    let tmp = tempfile::TempDir::new()?;
    let mut images = Vec::new();
    for (i, src) in req.images.iter().enumerate() {
        // Plain names: Codex splits its image list at commas.
        let mut name = format!("input-{}", i + 1);
        if let Some(ext) = src.extension() {
            name.push_str(&format!(".{}", ext.to_string_lossy()));
        }
        let dest = tmp.path().join(name);
        std::fs::copy(src, &dest).map_err(|e| anyhow!("Cannot read {}: {e}", src.display()))?;
        images.push(dest);
    }
    let mut red = Redacted::default();
    let wish = redact_into(&req.prompt, req.redact, &mut red);
    if let Some(notice) = red.notice() {
        t.log(&notice);
    }
    let source = if images.is_empty() {
        ""
    } else {
        " Work from the attached images."
    };
    let prompt = format!(
        "Use your built-in image generation tool to make exactly one image.{source} Run no commands, \
         do not copy or move the file, and do not draw it with code instead. If the tool is missing or \
         fails, say why. When it is done, answer with one short sentence.\n\nThe image:\n{wish}"
    );
    let (model, effort) = settle_model(t, req)?;
    let spec = RunSpec {
        dir: tmp.path().to_path_buf(),
        prompt,
        model: model.clone(),
        variant: effort,
        agent: None,
        session: None,
        title: None,
        profile: Profile::ReadOnly,
        pure: false,
        timeout: None,
        strip_repo_env: true,
        archived: false,
        fork: false,
    };
    let outcome = run_engine(t, req, &spec, &images)?;
    if !outcome.succeeded() {
        bail!("{}", outcome.failure_message());
    }
    let made = outcome
        .session_id
        .as_deref()
        .and_then(newest_image)
        .ok_or_else(|| anyhow!("Codex made no image: {}", outcome.answer.trim()))?;
    save_image(&made, &out, req.force)?;
    let mut acc = Acc::new(req.engine);
    acc.add(&outcome);
    acc.touched = vec![out.display().to_string()];
    let result = JobResult {
        rendered: format!("Image saved to {}", out.display()),
        raw: outcome.answer,
        ..Default::default()
    };
    Ok(done_from(Status::Completed, None, result, acc, model))
}

/// The last picture Codex stored for this thread.
fn newest_image(thread: &str) -> Option<PathBuf> {
    // The id names a folder: anything but a plain name is not one.
    if thread.is_empty()
        || !thread
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    std::fs::read_dir(codex::home()?.join("generated_images").join(thread))
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
        .map(|e| e.path())
}

/// Copy without replacing a file that appeared while the picture was being made.
fn save_image(from: &Path, to: &Path, force: bool) -> Result<()> {
    let mut source = std::fs::File::open(from)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    if force {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    let mut target = options.open(to).map_err(|e| {
        anyhow!(
            "Cannot write {}: {e}. The image is at {}",
            to.display(),
            from.display()
        )
    })?;
    std::io::copy(&mut source, &mut target)?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// background jobs and workers

fn background(c: &Ctx, kind: Kind, title: &str, summary: &str, req: TaskRequest) -> Result<i32> {
    let mut job = Job::new(kind, title, summary, &c.store.workspace);
    job.write = req.write;
    job.model.clone_from(&req.model);
    job.engine = req.engine;
    job.request = Some(req);
    job.log_file = Some(c.store.log_file(&job.id));
    c.store.log(&job.id, "queued");
    jobs::spawn_worker(&c.store, &mut job)?;
    if c.json {
        print_json(&json!({"id": job.id, "status": "queued", "title": job.title}));
    } else {
        println!(
            "{title} started in the background as {id}. Check /relay:status {id} for progress.",
            id = job.id
        );
    }
    Ok(exit::OK)
}

fn execute(t: &mut Tracker, req: &TaskRequest) -> Result<Done> {
    match t.job.kind {
        Kind::Review => exec_review(t, Flavor::Balanced, req),
        Kind::AdversarialReview => exec_review(t, Flavor::Adversarial, req),
        Kind::Task => exec_task(t, req),
        Kind::Image => exec_image(t, req),
        other => bail!("jobs of kind {other:?} cannot run in the background"),
    }
}

fn cmd_worker(rest: &[OsString]) -> Result<i32> {
    let p = args::parse(rest, &spec_for("task-worker"))?;
    let Some(id) = p.value("job-id") else {
        return usage("task-worker needs --job-id");
    };
    let c = ctx(&p)?;
    let job = c
        .store
        .read_job_file(id)
        .ok_or_else(|| anyhow!("No job file for {id}"))?;
    let req = job
        .request
        .clone()
        .ok_or_else(|| anyhow!("Job {id} has no stored request"))?;
    let mut t = Tracker::adopt(&c.store, job, false)?;
    // Cancelled while queued (before its pid was recorded, so nothing was killed): do not start.
    if t.job.status == Status::Cancelled {
        t.log("cancelled before it started");
        return Ok(exit::OK);
    }
    let r = execute(&mut t, &req);
    conclude(t, r)?;
    Ok(exit::OK)
}

fn job_json(job: &Job) -> Value {
    let result = job.result.clone().unwrap_or_default();
    json!({
        "id": job.id,
        "kind": serde_json::to_value(job.kind).unwrap_or_default(),
        "status": serde_json::to_value(job.status).unwrap_or_default(),
        "title": job.title,
        "engine": job.engine.name(),
        "model": job.model,
        "effort": job.effort,
        "session": job.opencode_session,
        "tokens": job.tokens.total,
        "cost": job.cost,
        "touchedFiles": job.touched_files,
        "worktree": job.worktree,
        "error": job.error,
        "rendered": result.rendered,
        "raw": result.raw,
        "parsed": result.parsed,
        "parseError": result.parse_error,
    })
}

/// Print a finished foreground job; the exit code follows its status.
fn present(c: &Ctx, job: &Job, findings_fail: bool) -> i32 {
    if c.json {
        print_json(&job_json(job));
    } else {
        print!("{}", render::result(job));
    }
    match job.status {
        Status::Completed if findings_fail => exit::FINDINGS,
        Status::Completed => exit::OK,
        Status::Cancelled => exit::FAILURE,
        _ => {
            if !c.json {
                if let Some(e) = &job.error {
                    eprintln!("error: {e}");
                }
            }
            exit::FAILURE
        }
    }
}

fn cmd_resume_candidate(rest: &[OsString]) -> Result<i32> {
    let p = args::parse(rest, &spec_for("task-resume-candidate"))?;
    let c = ctx(&p)?;
    let engine = engine_args(&p)?;
    let value = match jobs::resume_candidate(&jobs::list(&c.store), engine) {
        Ok(Some(j)) => json!({
            "available": true,
            "sessionId": j.opencode_session,
            "candidate": {
                "id": j.id,
                "status": serde_json::to_value(j.status).unwrap_or_default(),
                "title": j.title,
                "summary": j.summary,
                "opencodeSession": j.opencode_session,
                "completedAt": j.completed_at,
            },
        }),
        Ok(None) => json!({"available": false, "sessionId": null, "candidate": null}),
        Err(e) => json!({
            "available": false,
            "sessionId": null,
            "candidate": null,
            "reason": e.to_string(),
        }),
    };
    print_json(&value);
    Ok(exit::OK)
}

// ---------------------------------------------------------------------------------------------
// status / result / cancel

fn log_tail(store: &Store, id: &str, n: usize) -> Vec<String> {
    let text = std::fs::read_to_string(store.log_file(id)).unwrap_or_default();
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines[lines.len().saturating_sub(n)..].to_vec()
}

fn cmd_status(rest: &[OsString]) -> Result<i32> {
    let p = args::parse(rest, &spec_for("status"))?;
    let c = ctx(&p)?;
    let id = p.positionals.first().cloned().unwrap_or_default();
    let timeout_ms = match p.value("timeout-ms") {
        Some(v) => v
            .parse::<u64>()
            .map_err(|_| UsageError(format!("invalid --timeout-ms {v}")))?,
        None => 240_000,
    };
    let all = p.flag("all");
    let wait = p.flag("wait");
    let gate = c.store.load().config.stop_review_gate;
    let scoped = |list: Vec<Job>| {
        if all {
            list
        } else {
            jobs::for_current_session(list)
        }
    };
    if id.is_empty() && !wait {
        let list = scoped(jobs::list(&c.store));
        if c.json {
            print_json(
                &json!({"jobs": list.iter().map(job_json).collect::<Vec<_>>(), "reviewGate": gate}),
            );
        } else {
            print!("{}", render::status_table(&list, gate));
        }
        return Ok(exit::OK);
    }
    let list = jobs::list(&c.store);
    let mut job = if id.is_empty() {
        let mine = scoped(list);
        match jobs::resolve(&mine, "", |j| j.status.is_active())
            .or_else(|_| jobs::resolve(&mine, "", |_| true))
        {
            Ok(j) => j,
            Err(_) => {
                print!("{}", render::status_table(&[], gate));
                return Ok(exit::OK);
            }
        }
    } else {
        jobs::resolve(&list, &id, |_| true)?
    };
    let mut timed_out = false;
    if wait {
        let start = Instant::now();
        loop {
            if let Some(cur) = jobs::list(&c.store).into_iter().find(|j| j.id == job.id) {
                job = cur;
            }
            if !job.status.is_active() {
                break;
            }
            if start.elapsed() >= Duration::from_millis(timeout_ms) {
                timed_out = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(1000));
        }
    }
    let full = c
        .store
        .read_job_file(&job.id)
        .unwrap_or_else(|| job.clone());
    if c.json {
        let mut v = job_json(&full);
        v["timedOut"] = json!(timed_out);
        v["log"] = json!(log_tail(&c.store, &job.id, 20));
        print_json(&v);
    } else {
        print!(
            "{}",
            render::job_detail(&full, &log_tail(&c.store, &job.id, 20))
        );
        if timed_out {
            println!(
                "\nStill running after {}s. Run `/relay:status {} --wait` to keep waiting.",
                timeout_ms / 1000,
                job.id
            );
        }
    }
    Ok(exit::OK)
}

fn cmd_result(rest: &[OsString]) -> Result<i32> {
    let p = args::parse(rest, &spec_for("result"))?;
    let c = ctx(&p)?;
    let id = p.positionals.first().cloned().unwrap_or_default();
    let list = jobs::list(&c.store);
    let job = if id.is_empty() {
        jobs::resolve(&jobs::for_current_session(list), "", |j| {
            !j.status.is_active()
        })?
    } else {
        jobs::resolve(&list, &id, |_| true)?
    };
    if job.status.is_active() {
        bail!(
            "Job {} is still {:?}. Check /relay:status {}.",
            job.id,
            job.status,
            job.id
        );
    }
    let full = c.store.read_job_file(&job.id).unwrap_or(job);
    if c.json {
        print_json(&job_json(&full));
    } else {
        print!("{}", render::result(&full));
    }
    Ok(exit::OK)
}

fn cmd_cancel(rest: &[OsString]) -> Result<i32> {
    let p = args::parse(rest, &spec_for("cancel"))?;
    let c = ctx(&p)?;
    let id = p.positionals.first().cloned().unwrap_or_default();
    let list = jobs::list(&c.store);
    let job = if id.is_empty() {
        jobs::resolve(&jobs::for_current_session(list), "", |j| {
            j.status.is_active()
        })
        .map_err(|_| anyhow!("No active opencode job to cancel."))?
    } else {
        jobs::resolve(&list, &id, |_| true)?
    };
    let cancelled = cancel_tree(&c.store, &job)?;
    if c.json {
        print_json(&job_json(&cancelled));
    } else {
        print!("{}", render::cancelled(&cancelled));
    }
    Ok(exit::OK)
}

// ---------------------------------------------------------------------------------------------
// transfer

/// This Claude Code session as a Codex thread the user can go on with. No job: it takes a second and
/// asks no model.
fn cmd_transfer(rest: &[OsString]) -> Result<i32> {
    let p = args::parse(rest, &spec_for("transfer"))?;
    let c = ctx(&p)?;
    if !p.positionals.is_empty() {
        return usage("transfer takes no text; name another session with --source");
    }
    let source = match p.value("source") {
        Some(file) => c.cwd.join(file),
        None => std::env::var(crate::SESSION_ID_ENV)
            .ok()
            .and_then(|id| codex::claude_transcript(&id))
            .ok_or_else(|| {
                anyhow!("Could not find this Claude session's file. Name it with --source ~/.claude/projects/<project>/<session>.jsonl")
            })?,
    };
    let thread = codex::import_claude_session(&source, &c.cwd)?;
    // Codex reads the file itself, so nothing can be redacted on the way.
    let secrets = std::fs::read(&source)
        .map(|text| secrets::redact(&String::from_utf8_lossy(&text)).total())
        .unwrap_or_default();
    if c.json {
        print_json(&json!({"thread": thread, "source": source, "secrets": secrets}));
        return Ok(exit::OK);
    }
    println!("This Claude session is now Codex thread {thread}.\nContinue it with: codex resume {thread}");
    if secrets > 0 {
        println!(
            "\nWarning: the session has {secrets} place(s) that look like keys or passwords. They were copied as \
             they are, and go to OpenAI when you continue the thread."
        );
    }
    Ok(exit::OK)
}

// ---------------------------------------------------------------------------------------------
// models / setup

fn cmd_models(rest: &[OsString]) -> Result<i32> {
    let p = args::parse(rest, &spec_for("models"))?;
    let c = ctx(&p)?;
    let models = model::list_models()?;
    c.store.update(|s| {
        s.config.models_cache = Some(state::ModelsCache {
            fetched_at: crate::now_rfc3339(),
            models: models.clone(),
        })
    })?;
    let config = c.store.load().config;
    let filter = p.text().to_lowercase();
    let shown: Vec<&String> = models
        .iter()
        .filter(|m| filter.is_empty() || m.to_lowercase().contains(&filter))
        .collect();
    if c.json {
        print_json(&json!({
            "models": shown,
            "aliases": config.aliases,
            "defaultModel": config.default_model,
        }));
        return Ok(exit::OK);
    }
    println!("## opencode models ({})\n", shown.len());
    for m in &shown {
        let mut line = format!("- {m}");
        let names: Vec<&str> = config
            .aliases
            .iter()
            .filter(|(_, target)| target == m)
            .map(|(name, _)| name.as_str())
            .collect();
        if !names.is_empty() {
            line.push_str(&format!(" (alias: {})", names.join(", ")));
        }
        if config.default_model.as_deref() == Some(m.as_str()) {
            line.push_str(" [default]");
        }
        println!("{line}");
    }
    if shown.is_empty() {
        println!("No models match.");
    }
    if !config.aliases.is_empty() {
        println!("\n### Aliases\n");
        for (name, target) in &config.aliases {
            let mark = if config.default_model.as_deref() == Some(name.as_str()) {
                " [default]"
            } else {
                ""
            };
            println!("- {name} → {target}{mark}");
        }
    }
    println!(
        "\nDefault model: {}",
        config
            .default_model
            .as_deref()
            .unwrap_or("(opencode's own default)")
    );
    Ok(exit::OK)
}

fn valid_alias(spec: &str) -> Option<(String, String)> {
    let (name, target) = spec.split_once('=')?;
    let (provider, model) = target.split_once('/')?;
    let name = name.trim();
    let ok = !name.is_empty()
        && !name.contains('/')
        && !name.chars().any(char::is_whitespace)
        && !provider.is_empty()
        && !model.is_empty()
        && !target.chars().any(char::is_whitespace);
    ok.then(|| (name.to_owned(), target.to_owned()))
}

fn cmd_setup(rest: &[OsString]) -> Result<i32> {
    let p = args::parse(rest, &spec_for("setup"))?;
    let c = ctx(&p)?;
    c.store.adopt_old_prefs()?;
    if p.flag("enable-review-gate") && p.flag("disable-review-gate") {
        return usage("--enable-review-gate and --disable-review-gate conflict");
    }
    let mut aliases = Vec::new();
    for a in p.all("alias") {
        match valid_alias(a) {
            Some(pair) => aliases.push(pair),
            None => {
                return usage(format!(
                    "invalid --alias {a} (expected name=provider/model)"
                ))
            }
        }
    }
    let unaliases = p.all("unalias").to_vec();
    let default_model = p.value("default-model").map(str::to_owned);
    let gate_model = p.value("gate-model").map(str::to_owned);
    let enable = p.flag("enable-review-gate");
    let disable = p.flag("disable-review-gate");
    let codex_model = p.value("codex-model").map(str::to_owned);
    let codex_effort = p.value("codex-effort").map(str::to_owned);
    let clears = |v: &str| v.is_empty() || v == "none";
    check_codex_model(
        codex_model.as_deref().filter(|m| !clears(m)),
        codex_effort.as_deref().filter(|e| !clears(e)),
    )?;
    if codex_model.as_deref().is_some_and(codex::is_sol) {
        return usage(
            "a Sol model cannot be the default; name it with --model for the run that needs it",
        );
    }
    let codex_timeout = seconds(&p, "codex-command-timeout")?;
    let mut codex_env = Vec::new();
    for text in p.all("codex-env") {
        codex_env.push(codex::parse_env(text).map_err(UsageError)?);
    }
    let codex_unset = p.all("codex-unset-env").to_vec();
    let mut actions = Vec::new();
    if enable
        || disable
        || default_model.is_some()
        || gate_model.is_some()
        || !aliases.is_empty()
        || !unaliases.is_empty()
        || codex_model.is_some()
        || codex_effort.is_some()
        || codex_timeout.is_some()
        || !codex_env.is_empty()
        || !codex_unset.is_empty()
    {
        c.store.update(|s| {
            if enable {
                s.config.stop_review_gate = true;
                actions.push("Enabled the stop-time review gate".to_owned());
            }
            if disable {
                s.config.stop_review_gate = false;
                actions.push("Disabled the stop-time review gate".to_owned());
            }
            if let Some(m) = &default_model {
                if m.is_empty() || m == "none" {
                    s.config.default_model = None;
                    actions.push("Cleared the default model".to_owned());
                } else {
                    s.config.default_model = Some(m.clone());
                    actions.push(format!("Default model set to {m}"));
                }
            }
            if let Some(m) = &gate_model {
                if m.is_empty() || m == "none" {
                    s.config.gate_model = None;
                    actions.push("Cleared the gate model".to_owned());
                } else {
                    s.config.gate_model = Some(m.clone());
                    actions.push(format!("Gate model set to {m}"));
                }
            }
            for (name, target) in &aliases {
                s.config.aliases.insert(name.clone(), target.clone());
                actions.push(format!("Alias {name} → {target}"));
            }
            for name in &unaliases {
                if s.config.aliases.remove(name).is_some() {
                    actions.push(format!("Removed alias {name}"));
                } else {
                    actions.push(format!("No alias named {name}"));
                }
            }
            let prefs = &mut s.config.codex;
            for (what, value, slot) in [
                ("model", &codex_model, &mut prefs.model),
                ("effort", &codex_effort, &mut prefs.effort),
            ] {
                if let Some(value) = value {
                    *slot = (!clears(value)).then(|| value.clone());
                    actions.push(match slot {
                        Some(v) => format!("Codex {what} set to {v}"),
                        None => format!("Codex {what} back to the default"),
                    });
                }
            }
            if let Some(secs) = codex_timeout {
                prefs.command_timeout = Some(secs);
                actions.push(format!("Codex command timeout set to {secs}s"));
            }
            for (name, value) in &codex_env {
                prefs.env.insert(name.clone(), value.clone());
                actions.push(format!("Codex variable {name} set"));
            }
            for name in &codex_unset {
                actions.push(match prefs.env.remove(name) {
                    Some(_) => format!("Codex variable {name} removed"),
                    None => format!("No Codex variable named {name}"),
                });
            }
        })?;
    }
    let report = crate::setup::report(&c.store, actions);
    if c.json {
        print_json(&serde_json::to_value(&report)?);
    } else {
        print!("{}", crate::setup::render(&report));
    }
    Ok(exit::OK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alias_validation() {
        assert!(valid_alias("fast=a/b").is_some());
        assert!(valid_alias("fast=ab").is_none());
        assert!(valid_alias("=a/b").is_none());
        assert!(valid_alias("x y=a/b").is_none());
    }
}
