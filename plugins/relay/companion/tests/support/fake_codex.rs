//! Test double for the Codex CLI, used by `tests/codex.rs` through `CODEX_BIN` on every platform.
//! Not shipped.
//!
//! `$FAKE_CX_MODE` picks the behaviour. Every call appends its argv, prompt, cwd and the environment
//! the companion is responsible for to `$FAKE_CX_LOG`.

use std::io::{Read, Write};
use std::time::Duration;

use serde_json::{json, Value};

const OK_REVIEW: &str =
    r#"{"verdict":"approve","summary":"Looks fine","findings":[],"next_steps":[]}"#;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = std::env::var("FAKE_CX_MODE").unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("--version") => return println!("codex-cli 0.180.0"),
        Some("login") => {
            return eprintln!("Logged in using an API key - sk-fake***part");
        }
        // The command a hung run left running, or somebody else's Codex.
        Some("sleep") => return std::thread::sleep(Duration::from_secs(60)),
        Some("sandbox") => {
            log(&args, "");
            if mode == "no-write" && args.iter().any(|arg| arg == "mkdir") {
                std::process::exit(1);
            }
            return;
        }
        Some("app-server") => return import(&mode),
        Some("mcp") if mode == "mcp-broken" => {
            eprintln!("Error: invalid configuration");
            std::process::exit(1);
        }
        Some("mcp") => {
            return println!(
                "{}",
                json!([{"name": "notes", "enabled": true,
                    "transport": {"type": "stdio", "command": "n", "env": {"NOTES_KEY": "hidden"}}}])
            );
        }
        _ => {}
    }
    let mut prompt = String::new();
    let _ = std::io::stdin().read_to_string(&mut prompt);
    log(&args, &prompt);
    let resumed = args
        .windows(2)
        .find(|w| w[0] == "resume" || w[0] == "fork")
        .map(|w| w[1].clone());
    let thread = resumed.clone().unwrap_or_else(|| "thread-1".into());
    event(json!({"type": "thread.started", "thread_id": thread}));
    event(json!({"type": "turn.started"}));
    match mode.as_str() {
        "hang" => {
            let mut child = std::process::Command::new(std::env::current_exe().expect("exe"))
                .arg("sleep")
                .spawn()
                .expect("child");
            std::fs::write(
                std::env::var_os("FAKE_CX_PIDFILE").expect("pidfile"),
                format!("{} {}", std::process::id(), child.id()),
            )
            .expect("pidfile");
            event(
                json!({"type": "item.started", "item": {"id": "i0", "type": "command_execution",
                "command": "go test ./...", "aggregated_output": "", "exit_code": null, "status": "in_progress"}}),
            );
            let _ = child.wait();
        }
        "fail" => {
            event(
                json!({"type": "turn.failed", "error": {"message": "The model is not available"}}),
            );
            std::process::exit(1);
        }
        "read-only" => {
            eprintln!("ERROR error=patch rejected: writing is blocked by read-only sandbox; rejected by user approval settings");
            answer("I could not write");
        }
        "write-file" => {
            std::fs::write("файл.txt", "привет\n").expect("write");
            event(
                json!({"type": "item.completed", "item": {"id": "i1", "type": "file_change",
                "changes": [{"path": "файл.txt", "kind": "add"}], "status": "completed"}}),
            );
            answer("готово");
        }
        "review-bad-then-ok" => answer(if resumed.is_some() {
            OK_REVIEW
        } else {
            "not json"
        }),
        "image" => {
            let home = std::env::var_os("CODEX_HOME").expect("CODEX_HOME");
            let dir = std::path::PathBuf::from(home)
                .join("generated_images")
                .join(&thread);
            std::fs::create_dir_all(&dir).expect("dir");
            std::fs::write(dir.join("exec-1.png"), "fake png").expect("png");
            answer("Here it is.");
        }
        _ => answer("fake answer"),
    }
}

/// The part of `codex app-server` that imports a Claude session.
fn import(mode: &str) {
    for line in std::io::stdin().lines() {
        let message: Value = serde_json::from_str(&line.expect("line")).expect("json");
        match message["method"].as_str().expect("method") {
            "initialize" => event(json!({"id": message["id"], "result": {}})),
            "externalAgentConfig/import" if mode == "import-old" => event(
                json!({"id": message["id"], "error": {"code": -32601, "message": "unknown method"}}),
            ),
            "externalAgentConfig/import" => {
                let session = &message["params"]["migrationItems"][0]["details"]["sessions"][0];
                let source = session["path"].as_str().expect("path");
                let (ok, failed) = match mode {
                    "import-again" => {
                        let home = std::env::var_os("CODEX_HOME").expect("CODEX_HOME");
                        let ledger = json!({"records": [{"source_path": source, "imported_thread_id": "thread-old"}]});
                        std::fs::create_dir_all(&home).expect("home");
                        std::fs::write(
                            std::path::Path::new(&home).join("external_agent_session_imports.json"),
                            ledger.to_string(),
                        )
                        .expect("ledger");
                        (json!([]), json!([]))
                    }
                    "import-fails" => (json!([]), json!([{"message": "session was not detected"}])),
                    _ => {
                        assert!(std::path::Path::new(source).is_file());
                        (
                            json!([{"source": source, "target": "thread-new"}]),
                            json!([]),
                        )
                    }
                };
                event(json!({"id": message["id"], "result": {"importId": "i"}}));
                event(
                    json!({"method": "externalAgentConfig/import/completed", "params": {"importId": "i",
                    "itemTypeResults": [{"itemType": "SESSIONS", "successes": ok, "failures": failed}]}}),
                );
            }
            _ => {}
        }
    }
}

fn answer(text: &str) {
    event(
        json!({"type": "item.completed", "item": {"id": "m", "type": "agent_message", "text": text}}),
    );
    event(
        json!({"type": "turn.completed", "usage": {"input_tokens": 1000, "cached_input_tokens": 400,
        "output_tokens": 500, "reasoning_output_tokens": 100}}),
    );
}

fn event(event: Value) {
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{event}").expect("stdout");
    stdout.flush().expect("flush");
}

fn log(args: &[String], prompt: &str) {
    let Some(path) = std::env::var_os("FAKE_CX_LOG") else {
        return;
    };
    let mut text = format!("--- {}\n", args.join(" "));
    text.push_str(&format!("PROMPT: {prompt}\n"));
    for name in [
        "TMPDIR",
        "TEMP",
        "TMP",
        "GOTOOLCHAIN",
        "GOPROXY",
        "GOCACHE",
        "GIT_DIR",
    ] {
        let value = std::env::var(name).unwrap_or_else(|_| "(unset)".into());
        text.push_str(&format!("ENV {name}={value}\n"));
    }
    let cwd = std::env::current_dir().map(|d| d.display().to_string());
    text.push_str(&format!("CWD: {}\n", cwd.unwrap_or_default()));
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .expect("log");
}
