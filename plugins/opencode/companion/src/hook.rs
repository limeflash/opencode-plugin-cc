//! Hook entry points (`hook session-start|session-end|stop`), reading hook JSON on stdin.
//! Hooks never fail the session: errors go to stderr and the exit code is 0.

use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;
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

fn shell_quote(v: &str) -> String {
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
    let mut text = String::new();
    if let Some(id) = session_id(input) {
        text.push_str(&format!(
            "export {}={}\n",
            crate::SESSION_ID_ENV,
            shell_quote(&id)
        ));
    }
    if let Ok(data) = std::env::var(state::PLUGIN_DATA_ENV) {
        text.push_str(&format!(
            "export {}={}\n",
            state::PLUGIN_DATA_ENV,
            shell_quote(&data)
        ));
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

fn session_end(input: &Value) -> Result<()> {
    let Some(sid) = session_id(input) else {
        return Ok(());
    };
    let store = store_for(input);
    for job in jobs::list(&store) {
        if job.status.is_active() && job.session_id.as_deref() == Some(sid.as_str()) {
            if let Err(e) = crate::cli::cancel_tree(&store, &job) {
                eprintln!("opencode: could not cancel {}: {e:#}", job.id);
            }
        }
    }
    Ok(())
}

fn stop(input: &Value) -> Result<()> {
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
                "opencode: {} job(s) still running: {}. Check /opencode:status.",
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
    let r = gate_run(&mut t, &root, input);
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

fn gate_run(t: &mut Tracker, root: &std::path::Path, input: &Value) -> Result<Done> {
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
        timeout: Some(Duration::from_secs(900)),
        strip_repo_env: false,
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
