//! Running `opencode run --format json` and turning its JSONL event stream into a [`RunOutcome`].
//!
//! Event facts (verified against opencode 1.19.6, see DESIGN.md §1): the answer is the text of the
//! LAST assistant message that produced text; `step_finish` carries tokens and cost; `error` carries
//! `error.data.message`; unknown event types are ignored.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

use crate::permissions::Profile;

/// Env var overriding the opencode executable (tests point it at a fake).
pub const OPENCODE_BIN_ENV: &str = "OPENCODE_BIN";

/// Env vars that point tools at a repository; removed for runs outside the repo (`ask`).
pub const REPO_LOCATING_ENV: &[&str] = &[
    "CLAUDE_PROJECT_DIR",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
];

/// Everything needed for one `opencode run`.
#[derive(Debug, Clone)]
pub struct RunSpec {
    /// Directory opencode runs in: passed as `--dir` and used as the child's cwd.
    pub dir: PathBuf,
    pub prompt: String,
    pub model: Option<String>,
    /// Passed as `--variant` (reasoning effort).
    pub variant: Option<String>,
    /// Ignored for [`Profile::ReadOnly`], which always uses its own throwaway agent.
    pub agent: Option<String>,
    /// Continue this opencode session (`-s`).
    pub session: Option<String>,
    pub title: Option<String>,
    pub profile: Profile,
    /// Add `--pure` (no external opencode plugins).
    pub pure: bool,
    /// Kill the process tree and report `timed_out` after this long.
    pub timeout: Option<Duration>,
    /// Strip [`REPO_LOCATING_ENV`] from the child's environment.
    pub strip_repo_env: bool,
    /// opencode 2: create the session archived (`--archived`), out of the user's session lists, for
    /// throwaway runs (ask, reviews, the stop gate). It can still be continued with `-s`. Ignored by 1.x,
    /// which has no such flag.
    pub archived: bool,
    /// Fork `session` and continue the copy (`--fork`), leaving the original untouched.
    pub fork: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tokens {
    pub total: u64,
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub tool: String,
    /// `completed` or `error` (as reported by opencode).
    pub status: String,
    /// Short human summary: `title`, else the key input (`filePath`, `command`, `pattern`, `url`).
    pub summary: String,
    pub error: Option<String>,
}

/// One progress notification, emitted as events arrive.
#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    Started {
        session_id: String,
    },
    Tool(ToolCall),
    StepFinished {
        reason: String,
        tokens: u64,
        cost: f64,
    },
    Text {
        preview: String,
    },
    Error {
        message: String,
    },
    /// The model provider failed and opencode is retrying (from its error log, not a JSON event).
    ProviderRetry {
        message: String,
    },
    /// Work before the engine itself starts.
    Preparing(String),
    /// A stdout line that was not a JSON event.
    Noise(String),
}

impl Progress {
    /// One-line log form, e.g. `read src/main.rs`, `bash: cargo test`, `step finished (stop) 11.2k tok`.
    pub fn log_line(&self) -> String {
        match self {
            Self::Started { session_id } => format!("session {session_id}"),
            Self::Tool(t) => format!("{} {}", t.tool, t.summary),
            Self::StepFinished { reason, tokens, .. } => {
                format!("step finished ({reason}) {tokens} tok")
            }
            Self::Text { preview } => preview.clone(),
            Self::Error { message } => format!("error: {message}"),
            Self::ProviderRetry { message } => {
                format!("model provider error, opencode is retrying: {message}")
            }
            Self::Preparing(line) | Self::Noise(line) => line.clone(),
        }
    }
}

/// Accumulated state of one run. Feed it stdout lines in order.
#[derive(Debug, Clone, Default)]
pub struct EventSink {
    pub session_id: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    /// Paths from completed `write`/`edit`/`patch` calls, deduplicated, in first-seen order.
    pub touched_files: Vec<String>,
    pub tokens: Tokens,
    pub cost: f64,
    pub steps: u32,
    pub error: Option<String>,
    pub last_finish_reason: Option<String>,
    answer_message: Option<String>,
    answer: String,
}

impl EventSink {
    /// Parse one stdout line; returns the progress it produced, if any. Never panics on bad input.
    pub fn feed(&mut self, line: &str) -> Option<Progress> {
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => return Some(Progress::Noise(line.to_owned())),
        };
        let id = v["sessionID"].as_str();
        let started = if self.session_id.is_none() {
            id.map(|id| {
                self.session_id = Some(id.into());
                Progress::Started {
                    session_id: id.into(),
                }
            })
        } else {
            None
        };
        let p = &v["part"];
        let string = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        match v["type"].as_str().unwrap_or("") {
            "text" => {
                let text = string(&p["text"]);
                if text.is_empty() {
                    return started;
                }
                let id = string(&p["messageID"]);
                if self.answer_message.as_ref() != Some(&id) {
                    self.answer.clear();
                    self.answer_message = Some(id);
                }
                self.answer.push_str(&text);
                Some(Progress::Text { preview: text })
            }
            "tool_use" => {
                let state = &p["state"];
                let input = &state["input"];
                let tool = string(&p["tool"]);
                let status = string(&state["status"]);
                let summary = state["title"]
                    .as_str()
                    .or_else(|| {
                        ["filePath", "path", "command", "pattern", "url"]
                            .iter()
                            .find_map(|k| input[*k].as_str())
                    })
                    .unwrap_or("")
                    .to_owned();
                if status == "completed" && ["write", "edit", "patch"].contains(&tool.as_str()) {
                    if let Some(path) = input["filePath"]
                        .as_str()
                        .or_else(|| input["path"].as_str())
                    {
                        if !self.touched_files.iter().any(|x| x == path) {
                            self.touched_files.push(path.into());
                        }
                    }
                }
                let call = ToolCall {
                    tool,
                    status,
                    summary,
                    error: state["error"].as_str().map(str::to_owned),
                };
                self.tool_calls.push(call.clone());
                Some(Progress::Tool(call))
            }
            "step_finish" => {
                let t = &p["tokens"];
                let num = |v: &Value| v.as_u64().unwrap_or(0);
                let (input, output, reasoning) =
                    (num(&t["input"]), num(&t["output"]), num(&t["reasoning"]));
                let (cache_read, cache_write) =
                    (num(&t["cache"]["read"]), num(&t["cache"]["write"]));
                // opencode 1 sends `total` (always the sum of the parts); opencode 2 sends only the parts.
                let total = t["total"]
                    .as_u64()
                    .unwrap_or(input + output + reasoning + cache_read + cache_write);
                self.tokens.total += total;
                self.tokens.input += input;
                self.tokens.output += output;
                self.tokens.reasoning += reasoning;
                self.tokens.cache_read += cache_read;
                self.tokens.cache_write += cache_write;
                let cost = p["cost"].as_f64().unwrap_or(0.0);
                self.cost += cost;
                self.steps += 1;
                let reason = string(&p["reason"]);
                self.last_finish_reason = Some(reason.clone());
                Some(Progress::StepFinished {
                    reason,
                    tokens: total,
                    cost,
                })
            }
            "error" => {
                // 1.x: `error.data.message`; 2.x: `error.message` (with `error.type`).
                let message = v["error"]["data"]["message"]
                    .as_str()
                    .or_else(|| v["error"]["message"].as_str())
                    .or_else(|| v["error"]["name"].as_str())
                    .unwrap_or("opencode error")
                    .to_owned();
                self.error = Some(message.clone());
                Some(Progress::Error { message })
            }
            _ => started,
        }
    }

    /// Text of the last assistant message that produced text.
    pub fn answer(&self) -> &str {
        &self.answer
    }
}

/// Result of a finished (or killed) run.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunOutcome {
    pub session_id: Option<String>,
    pub answer: String,
    pub error: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub touched_files: Vec<String>,
    pub tokens: Tokens,
    pub cost: f64,
    pub steps: u32,
    pub exit_code: Option<i32>,
    /// Last 64 KiB of stderr.
    pub stderr_tail: String,
    pub timed_out: bool,
}

impl RunOutcome {
    /// True when opencode exited 0, produced an answer and reported no error.
    pub fn succeeded(&self) -> bool {
        self.exit_code == Some(0)
            && self.error.is_none()
            && !self.answer.is_empty()
            && !self.timed_out
    }

    /// Best error text: the `error` event, else the end of stderr (see [`brief_stderr`]), else a
    /// generic message.
    pub fn failure_message(&self) -> String {
        self.error
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| brief_stderr(&self.stderr_tail))
            .unwrap_or_else(|| {
                if self.timed_out {
                    "opencode timed out".into()
                } else {
                    "opencode failed".into()
                }
            })
    }
}

/// Most of stderr that becomes an error message: it reaches Claude's context and the job record, so
/// only its end (a crash's last lines) is kept.
const STDERR_BRIEF_BYTES: usize = 2048;

/// The trimmed end of `stderr`, at most [`STDERR_BRIEF_BYTES`] and cut at a line start where one is
/// near, prefixed with "…" when cut; `None` when blank.
pub(crate) fn brief_stderr(stderr: &str) -> Option<String> {
    let text = stderr.trim();
    if text.is_empty() {
        return None;
    }
    if text.len() <= STDERR_BRIEF_BYTES {
        return Some(text.to_owned());
    }
    let mut start = text.len() - STDERR_BRIEF_BYTES;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let tail = &text[start..];
    let tail = tail.find('\n').map_or(tail, |i| &tail[i + 1..]);
    Some(format!("…{}", tail.trim_start()))
}

/// The opencode executable: `$OPENCODE_BIN`, else `opencode` on PATH. On Windows the npm install puts
/// a `opencode.cmd` shim on PATH; the native `opencode.exe` behind it is run directly (see
/// [`windows_native`]), since arguments to a `.cmd` pass through `cmd.exe`, which cannot carry an
/// arbitrary prompt safely.
pub fn opencode_bin() -> OsString {
    if let Some(bin) = std::env::var_os(OPENCODE_BIN_ENV) {
        return bin;
    }
    #[cfg(windows)]
    if let Some(exe) = std::env::var_os("PATH").and_then(|p| windows_native(&p)) {
        return exe.into_os_string();
    }
    "opencode".into()
}

/// The opencode to run on a Windows `PATH`, in PATH order: an `opencode.exe` (scoop, choco, a manual
/// install), or for an `opencode.cmd` shim (npm, pnpm, yarn) the `.exe` it launches. A shim whose
/// target cannot be found is used only when no later PATH entry has a native exe: arguments to a
/// `.cmd` pass through `cmd.exe`, which refuses or mangles prompts with quotes, `%` or newlines.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn windows_native(path: &std::ffi::OsStr) -> Option<PathBuf> {
    let mut first_shim = None;
    for dir in std::env::split_paths(path) {
        let exe = dir.join("opencode.exe");
        if exe.is_file() {
            return Some(exe);
        }
        let shim = dir.join("opencode.cmd");
        if !shim.is_file() {
            continue;
        }
        let npm_layout = ["node_modules", "opencode-ai", "bin", "opencode.exe"]
            .iter()
            .fold(dir.clone(), |p, part| p.join(part));
        let target = std::fs::read_to_string(&shim)
            .ok()
            .and_then(|text| shim_target(&dir, &text))
            .filter(|t| t.is_file())
            .or_else(|| npm_layout.is_file().then_some(npm_layout));
        if target.is_some() {
            return target;
        }
        first_shim.get_or_insert(shim);
    }
    first_shim
}

/// The `.exe` a cmd shim launches: its first quoted path ending in `opencode.exe`, with the shim's own
/// directory (`%dp0%`, `%~dp0`) substituted.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn shim_target(dir: &std::path::Path, text: &str) -> Option<PathBuf> {
    let quoted = text
        .split('"')
        .skip(1)
        .step_by(2)
        .find(|q| q.to_ascii_lowercase().ends_with("opencode.exe"))?;
    let Some(rest) = ["%dp0%", "%~dp0"]
        .iter()
        .find_map(|var| quoted.strip_prefix(var))
    else {
        // An absolute path: Windows reads it as written.
        return Some(PathBuf::from(quoted));
    };
    Some(
        rest.split(['\\', '/'])
            .filter(|part| !part.is_empty())
            .fold(dir.to_path_buf(), |p, part| p.join(part)),
    )
}

/// The full argv after the executable, for `spec` and an opencode CLI of major version `major`
/// (exposed for tests and logs). The error log on stderr is the only place opencode reports a provider
/// failure it keeps retrying (see [`provider_error`]).
///
/// - 1.x: `run --format json --print-logs --log-level ERROR [--pure] [-m M] [--variant V] [--agent A]
///   [-s S] [--auto] [--title T] --dir D`.
/// - 2.x: `run --standalone --format json --print-logs --log-level error [-m M[#V]] [--agent A] [-s S]
///   [--auto] [--title T]`. `--standalone` gives the run a private server: the shared background
///   service would not see our `OPENCODE_CONFIG_CONTENT`, and the read-only agent would not exist. 2.x
///   has no `--pure`, `--variant` (the effort rides on the model as `model#variant`) or `--dir` (the
///   child's cwd is the directory), and takes the log level in lower case.
pub fn build_args(spec: &RunSpec, agent_name: Option<&str>, major: u32) -> Vec<OsString> {
    let v2 = major >= 2;
    let mut args: Vec<OsString> = vec!["run".into()];
    if v2 {
        args.push("--standalone".into());
    }
    for a in ["--format", "json", "--print-logs", "--log-level"] {
        args.push(a.into());
    }
    args.push(if v2 { "error" } else { "ERROR" }.into());
    if spec.pure && !v2 {
        args.push("--pure".into());
    }
    let (model, variant) = if v2 {
        let model = match (&spec.model, &spec.variant) {
            (Some(m), Some(v)) if !m.contains('#') => Some(format!("{m}#{v}")),
            (m, _) => m.clone(),
        };
        (model, None)
    } else {
        (spec.model.clone(), spec.variant.clone())
    };
    for (flag, value) in [
        ("-m", model.as_deref()),
        ("--variant", variant.as_deref()),
        ("--agent", agent_name),
        ("-s", spec.session.as_deref()),
    ] {
        if let Some(value) = value {
            args.push(flag.into());
            args.push(value.into());
        }
    }
    if spec.fork && spec.session.is_some() {
        args.push("--fork".into());
    }
    if spec.archived && v2 {
        args.push("--archived".into());
    }
    if spec.profile == Profile::Write {
        args.push("--auto".into());
    }
    if let Some(title) = &spec.title {
        args.push("--title".into());
        args.push(title.into());
    }
    if !v2 {
        args.push("--dir".into());
        args.push(spec.dir.as_os_str().to_owned());
    }
    // The prompt goes to stdin (see `run_with`), not argv: a review prompt with an inline diff passes
    // Windows' 32 767-character command line and Linux's 128 KiB per argument, and argv is readable by
    // every local user through `ps`.
    args
}

/// The message of an opencode `stream error` log line (a model-provider failure opencode retries
/// silently in `run` mode, e.g. a spent quota or an expired key), without the `AI_…Error: ` prefix.
pub fn provider_error(log_line: &str) -> Option<String> {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"error\.error="((?:[^"\\]|\\.)*)""#).expect("valid regex")
    });
    if !log_line.contains("level=ERROR") || !log_line.contains(r#"message="stream error""#) {
        return None;
    }
    let raw = RE
        .captures(log_line)?
        .get(1)?
        .as_str()
        .replace(r#"\""#, "\"");
    let message = match raw.split_once(": ") {
        Some((kind, rest)) if kind.starts_with("AI_") && kind.ends_with("Error") => rest,
        _ => raw.as_str(),
    };
    Some(message.trim().to_owned()).filter(|m| !m.is_empty())
}

/// How long to keep reading after opencode exited or was killed before giving up on EOF.
const PIPE_GRACE: Duration = Duration::from_secs(5);

/// How long a run may go without progress after a provider error before it is stopped.
pub const PROVIDER_STALL: Duration = Duration::from_secs(120);

/// Run opencode to completion, streaming progress. The child gets its own process group, stdin null,
/// `OPENCODE_CONFIG_CONTENT` from [`crate::permissions::config_content`], and is killed as a tree on
/// timeout, or when the model provider keeps failing with no progress for [`PROVIDER_STALL`].
/// Returns `Err` only when the process could not be started.
pub fn run(spec: &RunSpec, on_progress: &mut dyn FnMut(&Progress)) -> anyhow::Result<RunOutcome> {
    run_with(spec, PROVIDER_STALL, on_progress)
}

enum Feed {
    Line(String),
    Provider(String),
    Eof,
}

/// Why the run was stopped by us.
enum Stop {
    Timeout,
    Stalled(String),
}

fn run_with(
    spec: &RunSpec,
    stall: Duration,
    on_progress: &mut dyn FnMut(&Progress),
) -> anyhow::Result<RunOutcome> {
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Instant;

    let agent = if spec.profile == Profile::ReadOnly {
        if spec.agent.is_some() {
            eprintln!("Ignoring requested agent for read-only run");
        }
        Some(crate::permissions::readonly_agent_name())
    } else {
        spec.agent.clone()
    };
    let config = crate::permissions::config_content(
        spec.profile,
        std::env::var(crate::permissions::CONFIG_CONTENT_ENV)
            .ok()
            .as_deref(),
        agent.as_deref(),
    );
    let major = cli_major();
    if major >= 2 && spec.model.is_none() && spec.variant.is_some() {
        eprintln!(
            "opencode 2 takes the effort as part of the model (`model#variant`): pass --model too, or set a default model, for --effort to apply"
        );
    }
    let mut cmd = Command::new(opencode_bin());
    cmd.args(build_args(spec, agent.as_deref(), major))
        .current_dir(&spec.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env(crate::permissions::CONFIG_CONTENT_ENV, config);
    if spec.strip_repo_env {
        for key in REPO_LOCATING_ENV {
            cmd.env_remove(key);
        }
    }
    // opencode stays in our process group, so Ctrl-C or a timeout signal sent to the group reaches it
    // too; `kill_tree` walks the descendants itself and needs no group of its own.
    crate::process::no_console_window(&mut cmd);
    let mut child = cmd.spawn().map_err(spawn_error)?;
    let pid = child.id();
    // opencode reads a piped stdin to its end before it starts (verified with 1.19.6). A writer thread,
    // so a prompt larger than the pipe buffer cannot block us; an early exit just ends the write.
    let mut stdin = child.stdin.take().expect("piped stdin");
    let prompt = spec.prompt.clone();
    std::thread::spawn(move || {
        use std::io::Write;
        let _ = stdin.write_all(prompt.as_bytes());
    });
    let (tx, rx) = std::sync::mpsc::channel();
    let stdout = child.stdout.take().expect("piped stdout");
    let out_tx = tx.clone();
    std::thread::spawn(move || {
        // Bytes, not `lines()`: one line that is not UTF-8 must not end the reading.
        let mut r = BufReader::new(stdout);
        let mut line = Vec::new();
        while r.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            let text = String::from_utf8_lossy(&line)
                .trim_end_matches(['\n', '\r'])
                .to_owned();
            line.clear();
            if out_tx.send(Feed::Line(text)).is_err() {
                return;
            }
        }
        let _ = out_tx.send(Feed::Eof);
    });
    let stderr = child.stderr.take().expect("piped stderr");
    // Shared, not returned by the thread: a grandchild that inherited stderr can keep the pipe open
    // after opencode died, and what was already read must still reach the error message.
    let tail = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let reader_tail = std::sync::Arc::clone(&tail);
    let reader = std::thread::spawn(move || {
        let mut r = BufReader::new(stderr);
        let mut line = Vec::new();
        while r.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            let text = String::from_utf8_lossy(&line);
            if let Some(message) = provider_error(&text) {
                let _ = tx.send(Feed::Provider(message));
            }
            // opencode 2 logs its server at INFO whatever `--log-level` says: keep only what helps.
            if !is_log_noise(&text) {
                let mut tail = reader_tail.lock().unwrap_or_else(|e| e.into_inner());
                tail.extend_from_slice(&line);
                if tail.len() > 65536 {
                    let excess = tail.len() - 65536;
                    tail.drain(..excess);
                }
            }
            line.clear();
        }
    });

    let started = Instant::now();
    let mut last_progress = started;
    // The latest provider error not followed by progress, and when the first of that streak came.
    let mut failing: Option<(String, Instant)> = None;
    let mut stopped: Option<(Stop, Instant)> = None;
    // When opencode itself exited; a surviving grandchild (an MCP server, say) may still hold the
    // pipes open, so EOF is not awaited forever.
    let mut exited: Option<Instant> = None;
    // stdout closed: no more events, but opencode may still be running (and must still be timed).
    let mut stdout_closed = false;
    let mut sink = EventSink::default();
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(Feed::Line(line)) => {
                if let Some(p) = sink.feed(&line) {
                    if !matches!(p, Progress::Noise(_)) {
                        last_progress = Instant::now();
                        failing = None;
                    }
                    on_progress(&p);
                }
            }
            Ok(Feed::Provider(message)) => {
                if failing.as_ref().map(|(m, _)| m) != Some(&message) {
                    on_progress(&Progress::ProviderRetry {
                        message: message.clone(),
                    });
                }
                let since = failing.map_or_else(Instant::now, |(_, t)| t);
                failing = Some((message, since));
            }
            Ok(Feed::Eof) => stdout_closed = true,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                stdout_closed = true;
                std::thread::sleep(Duration::from_millis(250));
            }
        }
        if exited.is_none() && child.try_wait().is_ok_and(|s| s.is_some()) {
            exited = Some(Instant::now());
        }
        if exited.is_some() && stdout_closed || exited.is_some_and(|at| at.elapsed() >= PIPE_GRACE)
        {
            break;
        }
        match &stopped {
            None => {
                let stop = if spec.timeout.is_some_and(|t| started.elapsed() >= t) {
                    Some(Stop::Timeout)
                } else {
                    failing
                        .as_ref()
                        .filter(|(_, since)| {
                            since.elapsed() >= stall && last_progress.elapsed() >= stall
                        })
                        .map(|(m, _)| Stop::Stalled(m.clone()))
                };
                if let Some(stop) = stop {
                    crate::process::kill_tree(pid, Duration::ZERO);
                    stopped = Some((stop, Instant::now()));
                }
            }
            // Something outside the process tree may still hold the pipe: do not wait for it forever.
            Some((_, at)) if at.elapsed() >= PIPE_GRACE => break,
            Some(_) => {}
        }
    }
    if stopped.is_some() {
        crate::process::kill_tree(pid, Duration::ZERO);
    }
    let status = child.wait().ok();
    // Same reason: give the stderr reader a moment, but never block on a pipe someone else holds.
    let deadline = Instant::now() + Duration::from_secs(2);
    while !reader.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    if reader.is_finished() {
        let _ = reader.join();
    }
    let stderr_tail = {
        let tail = tail.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&tail).into_owned()
    };
    let provider = failing.map(|(m, _)| m);
    let mut error = sink.error;
    let timed_out = matches!(stopped, Some((Stop::Timeout, _)));
    match stopped.map(|(s, _)| s) {
        Some(Stop::Stalled(message)) => {
            error = Some(format!(
                "The model provider keeps failing and opencode made no progress for {}s: {message}",
                stall.as_secs()
            ));
        }
        Some(Stop::Timeout) => {
            if let Some(message) = provider {
                error.get_or_insert(format!(
                    "opencode timed out while the model provider was failing: {message}"
                ));
            }
        }
        None => {
            if error.is_none() && status.as_ref().is_some_and(|s| !s.success()) {
                error = Some(
                    provider
                        .or_else(|| brief_stderr(&stderr_tail))
                        .unwrap_or_else(|| "opencode failed".into()),
                );
            }
        }
    }
    Ok(RunOutcome {
        session_id: sink.session_id,
        answer: sink.answer,
        error: error.map(with_model_hint),
        tool_calls: sink.tool_calls,
        touched_files: sink.touched_files,
        tokens: sink.tokens,
        cost: sink.cost,
        steps: sink.steps,
        exit_code: status.and_then(|s| s.code()),
        stderr_tail,
        timed_out,
    })
}

/// opencode's "Model unavailable" says nothing about why: our runs use a private server
/// (`--standalone`), which knows only the models `/relay:models` lists.
fn with_model_hint(error: String) -> String {
    if !error.starts_with("Model unavailable") {
        return error;
    }
    format!(
        "{error}. Pick a model from /relay:models, or declare this one under `provider` in opencode's config (~/.config/opencode/opencode.json)."
    )
}

/// opencode could not be started because the executable was not found.
#[derive(Debug)]
pub struct Missing(pub std::io::Error);

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "opencode could not be started: {}", self.0)
    }
}

impl std::error::Error for Missing {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// A spawn error of the opencode executable: [`Missing`] when it was not found.
pub fn spawn_error(e: std::io::Error) -> anyhow::Error {
    if e.kind() == std::io::ErrorKind::NotFound {
        Missing(e).into()
    } else {
        e.into()
    }
}

/// A logfmt line below WARN (`level=INFO`, `level=DEBUG`, `level=TRACE`): not worth keeping.
fn is_log_noise(line: &str) -> bool {
    ["level=INFO", "level=DEBUG", "level=TRACE"]
        .iter()
        .any(|l| line.contains(l))
}

/// The version number in `opencode --version` output: `1.19.6` from 1.x, `opencode v2.5.1` from 2.x.
pub fn version_number(raw: &str) -> &str {
    let raw = raw.trim();
    raw.rsplit(char::is_whitespace)
        .next()
        .unwrap_or(raw)
        .trim_start_matches(['v', 'V'])
}

/// Major version in `opencode --version` output; 1 when it cannot be read.
pub fn major_of(raw: &str) -> u32 {
    version_number(raw)
        .split('.')
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(1)
}

/// Major version of the opencode CLI the companion runs, asked once per executable and process.
pub fn cli_major() -> u32 {
    static SEEN: std::sync::Mutex<Vec<(OsString, u32)>> = std::sync::Mutex::new(Vec::new());
    let bin = opencode_bin();
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, major)) = seen.iter().find(|(b, _)| *b == bin) {
        return *major;
    }
    let major = version().as_deref().map_or(1, major_of);
    seen.push((bin, major));
    major
}

/// `opencode --version`, trimmed; `None` if opencode cannot be run.
pub fn version() -> Option<String> {
    let out = crate::process::output_within(
        Command::new(opencode_bin()).arg("--version"),
        Duration::from_secs(30),
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec_for_args() -> RunSpec {
        RunSpec {
            dir: PathBuf::from("/repo"),
            prompt: String::new(),
            model: Some("zai/glm-5".into()),
            variant: Some("high".into()),
            agent: None,
            session: Some("ses_1".into()),
            title: Some("t".into()),
            profile: Profile::ReadOnly,
            pure: true,
            timeout: None,
            strip_repo_env: false,
            archived: true,
            fork: true,
        }
    }

    #[test]
    fn args_for_opencode_1() {
        let args: Vec<String> = build_args(&spec_for_args(), Some("ro"), 1)
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args.join(" "),
            "run --format json --print-logs --log-level ERROR --pure -m zai/glm-5 --variant high \
             --agent ro -s ses_1 --fork --title t --dir /repo"
        );
    }

    #[test]
    fn args_for_opencode_2() {
        let args: Vec<String> = build_args(&spec_for_args(), Some("ro"), 2)
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args.join(" "),
            "run --standalone --format json --print-logs --log-level error -m zai/glm-5#high \
             --agent ro -s ses_1 --fork --archived --title t"
        );
        let mut no_model = spec_for_args();
        no_model.model = None;
        let args = build_args(&no_model, None, 2);
        assert!(!args.iter().any(|a| a == "--variant" || a == "-m"));
    }

    #[test]
    fn version_shapes() {
        assert_eq!(version_number("1.19.6\n"), "1.19.6");
        assert_eq!(version_number("opencode v2.5.1"), "2.5.1");
        assert_eq!(major_of("1.19.6"), 1);
        assert_eq!(major_of("opencode v2.5.1"), 2);
        assert_eq!(major_of("garbage"), 1);
    }

    #[test]
    fn opencode_2_error_event() {
        let mut sink = EventSink::default();
        sink.feed(r#"{"type":"error","sessionID":"s","error":{"type":"provider.no-route","message":"Model unavailable: x/y"}}"#);
        assert_eq!(sink.error.as_deref(), Some("Model unavailable: x/y"));
    }

    #[test]
    fn unavailable_model_gets_a_hint() {
        let hinted = with_model_hint("Model unavailable: x/y".into());
        assert!(hinted.starts_with("Model unavailable: x/y. "), "{hinted}");
        assert!(hinted.contains("/relay:models"), "{hinted}");
        assert_eq!(with_model_hint("boom".into()), "boom");
    }

    #[test]
    fn opencode_2_tokens_have_no_total() {
        let mut sink = EventSink::default();
        sink.feed(r#"{"type":"step_finish","sessionID":"s","part":{"reason":"tool-calls","cost":0,"tokens":{"input":2448,"output":86,"reasoning":444,"cache":{"read":10,"write":2}}}}"#);
        sink.feed(r#"{"type":"step_finish","sessionID":"s","part":{"reason":"stop","cost":0,"tokens":{"total":100,"input":90,"output":10,"reasoning":0,"cache":{"read":0,"write":0}}}}"#);
        assert_eq!(sink.tokens.total, 2990 + 100);
        assert_eq!(sink.tokens.input, 2448 + 90);
    }

    #[test]
    fn log_noise() {
        assert!(is_log_noise(
            "timestamp=1 level=INFO run=a message=\"cli starting\""
        ));
        assert!(!is_log_noise(
            "timestamp=1 level=ERROR message=\"stream error\""
        ));
    }

    #[test]
    fn fixtures() {
        let mut sink = EventSink::default();
        for line in include_str!("../tests/fixtures/tool-then-answer.jsonl").lines() {
            sink.feed(line);
        }
        assert_eq!(sink.answer(), "42");
        assert_eq!(
            sink.session_id.as_deref(),
            Some("ses_d808869ecffesn9zNhUhIb2SBa")
        );
        assert_eq!(sink.tool_calls.len(), 1);
        assert_eq!(sink.steps, 2);
        let mut sink = EventSink::default();
        for line in include_str!("../tests/fixtures/api-error.jsonl").lines() {
            sink.feed(line);
        }
        assert!(sink.error.expect("error").contains("was retired"));
        let mut sink = EventSink::default();
        for line in include_str!("../tests/fixtures/write-and-bash.jsonl").lines() {
            sink.feed(line);
        }
        sink.feed(r#"{"type":"tool_use","part":{"tool":"write","state":{"status":"completed","input":{"filePath":"hello.txt"}}}}"#);
        assert_eq!(sink.touched_files, ["hello.txt"]);
        assert!(matches!(sink.feed("noise"), Some(Progress::Noise(_))));
    }
    #[cfg(unix)]
    #[test]
    fn run_fake() {
        use std::os::unix::fs::PermissionsExt;
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = LOCK.lock().expect("lock");
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("fake");
        std::fs::write(&bin, "#!/bin/sh\n[ \"$1\" = --version ] && { echo 1.19.6; exit 0; }\nprintf '%s\\n' \"$@\" > args\ncat > prompt\nprintf '%s' \"$OPENCODE_CONFIG_CONTENT\" > config\nprintf '%s\\n' '{\"type\":\"text\",\"part\":{\"messageID\":\"m\",\"text\":\"ok\"}}'\n").expect("script");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let old = std::env::var_os(OPENCODE_BIN_ENV);
        std::env::set_var(OPENCODE_BIN_ENV, &bin);
        let spec = RunSpec {
            dir: dir.path().into(),
            prompt: "-prompt".into(),
            model: None,
            variant: None,
            agent: None,
            session: None,
            title: None,
            profile: Profile::ReadOnly,
            pure: true,
            timeout: Some(Duration::from_secs(2)),
            strip_repo_env: true,
            archived: false,
            fork: false,
        };
        let result = run(&spec, &mut |_| {}).expect("run");
        std::fs::write(&bin, "#!/bin/sh\nsleep 10\n").expect("script");
        let mut slow = spec.clone();
        slow.timeout = Some(Duration::from_millis(50));
        let started = std::time::Instant::now();
        assert!(run(&slow, &mut |_| {}).expect("timeout run").timed_out);
        assert!(started.elapsed() < Duration::from_secs(5));
        // A provider that keeps failing: one step of progress, then only error-log lines.
        // The pause between them: stdout and stderr are read apart, and an error that overtakes the
        // step is reported again after it.
        std::fs::write(
            &bin,
            "#!/bin/sh\nprintf '%s\\n' '{\"type\":\"step_start\",\"sessionID\":\"ses_x\",\"part\":{}}'\nsleep 0.5\n\
             while :; do echo 'timestamp=t level=ERROR message=\"stream error\" error.error=\"AI_APICallError: Free usage limit reached.\"' >&2; sleep 0.05; done\n",
        )
        .expect("script");
        let mut stalling = spec.clone();
        stalling.timeout = Some(Duration::from_secs(20));
        let mut retries = 0;
        let started = std::time::Instant::now();
        let stalled = run_with(&stalling, Duration::from_millis(300), &mut |p| {
            retries += usize::from(matches!(p, Progress::ProviderRetry { .. }));
        })
        .expect("stall run");
        assert!(started.elapsed() < Duration::from_secs(10), "stopped early");
        assert!(!stalled.timed_out);
        assert_eq!(retries, 1, "a repeated error is reported once");
        let message = stalled.failure_message();
        assert!(message.contains("Free usage limit reached."), "{message}");
        // opencode exits but leaves a background child holding stdout and stderr open.
        std::fs::write(
            &bin,
            "#!/bin/sh\nsleep 30 &\nprintf '%s\\n' '{\"type\":\"text\",\"part\":{\"messageID\":\"m\",\"text\":\"done\"}}'\nexit 0\n",
        )
        .expect("script");
        let mut held = spec.clone();
        held.timeout = None;
        let started = std::time::Instant::now();
        let outcome = run(&held, &mut |_| {}).expect("held run");
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "did not wait for the stray holder"
        );
        assert_eq!(outcome.answer, "done");
        assert!(outcome.succeeded());
        if let Some(old) = old {
            std::env::set_var(OPENCODE_BIN_ENV, old);
        } else {
            std::env::remove_var(OPENCODE_BIN_ENV);
        }
        assert_eq!(result.answer, "ok");
        let args = std::fs::read_to_string(dir.path().join("args")).expect("args");
        assert!(args.contains("--agent\nocc-ro-"));
        assert!(args.contains("--print-logs\n--log-level\nERROR\n"));
        assert!(
            !args.contains("-prompt"),
            "the prompt is not in argv: {args}"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("prompt")).expect("prompt"),
            "-prompt"
        );
        // Far past any command-line limit: still delivered whole.
        std::fs::write(&bin, "#!/bin/sh\ncat > prompt\nprintf '%s\\n' '{\"type\":\"text\",\"part\":{\"messageID\":\"m\",\"text\":\"ok\"}}'\n").expect("script");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        std::env::set_var(OPENCODE_BIN_ENV, &bin);
        let mut big = spec.clone();
        big.prompt = "x".repeat(300 * 1024);
        let answer = run(&big, &mut |_| {}).map(|o| o.answer);
        std::env::remove_var(OPENCODE_BIN_ENV);
        assert_eq!(answer.expect("big run"), "ok");
        assert_eq!(
            std::fs::metadata(dir.path().join("prompt"))
                .expect("prompt")
                .len(),
            300 * 1024
        );
        let config: Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("config")).expect("config"))
                .expect("json");
        assert_eq!(config["permission"]["bash"], "deny");
    }

    #[test]
    fn windows_lookup_prefers_the_native_exe() {
        let root = tempfile::tempdir().expect("tempdir");
        let (empty, npm, scoop) = (
            root.path().join("e"),
            root.path().join("npm"),
            root.path().join("s"),
        );
        for d in [&empty, &npm, &scoop] {
            std::fs::create_dir_all(d).expect("dir");
        }
        let path = |dirs: &[&PathBuf]| std::env::join_paths(dirs.iter()).expect("path");
        assert_eq!(windows_native(&path(&[&empty])), None);
        // npm shim without the package (unusual install): the shim itself.
        std::fs::write(npm.join("opencode.cmd"), "@echo off").expect("shim");
        assert_eq!(
            windows_native(&path(&[&empty, &npm])),
            Some(npm.join("opencode.cmd"))
        );
        // npm shim with the package: the native exe behind it.
        let native = npm.join("node_modules").join("opencode-ai").join("bin");
        std::fs::create_dir_all(&native).expect("dir");
        std::fs::write(native.join("opencode.exe"), "").expect("exe");
        assert_eq!(
            windows_native(&path(&[&npm])),
            Some(native.join("opencode.exe"))
        );
        // An earlier PATH entry wins; within one directory the .exe beats the shim.
        std::fs::write(scoop.join("opencode.exe"), "").expect("exe");
        assert_eq!(
            windows_native(&path(&[&scoop, &npm])),
            Some(scoop.join("opencode.exe"))
        );
        std::fs::write(npm.join("opencode.exe"), "").expect("exe");
        assert_eq!(
            windows_native(&path(&[&npm])),
            Some(npm.join("opencode.exe"))
        );
    }

    #[test]
    fn windows_lookup_follows_shims_and_skips_broken_ones() {
        let root = tempfile::tempdir().expect("tempdir");
        let (broken, pnpm, store, later) = (
            root.path().join("broken"),
            root.path().join("pnpm"),
            root.path().join("store"),
            root.path().join("later"),
        );
        for d in [&broken, &pnpm, &store, &later] {
            std::fs::create_dir_all(d).expect("dir");
        }
        let path = |dirs: &[&PathBuf]| std::env::join_paths(dirs.iter()).expect("path");
        // A pnpm-style shim pointing elsewhere through %~dp0.
        let exe = store.join("opencode-ai").join("bin").join("opencode.exe");
        std::fs::create_dir_all(exe.parent().expect("parent")).expect("dir");
        std::fs::write(&exe, "").expect("exe");
        std::fs::write(
            pnpm.join("opencode.cmd"),
            "@SETLOCAL\r\n@\"%~dp0\\..\\store\\opencode-ai\\bin\\opencode.exe\" %*\r\n",
        )
        .expect("shim");
        let found = windows_native(&path(&[&pnpm])).expect("found");
        assert_eq!(
            std::fs::canonicalize(found).expect("canon"),
            std::fs::canonicalize(&exe).expect("canon")
        );
        // A shim whose target is missing loses to a native exe later on PATH...
        std::fs::write(
            broken.join("opencode.cmd"),
            "@\"%dp0%\\gone\\opencode.exe\" %*",
        )
        .expect("shim");
        std::fs::write(later.join("opencode.exe"), "").expect("exe");
        assert_eq!(
            windows_native(&path(&[&broken, &later])),
            Some(later.join("opencode.exe"))
        );
        // ...and is the last resort when there is none.
        assert_eq!(
            windows_native(&path(&[&broken])),
            Some(broken.join("opencode.cmd"))
        );
        assert_eq!(
            shim_target(&broken, r#""C:\tools\opencode.exe" %*"#),
            Some(PathBuf::from(r"C:\tools\opencode.exe"))
        );
    }

    #[test]
    fn stderr_brief_keeps_the_end() {
        assert_eq!(brief_stderr(" \n "), None);
        assert_eq!(brief_stderr("boom\n").as_deref(), Some("boom"));
        let long: String = (0..400).map(|i| format!("línea {i}\n")).collect();
        let brief = brief_stderr(&long).expect("brief");
        assert!(brief.len() <= STDERR_BRIEF_BYTES + "…".len());
        assert!(brief.starts_with("…línea "), "{brief}");
        assert!(brief.ends_with("línea 399"));
    }

    #[test]
    fn provider_error_lines() {
        let line = r#"timestamp=2026-12-16T17:41:20.072Z level=ERROR run=d4 message="stream error" providerID=opencode error.error="AI_APICallError: Free usage limit reached. See \"go\"""#;
        assert_eq!(
            provider_error(line).as_deref(),
            Some(r#"Free usage limit reached. See "go""#)
        );
        assert_eq!(
            provider_error(r#"level=ERROR message="stream error" error.error="boom""#).as_deref(),
            Some("boom")
        );
        assert!(provider_error(r#"level=INFO message="stream error" error.error="x""#).is_none());
        assert!(provider_error(r#"level=ERROR message="other" error.error="x""#).is_none());
    }
}
