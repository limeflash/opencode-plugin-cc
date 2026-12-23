//! Process groups and liveness checks.
use std::process::{Command, Stdio};
use std::time::Duration;
pub fn new_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x00000200 | 0x08000000);
    }
}
/// `cmd.output()`, but bounded by `limit`: for quick probes such as `opencode --version`, which must not
/// hang a command when opencode is stuck. Past the limit the probe's tree is killed and `TimedOut`
/// returned. The probe gets its own group, and its pipes are read with the same deadline, so a
/// grandchild that keeps them open after the probe exits cannot hold us either: a pipe it holds comes
/// back empty.
pub fn output_within(cmd: &mut Command, limit: Duration) -> std::io::Result<std::process::Output> {
    use std::io::Read;
    use std::sync::mpsc;
    use std::time::Instant;
    new_group(cmd);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            let _ = tx.send(bytes);
        });
        rx
    };
    let out = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let until = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= until {
            kill_tree(child.id(), Duration::ZERO);
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("no answer within {}s", limit.as_secs()),
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // The probe is done; a pipe still open belongs to a stray grandchild. Wait for it only until the
    // deadline (at least a moment, for output still in flight).
    let collect = |rx: mpsc::Receiver<Vec<u8>>| {
        let wait = until
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(200));
        rx.recv_timeout(wait).unwrap_or_default()
    };
    Ok(std::process::Output {
        status,
        stdout: collect(out),
        stderr: collect(err),
    })
}

/// Windows: run without opening a console window (the process group is left alone, so Ctrl-C still
/// reaches the child). Elsewhere a no-op.
pub fn no_console_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let _ = cmd;
}
/// Start `cmd` in the background, detached from our stdio, and return its pid.
///
/// Windows: a process inherits every inheritable handle of its parent, our own stdout and stderr
/// included, and `std` offers no safe way to turn that off. A worker holding them would keep whoever
/// reads our output (Claude Code's Bash tool, a test) waiting until the job ends. So the worker is
/// started by PowerShell's `Start-Process`, which inherits no handles; program and arguments travel in
/// environment variables, never in the script text. If that fails, it is spawned directly.
pub fn spawn_detached(cmd: &mut Command) -> std::io::Result<u32> {
    #[cfg(windows)]
    if let Some(pid) = start_process_without_handles(cmd) {
        return Ok(pid);
    }
    new_group(cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(cmd.spawn()?.id())
}

#[cfg(windows)]
fn start_process_without_handles(cmd: &Command) -> Option<u32> {
    const SCRIPT: &str = "$p = Start-Process -FilePath $env:OCC_SPAWN_EXE \
        -ArgumentList $env:OCC_SPAWN_ARGS -WindowStyle Hidden -PassThru; $p.Id";
    let args = cmd
        .get_args()
        .map(|a| windows_quote(&a.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ");
    let out = output_within(
        Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .env("OCC_SPAWN_EXE", cmd.get_program())
            .env("OCC_SPAWN_ARGS", args),
        Duration::from_secs(30),
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// One argument quoted for a Windows command line, as `CommandLineToArgvW` reads it back: wrapped in
/// quotes when it has spaces, tabs or quotes (or is empty); backslashes doubled only before a quote.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn windows_quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_owned();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(backslashes));
                out.push(ch);
                backslashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}
/// Terminate a process and everything below it: SIGTERM to the process, to every descendant, and to
/// each of their process groups; wait up to `grace`; then SIGKILL whatever is left.
///
/// Signalling only `pid`'s group is not enough: a background worker and the opencode child it runs
/// live in different groups (each run gets its own so a timeout can kill the run's tools), and a
/// foreground companion is not a group leader at all. Walking descendants reaches all of them.
/// Windows: `taskkill /PID <pid> /T /F`. Missing processes are not an error. Pid 0, our own pid and
/// out-of-range pids are ignored on every platform (`taskkill /T` on our own pid would kill us).
pub fn kill_tree(pid: u32, grace: Duration) {
    if pid == 0 || pid == std::process::id() || i32::try_from(pid).is_err() {
        return;
    }
    #[cfg(unix)]
    {
        use nix::sys::signal::Signal;

        let targets = with_descendants(pid);
        signal_all(&targets, Signal::SIGTERM);
        let until = std::time::Instant::now() + grace;
        while std::time::Instant::now() < until {
            if !targets.iter().any(|&p| is_alive(p)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        // Re-scan from every survivor, not only the root: a child orphaned when the root died may
        // have started helpers of its own while we waited.
        let mut survivors = with_descendants(pid);
        for &p in &targets {
            if is_alive(p) {
                survivors.extend(with_descendants(p));
            }
        }
        survivors.sort_unstable();
        survivors.dedup();
        signal_all(&survivors, Signal::SIGKILL);
    }
    #[cfg(windows)]
    {
        let _ = grace;
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .output();
    }
}

/// Kill what is left of a background worker that died: its opencode run stays in the worker's
/// process group (the worker led it, see [`spawn_detached`]) and would go on spending tokens and
/// editing files. Only members that are one of our programs are touched; a group id is not reused
/// while any member lives, so this cannot reach an unrelated process. No-op on Windows, where the
/// worker has no group (its children are gone with `taskkill /T` at cancel time).
pub fn kill_orphaned_group(pgid: u32) {
    #[cfg(windows)]
    let _ = pgid;
    #[cfg(unix)]
    {
        if pgid == 0 || i32::try_from(pgid).is_err() {
            return;
        }
        let table = Command::new("ps")
            .args(["-A", "-o", "pid=", "-o", "pgid=", "-o", "command="])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        for pid in group_members(&table, pgid) {
            kill_tree(pid, Duration::from_secs(3));
        }
    }
}

/// Pids in `pgid` whose command is one of our programs, from `ps -o pid=,pgid=,command=` output.
#[cfg_attr(not(any(unix, test)), allow(dead_code))]
pub(crate) fn group_members(table: &str, pgid: u32) -> Vec<u32> {
    table
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let pid: u32 = parts.next()?.parse().ok()?;
            let group: u32 = parts.next()?.parse().ok()?;
            let command = parts.collect::<Vec<_>>().join(" ");
            (group == pgid
                && pid != std::process::id()
                && (is_our_program(&command) || is_our_codex_run(&command)))
            .then_some(pid)
        })
        .collect()
}

/// A `codex exec` with the flags [`crate::codex`] passes. Only meaningful for a member of a dead
/// worker's process group: on its own it says nothing about who started that Codex.
#[cfg_attr(not(any(unix, test)), allow(dead_code))]
fn is_our_codex_run(command: &str) -> bool {
    let mut words = command.split_whitespace();
    let program = words.next().unwrap_or("");
    program.rsplit('/').next() == Some("codex")
        && words.next() == Some("exec")
        && command.contains("--json --skip-git-repo-check -m ")
}

/// `pid` followed by all its descendants (from one `ps` snapshot), never including our own pid.
#[cfg(unix)]
fn with_descendants(pid: u32) -> Vec<u32> {
    let table = Command::new("ps")
        .args(["-A", "-o", "pid=", "-o", "ppid="])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    descendants_from_table(pid, &table)
        .into_iter()
        .filter(|&p| p != std::process::id())
        .collect()
}

/// Pure part of [`with_descendants`]: walk a `pid ppid` table breadth-first from `root`.
#[cfg(unix)]
pub(crate) fn descendants_from_table(root: u32, table: &str) -> Vec<u32> {
    let pairs: Vec<(u32, u32)> = table
        .lines()
        .filter_map(|line| {
            let mut it = line.split_whitespace().map(str::parse::<u32>);
            match (it.next(), it.next()) {
                (Some(Ok(pid)), Some(Ok(ppid))) => Some((pid, ppid)),
                _ => None,
            }
        })
        .collect();
    let mut out = vec![root];
    let mut i = 0;
    while i < out.len() {
        let parent = out[i];
        for &(pid, ppid) in &pairs {
            if ppid == parent && pid != root && !out.contains(&pid) {
                out.push(pid);
            }
        }
        i += 1;
    }
    out
}

/// Send `sig` to each process and to the group it leads (if it leads one). A process group id is the
/// pid of its leader and cannot be reused while the group exists, so `killpg(p)` never hits a stranger.
#[cfg(unix)]
fn signal_all(pids: &[u32], sig: nix::sys::signal::Signal) {
    use nix::sys::signal::{kill, killpg};
    use nix::unistd::Pid;
    for &p in pids {
        if let Ok(n) = i32::try_from(p) {
            if n > 0 {
                let _ = killpg(Pid::from_raw(n), sig);
                let _ = kill(Pid::from_raw(n), sig);
            }
        }
    }
}
/// Whether a process with this pid exists. Pid 0 (Unix: "my group"; Windows: the System Idle
/// Process) and out-of-range pids are never alive. On Windows, when `tasklist` cannot answer the
/// process counts as alive: calling a running job dead would fail it while it keeps working.
pub fn is_alive(pid: u32) -> bool {
    if pid == 0 || i32::try_from(pid).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        use nix::{errno::Errno, sys::signal::kill, unistd::Pid};
        #[allow(clippy::cast_possible_wrap)]
        let n = pid as i32;
        matches!(kill(Pid::from_raw(n), None), Ok(()) | Err(Errno::EPERM))
    }
    #[cfg(windows)]
    {
        tasklist(pid).is_none_or(|csv| tasklist_image(&csv, pid).is_some())
    }
}

/// The image name (`opencode.exe`) of `pid` in `tasklist /FO CSV /NH` output, whose rows look like
/// `"name.exe","1234","Console","1","12,345 K"`. Matches the PID column exactly; a localized
/// "no tasks" line has no such column.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn tasklist_image(csv: &str, pid: u32) -> Option<String> {
    let want = pid.to_string();
    csv.lines().find_map(|line| {
        let mut fields = line.trim().split("\",\"");
        let image = fields.next()?.trim_start_matches('"');
        (fields.next()?.trim_end_matches('"') == want).then(|| image.to_owned())
    })
}

/// `tasklist` output for one pid; `None` when tasklist itself could not run.
#[cfg(windows)]
fn tasklist(pid: u32) -> Option<String> {
    let out = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Whether `pid` still runs one of our programs (the companion or opencode), judged by its command
/// line on Unix and its image name on Windows (see [`is_our_program`]). Guards against pid reuse: a
/// job record outlives its process, and its pid may since belong to an unrelated program that must not
/// be killed. A process that is gone is not ours; when `ps` / `tasklist` cannot run at all, the answer
/// is unknown and counts as ours, so cancel still works.
pub fn looks_like_ours(pid: u32) -> bool {
    match program_of(pid) {
        Program::Gone => false,
        Program::Unknown => true,
        Program::Is(text) => is_our_program(&text),
    }
}

/// Whether `pid` runs and could be one of our programs, for deciding that a job's worker is gone. A
/// reused pid must not keep a dead job "running" for ever, but failing a live job is worse than
/// noticing late, so unlike [`looks_like_ours`] any mention of our names counts.
pub fn may_be_ours(pid: u32) -> bool {
    match program_of(pid) {
        Program::Gone => false,
        Program::Unknown => true,
        Program::Is(text) => mentions_us(&text),
    }
}

fn mentions_us(text: &str) -> bool {
    let text = text.to_lowercase();
    let own = std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.file_stem()?.to_string_lossy().to_lowercase()));
    let names = ["relay-companion", "opencode"];
    names.iter().any(|name| text.contains(name)) || own.is_some_and(|own| text.contains(&own))
}

enum Program {
    Gone,
    /// `ps` / `tasklist` could not run.
    Unknown,
    /// Command line on Unix, image name on Windows.
    Is(String),
}

fn program_of(pid: u32) -> Program {
    if pid == 0 || i32::try_from(pid).is_err() {
        return Program::Gone;
    }
    #[cfg(unix)]
    {
        let out = Command::new("ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        match out {
            Ok(o) if o.status.success() => {
                Program::Is(String::from_utf8_lossy(&o.stdout).into_owned())
            }
            Ok(_) => Program::Gone,
            Err(_) => Program::Unknown,
        }
    }
    #[cfg(windows)]
    {
        match tasklist(pid) {
            Some(csv) => tasklist_image(&csv, pid).map_or(Program::Gone, Program::Is),
            None => Program::Unknown,
        }
    }
}

/// Whether a command line (Unix `ps -o command=`) or image name (Windows) is opencode or this
/// companion, judged by the program itself, never by its arguments: the line starts with the running
/// executable's path (background workers are started from it), or the program's file name, without
/// `.exe`, is `opencode`, `relay-companion` or the running executable's own name (a companion
/// renamed through `RELAY_COMPANION_BIN`). Case-insensitive.
fn is_our_program(text: &str) -> bool {
    let text = text.trim();
    let exe = std::env::current_exe().ok();
    if let Some(path) = exe.as_ref().and_then(|p| p.to_str()) {
        // The whole path, not a prefix of a sibling's (`/opt/relay-companion-old`).
        let rest = text.strip_prefix(path);
        if !path.is_empty()
            && rest.is_some_and(|r| r.is_empty() || r.starts_with(char::is_whitespace))
        {
            return true;
        }
    }
    let program = text.split_whitespace().next().unwrap_or("");
    let stem = |name: &str| {
        let name = name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(name)
            .to_lowercase();
        name.strip_suffix(".exe").map(str::to_owned).unwrap_or(name)
    };
    let program = stem(program);
    let own = exe
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| stem(&n.to_string_lossy()));
    !program.is_empty()
        && (program == "opencode"
            || program == "relay-companion"
            || own.is_some_and(|own| own == program))
}
#[cfg(test)]
mod tests {
    #[test]
    fn group_members_are_ours_and_in_the_group() {
        let table = " 10  10 /usr/local/bin/opencode run --format json\n\
                     11  10 /usr/bin/vim opencode.txt\n\
                     12  99 opencode run\n\
                     13  10 relay-companion task-worker --job-id x\n\
                     14  10 /opt/codex exec --sandbox read-only --json --skip-git-repo-check -m x\n\
                     15  10 codex\n\
                     16  10 codex exec --json hello\n\
                     17  99 codex exec --json --skip-git-repo-check -m x\n";
        assert_eq!(super::group_members(table, 10), [10, 13, 14]);
    }

    #[test]
    fn a_sibling_binary_is_not_ours() {
        let exe = std::env::current_exe().expect("exe");
        let exe = exe.to_string_lossy();
        assert!(super::is_our_program(&format!("{exe} task-worker")));
        assert!(!super::is_our_program(&format!("{exe}-old task-worker")));
    }

    use super::*;

    #[test]
    fn self_alive() {
        assert!(is_alive(std::process::id()));
        assert!(!is_alive(0));
        assert!(!is_alive(u32::MAX));
    }

    #[cfg(unix)]
    #[test]
    fn output_within_times_out_and_returns_output() {
        let quick = output_within(
            Command::new("sh").args(["-c", "echo hi; echo err >&2"]),
            Duration::from_secs(10),
        )
        .expect("quick");
        assert_eq!(String::from_utf8_lossy(&quick.stdout), "hi\n");
        assert_eq!(String::from_utf8_lossy(&quick.stderr), "err\n");
        let started = std::time::Instant::now();
        let slow = output_within(
            Command::new("sh").args(["-c", "sleep 30"]),
            Duration::from_millis(200),
        );
        assert_eq!(
            slow.expect_err("times out").kind(),
            std::io::ErrorKind::TimedOut
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn windows_command_line_quoting() {
        assert_eq!(windows_quote("task-worker"), "task-worker");
        assert_eq!(windows_quote(""), "\"\"");
        assert_eq!(
            windows_quote(r"C:\Users\A B\repo"),
            r#""C:\Users\A B\repo""#
        );
        assert_eq!(
            windows_quote(r"C:\dir with space\"),
            r#""C:\dir with space\\""#
        );
        assert_eq!(windows_quote(r#"say "hi""#), r#""say \"hi\"""#);
    }

    #[test]
    fn our_programs_by_name() {
        assert!(is_our_program("/usr/local/bin/opencode run --format json"));
        assert!(is_our_program("Relay-Companion.exe"));
        assert!(!is_our_program("C:\\Windows\\notepad.exe"));
        // Mentioning opencode in the arguments does not make a program ours (a reused pid).
        assert!(!is_our_program("vim /src/opencode-plugin-cc/README.md"));
        assert!(!is_our_program("grep -r opencode ."));
        let me = std::env::current_exe().expect("exe");
        assert!(is_our_program(&format!(
            "{} task-worker --job-id x",
            me.display()
        )));
        let name = me
            .file_name()
            .expect("name")
            .to_string_lossy()
            .to_uppercase();
        assert!(is_our_program(&format!("X:\\renamed\\{name}")));
    }

    #[cfg(unix)]
    #[test]
    fn output_within_does_not_wait_for_a_stray_pipe_holder() {
        let started = std::time::Instant::now();
        let out = output_within(
            Command::new("sh").args(["-c", "echo hi; sleep 30 & exit 0"]),
            Duration::from_secs(2),
        )
        .expect("probe");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert!(out.status.success());
    }

    #[test]
    fn tasklist_rows_match_the_pid_column_only() {
        let rows = "\"System Idle Process\",\"0\",\"Services\",\"0\",\"8 K\"\r\n\
                    \"Relay-Companion.exe\",\"1234\",\"Console\",\"1\",\"5,678 K\"\r\n";
        assert_eq!(
            tasklist_image(rows, 1234).as_deref(),
            Some("Relay-Companion.exe")
        );
        assert_eq!(
            tasklist_image(rows, 0).as_deref(),
            Some("System Idle Process")
        );
        assert_eq!(tasklist_image(rows, 5), None);
        assert_eq!(tasklist_image(rows, 678), None);
        assert_eq!(
            tasklist_image(
                "INFO: No tasks are running which match the specified criteria.\r\n",
                1234
            ),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn descendants_walk_the_whole_tree() {
        let table = "  1     0\n 10     1\n 11    10\n 12    11\n 13    10\n 20     1\n bad row\n";
        assert_eq!(descendants_from_table(10, table), vec![10, 11, 13, 12]);
        assert_eq!(descendants_from_table(20, table), vec![20]);
        assert_eq!(descendants_from_table(99, table), vec![99]);
    }

    /// The worker case: the parent is not in the group of the child it spawned. Killing the parent's
    /// group alone would orphan the child; kill_tree must take both down.
    #[cfg(unix)]
    #[test]
    fn kill_tree_reaches_a_child_in_another_group() {
        use std::io::{BufRead, BufReader};
        // `set -m` (job control) puts the background `sleep` in its own process group.
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "set -m; sleep 60 & echo $!; wait"])
            .stdout(Stdio::piped())
            .stdin(Stdio::null());
        new_group(&mut cmd);
        let mut parent = cmd.spawn().expect("spawn sh");
        let mut line = String::new();
        BufReader::new(parent.stdout.take().expect("stdout"))
            .read_line(&mut line)
            .expect("read child pid");
        let child: u32 = line.trim().parse().expect("child pid");
        assert!(is_alive(child));

        kill_tree(parent.id(), Duration::from_secs(2));
        let _ = parent.wait();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while is_alive(child) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!is_alive(child), "grandchild in its own group survived");
    }

    #[test]
    fn kill_tree_ignores_missing_and_own_pid() {
        kill_tree(0, Duration::ZERO);
        kill_tree(std::process::id(), Duration::ZERO);
        kill_tree(u32::MAX, Duration::ZERO);
    }
}
