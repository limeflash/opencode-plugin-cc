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
pub fn spawn_detached(cmd: &mut Command) -> std::io::Result<u32> {
    new_group(cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(cmd.spawn()?.id())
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
        // Re-scan: children may have been spawned while we waited.
        let mut survivors = with_descendants(pid);
        survivors.extend(targets.iter().copied().filter(|&p| is_alive(p)));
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
fn descendants_from_table(root: u32, table: &str) -> Vec<u32> {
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
/// Process) and out-of-range pids are never alive.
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
        Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .is_some_and(|o| tasklist_has_pid(&String::from_utf8_lossy(&o.stdout), pid))
    }
}

/// `tasklist /FO CSV /NH` rows look like `"name.exe","1234","Console","1","12,345 K"`: match the
/// PID column exactly (a localized "no tasks" line has no such column).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn tasklist_has_pid(csv: &str, pid: u32) -> bool {
    let want = pid.to_string();
    csv.lines()
        .filter_map(|line| line.split("\",\"").nth(1))
        .any(|field| field.trim_matches('"') == want)
}

/// Whether `pid` still runs one of our programs (the companion or opencode), judged by its command
/// line. Guards against pid reuse: a job record outlives its process, and its pid may since belong to
/// an unrelated program that must not be killed. Unknown (no `ps`, e.g. on Windows) counts as ours.
pub fn looks_like_ours(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let out = Command::new("ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        match out {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).contains("opencode"),
            // ps ran and found no such process: nothing of ours to kill.
            Ok(_) => false,
            Err(_) => true,
        }
    }
    #[cfg(windows)]
    {
        let _ = pid;
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_alive() {
        assert!(is_alive(std::process::id()));
        assert!(!is_alive(0));
        assert!(!is_alive(u32::MAX));
    }

    #[test]
    fn tasklist_rows_match_the_pid_column_only() {
        let rows = "\"System Idle Process\",\"0\",\"Services\",\"0\",\"8 K\"\r\n\
                    \"opencode.exe\",\"1234\",\"Console\",\"1\",\"5,678 K\"\r\n";
        assert!(tasklist_has_pid(rows, 1234));
        assert!(!tasklist_has_pid(rows, 5));
        assert!(!tasklist_has_pid(rows, 678));
        assert!(!tasklist_has_pid(
            "INFO: No tasks are running which match the specified criteria.\r\n",
            1234
        ));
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
