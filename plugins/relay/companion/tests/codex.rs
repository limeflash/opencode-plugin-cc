//! End-to-end tests of `--engine codex`: the real binary against the `fake-codex` test double. What
//! only the real Codex and its Windows sandbox can show is in `.github/scripts/codex-sandbox-e2e.py`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use relay_companion::process::is_alive;

struct Env {
    data: tempfile::TempDir,
    repo: tempfile::TempDir,
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("git");
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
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
        std::fs::create_dir(data.path().join("shared-temp")).expect("mkdir");
        Self { data, repo }
    }

    fn shared_temp(&self) -> PathBuf {
        self.data.path().join("shared-temp")
    }

    fn command(&self, mode: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_relay-companion"));
        cmd.current_dir(self.repo.path())
            .env("CODEX_BIN", env!("CARGO_BIN_EXE_fake-codex"))
            .env("OPENCODE_BIN", env!("CARGO_BIN_EXE_fake-opencode"))
            .env("CODEX_HOME", self.data.path().join("codex-home"))
            .env("CLAUDE_PLUGIN_DATA", self.data.path().join("plugin-data"))
            .env("RELAY_COMPANION_SESSION_ID", "test-session")
            .env("FAKE_CX_MODE", mode)
            .env("FAKE_CX_LOG", self.data.path().join("fake.log"))
            .env("FAKE_CX_PIDFILE", self.data.path().join("pids"))
            .env("TMPDIR", self.shared_temp())
            .env("TEMP", self.shared_temp())
            .env("TMP", self.shared_temp())
            .stdin(Stdio::null());
        for name in ["GOTOOLCHAIN", "GOPROXY", "GOCACHE", "CLAUDE_ENV_FILE"] {
            cmd.env_remove(name);
        }
        cmd
    }

    fn run(&self, args: &[&str], mode: &str) -> Out {
        let o = self.command(mode).args(args).output().expect("run");
        Out {
            code: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.data.path().join("fake.log")).unwrap_or_default()
    }

    fn pids(&self) -> Vec<u32> {
        let file = self.data.path().join("pids");
        wait_for("the fake to start", || {
            std::fs::read_to_string(&file).is_ok_and(|t| t.contains(' '))
        });
        std::fs::read_to_string(file)
            .expect("pids")
            .split(' ')
            .map(|p| p.parse().expect("pid"))
            .collect()
    }
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

/// Values of `ENV <name>=` over all logged calls.
fn env_values(log: &str, name: &str) -> Vec<String> {
    let prefix = format!("ENV {name}=");
    log.lines()
        .filter_map(|l| l.strip_prefix(&prefix).map(str::to_owned))
        .collect()
}

#[test]
fn a_write_task_is_explicit_and_keeps_the_shared_temp_out() {
    let env = Env::new();
    let o = env.run(
        &["task", "--engine", "codex", "--write", "сделай", "файл"],
        "write-file",
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("готово"), "{}", o.stdout);
    assert!(o.stdout.contains("- файл.txt"));
    assert!(o.stdout.contains("gpt-6.1-terra (low) · 1.5k tok\n"));
    assert!(o.stdout.contains("codex resume thread-1"));
    assert!(o.stdout.contains("/relay:codex --resume"));
    let written = std::fs::read_to_string(env.repo.path().join("файл.txt")).expect("file");
    assert_eq!(written, "привет\n");
    let log = env.log();
    assert!(log.contains("exec --sandbox workspace-write --json --skip-git-repo-check"));
    assert!(log.contains("-m gpt-6.1-terra -c model_reasoning_effort=\"low\""));
    assert!(log.contains("PROMPT: сделай файл"));
    assert!(!log.contains("danger-full-access"));
    // Windows only: the sandbox is prepared by one command alone, then set for the run itself.
    let setting = "-c windows.sandbox=\"unelevated\"";
    let expected = if cfg!(windows) { 2 } else { 0 };
    assert_eq!(log.matches(setting).count(), expected, "{log}");
    if cfg!(windows) {
        assert!(log.starts_with("--- sandbox -P :workspace"), "{log}");
    }
    let shared = env.shared_temp().display().to_string();
    let mut seen = Vec::new();
    for name in ["TMPDIR", "TEMP", "TMP"] {
        seen.extend(env_values(&log, name));
    }
    assert!(!seen.is_empty());
    for value in &seen {
        assert_ne!(value, &shared, "the shared temp reached Codex");
        assert_eq!(value, &seen[0], "one directory for all three");
        assert!(Path::new(value).is_dir(), "kept after the run: {value}");
    }
    assert_eq!(env_values(&log, "GOPROXY").last().expect("set"), "off");
    assert!(env_values(&log, "GOCACHE")
        .last()
        .expect("set")
        .starts_with(&seen[0]));
}

#[cfg(windows)]
#[test]
fn a_write_task_stops_when_the_sandbox_cannot_write() {
    let env = Env::new();
    let o = env.run(&["task", "--engine", "codex", "--write", "x"], "no-write");
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("/setowner"), "{}", o.stderr);
    let log = env.log();
    assert!(log.contains("cmd /c mkdir .relay-probe-"), "{log}");
    assert!(log.contains("cmd /c exit 0"), "{log}");
    assert!(!log.contains("--- exec"), "{log}");
}

#[test]
fn another_folder_and_no_mcp_reach_the_run() {
    let env = Env::new();
    let extra = tempfile::tempdir().expect("tempdir");
    let dir = extra.path().join("общая");
    std::fs::create_dir(&dir).expect("mkdir");
    let dir = dir.to_str().expect("path");
    let task = |more: &[&str], mode: &str| {
        let mut args = vec!["task", "--engine", "codex"];
        args.extend(more);
        args.push("x");
        env.run(&args, mode)
    };
    let o = task(&["--write", "--add-dir", dir, "--no-mcp"], "");
    assert_eq!(o.code, 0, "{}", o.stderr);
    let log = env.log();
    let run = log
        .lines()
        .find(|l| l.starts_with("--- exec"))
        .expect("run");
    let roots = "sandbox_workspace_write.writable_roots=[\"";
    assert!(run.contains(roots) && run.contains("общая\"]"), "{run}");
    assert!(
        run.contains(r#"mcp_servers={"notes"={command="off",enabled=false}}"#),
        "{run}"
    );
    assert!(!run.contains(r"\\?\"), "{run}");
    if cfg!(windows) {
        let warm = log.lines().next().expect("first call");
        assert!(warm.starts_with("--- sandbox"), "{warm}");
        assert!(warm.contains(roots), "prepared with the folder: {warm}");
    }

    // Without the flags nothing of the user's setup is touched.
    let before = env.log().len();
    assert_eq!(task(&[], "").code, 0);
    let plain = &env.log()[before..];
    assert!(!plain.contains("mcp_servers") && !plain.contains("writable_roots"));

    // Asked for no servers, a run does not start with them.
    let before = env.log().len();
    let o = task(&["--no-mcp"], "mcp-broken");
    assert_eq!(o.code, 1);
    assert!(
        o.stderr.contains("could not switch them off"),
        "{}",
        o.stderr
    );
    assert!(!env.log()[before..].contains("--- exec"));

    let shared = env.shared_temp();
    let shared = shared.to_str().expect("path");
    for (args, why) in [
        (vec!["--add-dir", dir], "requires --write"),
        (vec!["--write", "--add-dir", "nowhere"], "folder not found"),
        (vec!["--write", "--add-dir", shared], "shared temp"),
    ] {
        let o = task(&args, "");
        assert_eq!(o.code, 2, "{}", o.stderr);
        assert!(o.stderr.contains(why), "{}", o.stderr);
    }
    let o = env.run(&["task", "--no-mcp", "x"], "");
    assert!(o.stderr.contains("need --engine codex"), "{}", o.stderr);
}

#[test]
fn this_claude_session_becomes_a_codex_thread() {
    let env = Env::new();
    let home = tempfile::tempdir().expect("tempdir");
    let transfer = |more: &[&str], mode: &str| {
        let o = env
            .command(mode)
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .arg("transfer")
            .args(more)
            .output()
            .expect("run");
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (o.status.code(), text(&o.stdout), text(&o.stderr))
    };
    let (code, _, err) = transfer(&[], "");
    assert_eq!(code, Some(1));
    assert!(err.contains("--source"), "{err}");

    // `test-session` is the session id the tests run under.
    let project = home.path().join(".claude/projects/-some-project");
    std::fs::create_dir_all(&project).expect("mkdir");
    let file = project.join("test-session.jsonl");
    std::fs::write(&file, "{\"type\":\"user\"}\n").expect("write");
    let (code, out, err) = transfer(&[], "");
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("codex resume thread-new"), "{out}");
    assert!(!out.contains("Warning"), "{out}");

    let key = format!("ghp_{}", "a1B2".repeat(9));
    std::fs::write(&file, format!("{{\"text\":\"{key}\"}}\n")).expect("write");
    let (_, out, _) = transfer(&["--source", file.to_str().expect("path")], "import-again");
    assert!(out.contains("codex resume thread-old"), "{out}");
    assert!(out.contains("Warning: the session has 1 place"), "{out}");
    assert!(!out.contains(&key), "{out}");

    for (mode, why) in [
        ("import-fails", "session was not detected"),
        ("import-old", "update it with"),
    ] {
        let (code, _, err) = transfer(&[], mode);
        assert_eq!(code, Some(1));
        assert!(err.contains(why), "{err}");
    }
}

#[test]
fn a_hung_command_stops_only_our_own_processes() {
    let env = Env::new();
    // Somebody else's Codex: same program, not started by the companion.
    let mut foreign = Command::new(env!("CARGO_BIN_EXE_fake-codex"))
        .arg("sleep")
        .spawn()
        .expect("foreign");
    let started = Instant::now();
    let o = env.run(
        &[
            "task",
            "--engine",
            "codex",
            "--write",
            "--command-timeout",
            "2",
            "run",
            "the",
            "tests",
        ],
        "hang",
    );
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "stopped in time"
    );
    assert_eq!(o.code, 1, "{}", o.stdout);
    assert!(
        o.stderr
            .contains("A command gave no result for 2s, so this Codex run was stopped"),
        "{}",
        o.stderr
    );
    assert!(o.stderr.contains("`go test ./...`"), "{}", o.stderr);
    for pid in env.pids() {
        wait_for("our processes to end", || !is_alive(pid));
    }
    assert!(is_alive(foreign.id()), "a foreign Codex was stopped");
    foreign.kill().expect("kill");
    foreign.wait().expect("wait");
    let s = env.run(&["status", "--all"], "");
    assert!(s.stdout.contains("failed"), "{}", s.stdout);
}

#[test]
fn background_task_can_be_cancelled() {
    let env = Env::new();
    let o = env.run(
        &["task", "--engine", "codex", "--background", "--json", "x"],
        "hang",
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    let v: serde_json::Value = serde_json::from_str(&o.stdout).expect("json");
    let id = v["id"].as_str().expect("id").to_owned();
    let pids = env.pids();
    let c = env.run(&["cancel", &id], "");
    assert_eq!(c.code, 0, "{}", c.stderr);
    for pid in pids {
        wait_for("codex to end", || !is_alive(pid));
    }
    let s = env.run(&["status", &id], "");
    assert!(s.stdout.contains("cancelled"), "{}", s.stdout);
}

#[test]
fn background_task_status_and_result() {
    let env = Env::new();
    let o = env.run(
        &["task", "--engine", "codex", "--background", "--json", "x"],
        "answer",
    );
    let v: serde_json::Value = serde_json::from_str(&o.stdout).expect("json");
    let id = v["id"].as_str().expect("id").to_owned();
    let s = env.run(&["status", &id, "--wait", "--json"], "");
    let v: serde_json::Value = serde_json::from_str(&s.stdout).expect("json");
    assert_eq!(v["status"], "completed", "{}", s.stdout);
    assert_eq!(v["engine"], "codex");
    assert_eq!(v["effort"], "low");
    let r = env.run(&["result", &id], "");
    assert!(r.stdout.contains("fake answer"), "{}", r.stdout);
}

#[test]
fn resume_stays_with_its_engine() {
    let env = Env::new();
    assert_eq!(env.run(&["task", "with", "opencode"], "").code, 0);
    let o = env.run(&["task", "--engine", "codex", "--resume-last", "x"], "");
    assert_eq!(o.code, 1);
    assert!(o.stderr.contains("No previous codex task"), "{}", o.stderr);
    assert_eq!(env.run(&["task", "--engine", "codex", "first"], "").code, 0);
    let o = env.run(
        &[
            "task",
            "--engine",
            "codex",
            "--write",
            "--resume-last",
            "more",
        ],
        "",
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(env
        .log()
        .contains("exec resume thread-1 -c sandbox_mode=\"workspace-write\""));
    let c = env.run(&["task-resume-candidate"], "");
    let v: serde_json::Value = serde_json::from_str(&c.stdout).expect("json");
    assert_eq!(v["sessionId"], "ses_fake1", "opencode keeps its own");
}

#[test]
fn a_failure_is_reported_and_the_model_stays() {
    let env = Env::new();
    let o = env.run(&["task", "--engine", "codex", "x"], "fail");
    assert_eq!(o.code, 1);
    assert!(
        o.stderr.contains("The model is not available")
            && o.stderr.contains("not retried with another model"),
        "{}",
        o.stderr
    );
    assert_eq!(env.log().matches("--- exec").count(), 1, "one attempt");
    let o = env.run(&["task", "--engine", "codex", "--write", "x"], "read-only");
    assert_eq!(o.code, 1, "{}", o.stdout);
    assert!(o.stderr.contains("ran read-only"), "{}", o.stderr);
}

#[test]
fn review_is_repaired_in_the_same_thread() {
    let env = Env::new();
    std::fs::write(env.repo.path().join("a.txt"), "one\ntwo\n").expect("write");
    let o = env.run(&["review", "--engine", "codex"], "review-bad-then-ok");
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.starts_with("## codex review"), "{}", o.stdout);
    assert!(o.stdout.contains("Looks fine"));
    // Codex counts the whole thread, so the second run replaces the first one's total.
    assert!(o.stdout.contains("1.5k tokens"), "{}", o.stdout);
    let log = env.log();
    assert!(log.contains("--sandbox read-only"));
    assert!(log.contains("exec resume thread-1 -c sandbox_mode=\"read-only\""));
}

#[test]
fn worktree_commit_names_codex() {
    let env = Env::new();
    let o = env.run(
        &["task", "--engine", "codex", "--write", "--worktree", "x"],
        "write-file",
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(!env.repo.path().join("файл.txt").exists());
    let subjects = git(env.repo.path(), &["log", "--all", "--format=%s"]);
    assert!(subjects.contains("codex: x"), "{subjects}");
}

#[test]
fn settings_reach_the_run_and_sol_needs_a_name() {
    let env = Env::new();
    let o = env.run(
        &[
            "setup",
            "--codex-effort",
            "medium",
            "--codex-env",
            "GOTOOLCHAIN=go1.26.0",
            "--json",
        ],
        "",
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    let v: serde_json::Value = serde_json::from_str(&o.stdout).expect("json");
    assert_eq!(v["codex"]["login"], "API key");
    assert_eq!(v["codex"]["effort"], "medium");
    assert_eq!(v["codex"]["env"][0], "GOTOOLCHAIN");
    assert!(!o.stdout.contains("sk-fake"), "{}", o.stdout);
    let o = env.run(
        &[
            "task",
            "--engine",
            "codex",
            "--env",
            "GOPROXY=direct",
            "--",
            "x",
        ],
        "",
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    let log = env.log();
    assert_eq!(env_values(&log, "GOTOOLCHAIN"), ["go1.26.0"]);
    assert_eq!(env_values(&log, "GOPROXY"), ["direct"]);
    assert!(log.contains("model_reasoning_effort=\"medium\""));
    for bad in [
        &["setup", "--codex-model", "gpt-6.1-sol"][..],
        &["setup", "--codex-env", "MY_API_KEY=x"],
        &["task", "--engine", "codex", "--env", "TEMP=x", "p"],
        &["task", "--env", "A=x", "p"],
        &["task", "--engine", "other", "p"],
        &["ask", "--engine", "codex", "--effort", "a\"b", "p"],
        &["task", "--engine", "codex", "--session=--last", "p"],
    ] {
        assert_eq!(env.run(bad, "").code, 2, "{bad:?}");
    }
    let o = env.run(
        &["task", "--engine", "codex", "--model", "gpt-6.1-sol", "p"],
        "",
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(env.log().contains("-m gpt-6.1-sol"));
}

#[test]
fn image_is_copied_out_and_never_replaced_silently() {
    let env = Env::new();
    std::fs::write(env.repo.path().join("in,put.png"), "source").expect("write");
    let args = [
        "image",
        "--out",
        "кот.png",
        "--image",
        "in,put.png",
        "a",
        "cat",
    ];
    let o = env.run(&args, "image");
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("Image saved to"), "{}", o.stdout);
    let saved = std::fs::read_to_string(env.repo.path().join("кот.png")).expect("saved");
    assert_eq!(saved, "fake png");
    let log = env.log();
    assert!(log.contains("--sandbox read-only"));
    assert!(log.contains("input-1.png"), "{log}");
    assert!(log.contains("a cat"));
    let again = env.run(&args, "image");
    assert_eq!(again.code, 1);
    assert!(again.stderr.contains("--force"), "{}", again.stderr);
    let fresh = Env::new();
    let none = fresh.run(&["image", "a", "dog"], "answer");
    assert_eq!(none.code, 1);
    assert!(
        none.stderr.contains("Codex made no image"),
        "{}",
        none.stderr
    );
}

#[test]
fn a_missing_codex_says_how_to_install_it() {
    let env = Env::new();
    let o = env
        .command("")
        .env("CODEX_BIN", "/nonexistent/codex")
        .args(["ask", "--engine", "codex", "hi"])
        .output()
        .expect("run");
    assert_eq!(o.status.code(), Some(3));
    let text = String::from_utf8_lossy(&o.stderr);
    assert!(text.contains("npm i -g @openai/codex"), "{text}");
}
