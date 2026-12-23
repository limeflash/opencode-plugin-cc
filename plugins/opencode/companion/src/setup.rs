//! The `setup` readiness report.

use std::path::PathBuf;
use std::process::Command;

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub ready: bool,
    pub opencode: Option<String>,
    pub opencode_path: Option<String>,
    pub npm: bool,
    /// Provider names only (never anything key-like).
    pub providers: Vec<String>,
    pub default_model: Option<String>,
    pub gate_model: Option<String>,
    pub aliases: std::collections::BTreeMap<String, String>,
    pub review_gate: bool,
    pub codex: CodexReport,
    pub actions_taken: Vec<String>,
    pub next_steps: Vec<String>,
}

/// The second engine. Optional: `ready` is about opencode alone.
#[derive(Debug, Clone, Serialize)]
pub struct CodexReport {
    pub version: Option<String>,
    /// `ChatGPT` or `API key`; never the credential itself.
    pub login: Option<String>,
    pub model: String,
    pub effort: String,
    pub command_timeout: u64,
    /// Names only: a value may be private.
    pub env: Vec<String>,
}

fn codex_report(prefs: &crate::state::CodexPrefs) -> CodexReport {
    use crate::codex;
    let version = codex::version();
    CodexReport {
        login: version
            .as_ref()
            .and_then(|_| codex::login())
            .map(str::to_owned),
        version,
        model: prefs
            .model
            .clone()
            .unwrap_or_else(|| codex::DEFAULT_MODEL.into()),
        effort: prefs
            .effort
            .clone()
            .unwrap_or_else(|| codex::DEFAULT_EFFORT.into()),
        command_timeout: prefs
            .command_timeout
            .unwrap_or(codex::COMMAND_TIMEOUT.as_secs()),
        env: prefs.env.keys().cloned().collect(),
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let direct = PathBuf::from(name);
    if name.contains('/') || name.contains('\\') {
        return direct.is_file().then_some(direct);
    }
    let path = std::env::var_os("PATH")?;
    let exts: &[&str] = if cfg!(windows) {
        &["", ".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    for dir in std::env::split_paths(&path) {
        for ext in exts {
            let candidate = dir.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn strip_ansi(text: &str) -> String {
    regex::Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]")
        .expect("constant regex")
        .replace_all(text, "")
        .into_owned()
}

fn safe_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    if name.is_empty() || name.len() > 40 {
        return false;
    }
    if [
        "key",
        "token",
        "secret",
        "password",
        "credential",
        "environment",
    ]
    .iter()
    .any(|w| lower.contains(w))
    {
        return false;
    }
    if regex::Regex::new(r"[A-Za-z0-9+/=_-]{24,}")
        .expect("constant regex")
        .is_match(name)
    {
        return false;
    }
    name.chars()
        .all(|c| c.is_alphanumeric() || " .-_()+".contains(c))
        && name.chars().next().is_some_and(char::is_alphabetic)
}

/// Extract provider names from opencode 2's `auth list` output: one row per credential, columns
/// (name, credential, source) separated by runs of spaces, e.g. `Z.AI Coding Plan  API key  stored`.
pub fn parse_auth_list(output: &str) -> Vec<String> {
    let clean = strip_ansi(output);
    let gap = regex::Regex::new(r"\s{2,}|\t").expect("constant regex");
    let mut out: Vec<String> = Vec::new();
    for line in clean.lines() {
        let line = line.trim();
        let Some(name) = gap.split(line).next().map(str::trim) else {
            continue;
        };
        if !line.is_empty() && name != line && safe_name(name) && !out.iter().any(|n| n == name) {
            out.push(name.to_owned());
        }
    }
    out
}

/// Extract provider names from opencode 1's `providers list` output.
pub fn parse_providers(output: &str) -> Vec<String> {
    let clean = strip_ansi(output);
    let has_bullets = clean.contains('●');
    let mut out: Vec<String> = Vec::new();
    for line in clean.lines() {
        if has_bullets && !line.contains('●') {
            continue;
        }
        let stripped =
            line.trim_start_matches(|c: char| c.is_whitespace() || "│┌└├●○◆◇─".contains(c));
        let mut tokens: Vec<&str> = stripped.split_whitespace().collect();
        while tokens.len() > 1 {
            let last = tokens[tokens.len() - 1];
            let credential_word = matches!(last, "oauth" | "api" | "wellknown" | "env");
            let env_name = last.chars().any(|c| c == '_')
                && last
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
            if credential_word || env_name {
                tokens.pop();
            } else {
                break;
            }
        }
        let name = tokens.join(" ");
        if safe_name(&name) && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// Probe opencode (`--version`, `providers list`), npm, and read config.
pub fn report(store: &crate::state::Store, actions_taken: Vec<String>) -> Report {
    let config = store.load().config;
    let version = crate::opencode::version();
    let bin = crate::opencode::opencode_bin();
    let path = version
        .as_ref()
        .and_then(|_| find_in_path(&bin.to_string_lossy()))
        .map(|p| p.display().to_string());
    // A PATH lookup, not `npm --version`: on Windows npm is `npm.cmd`, which `Command` does not find.
    let npm = find_in_path("npm").is_some();
    let major = version.as_deref().map_or(1, crate::opencode::major_of);
    let providers = if version.is_some() {
        // 2.x renamed `providers list` to `auth list`; `--standalone` keeps the probe from starting
        // opencode's background service.
        let args: &[&str] = if major >= 2 {
            &["auth", "list", "--standalone"]
        } else {
            &["providers", "list"]
        };
        crate::process::output_within(
            Command::new(&bin).args(args),
            std::time::Duration::from_secs(30),
        )
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            let text = String::from_utf8_lossy(&o.stdout);
            if major >= 2 {
                parse_auth_list(&text)
            } else {
                parse_providers(&text)
            }
        })
        .unwrap_or_default()
    } else {
        Vec::new()
    };
    let ready = version.is_some() && !providers.is_empty();
    let mut next_steps = Vec::new();
    if version.is_none() {
        if npm {
            next_steps.push("Install opencode: `npm i -g opencode-ai`".to_owned());
        } else {
            next_steps.push(
                "Install opencode: `curl -fsSL https://opencode.ai/install | bash` (or install Node.js and run `npm i -g opencode-ai`)"
                    .to_owned(),
            );
        }
        next_steps.push("Then run `/opencode:setup` again.".to_owned());
    } else if providers.is_empty() {
        next_steps.push(
            "Connect a provider: run `!opencode auth login`, then `/opencode:setup` again."
                .to_owned(),
        );
    } else {
        if config.default_model.is_none() {
            next_steps.push(
                "Optional: choose a default model with `/opencode:setup --default-model provider/model` (see `/opencode:models`).".to_owned(),
            );
        }
        if !config.stop_review_gate {
            next_steps.push(
                "Optional: enable the stop-time review gate with `/opencode:setup --enable-review-gate`.".to_owned(),
            );
        }
    }
    let codex = codex_report(&config.codex);
    if codex.version.is_some() && codex.login.is_none() {
        next_steps.push("Optional: sign Codex in with `!codex login`.".to_owned());
    }
    Report {
        ready,
        opencode: version
            .as_deref()
            .map(|v| crate::opencode::version_number(v).to_owned()),
        opencode_path: path,
        npm,
        providers,
        default_model: config.default_model,
        gate_model: config.gate_model,
        aliases: config.aliases,
        review_gate: config.stop_review_gate,
        codex,
        actions_taken,
        next_steps,
    }
}

pub fn render(report: &Report) -> String {
    let mut t = String::from("## opencode setup\n\n");
    t.push_str(&format!(
        "**{}**\n\n",
        if report.ready { "Ready" } else { "Not ready" }
    ));
    match &report.opencode {
        Some(v) => t.push_str(&format!(
            "- opencode: {v} ({})\n",
            report.opencode_path.as_deref().unwrap_or("path unknown")
        )),
        None => t.push_str("- opencode: not installed\n"),
    }
    t.push_str(&format!(
        "- npm: {}\n",
        if report.npm { "available" } else { "not found" }
    ));
    if report.providers.is_empty() {
        t.push_str("- Providers: none connected\n");
    } else {
        t.push_str(&format!("- Providers: {}\n", report.providers.join(", ")));
    }
    t.push_str(&format!(
        "- Default model: {}\n",
        report
            .default_model
            .as_deref()
            .unwrap_or("(opencode's own default)")
    ));
    t.push_str(&format!(
        "- Gate model: {}\n",
        report.gate_model.as_deref().unwrap_or("(default model)")
    ));
    if report.aliases.is_empty() {
        t.push_str("- Aliases: none\n");
    } else {
        t.push_str("- Aliases:\n");
        for (name, target) in &report.aliases {
            t.push_str(&format!("  - {name} → {target}\n"));
        }
    }
    t.push_str(&format!(
        "- Review gate: {}\n",
        if report.review_gate { "on" } else { "off" }
    ));
    let codex = &report.codex;
    match &codex.version {
        Some(v) => {
            t.push_str(&format!(
                "- Codex: {v} ({}), model {}, effort {}, command timeout {}s\n",
                match &codex.login {
                    Some(how) => format!("signed in with {how}"),
                    None => "not signed in".into(),
                },
                codex.model,
                codex.effort,
                codex.command_timeout
            ));
            if !codex.env.is_empty() {
                t.push_str(&format!("- Codex variables: {}\n", codex.env.join(", ")));
            }
        }
        None => t.push_str("- Codex: not installed (optional)\n"),
    }
    if !report.actions_taken.is_empty() {
        t.push_str("\n### Actions taken\n\n");
        for a in &report.actions_taken {
            t.push_str(&format!("- {a}\n"));
        }
    }
    if !report.next_steps.is_empty() {
        t.push_str("\n### Next steps\n\n");
        for s in &report.next_steps {
            t.push_str(&format!("- {s}\n"));
        }
    }
    t
}

#[cfg(test)]
mod tests {
    #[test]
    fn auth_list_of_opencode_2() {
        let out = "Architect Inference  LIQUID_API_KEY              environment\n\
                   ollama               API key                     stored\n\
                   Z.AI Coding Plan     API key                     stored\n\
                   OpenCode             Personal                    stored\n\n";
        assert_eq!(
            super::parse_auth_list(out),
            [
                "Architect Inference",
                "ollama",
                "Z.AI Coding Plan",
                "OpenCode"
            ]
        );
    }

    use super::*;

    #[test]
    fn providers_are_names_only() {
        let out = concat!("\x1b[90m┌\x1b[0m  Credentials ~/x/auth.json\n│\n●  Anthropic oauth\n●  OpenAI api\n●  GitHub Copilot GITHUB_TOKEN\n●  sk-", "abcdefghijklmnopqrstuvwxyz0123\n└  3 credentials\n");
        assert_eq!(
            parse_providers(out),
            vec!["Anthropic", "OpenAI", "GitHub Copilot"]
        );
    }
}
