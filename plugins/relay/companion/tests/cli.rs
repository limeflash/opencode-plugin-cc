//! End-to-end tests: the real binary against the `fake-opencode` test double
//! (`tests/support/fake_opencode.rs`), on every platform.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Env {
    data: tempfile::TempDir,
    repo: tempfile::TempDir,
    log: PathBuf,
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("git");
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

impl Env {
    fn new() -> Self {
        let data = tempfile::tempdir().expect("tempdir");
        let repo = tempfile::tempdir().expect("tempdir");
        git(repo.path(), &["init", "-q"]);
        git(repo.path(), &["config", "user.name", "Test"]);
        git(repo.path(), &["config", "user.email", "t@example.com"]);
        std::fs::write(repo.path().join("a.txt"), "one\n").expect("write");
        git(repo.path(), &["add", "a.txt"]);
        git(repo.path(), &["commit", "-q", "-m", "initial"]);
        let log = data.path().join("fake.log");
        Self { data, repo, log }
    }

    fn dirty(&self) {
        std::fs::write(self.repo.path().join("a.txt"), "one\ntwo\n").expect("write");
    }

    fn command(&self, mode: &str) -> Command {
        let fake = env!("CARGO_BIN_EXE_fake-opencode");
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_relay-companion"));
        cmd.current_dir(self.repo.path())
            .env("OPENCODE_BIN", fake)
            .env("CLAUDE_PLUGIN_DATA", self.data.path().join("plugin-data"))
            .env("RELAY_COMPANION_SESSION_ID", "test-session")
            .env("FAKE_OC_MODE", mode)
            .env("FAKE_OC_LOG", &self.log)
            .env("FAKE_OC_STATE", self.data.path().join("counter"))
            .env_remove("OPENCODE_CONFIG_CONTENT")
            .env_remove("CLAUDE_ENV_FILE")
            .stdin(Stdio::null());
        cmd
    }

    fn run(&self, args: &[&str], mode: &str) -> Out {
        out(self.command(mode).args(args).output().expect("run"))
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

fn out(o: std::process::Output) -> Out {
    Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn job_id(text: &str, prefix: &str) -> String {
    text.split_whitespace()
        .find(|w| w.starts_with(prefix))
        .expect("job id in output")
        .trim_end_matches('.')
        .to_owned()
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn ask_answers_outside_the_repo_read_only() {
    let env = Env::new();
    std::fs::write(env.repo.path().join("notes.txt"), "hello").expect("write");
    let o = env.run(
        &["ask", "--file", "notes.txt", "what", "is", "this"],
        "answer",
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("fake answer"));
    assert!(o.stdout.contains("tok"), "footer: {}", o.stdout);
    let log = env.log();
    assert!(log.contains("ARG: --agent"));
    assert!(log.contains("occ-ro-"));
    assert!(log.contains("notes.txt"));
    let dir_line = log
        .lines()
        .skip_while(|l| *l != "ARG: --dir")
        .nth(1)
        .expect("dir value")
        .trim_start_matches("ARG: ");
    assert!(
        !dir_line.starts_with(env.repo.path().to_str().expect("utf8")),
        "ask ran in {dir_line}"
    );
    assert!(!log.contains("ARG: --auto"));
}

#[test]
fn ask_json_and_missing_file() {
    let env = Env::new();
    let o = env.run(&["ask", "--json", "hi"], "answer");
    let v: serde_json::Value = serde_json::from_str(&o.stdout).expect("json");
    assert_eq!(v["answer"], "fake answer");
    assert_eq!(v["session"], "ses_fake1");
    assert_eq!(v["tokens"], 1500);
    let o = env.run(&["ask", "--file", "nope.txt", "hi"], "answer");
    assert_eq!(o.code, 1);
    assert!(o.stderr.contains("File not found"));
}

#[test]
fn review_ok_and_plain_review_rejects_focus() {
    let env = Env::new();
    env.dirty();
    let o = env.run(&["review"], "review-ok");
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("Looks fine"), "{}", o.stdout);
    let o = env.run(&["review", "look", "at", "x"], "review-ok");
    assert_eq!(o.code, 2);
    assert!(o.stderr.contains("adversarial-review"));
}

#[test]
fn review_is_repaired_once() {
    let env = Env::new();
    env.dirty();
    let o = env.run(&["review"], "review-bad-then-ok");
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("Looks fine"));
    let log = env.log();
    assert_eq!(log.matches("--- run").count(), 2);
    assert!(log.contains("ARG: -s\nARG: ses_fake1"));
}

#[test]
fn review_unparsed_after_failed_repair() {
    let env = Env::new();
    env.dirty();
    let o = env.run(&["review"], "review-bad");
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("Could not parse"));
    assert!(o.stdout.contains("this is not json"));
}

#[test]
fn fail_on_findings_exits_4() {
    let env = Env::new();
    env.dirty();
    let o = env.run(&["review", "--fail-on-findings"], "review-attention");
    assert_eq!(o.code, 4, "{}", o.stderr);
    assert!(o.stdout.contains("[HIGH]"));
    let o = env.run(&["review"], "review-attention");
    assert_eq!(o.code, 0);
}

#[test]
fn adversarial_focus_reaches_the_prompt() {
    let env = Env::new();
    env.dirty();
    let o = env.run(
        &["adversarial-review", "check", "the", "locking"],
        "review-ok",
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(env.log().contains("check the locking"));
}

#[test]
fn read_only_violation_is_detected() {
    let env = Env::new();
    env.dirty();
    let o = env.run(&["review"], "modify-repo");
    assert_eq!(o.code, 1);
    assert!(o
        .stderr
        .contains("WARNING: the read-only run changed files"));
    assert!(o.stdout.contains("WARNING"));
    let s = env.run(&["status", "--all"], "answer");
    assert!(s.stdout.contains("failed"), "{}", s.stdout);
}

#[test]
fn edits_made_meanwhile_are_noted_not_failed() {
    let env = Env::new();
    std::fs::write(env.repo.path().join("dirty-before.txt"), "x").expect("write");
    let o = env.run(&["review"], "edit-behind-its-back");
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("Looks fine"), "{}", o.stdout);
    assert!(
        o.stdout.contains("changed while opencode ran"),
        "{}",
        o.stdout
    );
    assert!(o.stdout.contains("a.txt"));
    assert!(
        !o.stdout.contains("dirty-before.txt"),
        "already-dirty files are not blamed: {}",
        o.stdout
    );
    let s = env.run(&["status", "--all"], "answer");
    assert!(s.stdout.contains("completed"), "{}", s.stdout);
}

#[test]
fn task_write_foreground_lists_touched_files() {
    let env = Env::new();
    let o = env.run(&["task", "--write", "make", "a", "file"], "write-file");
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("out.txt"), "{}", o.stdout);
    assert!(o.stdout.contains("opencode -s ses_fake1"));
    assert!(env.log().contains("ARG: --auto"));
    assert!(env.repo.path().join("out.txt").exists());
    // Claude reads stderr too: no progress echo unless asked for.
    assert!(!o.stderr.contains("[opencode]"), "{}", o.stderr);
    let loud = out(env
        .command("answer")
        .env("RELAY_COMPANION_PROGRESS", "1")
        .args(["task", "explain"])
        .output()
        .expect("run"));
    assert!(loud.stderr.contains("[opencode]"), "{}", loud.stderr);
    let s = env.run(&["status"], "answer");
    assert!(s.stdout.contains("completed"));
}

#[test]
fn task_without_write_is_read_only() {
    for args in [
        &["task", "explain"][..],
        &["task", "--read-only", "explain"],
    ] {
        let env = Env::new();
        let o = env.run(args, "answer");
        assert_eq!(o.code, 0, "{}", o.stderr);
        let log = env.log();
        assert!(!log.contains("ARG: --auto"), "{args:?}");
        assert!(log.contains("occ-ro-"), "{args:?}");
    }
    let env = Env::new();
    let o = env.run(&["task", "--read-only", "--write", "x"], "answer");
    assert_eq!(o.code, 2);
    assert!(o.stderr.contains("conflicts with --write"), "{}", o.stderr);
}

#[test]
fn background_task_status_wait_and_result() {
    let env = Env::new();
    let o = env.run(
        &["task", "--write", "--background", "do", "it"],
        "write-file",
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("started in the background"));
    let id = job_id(&o.stdout, "task-");
    let s = env.run(
        &["status", &id, "--wait", "--timeout-ms", "20000"],
        "answer",
    );
    assert_eq!(s.code, 0, "{}", s.stderr);
    assert!(s.stdout.contains("completed"), "{}", s.stdout);
    let r = env.run(&["result", &id], "answer");
    assert!(r.stdout.contains("wrote the file"), "{}", r.stdout);
    let r = env.run(&["result"], "answer");
    assert!(r.stdout.contains("wrote the file"));
}

#[test]
fn cancel_kills_a_slow_background_task() {
    let env = Env::new();
    let pidfile = env.data.path().join("fake.pid");
    let mut cmd = env.command("slow");
    cmd.env("FAKE_OC_PIDFILE", &pidfile)
        .args(["task", "--background", "slow", "work"]);
    let o = out(cmd.output().expect("run"));
    assert_eq!(o.code, 0, "{}", o.stderr);
    let id = job_id(&o.stdout, "task-");
    wait_for("fake opencode to start", || pidfile.exists());
    let pid: u32 = std::fs::read_to_string(&pidfile)
        .expect("pid")
        .trim()
        .parse()
        .expect("pid number");
    let c = env.run(&["cancel", &id], "slow");
    assert_eq!(c.code, 0, "{}", c.stderr);
    let s = env.run(&["status", &id], "slow");
    assert!(s.stdout.contains("cancelled"), "{}", s.stdout);
    wait_for("opencode process to exit", || {
        !relay_companion::process::is_alive(pid)
    });
    // stays cancelled even after the worker had a chance to notice
    std::thread::sleep(Duration::from_millis(500));
    let s = env.run(&["status", &id], "slow");
    assert!(s.stdout.contains("cancelled"), "{}", s.stdout);
}

#[test]
fn resume_last_passes_the_session() {
    let env = Env::new();
    let o = env.run(&["task", "first"], "answer");
    assert_eq!(o.code, 0, "{}", o.stderr);
    let c = env.run(&["task-resume-candidate"], "answer");
    let v: serde_json::Value = serde_json::from_str(&c.stdout).expect("json");
    assert_eq!(v["available"], true);
    assert_eq!(v["sessionId"], "ses_fake1");
    let o = env.run(&["task", "--resume-last", "more"], "answer");
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(env.log().contains("ARG: -s\nARG: ses_fake1"));
    let o = env.run(&["task", "--fresh", "--resume-last", "x"], "answer");
    assert_eq!(o.code, 2);
}

#[test]
fn resume_without_candidate_errors() {
    let env = Env::new();
    let o = env.run(&["task", "--resume-last"], "answer");
    assert_eq!(o.code, 1);
    assert!(o
        .stderr
        .contains("No previous opencode task in this session to resume."));
}

#[test]
fn worktree_isolates_the_change() {
    let env = Env::new();
    let o = env.run(
        &["task", "--write", "--worktree", "make", "file"],
        "write-file",
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("relay/task-"), "{}", o.stdout);
    let branches = Command::new("git")
        .current_dir(env.repo.path())
        .args(["branch", "--list", "relay/*"])
        .output()
        .expect("git");
    assert!(String::from_utf8_lossy(&branches.stdout).contains("relay/task-"));
    assert!(!env.repo.path().join("out.txt").exists());
    let o = env.run(&["task", "--worktree", "x"], "answer");
    assert_eq!(o.code, 2);
}

fn hook(env: &Env, event: &str, mode: &str, input: &str) -> Out {
    use std::io::Write;
    let mut child = env
        .command(mode)
        .args(["hook", event])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write");
    out(child.wait_with_output().expect("wait"))
}

#[test]
fn stop_hook_gate_off_is_silent() {
    let env = Env::new();
    env.dirty();
    let o = hook(&env, "stop", "stop-block", "{}");
    assert_eq!(o.code, 0);
    assert!(o.stdout.is_empty());
    assert!(env.log().is_empty());
}

#[test]
fn stop_hook_gate_blocks_and_fails_open() {
    let env = Env::new();
    env.dirty();
    assert_eq!(
        env.run(&["setup", "--enable-review-gate"], "answer").code,
        0
    );
    let o = hook(
        &env,
        "stop",
        "stop-block",
        r#"{"last_assistant_message":"I fixed it"}"#,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    let v: serde_json::Value = serde_json::from_str(o.stdout.trim()).expect("json");
    assert_eq!(v["decision"], "block");
    assert_eq!(v["reason"], "opencode stop-gate: tests are broken");
    assert!(env.log().contains("I fixed it"));
    let o = hook(&env, "stop", "stop-allow", "{}");
    assert_eq!((o.code, o.stdout.trim()), (0, ""));
    let o = hook(&env, "stop", "error", "{}");
    assert_eq!(o.code, 0);
    assert!(o.stdout.is_empty());
    assert!(o.stderr.contains("not blocking"), "{}", o.stderr);
    let o = hook(&env, "stop", "stop-block", r#"{"stop_hook_active":true}"#);
    assert!(o.stdout.is_empty());
}

#[test]
fn session_start_writes_the_env_file() {
    let env = Env::new();
    let file = env.data.path().join("env.sh");
    let mut cmd = env.command("answer");
    cmd.env("CLAUDE_ENV_FILE", &file)
        .args(["hook", "session-start"]);
    use std::io::Write;
    let mut child = cmd.stdin(Stdio::piped()).spawn().expect("spawn");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(br#"{"session_id":"abc'def"}"#)
        .expect("write");
    assert!(child.wait().expect("wait").success());
    let text = std::fs::read_to_string(&file).expect("env file");
    assert!(
        text.contains(r#"export RELAY_COMPANION_SESSION_ID='abc'"'"'def'"#),
        "{text}"
    );
    assert!(text.contains("export CLAUDE_PLUGIN_DATA='"));
}

#[test]
fn session_start_keeps_the_env_file_small() {
    // SessionStart runs again on every resume, clear and compaction; the file must not grow.
    let env = Env::new();
    let file = env.data.path().join("env.sh");
    let foreign = "export OTHER_PLUGIN=1\nexport RELAY_COMPANION_SESSION_IDX=keep\n";
    std::fs::write(&file, foreign).expect("seed");
    let mut sizes = Vec::new();
    for i in 0..100 {
        let mut cmd = env.command("answer");
        cmd.env("CLAUDE_ENV_FILE", &file)
            .args(["hook", "session-start"])
            .stdin(Stdio::piped());
        use std::io::Write;
        let mut child = cmd.spawn().expect("spawn");
        // The id changes after the first half, as on /clear: the line must follow it.
        let id = if i < 50 { "s1" } else { "s2" };
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(format!(r#"{{"session_id":"{id}"}}"#).as_bytes())
            .expect("write");
        assert!(child.wait().expect("wait").success());
        sizes.push(std::fs::metadata(&file).expect("env file").len());
    }
    let text = std::fs::read_to_string(&file).expect("env file");
    let count = |p: &str| text.lines().filter(|l| l.starts_with(p)).count();
    assert_eq!(count("export RELAY_COMPANION_SESSION_ID="), 1, "{text}");
    assert_eq!(count("export CLAUDE_PLUGIN_DATA="), 1, "{text}");
    assert!(
        text.contains("export RELAY_COMPANION_SESSION_ID='s2'\n"),
        "{text}"
    );
    assert!(text.starts_with(foreign), "other lines are kept: {text}");
    assert!(!text.contains("\n\n"), "no blank lines: {text:?}");
    assert_eq!(sizes[1], sizes[49]);
    assert_eq!(sizes[50], sizes[99]);
    let temps: Vec<_> = std::fs::read_dir(env.data.path())
        .expect("data dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert!(temps.is_empty(), "no temp files left: {temps:?}");
}

#[test]
fn usage_and_missing_opencode() {
    let env = Env::new();
    let o = env.run(&["ask"], "answer");
    assert_eq!(o.code, 2);
    assert!(o.stderr.contains("usage: ask"));
    let o = env.run(&["bogus"], "answer");
    assert_eq!(o.code, 2);
    let o = env.run(&["help"], "answer");
    assert_eq!(o.code, 0);
    assert!(o.stdout.contains("adversarial-review"));
    let o = out(env
        .command("answer")
        .env("OPENCODE_BIN", "/nonexistent/opencode")
        .args(["ask", "hi"])
        .output()
        .expect("run"));
    assert_eq!(o.code, 3, "{}", o.stderr);
    assert!(o
        .stderr
        .contains("opencode is not installed. Run /relay:setup."));
}

#[test]
fn setup_models_and_aliases() {
    let env = Env::new();
    let o = env.run(
        &[
            "setup",
            "--alias",
            "fast=fake/alpha",
            "--default-model",
            "fast",
            "--json",
        ],
        "answer",
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    let v: serde_json::Value = serde_json::from_str(&o.stdout).expect("json");
    assert_eq!(v["ready"], true);
    assert_eq!(v["providers"][0], "Fakeprov");
    assert_eq!(v["aliases"]["fast"], "fake/alpha");
    assert_eq!(env.run(&["setup", "--alias", "bad"], "answer").code, 2);
    let m = env.run(&["models", "beta"], "answer");
    assert!(m.stdout.contains("fake/beta-large"));
    assert!(!m.stdout.contains("other/gamma"));
    let a = env.run(&["ask", "hi"], "answer");
    assert_eq!(a.code, 0, "{}", a.stderr);
    assert!(env.log().contains("ARG: -m\nARG: fake/alpha"));
}

#[test]
fn works_with_opencode_2() {
    let env = Env::new();
    let run = |args: &[&str], mode: &str| {
        out(env
            .command(mode)
            .env("FAKE_OC_V2", "1")
            .args(args)
            .output()
            .expect("run"))
    };
    let s = run(&["setup", "--json"], "answer");
    assert_eq!(s.code, 0, "{}", s.stderr);
    let v: serde_json::Value = serde_json::from_str(&s.stdout).expect("json");
    assert_eq!(v["opencode"], "2.5.1");
    assert_eq!(v["providers"][0], "Fakeprov");
    assert_eq!(v["ready"], true);

    let a = run(
        &["ask", "--model", "fake/alpha", "--effort", "high", "hi"],
        "answer",
    );
    assert_eq!(a.code, 0, "{}", a.stderr);
    assert!(a.stdout.contains("fake answer"), "{}", a.stdout);
    let log = env.log();
    assert!(log.contains("--standalone"), "{log}");
    assert!(log.contains("fake/alpha#high"), "{log}");

    env.dirty();
    let r = run(&["review"], "review-ok");
    assert_eq!(r.code, 0, "{}", r.stderr);
    let t = run(&["task", "--write", "say hi"], "answer");
    assert_eq!(t.code, 0, "{}", t.stderr);
    // Throwaway runs are archived with 2.x; tasks are not.
    let log = env.log();
    let runs: Vec<&str> = log.split("--- run\n").filter(|r| !r.is_empty()).collect();
    assert!(
        runs.iter().any(|r| r.contains("ARG: --archived\n")),
        "{log}"
    );
    assert!(
        !runs.last().expect("task run").contains("ARG: --archived\n"),
        "{log}"
    );
}

#[test]
fn fork_continues_a_copy_and_needs_a_session() {
    let env = Env::new();
    let first = env.run(&["task", "look around"], "answer");
    assert_eq!(first.code, 0, "{}", first.stderr);
    let f = env.run(
        &["task", "--resume-last", "--fork", "try another way"],
        "answer",
    );
    assert_eq!(f.code, 0, "{}", f.stderr);
    let log = env.log();
    let last = log.rsplit("--- run\n").next().unwrap_or("");
    assert!(
        last.contains("ARG: --fork\n") && last.contains("ARG: -s\n"),
        "{last}"
    );
    assert!(
        !last.contains("--archived"),
        "opencode 1 has no --archived: {last}"
    );
    assert_eq!(env.run(&["task", "--fork", "x"], "answer").code, 2);
}

#[test]
fn a_second_worker_does_not_rerun_a_finished_job() {
    let env = Env::new();
    let o = env.run(&["task", "--background", "hello"], "answer");
    assert_eq!(o.code, 0, "{}", o.stderr);
    let id = job_id(&o.stdout, "task-");
    let s = env.run(
        &["status", &id, "--wait", "--timeout-ms", "20000"],
        "answer",
    );
    assert!(s.stdout.contains("completed"), "{}", s.stdout);
    let again = env.run(&["task-worker", "--job-id", &id], "answer");
    assert_ne!(again.code, 0, "a finished job ran again");
    assert_eq!(env.log().matches("PROMPT:").count(), 1, "{}", env.log());
    let s = env.run(&["status", &id], "answer");
    assert!(s.stdout.contains("completed"), "{}", s.stdout);
}

#[test]
fn help_inside_a_prompt_is_prompt_text() {
    let env = Env::new();
    let o = env.run(&["task", "explain", "--help", "handling"], "answer");
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        env.log().contains("explain --help handling"),
        "{}",
        env.log()
    );
}

#[test]
fn only_a_missing_opencode_is_reported_as_missing() {
    let env = Env::new();
    let o = out(env
        .command("answer")
        .env("OPENCODE_BIN", env.data.path().join("no-such-opencode"))
        .args(["ask", "hi"])
        .output()
        .expect("run"));
    assert_eq!(o.code, 3, "{}", o.stderr);
    assert!(o.stderr.contains("not installed"), "{}", o.stderr);
    let o = out(env
        .command("answer")
        .args(["ask", "hi"])
        .current_dir(env.data.path())
        .args(["--cwd", &env.data.path().join("gone").to_string_lossy()])
        .output()
        .expect("run"));
    assert!(!o.stderr.contains("not installed"), "{}", o.stderr);
}

#[test]
fn a_failed_start_removes_the_worktree() {
    let env = Env::new();
    let o = out(env
        .command("answer")
        .env("OPENCODE_BIN", env.data.path().join("no-such-opencode"))
        .args(["task", "--write", "--worktree", "change a.txt"])
        .output()
        .expect("run"));
    assert_eq!(o.code, 3, "{}", o.stderr);
    let list = Command::new("git")
        .args(["worktree", "list"])
        .current_dir(env.repo.path())
        .output()
        .expect("git");
    assert_eq!(String::from_utf8_lossy(&list.stdout).lines().count(), 1);
    let branches = Command::new("git")
        .args(["branch", "--list", "relay/*"])
        .current_dir(env.repo.path())
        .output()
        .expect("git");
    assert!(String::from_utf8_lossy(&branches.stdout).trim().is_empty());
}
