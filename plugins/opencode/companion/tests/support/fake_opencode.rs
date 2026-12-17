//! Test double for the `opencode` CLI, used by `tests/cli.rs` through `OPENCODE_BIN` on every platform.
//! Not shipped: release builds and the launcher build `--bin opencode-companion` only.
//!
//! Behaviour is chosen by `$FAKE_OC_MODE`. Each `run` appends its argv, its stdin (the prompt),
//! `OPENCODE_CONFIG_CONTENT` and cwd to `$FAKE_OC_LOG`; `$FAKE_OC_PIDFILE` receives the pid; `$FAKE_OC_STATE` counts runs for
//! `review-bad-then-ok`. With `$FAKE_OC_V2` set it behaves like opencode 2.x: `--version` reads
//! `opencode v2.5.1`, `auth list` replaces `providers list`, and `run` refuses the 1.x-only flags
//! (`--pure`, `--dir`, `--variant`, an upper-case `--log-level`) and a run without `--standalone`, the
//! way a 2.x run through the shared service would not see the companion's agent.

use std::io::{Read, Write};
use std::time::Duration;

use serde_json::{json, Value};

const OK_REVIEW: &str =
    r#"{"verdict":"approve","summary":"Looks fine","findings":[],"next_steps":[]}"#;
const ATTENTION_REVIEW: &str = r#"{"verdict":"needs-attention","summary":"Problem found","findings":[{"severity":"high","title":"Bad thing","body":"It breaks","file":"a.txt","line_start":1,"line_end":1,"confidence":0.9,"recommendation":"Fix it"}],"next_steps":["fix"]}"#;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let v2 = std::env::var_os("FAKE_OC_V2").is_some();
    if v2 {
        match args.first().map(String::as_str) {
            Some("--version") => return println!("opencode v2.5.1"),
            Some("providers") => {
                eprintln!("ERRORS\n  Unknown command: providers");
                std::process::exit(1)
            }
            Some("auth") if args.get(1).map(String::as_str) == Some("list") => {
                return println!("Fakeprov             API key                     stored")
            }
            Some("run") => {
                let bad = args
                    .iter()
                    .find(|a| ["--pure", "--dir", "--variant", "ERROR"].contains(&a.as_str()));
                if let Some(bad) = bad {
                    eprintln!(
                        "ERRORS\n  Unrecognized flag or value: {bad} in command opencode run"
                    );
                    std::process::exit(1);
                }
                if !args.iter().any(|a| a == "--standalone") {
                    println!(
                        r#"{{"type":"error","sessionID":"s","error":{{"type":"unknown","message":"Agent not found"}}}}"#
                    );
                    std::process::exit(1);
                }
            }
            _ => {}
        }
    }
    match args.first().map(String::as_str) {
        Some("--version") => return println!("1.19.6"),
        Some("models") => return print!("fake/alpha\nfake/beta-large\nother/gamma\n"),
        Some("providers") => {
            return print!(
                "\x1b[90m┌\x1b[0m  Credentials ~/x/auth.json\n│\n●  Fakeprov api\n│\n└  1 credentials\n"
            )
        }
        _ => {}
    }
    // Like opencode 1.19.6: a piped stdin is read to its end and is the message.
    let mut prompt = String::new();
    let _ = std::io::stdin().read_to_string(&mut prompt);
    log_run(&args, &prompt);
    if let Some(file) = std::env::var_os("FAKE_OC_PIDFILE") {
        let _ = std::fs::write(file, std::process::id().to_string());
    }
    let session = args
        .windows(2)
        .rfind(|w| w[0] == "-s")
        .map_or("ses_fake1", |w| w[1].as_str())
        .to_owned();
    let mut out = Out {
        session,
        message: 0,
    };
    let mode = std::env::var("FAKE_OC_MODE").unwrap_or_else(|_| "answer".into());
    match mode.as_str() {
        "answer" => out.text("fake answer"),
        "review-ok" => out.text(OK_REVIEW),
        "review-attention" => out.text(ATTENTION_REVIEW),
        "stop-allow" => out.text("ALLOW: nothing wrong"),
        "stop-block" => out.text("BLOCK: tests are broken"),
        "review-bad" => out.text("this is not json"),
        "review-bad-then-ok" => {
            let state = std::env::var_os("FAKE_OC_STATE").expect("FAKE_OC_STATE");
            let n = std::fs::read_to_string(&state)
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
                .unwrap_or(0)
                + 1;
            std::fs::write(&state, n.to_string()).expect("state");
            out.text(if n == 1 { "not json at all" } else { OK_REVIEW });
        }
        "slow" => {
            out.event(
                json!({"type": "step_start", "part": {"messageID": "msg_1", "type": "step-start"}}),
            );
            std::thread::sleep(Duration::from_secs(30));
            out.text("late answer");
        }
        "error" => {
            out.event(json!({"type": "error", "error": {"name": "APIError", "data": {"message": "boom from fake", "statusCode": 500}}}));
            std::process::exit(1);
        }
        "write-file" | "modify-repo" => {
            let name = if mode == "write-file" {
                "out.txt"
            } else {
                "sneaky.txt"
            };
            let file = std::env::current_dir().expect("cwd").join(name);
            std::fs::write(&file, "written by fake\n").expect("write");
            out.event(json!({"type": "tool_use", "part": {"type": "tool", "tool": "write", "state": {
                "status": "completed", "input": {"filePath": file.to_string_lossy()}, "output": "ok"}}}));
            out.text("wrote the file");
        }
        // Changes a file without reporting a tool call: like the user editing during a run.
        "edit-behind-its-back" => {
            let file = std::env::current_dir().expect("cwd").join("a.txt");
            std::fs::write(file, "edited meanwhile\n").expect("write");
            out.text(OK_REVIEW);
        }
        _ => out.text("unknown mode"),
    }
}

fn log_run(args: &[String], prompt: &str) {
    let Some(path) = std::env::var_os("FAKE_OC_LOG") else {
        return;
    };
    let mut text = String::from("--- run\n");
    for arg in args {
        text.push_str(&format!("ARG: {arg}\n"));
    }
    text.push_str(&format!("PROMPT: {prompt}\n"));
    text.push_str(&format!(
        "CONFIG: {}\nCWD: {}\n",
        std::env::var("OPENCODE_CONFIG_CONTENT").unwrap_or_default(),
        std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default()
    ));
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("log");
    file.write_all(text.as_bytes()).expect("log write");
}

/// Writes opencode-shaped JSONL events.
struct Out {
    session: String,
    message: u32,
}

impl Out {
    fn event(&mut self, mut event: Value) {
        event["timestamp"] = json!(1);
        event["sessionID"] = json!(self.session);
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{event}").expect("stdout");
        stdout.flush().expect("flush");
    }

    /// One assistant message: step start, its text, step finish with tokens and cost.
    fn text(&mut self, text: &str) {
        self.message += 1;
        let id = format!("msg_{}", self.message);
        self.event(json!({"type": "step_start", "part": {"messageID": id, "type": "step-start"}}));
        self.event(
            json!({"type": "text", "part": {"messageID": id, "type": "text", "text": text}}),
        );
        self.event(json!({"type": "step_finish", "part": {"messageID": id, "reason": "stop", "type": "step-finish",
            "tokens": {"total": 1500, "input": 1000, "output": 500, "reasoning": 0, "cache": {"write": 0, "read": 0}},
            "cost": 0.002}}));
    }
}
