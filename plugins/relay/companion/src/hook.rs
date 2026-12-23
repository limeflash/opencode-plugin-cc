//! Hook entry points (`hook session-start|session-end|stop`), reading hook JSON on stdin.
//! Hooks never fail the session: errors go to stderr and the exit code is 0.

use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use serde_json::{json, Value};

use crate::cli::{conclude, Done, Tracker};
use crate::git;
use crate::jobs::{self, JobResult, Kind, Status};
use crate::opencode::{self, RunSpec};
use crate::permissions::Profile;
use crate::review;
use crate::secrets;
use crate::state::{self, Store};

fn read_input() -> Value {
    if std::io::stdin().is_terminal() {
        return json!({});
    }
    let mut s = String::new();
    let _ = std::io::stdin().read_to_string(&mut s);
    serde_json::from_str(&s)
        .ok()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

pub(crate) fn shell_quote(v: &str) -> String {
    format!("'{}'", v.replace('\'', "'\"'\"'"))
}

/// Returns the process exit code.
pub fn run(event: &str) -> i32 {
    let input = read_input();
    let result = match event {
        "session-start" => session_start(&input),
        "session-end" => session_end(&input),
        "stop" => stop(&input),
        other => {
            eprintln!("opencode hook: unknown event {other}");
            Ok(())
        }
    };
    if let Err(e) = result {
        eprintln!("opencode hook {event}: {e:#}");
    }
    0
}

fn session_id(input: &Value) -> Option<String> {
    input["session_id"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| std::env::var(crate::SESSION_ID_ENV).ok())
        .filter(|s| !s.is_empty())
}

fn store_for(input: &Value) -> Store {
    let cwd = input["cwd"]
        .as_str()
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(std::env::temp_dir);
    Store::for_workspace(&state::workspace_root(&cwd))
}

fn session_start(input: &Value) -> Result<()> {
    let Some(path) = std::env::var_os("CLAUDE_ENV_FILE") else {
        return Ok(());
    };
    let path = PathBuf::from(path);
    let mut vars: Vec<(&str, String)> = Vec::new();
    if let Some(id) = session_id(input) {
        vars.push((crate::SESSION_ID_ENV, id));
    }
    if let Ok(data) = std::env::var(state::PLUGIN_DATA_ENV) {
        vars.push((state::PLUGIN_DATA_ENV, data));
    }
    // SessionStart fires again on every resume, clear and compaction, and Claude Code prefixes the
    // file to every Bash command: appending made it grow until Windows refused the command line. So
    // the file is rewritten with one line per variable of ours; other lines are kept as they are.
    let old = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let new = env_file_with(&old, &vars);
    if new != old {
        write_atomic(&path, &new)?;
    }
    Ok(())
}

/// Writes `text` to a sibling temp file and renames it over `path`: Claude Code runs the env file
/// before each Bash command, and a reader must never see half of it.
fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "env".to_owned());
    let tmp = path.with_file_name(format!("{name}.opencode-{}.tmp", std::process::id()));
    std::fs::write(&tmp, text)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// `old` without any `export NAME=` line for the given names (and without blank lines), then one
/// `export NAME='value'` line for each.
fn env_file_with(old: &str, vars: &[(&str, String)]) -> String {
    let ours = |line: &str| {
        let line = line.trim_start();
        vars.iter().any(|(name, _)| {
            line.strip_prefix("export ")
                .map(str::trim_start)
                .and_then(|rest| rest.strip_prefix(name))
                .is_some_and(|rest| rest.starts_with('='))
        })
    };
    let mut text = String::new();
    for line in old.lines() {
        if line.trim().is_empty() || ours(line) {
            continue;
        }
        text.push_str(line);
        text.push('\n');
    }
    for (name, value) in vars {
        text.push_str(&format!("export {name}={}\n", shell_quote(value)));
    }
    text
}

fn session_end(input: &Value) -> Result<()> {
    let Some(sid) = session_id(input) else {
        return Ok(());
    };
    let store = store_for(input);
    let mine: Vec<_> = jobs::list(&store)
        .into_iter()
        .filter(|job| job.status.is_active() && job.session_id.as_deref() == Some(sid.as_str()))
        .collect();
    // In parallel: each cancel waits up to 3 s for its tree to exit, and the hook has 10 s in all.
    std::thread::scope(|scope| {
        for job in &mine {
            let store = &store;
            scope.spawn(move || {
                if let Err(e) = crate::cli::cancel_tree(store, job) {
                    eprintln!("opencode: could not cancel {}: {e:#}", job.id);
                }
            });
        }
    });
    Ok(())
}

/// The Stop hook's own limit in `hooks/hooks.json`. Claude Code kills the hook at that point, so the
/// gate's run must end, by our own timeout, a margin before it.
const STOP_HOOK_LIMIT: Duration = Duration::from_secs(900);
const STOP_HOOK_MARGIN: Duration = Duration::from_secs(60);

fn stop(input: &Value) -> Result<()> {
    let entered = std::time::Instant::now();
    if input["stop_hook_active"].as_bool().unwrap_or(false) {
        return Ok(());
    }
    let store = store_for(input);
    let config = store.load().config;
    if !config.stop_review_gate {
        let sid = session_id(input);
        let active: Vec<String> = jobs::list(&store)
            .into_iter()
            .filter(|j| j.status.is_active() && (sid.is_none() || j.session_id == sid))
            .map(|j| j.id)
            .collect();
        if !active.is_empty() {
            eprintln!(
                "opencode: {} job(s) still running: {}. Check /relay:status.",
                active.len(),
                active.join(", ")
            );
        }
        return Ok(());
    }
    let cwd = input["cwd"]
        .as_str()
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(std::env::temp_dir);
    let Ok(root) = git::repo_root(&cwd) else {
        return Ok(());
    };
    if !git::working_tree_state(&root).is_ok_and(|s| s.is_dirty()) {
        return Ok(());
    }
    let mut t = Tracker::begin(
        &store,
        Kind::StopGate,
        "opencode stop gate",
        "stop-time review of the working tree",
        None,
        false,
    )?;
    let r = gate_run(&mut t, &root, input, entered);
    let (job, _) = match conclude(t, r) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("opencode stop gate failed, not blocking: {e:#}");
            return Ok(());
        }
    };
    let answer = job.result.map(|r| r.raw).unwrap_or_default();
    let first = answer
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if first.starts_with("ALLOW:") {
        return Ok(());
    }
    if let Some(reason) = first.strip_prefix("BLOCK:") {
        println!(
            "{}",
            json!({"decision": "block", "reason": format!("opencode stop-gate: {}", reason.trim())})
        );
        return Ok(());
    }
    eprintln!("opencode stop gate: unexpected answer, not blocking: {first}");
    Ok(())
}

fn gate_run(
    t: &mut Tracker,
    root: &std::path::Path,
    input: &Value,
    entered: std::time::Instant,
) -> Result<Done> {
    let config = t.store.load().config;
    let target = git::resolve_target(root, None, Some("working-tree"))?;
    let ctx = git::collect_context(root, &target)?;
    let content = secrets::redact(&ctx.content).text;
    let response = input["last_assistant_message"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(|s| format!("Previous Claude response:\n{}", secrets::redact(s).text))
        .unwrap_or_default();
    let prompt = review::interpolate(
        &review::template("stop-review-gate"),
        &[
            ("CLAUDE_RESPONSE_BLOCK", &response),
            ("REVIEW_INPUT", &content),
        ],
    );
    let model = match crate::model::resolve(config.gate_model.as_deref(), &t.store)? {
        crate::model::Resolution::Model(m) => Some(m),
        crate::model::Resolution::Default => None,
    };
    let resolved = model.clone();
    t.apply(|j| j.model = resolved);
    let spec = RunSpec {
        dir: root.to_path_buf(),
        prompt,
        model: model.clone(),
        variant: None,
        agent: None,
        session: None,
        title: Some("opencode stop gate".into()),
        profile: Profile::ReadOnly,
        pure: config.pure_readonly,
        // Counted from hook entry: collecting the diff and resolving the model come out of it too.
        timeout: Some(
            (STOP_HOOK_LIMIT - STOP_HOOK_MARGIN)
                .saturating_sub(entered.elapsed())
                .max(Duration::from_secs(1)),
        ),
        strip_repo_env: false,
        archived: true,
        fork: false,
    };
    t.set_phase("running");
    let outcome = opencode::run(&spec, &mut |p| t.progress(p))?;
    if !outcome.succeeded() {
        anyhow::bail!("{}", outcome.failure_message());
    }
    Ok(Done {
        status: Status::Completed,
        error: None,
        result: JobResult {
            rendered: outcome.answer.clone(),
            raw: outcome.answer,
            ..Default::default()
        },
        tokens: outcome.tokens,
        cost: outcome.cost,
        touched: outcome.touched_files,
        session: outcome.session_id,
        model,
        needs_attention: false,
    })
}
