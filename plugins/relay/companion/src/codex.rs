//! The second engine: running `codex exec --json` and turning its events into a [`RunOutcome`].
//!
//! `codex exec`, not `codex app-server`: the app server is marked experimental and is one long-lived
//! process shared by every thread, while a job here is one process that can be timed, killed and
//! reported on its own. `exec` has everything the companion needs: `resume`, `fork`, and an event when
//! a command starts and when it ends.
//!
//! What the Windows sandbox needs from us (codex-cli 0.180.0, `windows.sandbox = "unelevated"`,
//! measured on CI; openai/codex issues 67602 and 64271):
//! - It grants rights on the workspace and on the whole of `TEMP`/`TMP`, file by file. Every run gets a
//!   small temp directory of its own instead of the shared one ([`TempRoot`]).
//! - The labels it grants are kept in `cap_sid` and written without a lock, so parallel first commands
//!   overwrite each other's and lose write access (4 of 10 runs). One command run alone beforehand
//!   ([`warm_sandbox`]) settles them (0 of 10). The file itself is never touched here.
//! - Commands print in the code page of the console codex was started in. A hidden console has the OEM
//!   one, where Cyrillic becomes `?`, so codex is started through [`host`], which sets UTF-8 first.
//! - Without `windows.sandbox` in the config a write run silently becomes read-only, so the setting is
//!   passed on every run.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context;
use serde_json::{json, Value};

use crate::opencode::{Progress, RunOutcome, RunSpec, Tokens, ToolCall, REPO_LOCATING_ENV};
use crate::permissions::Profile;

/// Env var overriding the codex executable (tests point it at a fake).
pub const CODEX_BIN_ENV: &str = "CODEX_BIN";

/// Model and effort of a run that names none. Always passed explicitly, so a change in the user's
/// `config.toml` cannot move a run to another model.
pub const DEFAULT_MODEL: &str = "gpt-6.1-terra";
pub const DEFAULT_EFFORT: &str = "low";

/// How long one command may run with nothing at all happening before the run is stopped.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(600);

/// Granting rights on a large workspace for the first time takes minutes; it happens once.
const WARM_LIMIT: Duration = Duration::from_secs(30 * 60);

/// How long to wait for the pipes after codex exited or was killed.
const PIPE_GRACE: Duration = Duration::from_secs(5);

const STDERR_KEEP: usize = 64 * 1024;

/// Hidden subcommand of the companion that runs [`host`].
pub const HOST_COMMAND: &str = "codex-host";

/// Exit code of [`host`] when codex itself was not found.
const HOST_MISSING: i32 = 9127;

const TEMP_VARS: [&str; 3] = ["TMPDIR", "TEMP", "TMP"];

/// What a Codex run needs besides the [`RunSpec`].
#[derive(Debug, Clone)]
pub struct Options {
    /// Extra environment for codex and the commands it runs.
    pub env: BTreeMap<String, String>,
    pub command_timeout: Duration,
    /// Folders a write run may change besides its own, checked by [`check_add_dir`].
    pub add_dirs: Vec<PathBuf>,
    /// Start none of the user's MCP servers.
    pub no_mcp: bool,
    /// Images attached to the prompt.
    pub images: Vec<PathBuf>,
    /// This workspace's state directory.
    pub state_dir: PathBuf,
}

/// codex could not be started because the executable was not found.
#[derive(Debug)]
pub struct Missing(pub std::io::Error);

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "codex could not be started: {}", self.0)
    }
}

impl std::error::Error for Missing {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

fn spawn_error(e: std::io::Error) -> anyhow::Error {
    if e.kind() == std::io::ErrorKind::NotFound {
        Missing(e).into()
    } else {
        e.into()
    }
}

// ---------------------------------------------------------------------------------------------
// the executable

/// The codex executable: `$CODEX_BIN`, else `codex` on PATH. On Windows the native `codex.exe`
/// behind an npm shim is run directly: one process less to kill, and no `cmd.exe` quoting.
pub fn codex_bin() -> OsString {
    if let Some(bin) = std::env::var_os(CODEX_BIN_ENV) {
        return bin;
    }
    #[cfg(windows)]
    if let Some(exe) = std::env::var_os("PATH").and_then(|p| windows_native(&p)) {
        return exe.into_os_string();
    }
    "codex".into()
}

/// The first codex on a Windows `PATH`: a `codex.exe`, or for npm's `codex.cmd` the native program in
/// its platform package (nested or hoisted), or the shim itself when that is not found.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn windows_native(path: &std::ffi::OsStr) -> Option<PathBuf> {
    for dir in std::env::split_paths(path) {
        let exe = dir.join("codex.exe");
        if exe.is_file() {
            return Some(exe);
        }
        let shim = dir.join("codex.cmd");
        if !shim.is_file() {
            continue;
        }
        let scope = dir.join("node_modules").join("@openai");
        let nested = scope.join("codex").join("node_modules").join("@openai");
        for base in [nested, scope] {
            for (package, triple) in [
                ("codex-win32-x64", "x86_64-pc-windows-msvc"),
                ("codex-win32-arm64", "aarch64-pc-windows-msvc"),
            ] {
                let exe = base
                    .join(package)
                    .join("vendor")
                    .join(triple)
                    .join("bin")
                    .join("codex.exe");
                if exe.is_file() {
                    return Some(exe);
                }
            }
        }
        return Some(shim);
    }
    None
}

/// `0.180.0`, or `None` when codex is missing or does not answer.
pub fn version() -> Option<String> {
    let out = crate::process::output_within(
        Command::new(codex_bin()).arg("--version"),
        Duration::from_secs(10),
    )
    .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    out.status
        .success()
        .then(|| text.split_whitespace().last().map(str::to_owned))?
}

/// How codex is signed in: `ChatGPT`, `API key`, or `None`. Only the kind is kept from the answer,
/// which may show part of a key.
pub fn login() -> Option<&'static str> {
    let out = crate::process::output_within(
        Command::new(codex_bin()).args(["login", "status"]),
        Duration::from_secs(10),
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = [out.stdout, out.stderr].concat();
    let text = String::from_utf8_lossy(&text);
    Some(if text.contains("ChatGPT") {
        "ChatGPT"
    } else {
        "API key"
    })
}

/// `$CODEX_HOME`, else `~/.codex`.
pub fn home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CODEX_HOME").filter(|d| !d.is_empty()) {
        return Some(dir.into());
    }
    user_home().map(|d| d.join(".codex"))
}

fn user_home() -> Option<PathBuf> {
    let user = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(user).map(PathBuf::from)
}

/// Windows: a resolved path without the `\\?\` that `canonicalize` puts before `C:\…`. Codex compares and
/// labels plain paths.
fn plain_path(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

// ---------------------------------------------------------------------------------------------
// settings

/// Whether the model is one of the Sol family, used only when a run names it.
pub fn is_sol(model: &str) -> bool {
    model
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| part == "sol")
}

/// Check one `NAME=VALUE`. The values are stored in plain text, so names that look like credentials
/// are refused; the variables this module sets itself are refused too.
pub fn parse_env(text: &str) -> Result<(String, String), String> {
    let Some((name, value)) = text.split_once('=') else {
        return Err(format!("invalid variable {text} (expected NAME=VALUE)"));
    };
    let valid = name
        .chars()
        .enumerate()
        .all(|(i, c)| c == '_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit()));
    if name.is_empty() || !valid || value.contains(['\0', '\n', '\r']) {
        return Err(format!("invalid variable name or value for {name}"));
    }
    let upper = name.to_ascii_uppercase();
    if TEMP_VARS.contains(&upper.as_str()) || upper == "CODEX_HOME" {
        return Err(format!(
            "{name} cannot be set here; set it in the environment that relay is started from"
        ));
    }
    if ["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL"]
        .iter()
        .any(|word| upper.contains(word))
    {
        return Err(format!(
            "{name} looks like a credential and would be stored in plain text; set it in the environment instead"
        ));
    }
    Ok((name.to_owned(), value.to_owned()))
}

/// The folder of an `--add-dir`, resolved, or why it is refused. A folder that holds the shared temp
/// directory would bring back the slow granting of rights that [`TempRoot`] avoids, and Codex's own
/// folder (sign-in, `cap_sid`) or the plugin's data must not be writable from the sandbox.
pub fn check_add_dir(dir: &Path) -> Result<PathBuf, String> {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !dir.is_dir() {
        return Err(format!("--add-dir: folder not found: {}", dir.display()));
    }
    let dir = real(dir);
    let home = home().map(|h| real(&h));
    if let Some(what) = protected(
        &dir,
        &real(&std::env::temp_dir()),
        home.as_deref(),
        &real(&crate::state::data_root()),
    ) {
        return Err(format!(
            "--add-dir {} would give Codex {what}; name a smaller folder",
            dir.display()
        ));
    }
    if dir.to_str().is_none() {
        return Err(format!("--add-dir: not a Unicode path: {}", dir.display()));
    }
    Ok(plain_path(dir))
}

fn protected(dir: &Path, temp: &Path, home: Option<&Path>, data: &Path) -> Option<&'static str> {
    if temp.starts_with(dir) {
        Some("the shared temp directory")
    } else if home.is_some_and(|home| home.starts_with(dir) || dir.starts_with(home)) {
        Some("its own settings and sign-in")
    } else if data.starts_with(dir) {
        Some("the plugin's data")
    } else {
        None
    }
}

/// A string as TOML, which reads JSON's escapes.
fn toml_string(text: &str) -> String {
    Value::from(text).to_string()
}

fn writable_roots(dirs: &[PathBuf]) -> String {
    let dirs: Vec<String> = dirs
        .iter()
        .map(|d| toml_string(&d.to_string_lossy()))
        .collect();
    format!(
        "sandbox_workspace_write.writable_roots=[{}]",
        dirs.join(",")
    )
}

/// The settings that switch off every server in the output of `codex mcp list --json`.
///
/// Codex has no single switch. `mcp_servers={}` changes nothing, because tables are merged, and
/// `enabled=false` alone is an error for a server that a Codex plugin brings, since the entry then has
/// no transport. So each entry gets one of its own kind, which a disabled server never uses. One
/// table for all, because a name with a dot cannot be written in the key of a `-c`.
fn mcp_off(list: &str) -> Option<String> {
    let servers: Vec<Value> = serde_json::from_str(list).ok()?;
    let mut entries = Vec::new();
    for server in &servers {
        let name = toml_string(server["name"].as_str()?);
        let transport = match server["transport"]["type"].as_str()? {
            "stdio" => "command=\"off\"",
            _ => "url=\"http://127.0.0.1:9\"",
        };
        if server["enabled"] != false {
            entries.push(format!("{name}={{{transport},enabled=false}}"));
        }
    }
    Some(format!("mcp_servers={{{}}}", entries.join(",")))
}

/// [`mcp_off`] for a run in `dir`, whose project may configure servers too. A run that was asked for no
/// servers must not start with them: they work outside the sandbox. The list can hold keys, so it is
/// never shown.
fn no_mcp_setting(dir: &Path, env: &BTreeMap<String, OsString>) -> anyhow::Result<String> {
    let mut cmd = Command::new(codex_bin());
    cmd.args(["mcp", "list", "--json"])
        .current_dir(dir)
        .envs(env);
    let out = match crate::process::output_within(&mut cmd, Duration::from_secs(30)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(spawn_error(e)),
        other => other.ok().filter(|out| out.status.success()),
    };
    out.and_then(|out| mcp_off(&String::from_utf8_lossy(&out.stdout)))
        .context("Codex did not list its MCP servers, so --no-mcp could not switch them off and Codex was not started. Check `codex mcp list`.")
}

/// The environment of a run, on top of the inherited one: the user's variables, defaults for Go, and
/// the run's own temp directory. `inherited` tells whether a variable is already set.
///
/// The sandbox has no network, and Go waits for a toolchain or module download that cannot finish.
/// With `GOPROXY=off` it fails at once and still uses everything already downloaded (which
/// `GOTOOLCHAIN=local` would not). Go's build cache is outside the writable folders, so a write run
/// gets one in its temp directory.
fn run_env(
    opts: &Options,
    profile: Profile,
    tmp: &Path,
    inherited: impl Fn(&str) -> bool,
) -> BTreeMap<String, OsString> {
    let mut env: BTreeMap<String, OsString> = opts
        .env
        .iter()
        .map(|(k, v)| (k.clone(), v.into()))
        .collect();
    let mut default = |name: &str, value: OsString| {
        if !inherited(name) {
            env.entry(name.to_owned()).or_insert(value);
        }
    };
    default("GOPROXY", "off".into());
    if profile == Profile::Write {
        default("GOCACHE", tmp.join("go-build").into());
    }
    for name in TEMP_VARS {
        env.insert(name.to_owned(), tmp.into());
    }
    env
}

/// The argv after the executable. The prompt goes to stdin (`-`).
///
/// `resume` and `fork` do not take `--sandbox`, so there the same setting goes through `-c`. Never
/// `danger-full-access`, and never an approval prompt: nobody is there to answer it. The same goes for
/// `--add-dir`, which `resume` lacks. `mcp_off` is the setting [`mcp_off`] made.
fn build_args(
    spec: &RunSpec,
    opts: &Options,
    mcp_off: Option<&str>,
    windows: bool,
) -> Vec<OsString> {
    let sandbox = match spec.profile {
        Profile::Write => "workspace-write",
        Profile::ReadOnly => "read-only",
    };
    let mut args: Vec<OsString> = vec!["exec".into()];
    let mut push = |items: &[&str]| args.extend(items.iter().map(OsString::from));
    match &spec.session {
        Some(id) => {
            push(&[if spec.fork { "fork" } else { "resume" }, id]);
            push(&["-c", &format!("sandbox_mode=\"{sandbox}\"")]);
        }
        None => push(&["--sandbox", sandbox]),
    }
    push(&["--json", "--skip-git-repo-check"]);
    push(&["-m", spec.model.as_deref().unwrap_or(DEFAULT_MODEL)]);
    let effort = spec.variant.as_deref().unwrap_or(DEFAULT_EFFORT);
    push(&["-c", &format!("model_reasoning_effort=\"{effort}\"")]);
    push(&["-c", "approval_policy=\"never\""]);
    if windows {
        push(&["-c", WINDOWS_SANDBOX]);
    }
    if spec.profile == Profile::Write && !opts.add_dirs.is_empty() {
        push(&["-c", &writable_roots(&opts.add_dirs)]);
    }
    if let Some(setting) = mcp_off {
        // `apps` are the connectors of the ChatGPT account, which the list does not have.
        push(&["-c", setting, "-c", "features.apps=false"]);
    }
    for image in &opts.images {
        let mut arg = OsString::from("--image=");
        arg.push(image);
        args.push(arg);
    }
    args.push("-".into());
    args
}

const WINDOWS_SANDBOX: &str = "windows.sandbox=\"unelevated\"";

// ---------------------------------------------------------------------------------------------
// the temp directory

/// The workspace's own temp directory for Codex, held for the length of a run.
///
/// It stays between runs, because the sandbox labels a folder once and then finds the label. It is
/// emptied only when no run holds it: each run keeps a shared lock on a file beside the state, and
/// cleaning needs the exclusive one. The system drops the lock of a process that died, so each run also
/// leaves a file named after its codex: one that outlived its companion still counts as using it. Before
/// the start there is no pid to name, so a `starting` file covers a companion that dies right then.
#[derive(Debug)]
pub struct TempRoot {
    pub path: PathBuf,
    runs: PathBuf,
    marker: Option<PathBuf>,
    _lock: std::fs::File,
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        if let Some(marker) = &self.marker {
            let _ = std::fs::remove_file(marker);
        }
    }
}

impl TempRoot {
    pub fn open(state_dir: &Path) -> anyhow::Result<Self> {
        std::fs::create_dir_all(state_dir)?;
        let path = temp_path(state_dir);
        let runs = state_dir.join("codex-runs");
        std::fs::create_dir_all(&runs)?;
        let lock = open_lock(&state_dir.join("codex-tmp.lock"))?;
        match lock.try_lock() {
            Ok(()) => {
                if !survivors(&runs) {
                    empty_dir(&path);
                }
                lock.unlock()?;
            }
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
        lock.lock_shared()?;
        create_private(&path, state_dir)
            .with_context(|| format!("Codex temp directory {}", path.display()))?;
        Ok(Self {
            path,
            runs,
            marker: None,
            _lock: lock,
        })
    }

    /// Record that a process using the directory is about to start, then which one it is.
    fn mark(&mut self, name: &str) -> std::io::Result<()> {
        let marker = self.runs.join(name);
        std::fs::write(&marker, "")?;
        if let Some(old) = self.marker.replace(marker) {
            let _ = std::fs::remove_file(old);
        }
        Ok(())
    }
}

/// How long a `starting` file counts after its companion is gone: nobody knows whether codex started.
const STARTING_COUNTS: Duration = Duration::from_secs(24 * 60 * 60);

/// Whether the run behind a file in `codex-runs` may still use the directory. Asked only under the
/// exclusive lock, that is, when no companion is running one. A reused pid only puts cleaning off.
/// Explored in `crate::verify`.
pub(crate) fn marker_counts(name: &str, age: Duration, is_alive: impl Fn(u32) -> bool) -> bool {
    match name.parse() {
        Ok(pid) => is_alive(pid),
        Err(_) => name.starts_with("starting-") && age < STARTING_COUNTS,
    }
}

/// Whether a codex whose companion died may still be running; files that no longer count are removed.
fn survivors(runs: &Path) -> bool {
    let mut alive = false;
    for entry in std::fs::read_dir(runs).into_iter().flatten().flatten() {
        let age = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .unwrap_or_default();
        let name = entry.file_name();
        if marker_counts(&name.to_string_lossy(), age, crate::process::is_alive) {
            alive = true;
        } else {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    alive
}

/// Windows: inside the workspace's state. Elsewhere: a short path under the system temp directory,
/// since programs put Unix sockets in `TMPDIR` and a socket path is limited to about 100 bytes.
fn temp_path(state_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        return state_dir.join("codex-tmp");
    }
    use sha2::{Digest, Sha256};
    let hash = hex::encode(Sha256::digest(state_dir.to_string_lossy().as_bytes()));
    std::env::temp_dir().join(format!("codex-{}", &hash[..12]))
}

/// Create the directory for this user only. `/tmp` is shared on Linux and the name can be guessed, so
/// an existing one is used only when it is a real directory with the same owner as our state.
fn create_private(path: &Path, state_dir: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        match std::fs::DirBuilder::new().mode(0o700).create(path) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        let meta = std::fs::symlink_metadata(path)?;
        let owner = std::fs::metadata(state_dir)?.uid();
        anyhow::ensure!(
            meta.is_dir() && meta.uid() == owner && meta.mode() & 0o022 == 0,
            "it exists and does not belong to this user"
        );
    }
    #[cfg(not(unix))]
    {
        let _ = state_dir;
        std::fs::create_dir_all(path)?;
    }
    Ok(())
}

/// Delete what is inside `dir`, not `dir` itself, and never through a link. Best effort: a file still
/// in use stays until next time.
fn empty_dir(dir: &Path) {
    if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return;
    }
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(&path);
        } else if std::fs::remove_file(&path).is_err() {
            let _ = std::fs::remove_dir(&path);
        }
    }
}

fn open_lock(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

// ---------------------------------------------------------------------------------------------
// running

/// Run a write probe in the sandbox, alone, so the labels and rights exist before the model starts
/// commands in parallel. One run at a time on this machine: they all share `cap_sid`. If the sandbox
/// works but cannot write here, stop; other failures are left to the real run to report.
///
/// With `add_dirs` the command has to run under the same settings as the real run, because the
/// `:workspace` profile ignores `writable_roots` and would leave those folders without rights.
fn warm_sandbox(
    dir: &Path,
    add_dirs: &[PathBuf],
    env: &BTreeMap<String, OsString>,
    on_progress: &mut dyn FnMut(&Progress),
) -> anyhow::Result<()> {
    on_progress(&Progress::Preparing(
        "preparing the Windows sandbox (the first time in a large folder takes minutes)".into(),
    ));
    let root = crate::state::data_root();
    std::fs::create_dir_all(&root)?;
    let lock = open_lock(&root.join("codex-sandbox.lock"))?;
    lock.lock()?;
    let run = |args: &[&str]| {
        let mut cmd = Command::new(codex_bin());
        cmd.arg("sandbox");
        if add_dirs.is_empty() {
            cmd.args(["-P", ":workspace"]).arg("-C").arg(dir);
        } else {
            cmd.args(["-c", "sandbox_mode=\"workspace-write\"", "-c"])
                .arg(writable_roots(add_dirs));
        }
        cmd.args(["-c", WINDOWS_SANDBOX, "--", "cmd", "/c"])
            .args(args)
            .current_dir(dir)
            .envs(env);
        crate::process::output_within(&mut cmd, WARM_LIMIT)
    };
    // ponytail: Only the workspace is probed, not the --add-dir folders.
    let probe = format!(".relay-probe-{}", std::process::id());
    let result = run(&["mkdir", &probe]);
    let _ = std::fs::remove_dir(dir.join(&probe));
    let check = |result: std::io::Result<std::process::Output>| match result {
        Ok(out) => Ok(out),
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => anyhow::bail!(
            "The Windows sandbox was still granting rights on {} after {} minutes, so Codex was \
             not started. Work in a smaller folder, or use --worktree.",
            dir.display(),
            WARM_LIMIT.as_secs() / 60
        ),
        Err(e) => Err(spawn_error(e)),
    };
    let out = check(result)?;
    if !out.status.success() {
        // Windows localises errors, so do not match their text.
        if check(run(&["exit 0"]))?.status.success() {
            let user = std::env::var("USERNAME").unwrap_or_else(|_| "%USERNAME%".into());
            anyhow::bail!("{}", no_write_message(dir, &user));
        }
        on_progress(&Progress::Noise(format!(
            "could not prepare the sandbox in advance: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

fn no_write_message(dir: &Path, user: &str) -> String {
    format!(
        "The Windows sandbox could not write in {}, so Codex was not started. This usually means the \
         folder belongs to another account (often Administrators), and Codex can only open a folder \
         whose permissions you may change. To fix this, run in a terminal opened as administrator: \
         icacls \"{}\" /setowner \"{}\" /t /c /q. Or, in a git repository, use --worktree.",
        dir.display(),
        dir.display(),
        user
    )
}

enum Feed {
    Line(String),
    Eof,
}

enum Stop {
    Timeout,
    Hung(String),
}

/// Windows: `codex-host <codex> <args...>` runs codex in this process's own hidden console after
/// switching that console to UTF-8, and exits with its code. A wrapper process, because a console's code
/// page can only be set from inside it, and `cmd /c "chcp … & codex …"` would interpret the arguments.
pub fn host(args: &[OsString]) -> i32 {
    let Some((program, args)) = args.split_first() else {
        return 2;
    };
    let _ = Command::new("chcp.com")
        .arg("65001")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match Command::new(program).args(args).status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => HOST_MISSING,
        Err(e) => {
            eprintln!("could not start codex: {e}");
            1
        }
    }
}

/// The command that starts codex: directly, or through [`host`] on Windows.
fn launcher() -> anyhow::Result<Command> {
    if !cfg!(windows) {
        return Ok(Command::new(codex_bin()));
    }
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg(HOST_COMMAND).arg(codex_bin());
    Ok(cmd)
}

/// Run codex to completion, streaming progress. Uses `spec`'s directory, prompt, model, effort,
/// session, fork, profile, timeout and `strip_repo_env`; the rest is opencode's. Only the process
/// started here and its descendants are ever stopped.
pub fn run(
    spec: &RunSpec,
    opts: &Options,
    on_progress: &mut dyn FnMut(&Progress),
) -> anyhow::Result<RunOutcome> {
    let mut tmp = TempRoot::open(&opts.state_dir)?;
    let env = run_env(opts, spec.profile, &tmp.path, |name| {
        std::env::var_os(name).is_some()
    });
    if cfg!(windows) && spec.profile == Profile::Write {
        warm_sandbox(&spec.dir, &opts.add_dirs, &env, on_progress)?;
    }
    let mcp_off = opts
        .no_mcp
        .then(|| no_mcp_setting(&spec.dir, &env))
        .transpose()?;
    let mut cmd = launcher()?;
    cmd.args(build_args(spec, opts, mcp_off.as_deref(), cfg!(windows)))
        .current_dir(&spec.dir)
        .envs(&env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if spec.strip_repo_env {
        for key in REPO_LOCATING_ENV {
            cmd.env_remove(key);
        }
    }
    crate::process::no_console_window(&mut cmd);
    tmp.mark(&format!("starting-{}", std::process::id()))?;
    let mut child = cmd.spawn().map_err(spawn_error)?;
    let pid = child.id();
    // If this fails, the `starting` file stays and still protects the directory.
    let _ = tmp.mark(&pid.to_string());
    let mut stdin = child.stdin.take().expect("piped stdin");
    let prompt = spec.prompt.clone();
    std::thread::spawn(move || {
        let _ = stdin.write_all(prompt.as_bytes());
    });
    let (tx, rx) = mpsc::channel();
    let stdout = child.stdout.take().expect("piped stdout");
    std::thread::spawn(move || {
        read_lines(stdout, |line| tx.send(Feed::Line(line)).is_ok());
        let _ = tx.send(Feed::Eof);
    });
    let stderr = child.stderr.take().expect("piped stderr");
    // Shared rather than returned: a process that inherited stderr can hold it open after codex ended.
    let tail = Arc::new(Mutex::new(String::new()));
    let writer = Arc::clone(&tail);
    let stderr_reader = std::thread::spawn(move || {
        read_lines(stderr, |line| {
            if !is_noise(&line) {
                let mut tail = writer.lock().unwrap_or_else(|e| e.into_inner());
                tail.push_str(&line);
                tail.push('\n');
                if tail.len() > STDERR_KEEP {
                    let cut = tail.len() - STDERR_KEEP;
                    let cut = (cut..tail.len()).find(|&i| tail.is_char_boundary(i));
                    tail.drain(..cut.unwrap_or(0));
                }
            }
            true
        });
    });

    let started = Instant::now();
    let mut sink = EventSink::default();
    let mut last_event = started;
    let mut stdout_closed = false;
    let mut exited: Option<Instant> = None;
    let mut stopped: Option<(Stop, Instant)> = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(Feed::Line(line)) => {
                last_event = Instant::now();
                if let Some(p) = sink.feed(&line, last_event) {
                    on_progress(&p);
                }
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
        if exited.is_some_and(|at| stdout_closed || at.elapsed() >= PIPE_GRACE) {
            break;
        }
        match &stopped {
            Some((_, at)) if at.elapsed() >= PIPE_GRACE => break,
            Some(_) => {}
            None => {
                let stop = if spec.timeout.is_some_and(|t| started.elapsed() >= t) {
                    Some(Stop::Timeout)
                } else {
                    sink.hung_command(last_event, Instant::now(), opts.command_timeout)
                        .map(|c| Stop::Hung(c.to_owned()))
                };
                if let Some(stop) = stop {
                    crate::process::kill_tree(pid, Duration::ZERO);
                    stopped = Some((stop, Instant::now()));
                }
            }
        }
    }
    if stopped.is_some() {
        crate::process::kill_tree(pid, Duration::ZERO);
    }
    let status = child.wait().ok();
    if cfg!(windows) && status.and_then(|s| s.code()) == Some(HOST_MISSING) {
        return Err(spawn_error(std::io::ErrorKind::NotFound.into()));
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while !stderr_reader.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let stderr_tail = tail.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let success = status
        .as_ref()
        .is_some_and(std::process::ExitStatus::success);
    let timed_out = matches!(stopped, Some((Stop::Timeout, _)));
    let error = match stopped.map(|(s, _)| s) {
        Some(Stop::Hung(command)) => Some(hung_message(
            &command,
            opts.command_timeout,
            cfg!(windows) && spec.profile == Profile::Write,
        )),
        Some(Stop::Timeout) => Some("Codex timed out".to_owned()),
        None => sink
            .failure(success, &stderr_tail)
            .or_else(|| {
                (spec.profile == Profile::Write && became_read_only(&stderr_tail))
                    .then(|| READ_ONLY_MESSAGE.to_owned())
            })
            .map(|message| explain(&message, spec)),
    };
    Ok(RunOutcome {
        session_id: sink.session_id,
        answer: sink.answer,
        error,
        tool_calls: sink.tool_calls,
        touched_files: sink.touched_files,
        tokens: sink.tokens,
        cost: 0.0,
        steps: sink.steps,
        exit_code: status.and_then(|s| s.code()),
        stderr_tail,
        timed_out,
    })
}

// ---------------------------------------------------------------------------------------------
// taking over a Claude session

/// The transcript Claude Code keeps of the session `id`.
pub fn claude_transcript(id: &str) -> Option<PathBuf> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    let projects = std::fs::read_dir(user_home()?.join(".claude").join("projects")).ok()?;
    projects
        .flatten()
        .map(|project| project.path().join(format!("{id}.jsonl")))
        .find(|file| file.is_file())
}

/// Have Codex import a Claude Code transcript as a thread of its own; returns the thread id. Nothing
/// goes to a model. Only `codex app-server` can do this, so it is started for the one request.
pub fn import_claude_session(source: &Path, cwd: &Path) -> anyhow::Result<String> {
    let source = plain_path(
        source
            .canonicalize()
            .with_context(|| format!("Claude session not found: {}", source.display()))?,
    );
    let cwd = plain_path(cwd.canonicalize()?);
    let mut cmd = Command::new(codex_bin());
    cmd.arg("app-server")
        .current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::process::no_console_window(&mut cmd);
    let mut child = cmd.spawn().map_err(spawn_error)?;
    let result = import_over(&mut child, &source, &cwd);
    crate::process::kill_tree(child.id(), Duration::ZERO);
    let _ = child.kill();
    let _ = child.wait();
    match result? {
        Some(thread) => Ok(thread),
        // Not imported again because nothing changed since the last time.
        None => earlier_import(&source).context(
            "Codex imported nothing: the session has no messages it can use, or they are all imported already",
        ),
    }
}

const IMPORT_LIMIT: Duration = Duration::from_secs(120);

fn import_over(
    child: &mut std::process::Child,
    source: &Path,
    cwd: &Path,
) -> anyhow::Result<Option<String>> {
    let mut stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || read_lines(stdout, |line| tx.send(line).is_ok()));
    let mut send = |message: Value| writeln!(stdin, "{message}");
    send(json!({"id": 1, "method": "initialize", "params": {
        "clientInfo": {"name": "relay", "title": "relay", "version": env!("CARGO_PKG_VERSION")},
        "capabilities": {"experimentalApi": false, "requestAttestation": false}}}))?;
    let until = Instant::now() + IMPORT_LIMIT;
    loop {
        let line = match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => anyhow::bail!(
                "Codex did not finish importing the session within {}s",
                IMPORT_LIMIT.as_secs()
            ),
            Err(RecvTimeoutError::Disconnected) => {
                anyhow::bail!("Codex ended before the session was imported")
            }
        };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if message["error"]["code"] == -32601 {
            anyhow::bail!("This Codex cannot import Claude sessions; update it with `npm install -g @openai/codex@latest`");
        }
        if let Some(error) = message["error"]["message"].as_str() {
            anyhow::bail!("Codex could not import the session: {error}");
        }
        if message["id"] == 1 {
            send(json!({"method": "initialized", "params": {}}))?;
            send(
                json!({"id": 2, "method": "externalAgentConfig/import", "params": {"migrationItems": [{
                "itemType": "SESSIONS", "description": "Claude Code session", "cwd": null,
                "details": {"sessions": [{"path": source, "cwd": cwd, "title": null}]}}]}}),
            )?;
        }
        if message["method"] == "externalAgentConfig/import/completed" {
            return imported_thread(&message["params"]);
        }
    }
}

/// The thread in the report of a finished import; `None` if there was nothing new.
fn imported_thread(report: &Value) -> anyhow::Result<Option<String>> {
    let results = report["itemTypeResults"].as_array();
    let all = |key: &'static str| {
        results
            .into_iter()
            .flatten()
            .flat_map(move |r| r[key].as_array().into_iter().flatten())
    };
    if let Some(failure) = all("failures").next() {
        let why = failure["message"].as_str().unwrap_or("no reason given");
        anyhow::bail!("Codex could not import the session: {why}");
    }
    Ok(all("successes").find_map(|s| s["target"].as_str().map(str::to_owned)))
}

/// Codex's own note of the last import of `source`.
fn earlier_import(source: &Path) -> Option<String> {
    let ledger = std::fs::read(home()?.join("external_agent_session_imports.json")).ok()?;
    let ledger: Value = serde_json::from_slice(&ledger).ok()?;
    ledger["records"]
        .as_array()?
        .iter()
        .rfind(|r| r["source_path"].as_str().map(Path::new) == Some(source))?["imported_thread_id"]
        .as_str()
        .map(str::to_owned)
}

/// Lines as bytes, decoded leniently: one that is not UTF-8 must not end the reading.
fn read_lines(pipe: impl std::io::Read, mut on_line: impl FnMut(String) -> bool) {
    let mut reader = BufReader::new(pipe);
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        let text = String::from_utf8_lossy(&line);
        if !on_line(text.trim_end_matches(['\n', '\r']).to_owned()) {
            return;
        }
        line.clear();
    }
}

/// stderr lines codex prints on every run of ours.
fn is_noise(line: &str) -> bool {
    line.starts_with("Reading prompt from stdin")
        || (line.starts_with("Warning: -c/--config") && line.contains("deprecated"))
}

const READ_ONLY_MESSAGE: &str =
    "Codex was started with write access but ran read-only, so its edits were rejected. \
     On Windows this happens when its sandbox is turned off or set up differently by policy.";

/// Codex reports a refused edit only on stderr and still exits with 0.
fn became_read_only(stderr: &str) -> bool {
    stderr.contains("writing is blocked by read-only sandbox")
}

fn hung_message(command: &str, limit: Duration, windows_write: bool) -> String {
    let command: String = crate::secrets::redact(command)
        .text
        .chars()
        .take(200)
        .collect();
    let mut text = format!(
        "A command gave no result for {}s, so this Codex run was stopped (only its own processes): `{command}`. \
         If it needs longer, raise the limit with --command-timeout <seconds>.",
        limit.as_secs()
    );
    if windows_write {
        text.push_str(
            " If it never started, the Windows sandbox may still have been granting rights on the folder.",
        );
    }
    text
}

/// The error with what to do about it. The model is never changed after a failure, so say which one
/// failed.
fn explain(message: &str, spec: &RunSpec) -> String {
    let lower = message.to_lowercase();
    let mut text = message.trim().to_owned();
    if lower.contains("401") || lower.contains("not logged in") {
        text.push_str(" Sign in with `codex login`.");
    }
    text.push_str(&format!(
        " (model {}, effort {}; not retried with another model)",
        spec.model.as_deref().unwrap_or(DEFAULT_MODEL),
        spec.variant.as_deref().unwrap_or(DEFAULT_EFFORT)
    ));
    text
}

// ---------------------------------------------------------------------------------------------
// events

struct RunningCommand {
    id: String,
    command: String,
    since: Instant,
}

/// Accumulated state of one run, fed with stdout lines in order.
#[derive(Default)]
struct EventSink {
    session_id: Option<String>,
    answer: String,
    tool_calls: Vec<ToolCall>,
    touched_files: Vec<String>,
    tokens: Tokens,
    steps: u32,
    running: Vec<RunningCommand>,
    completed: bool,
    /// From `turn.failed`: the run is over.
    failed: Option<String>,
    /// From `error`, which codex also sends before a reconnect that then works.
    last_error: Option<String>,
}

impl EventSink {
    fn feed(&mut self, line: &str, now: Instant) -> Option<Progress> {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return Some(Progress::Noise(line.to_owned()));
        };
        let string = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let item = &v["item"];
        match v["type"].as_str().unwrap_or_default() {
            "thread.started" => {
                let session_id = string(&v["thread_id"]);
                self.session_id = Some(session_id.clone());
                Some(Progress::Started { session_id })
            }
            "item.started" if item["type"] == "command_execution" => {
                let command = string(&item["command"]);
                self.running.push(RunningCommand {
                    id: string(&item["id"]),
                    command: command.clone(),
                    since: now,
                });
                Some(Progress::Tool(ToolCall {
                    tool: "exec".into(),
                    status: "running".into(),
                    summary: command,
                    error: None,
                }))
            }
            "item.completed" => self.item_completed(item),
            "turn.completed" => {
                self.completed = true;
                self.steps += 1;
                let num = |name: &str| v["usage"][name].as_u64().unwrap_or(0);
                let (input, cached) = (num("input_tokens"), num("cached_input_tokens"));
                // Totals of the whole thread so far, not of this turn.
                self.tokens = Tokens {
                    total: input + num("output_tokens"),
                    input: input.saturating_sub(cached),
                    output: num("output_tokens"),
                    reasoning: num("reasoning_output_tokens"),
                    cache_read: cached,
                    cache_write: num("cache_write_input_tokens"),
                };
                Some(Progress::StepFinished {
                    reason: "stop".into(),
                    tokens: self.tokens.total,
                    cost: 0.0,
                })
            }
            "turn.failed" => {
                let message = string(&v["error"]["message"]);
                self.failed = Some(message.clone());
                Some(Progress::Error { message })
            }
            "error" => {
                let message = string(&v["message"]);
                self.last_error = Some(message.clone());
                Some(Progress::Error { message })
            }
            _ => None,
        }
    }

    fn item_completed(&mut self, item: &Value) -> Option<Progress> {
        let string = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let status = string(&item["status"]);
        let call = match item["type"].as_str().unwrap_or_default() {
            "agent_message" => {
                self.answer = string(&item["text"]);
                return Some(Progress::Text {
                    preview: self.answer.clone(),
                });
            }
            "command_execution" => {
                self.running.retain(|c| item["id"] != *c.id);
                let failed = status != "completed" || item["exit_code"].as_i64() != Some(0);
                let error = failed.then(|| match item["exit_code"].as_i64() {
                    Some(code) => format!("exit {code}"),
                    None => status.clone(),
                });
                let command = string(&item["command"]);
                ToolCall {
                    tool: "exec".into(),
                    status,
                    summary: match &error {
                        Some(e) => format!("({e}) {command}"),
                        None => format!("(done) {command}"),
                    },
                    error,
                }
            }
            "file_change" => {
                let paths: Vec<String> = item["changes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|c| string(&c["path"]))
                    .collect();
                if status == "completed" {
                    for path in &paths {
                        if !self.touched_files.contains(path) {
                            self.touched_files.push(path.clone());
                        }
                    }
                }
                ToolCall {
                    tool: "edit".into(),
                    error: (status == "failed").then(|| "the edit was not applied".into()),
                    status,
                    summary: paths.join(", "),
                }
            }
            // A warning; codex goes on.
            "error" => {
                return Some(Progress::Error {
                    message: string(&item["message"]),
                })
            }
            // Only the envelope of commands that come as `command_execution` themselves.
            "tool_call" if item["tool"] == "exec" => return None,
            kind @ ("mcp_tool_call" | "tool_call" | "web_search") => ToolCall {
                tool: item["tool"].as_str().unwrap_or(kind).to_owned(),
                status,
                summary: string(&item["query"]),
                error: None,
            },
            _ => return None,
        };
        self.tool_calls.push(call.clone());
        Some(Progress::Tool(call))
    }

    /// The oldest running command, once it has run for `limit` and nothing else happened for as long.
    /// While other events arrive the model is still working and can deal with the command itself.
    fn hung_command(&self, last_event: Instant, now: Instant, limit: Duration) -> Option<&str> {
        let oldest = self.running.first()?;
        let quiet_since = oldest.since.max(last_event);
        (now.saturating_duration_since(quiet_since) >= limit).then_some(oldest.command.as_str())
    }

    /// Why the run failed, or `None` when it completed with an answer.
    fn failure(&self, exit_ok: bool, stderr: &str) -> Option<String> {
        if exit_ok && self.completed && self.failed.is_none() {
            return self
                .answer
                .trim()
                .is_empty()
                .then(|| "Codex finished without an answer".to_owned());
        }
        self.failed
            .clone()
            .or_else(|| self.last_error.clone())
            .filter(|m| !m.trim().is_empty())
            .or_else(|| crate::opencode::brief_stderr(stderr))
            .or_else(|| Some("Codex ended before it finished the task".to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(profile: Profile) -> RunSpec {
        RunSpec {
            dir: PathBuf::from("/w"),
            prompt: "p".into(),
            model: Some(DEFAULT_MODEL.into()),
            variant: Some(DEFAULT_EFFORT.into()),
            agent: None,
            session: None,
            title: None,
            profile,
            pure: false,
            timeout: None,
            strip_repo_env: false,
            archived: false,
            fork: false,
        }
    }

    fn options() -> Options {
        Options {
            env: BTreeMap::new(),
            command_timeout: COMMAND_TIMEOUT,
            add_dirs: vec![],
            no_mcp: false,
            images: vec![],
            state_dir: PathBuf::new(),
        }
    }

    fn args(spec: &RunSpec, windows: bool) -> Vec<String> {
        args_with(spec, &options(), None, windows)
    }

    fn args_with(
        spec: &RunSpec,
        opts: &Options,
        mcp_off: Option<&str>,
        windows: bool,
    ) -> Vec<String> {
        build_args(spec, opts, mcp_off, windows)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn feed(sink: &mut EventSink, event: Value) -> Option<Progress> {
        sink.feed(&event.to_string(), Instant::now())
    }

    #[test]
    fn no_write_message_names_the_folder_and_owner() {
        let message = no_write_message(Path::new(r"C:\my project"), "alice");
        assert!(message.contains(r#"icacls "C:\my project" /setowner "alice" /t /c /q"#));
        assert!(message.contains("Codex was not started"));
        assert!(message.contains("Administrators"));
        assert!(message.contains("permissions you may change"));
        assert!(message.contains("--worktree"));
    }

    #[test]
    fn every_run_names_model_effort_and_sandbox() {
        let write = args(&spec(Profile::Write), true).join(" ");
        assert!(write.starts_with("exec --sandbox workspace-write --json"));
        assert!(write.contains("-m gpt-6.1-terra -c model_reasoning_effort=\"low\""));
        assert!(write.contains("-c windows.sandbox=\"unelevated\""));
        assert!(write.contains("-c approval_policy=\"never\""));
        assert!(write.ends_with(" -"));
        assert!(!write.contains("danger"));
        let read = args(&spec(Profile::ReadOnly), false).join(" ");
        assert!(read.contains("--sandbox read-only"));
        assert!(!read.contains("windows.sandbox"));
    }

    #[test]
    fn resume_and_fork_set_the_sandbox_through_config() {
        let mut spec = spec(Profile::Write);
        spec.session = Some("abc".into());
        let resumed = args(&spec, false).join(" ");
        assert!(resumed.starts_with("exec resume abc -c sandbox_mode=\"workspace-write\""));
        assert!(!resumed.contains("--sandbox"));
        spec.fork = true;
        assert!(args(&spec, false).join(" ").starts_with("exec fork abc"));
    }

    #[test]
    fn extra_folders_are_for_write_runs_new_or_resumed() {
        let opts = Options {
            add_dirs: vec![r"C:\my libs".into(), "/б".into()],
            ..options()
        };
        let setting = r#"sandbox_workspace_write.writable_roots=["C:\\my libs","/б"]"#.to_owned();
        let mut spec = spec(Profile::Write);
        assert!(args_with(&spec, &opts, None, true).contains(&setting));
        spec.session = Some("abc".into());
        assert!(args_with(&spec, &opts, None, true).contains(&setting));
        spec.profile = Profile::ReadOnly;
        assert!(!args_with(&spec, &opts, None, true).contains(&setting));
    }

    #[test]
    fn a_folder_with_temp_sign_in_or_our_data_is_refused() {
        let check = |dir: &str| {
            protected(
                Path::new(dir),
                Path::new("/u/me/tmp"),
                Some(Path::new("/u/me/.codex")),
                Path::new("/u/me/.claude/data"),
            )
        };
        for bad in [
            "/",
            "/u/me",
            "/u/me/tmp",
            "/u/me/.codex",
            "/u/me/.codex/sessions",
            "/u/me/.claude",
        ] {
            assert!(check(bad).is_some(), "{bad}");
        }
        for good in ["/u/me/lib", "/u/me/tmp/one", "/u/me/.codex-old"] {
            assert_eq!(check(good), None, "{good}");
        }
    }

    #[test]
    fn every_enabled_mcp_server_is_switched_off() {
        let list = r#"[{"name":"a.b","enabled":true,"transport":{"type":"stdio","command":"x","env":{"K":"hidden"}}},
            {"name":"web","enabled":true,"transport":{"type":"streamable_http","url":"https://x"}},
            {"name":"old","enabled":false,"transport":{"type":"stdio","command":"x"}}]"#;
        let setting = mcp_off(list).expect("list");
        assert_eq!(
            setting,
            r#"mcp_servers={"a.b"={command="off",enabled=false},"web"={url="http://127.0.0.1:9",enabled=false}}"#
        );
        assert_eq!(mcp_off("[]").as_deref(), Some("mcp_servers={}"));
        for unknown in ["", "{}", r#"[{"name":"a"}]"#] {
            assert_eq!(mcp_off(unknown), None, "{unknown}");
        }
        let run = args_with(&spec(Profile::Write), &options(), Some(&setting), false);
        assert!(run.contains(&setting) && run.contains(&"features.apps=false".to_owned()));
    }

    #[test]
    fn environment_has_our_temp_and_go_defaults() {
        let mut opts = Options {
            env: BTreeMap::from([("GOTOOLCHAIN".into(), "go1.26.0".into())]),
            ..options()
        };
        let tmp = Path::new("own");
        let env = run_env(&opts, Profile::Write, tmp, |_| false);
        for name in TEMP_VARS {
            assert_eq!(env[name], "own");
        }
        assert_eq!(env["GOTOOLCHAIN"], "go1.26.0");
        assert_eq!(env["GOPROXY"], "off");
        assert_eq!(env["GOCACHE"], tmp.join("go-build"));
        // The user's own settings win, wherever they come from.
        opts.env.insert("GOPROXY".into(), "direct".into());
        let env = run_env(&opts, Profile::Write, tmp, |name| name == "GOCACHE");
        assert_eq!(env["GOPROXY"], "direct");
        assert!(!env.contains_key("GOCACHE"));
        assert!(!run_env(&opts, Profile::ReadOnly, tmp, |_| false).contains_key("GOCACHE"));
    }

    #[test]
    fn variables_are_checked() {
        assert_eq!(parse_env("A_1=x=y"), Ok(("A_1".into(), "x=y".into())));
        assert_eq!(parse_env("EMPTY="), Ok(("EMPTY".into(), String::new())));
        for bad in ["NOVALUE", "=x", "1A=x", "A B=x", "temp=x", "TMPDIR=x"] {
            assert!(parse_env(bad).is_err(), "{bad}");
        }
        assert!(parse_env("CODEX_HOME=x").is_err());
        let refused = parse_env("OPENAI_API_KEY=value").unwrap_err();
        assert!(!refused.contains("value"), "{refused}");
    }

    #[test]
    fn sol_is_recognised_as_a_word() {
        assert!(is_sol("gpt-6.1-sol") && is_sol("GPT-6.1-Sol"));
        assert!(!is_sol("gpt-6.1-terra") && !is_sol("solar-1"));
    }

    /// Open until a run finds nobody else there, which `done` tells. A process that another test is
    /// starting right now holds a copy of our lock file until its exec, so the directory can look
    /// used for a moment and cleaning is put off to a later run. It is never done early.
    fn open_when_idle(state: &Path, done: impl Fn() -> bool) -> TempRoot {
        for _ in 0..1000 {
            let root = TempRoot::open(state).expect("open");
            if done() {
                return root;
            }
            drop(root);
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the idle directory was never cleaned");
    }

    #[test]
    fn temp_is_kept_while_used_and_emptied_when_idle() {
        let state = tempfile::tempdir().expect("tempdir");
        let first = TempRoot::open(state.path()).expect("first");
        assert_ne!(first.path, std::env::temp_dir());
        let entries = |dir: &Path| std::fs::read_dir(dir).expect("dir").count();
        let file = first.path.join("in-use");
        std::fs::create_dir(first.path.join("sub")).expect("mkdir");
        std::fs::write(&file, "x").expect("write");
        let second = TempRoot::open(state.path()).expect("second");
        assert_eq!(first.path, second.path);
        assert!(file.exists(), "cleaned under a running job");
        drop(first);
        drop(TempRoot::open(state.path()).expect("third"));
        assert!(file.exists(), "the second run still holds it");
        let path = second.path.clone();
        drop(second);
        drop(open_when_idle(state.path(), || entries(&path) == 0));
        std::fs::write(&file, "x").expect("write");
        // A codex that outlived its companion: no lock any more, but the process is there.
        let marker = state.path().join("codex-runs");
        std::fs::write(marker.join(std::process::id().to_string()), "").expect("write");
        std::fs::write(marker.join("0"), "").expect("write");
        // The file of the dead process goes, which shows that this run did look.
        drop(open_when_idle(state.path(), || entries(&marker) == 1));
        assert!(file.exists(), "cleaned under a codex without a companion");
        let _ = std::fs::remove_dir_all(path);
    }

    #[cfg(unix)]
    #[test]
    fn temp_does_not_follow_a_planted_link() {
        let state = tempfile::tempdir().expect("tempdir");
        let victim = tempfile::tempdir().expect("tempdir");
        std::fs::write(victim.path().join("keep"), "x").expect("write");
        let path = temp_path(state.path());
        std::os::unix::fs::symlink(victim.path(), &path).expect("symlink");
        assert!(TempRoot::open(state.path()).is_err());
        assert!(victim.path().join("keep").exists());
        std::fs::remove_file(path).expect("unlink");
    }

    #[test]
    fn events_become_an_outcome() {
        let mut sink = EventSink::default();
        feed(
            &mut sink,
            serde_json::json!({"type":"thread.started","thread_id":"t1"}),
        );
        feed(
            &mut sink,
            serde_json::json!({"type":"item.completed","item":{"id":"1","type":"agent_message","text":"working"}}),
        );
        feed(
            &mut sink,
            serde_json::json!({"type":"item.completed","item":{"id":"2","type":"file_change","status":"completed","changes":[{"path":"привет.txt","kind":"add"}]}}),
        );
        feed(
            &mut sink,
            serde_json::json!({"type":"item.completed","item":{"id":"3","type":"agent_message","text":"готово"}}),
        );
        let calls = sink.tool_calls.len();
        feed(
            &mut sink,
            serde_json::json!({"type":"item.completed","item":{"id":"4","type":"tool_call","tool":"exec"}}),
        );
        assert_eq!(sink.tool_calls.len(), calls, "an envelope is not a call");
        assert!(sink.failure(true, "").is_some(), "the turn has not ended");
        feed(
            &mut sink,
            serde_json::json!({"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":40,"output_tokens":5}}),
        );
        assert_eq!(sink.session_id.as_deref(), Some("t1"));
        assert_eq!(sink.answer, "готово");
        assert_eq!(sink.touched_files, ["привет.txt"]);
        assert_eq!((sink.tokens.total, sink.tokens.input), (105, 60));
        assert_eq!(sink.failure(true, ""), None);
    }

    #[test]
    fn an_error_before_a_reconnect_does_not_fail_the_run() {
        let mut sink = EventSink::default();
        feed(
            &mut sink,
            serde_json::json!({"type":"error","message":"Reconnecting... 1/5"}),
        );
        assert_eq!(
            sink.failure(false, "").as_deref(),
            Some("Reconnecting... 1/5")
        );
        feed(
            &mut sink,
            serde_json::json!({"type":"item.completed","item":{"type":"agent_message","text":"ok"}}),
        );
        feed(&mut sink, serde_json::json!({"type":"turn.completed"}));
        assert_eq!(sink.failure(true, ""), None);
        feed(
            &mut sink,
            serde_json::json!({"type":"turn.failed","error":{"message":"quota"}}),
        );
        assert_eq!(sink.failure(true, "").as_deref(), Some("quota"));
    }

    #[test]
    fn a_command_hangs_only_when_nothing_else_happens() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let limit = Duration::from_secs(10);
        let mut sink = EventSink::default();
        let started = |id: &str| {
            serde_json::json!({"type":"item.started","item":{"id":id,"type":"command_execution","command":format!("cmd {id}")}})
                .to_string()
        };
        assert_eq!(sink.hung_command(start, at(99), limit), None);
        sink.feed(&started("a"), start);
        sink.feed(&started("b"), at(5));
        assert_eq!(sink.hung_command(at(5), at(14), limit), None);
        assert_eq!(sink.hung_command(at(5), at(15), limit), Some("cmd a"));
        let done = serde_json::json!({"type":"item.completed","item":{"id":"a","type":"command_execution","command":"cmd a","status":"completed","exit_code":0}});
        sink.feed(&done.to_string(), at(15));
        assert_eq!(sink.hung_command(at(15), at(25), limit), Some("cmd b"));
    }

    #[test]
    fn failures_name_the_model_and_the_way_out() {
        let text = explain("401 Unauthorized", &spec(Profile::Write));
        assert!(text.contains("codex login") && text.contains("gpt-6.1-terra, effort low"));
        let text = hung_message("go test ./...", Duration::from_secs(600), true);
        assert!(text.contains("go test") && text.contains("600s") && text.contains("Windows"));
        assert!(became_read_only(
            "ERROR error=patch rejected: writing is blocked by read-only sandbox; rejected"
        ));
    }

    #[test]
    fn windows_path_lookup() {
        let root = tempfile::tempdir().expect("tempdir");
        let npm = root.path().join("npm");
        let native = npm.join("node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin");
        std::fs::create_dir_all(&native).expect("mkdir");
        std::fs::write(npm.join("codex.cmd"), "").expect("write");
        let path = std::env::join_paths([root.path(), npm.as_path()]).expect("path");
        assert_eq!(windows_native(&path), Some(npm.join("codex.cmd")));
        std::fs::write(native.join("codex.exe"), "").expect("write");
        let found = windows_native(&path).expect("native");
        assert!(found.ends_with("codex.exe"), "{found:?}");
    }
}
