//! Structured reviews: prompt building, JSON extraction + validation, one repair turn, rendering.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Critical,
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub severity: Severity,
    pub title: String,
    pub body: String,
    pub file: String,
    pub line_start: u64,
    pub line_end: u64,
    pub confidence: f64,
    pub recommendation: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewOutput {
    /// "approve" | "needs-attention"
    pub verdict: String,
    pub summary: String,
    pub findings: Vec<Finding>,
    pub next_steps: Vec<String>,
}

/// Which template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    Balanced,
    Adversarial,
}

/// Load a prompt template by name (`review`, `adversarial-review`, `stop-review-gate`):
/// `$CLAUDE_PLUGIN_ROOT/prompts/<name>.md`, then `<exe dir>/../../prompts`, then the compiled-in copy.
pub fn template(name: &str) -> String {
    let fallback = match name {
        "review" => include_str!("../../prompts/review.md"),
        "adversarial-review" => include_str!("../../prompts/adversarial-review.md"),
        "stop-review-gate" => include_str!("../../prompts/stop-review-gate.md"),
        _ => "",
    };
    load("prompts", &format!("{name}.md"), fallback)
}

/// The review JSON schema text (same lookup order; compiled-in fallback `schemas/review-output.schema.json`).
pub fn schema() -> String {
    load(
        "schemas",
        "review-output.schema.json",
        include_str!("../../schemas/review-output.schema.json"),
    )
}

/// Replace `{{KEY}}` placeholders; unknown placeholders become empty.
pub fn interpolate(template: &str, vars: &[(&str, &str)]) -> String {
    let re = regex::Regex::new(r"\{\{([A-Za-z0-9_]+)\}\}").expect("valid placeholder regex");
    re.replace_all(template, |caps: &regex::Captures<'_>| {
        vars.iter()
            .find(|(key, _)| *key == &caps[1])
            .map(|(_, value)| *value)
            .unwrap_or("")
            .to_owned()
    })
    .into_owned()
}

pub fn build_prompt(
    flavor: Flavor,
    ctx: &crate::git::ReviewContext,
    focus: Option<&str>,
) -> String {
    let name = match flavor {
        Flavor::Balanced => "review",
        Flavor::Adversarial => "adversarial-review",
    };
    interpolate(
        &template(name),
        &[
            ("TARGET_LABEL", ctx.target.label()),
            (
                "USER_FOCUS",
                focus
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("No extra focus provided."),
            ),
            ("REVIEW_COLLECTION_GUIDANCE", &ctx.guidance),
            ("REVIEW_INPUT", &ctx.content),
            ("SCHEMA", &schema()),
        ],
    )
}

/// Find the review object in a model answer and validate it. Every balanced `{…}` in the answer is
/// tried in order (so prose or fenced code before the JSON does not matter); the first that
/// deserializes as a review is validated (verdict enum, non-empty summary/title/body/file,
/// 1 ≤ line_start ≤ line_end, 0 ≤ confidence ≤ 1). Err = message for the repair turn.
pub fn parse(answer: &str) -> Result<ReviewOutput, String> {
    let mut first_error: Option<String> = None;
    let mut found_object = false;
    for (start, _) in answer.match_indices('{') {
        let Some(end) = balanced_object_end(answer, start) else {
            continue;
        };
        found_object = true;
        match serde_json::from_str::<ReviewOutput>(&answer[start..end]) {
            Ok(out) => return validate(out),
            Err(e) => {
                first_error.get_or_insert_with(|| e.to_string());
            }
        }
    }
    Err(match (found_object, first_error) {
        (_, Some(e)) => format!("the JSON does not match the schema: {e}"),
        (true, None) | (false, None) => {
            if answer.contains('{') {
                "the JSON object is not terminated".to_owned()
            } else {
                "no JSON object found in the answer".to_owned()
            }
        }
    })
}

/// Byte index just past the `}` closing the object that opens at `start`, honouring strings and
/// escapes; `None` if it never closes.
fn balanced_object_end(text: &str, start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for (i, c) in text[start..].char_indices() {
        if quoted {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => quoted = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(start + i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn validate(out: ReviewOutput) -> Result<ReviewOutput, String> {
    if !["approve", "needs-attention"].contains(&out.verdict.as_str()) {
        return Err(format!(
            "verdict must be \"approve\" or \"needs-attention\", got \"{}\"",
            out.verdict
        ));
    }
    if out.summary.trim().is_empty() {
        return Err("summary must not be empty".into());
    }
    for (i, f) in out.findings.iter().enumerate() {
        for (name, value) in [("title", &f.title), ("body", &f.body), ("file", &f.file)] {
            if value.trim().is_empty() {
                return Err(format!("findings[{i}].{name} must not be empty"));
            }
        }
        if f.line_start < 1 {
            return Err(format!("findings[{i}].line_start must be at least 1"));
        }
        if f.line_end < f.line_start {
            return Err(format!("findings[{i}].line_end < line_start"));
        }
        if !(0.0..=1.0).contains(&f.confidence) {
            return Err(format!(
                "findings[{i}].confidence must be between 0 and 1, got {}",
                f.confidence
            ));
        }
    }
    if out.verdict == "approve"
        && out
            .findings
            .iter()
            .any(|f| matches!(f.severity, Severity::Critical | Severity::High))
    {
        return Err(
            "verdict is \"approve\" but there are critical/high findings; use \"needs-attention\" or drop them"
                .into(),
        );
    }
    Ok(out)
}

/// The follow-up prompt for the single repair turn.
pub fn repair_prompt(error: &str) -> String {
    format!(
        "Your previous answer was not valid JSON for the required schema: {error}\n\
         Reply with ONLY the corrected JSON object. No prose, no code fence."
    )
}

/// Footer facts shown under every rendered result.
#[derive(Debug, Clone, Default)]
pub struct RunFacts {
    pub engine: crate::jobs::Engine,
    pub model: Option<String>,
    pub tokens: u64,
    pub cost: f64,
    pub opencode_session: Option<String>,
    pub redaction_notice: Option<String>,
}

/// Markdown: `## <engine> <label> — <target>`, verdict, summary, findings sorted by severity then
/// confidence desc (`### [HIGH] title — path:start-end (confidence 0.80)`, body, `Recommendation: …`),
/// next steps, footer (`model · 12.3k tokens · $0.0040 · session ses_… · continue: opencode -s ses_…`).
pub fn render(label: &str, target: &str, out: &ReviewOutput, facts: &RunFacts) -> String {
    let mut text = format!(
        "## {} {label} — {target}\n\n**Verdict:** {}\n\n{}\n\n",
        facts.engine.name(),
        out.verdict,
        out.summary.trim()
    );
    let mut findings = out.findings.iter().collect::<Vec<_>>();
    findings.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| b.confidence.total_cmp(&a.confidence))
    });
    if findings.is_empty() {
        text.push_str("No findings.\n\n");
    }
    for f in findings {
        let lines = if f.line_start == f.line_end {
            f.line_start.to_string()
        } else {
            format!("{}-{}", f.line_start, f.line_end)
        };
        text.push_str(&format!(
            "### [{}] {} — {}:{} (confidence {:.2})\n\n{}\n\n",
            f.severity.label(),
            f.title.trim(),
            f.file,
            lines,
            f.confidence,
            f.body.trim()
        ));
        if !f.recommendation.trim().is_empty() {
            text.push_str(&format!("Recommendation: {}\n\n", f.recommendation.trim()));
        }
    }
    if !out.next_steps.is_empty() {
        text.push_str("### Next steps\n\n");
        for step in &out.next_steps {
            text.push_str(&format!("- {step}\n"));
        }
        text.push('\n');
    }
    text.push_str(&footer(facts));
    text
}

impl Severity {
    /// `CRITICAL`, `HIGH`, `MEDIUM`, `LOW`.
    pub fn label(self) -> &'static str {
        match self {
            Severity::Critical => "CRITICAL",
            Severity::High => "HIGH",
            Severity::Medium => "MEDIUM",
            Severity::Low => "LOW",
        }
    }
}

/// Fallback when parsing failed twice: raw answer under a clear "could not parse" note + footer.
pub fn render_unparsed(
    label: &str,
    target: &str,
    raw: &str,
    error: &str,
    facts: &RunFacts,
) -> String {
    format!(
        "## {} {label} — {target}\n\nCould not parse review: {error}\n\n{raw}\n\n{}",
        facts.engine.name(),
        footer(facts)
    )
}

fn load(dir: &str, file: &str, fallback: &str) -> String {
    let root = std::env::var_os("CLAUDE_PLUGIN_ROOT").map(std::path::PathBuf::from);
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("../..")));
    for base in [root, exe].into_iter().flatten() {
        if let Ok(text) = std::fs::read_to_string(base.join(dir).join(file)) {
            return text;
        }
    }
    fallback.to_owned()
}
fn footer(f: &RunFacts) -> String {
    let mut parts = Vec::new();
    if let Some(m) = &f.model {
        parts.push(m.clone());
    }
    if f.tokens > 0 {
        parts.push(if f.tokens >= 1000 {
            format!("{:.1}k tokens", f.tokens as f64 / 1000.0)
        } else {
            format!("{} tokens", f.tokens)
        });
    }
    if f.cost != 0.0 {
        parts.push(format!("${:.4}", f.cost));
    }
    if let Some(s) = &f.opencode_session {
        parts.push(format!("session {s}"));
        parts.push(format!("continue: {}", f.engine.continue_command(s)));
    }
    if let Some(s) = &f.redaction_notice {
        parts.push(s.clone());
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = r#"{"verdict":"needs-attention","summary":"Ship blocker in parser.","findings":[
        {"severity":"low","title":"Nit","body":"Minor.","file":"src/a.rs","line_start":3,"line_end":3,"confidence":0.9,"recommendation":""},
        {"severity":"high","title":"Off by one","body":"Loop skips the last item.","file":"src/b.rs","line_start":10,"line_end":14,"confidence":0.7,"recommendation":"Use ..= here."},
        {"severity":"high","title":"Unchecked unwrap","body":"Panics on empty input.","file":"src/c.rs","line_start":1,"line_end":2,"confidence":0.95,"recommendation":"Return an error."}
      ],"next_steps":["Fix the loop bound."]}"#;

    #[test]
    fn extracts_and_validates() {
        let json = r#"prose ```json
{"verdict":"approve","summary":"brace } inside","findings":[],"next_steps":[]}
```"#;
        assert_eq!(parse(json).expect("valid review").summary, "brace } inside");
        assert!(parse(&json.replace("approve", "invalid")).is_err());
    }

    #[test]
    fn prose_with_braces_before_the_json_is_skipped() {
        let answer = format!("I looked at {{the parser}} and fn f() {{ x }}.\n\n{OK}\nThanks!");
        let out = parse(&answer).expect("the review object is found");
        assert_eq!(out.findings.len(), 3);
    }

    #[test]
    fn errors_are_specific_for_the_repair_turn() {
        assert_eq!(
            parse("no json here").unwrap_err(),
            "no JSON object found in the answer"
        );
        assert_eq!(
            parse(r#"{"verdict":"approve""#).unwrap_err(),
            "the JSON object is not terminated"
        );
        let missing = parse(r#"{"verdict":"approve","summary":"x"}"#).unwrap_err();
        assert!(missing.contains("missing field `findings`"), "{missing}");

        let bad_lines = OK.replace("\"line_end\":14", "\"line_end\":9");
        assert_eq!(
            parse(&bad_lines).unwrap_err(),
            "findings[1].line_end < line_start"
        );
        let bad_conf = OK.replace("0.95", "1.5");
        assert!(parse(&bad_conf)
            .unwrap_err()
            .contains("findings[2].confidence"));
        let zero = OK.replace("\"line_start\":3", "\"line_start\":0");
        assert!(parse(&zero).unwrap_err().contains("at least 1"));
        let empty_title = OK.replace("\"title\":\"Nit\"", "\"title\":\" \"");
        assert_eq!(
            parse(&empty_title).unwrap_err(),
            "findings[0].title must not be empty"
        );
        let approve_with_high = OK.replace("needs-attention", "approve");
        assert!(parse(&approve_with_high)
            .unwrap_err()
            .contains("critical/high"));
    }

    #[test]
    fn render_orders_by_severity_then_confidence() {
        let out = parse(OK).expect("valid");
        let facts = RunFacts {
            engine: crate::jobs::Engine::Opencode,
            model: Some("opencode/big-pickle".into()),
            tokens: 12_345,
            cost: 0.004,
            opencode_session: Some("ses_abc".into()),
            redaction_notice: Some("1 secret redacted before sending (aws-access-key)".into()),
        };
        let text = render("review", "working tree diff", &out, &facts);
        let unwrap_at = text.find("[HIGH] Unchecked unwrap — src/c.rs:1-2 (confidence 0.95)");
        let loop_at = text.find("[HIGH] Off by one — src/b.rs:10-14 (confidence 0.70)");
        let nit_at = text.find("[LOW] Nit — src/a.rs:3 (confidence 0.90)");
        assert!(unwrap_at < loop_at && loop_at < nit_at, "{text}");
        assert!(unwrap_at.is_some() && nit_at.is_some());
        assert!(text
            .starts_with("## opencode review — working tree diff\n\n**Verdict:** needs-attention"));
        assert!(text.contains("Recommendation: Use ..= here."));
        assert!(
            !text.contains("Recommendation: \n"),
            "empty recommendation is omitted"
        );
        assert!(text.contains("### Next steps\n\n- Fix the loop bound."));
        assert!(text.ends_with(
            "opencode/big-pickle · 12.3k tokens · $0.0040 · session ses_abc · continue: opencode -s ses_abc · 1 secret redacted before sending (aws-access-key)"
        ));
    }

    #[test]
    fn placeholders_and_templates() {
        assert_eq!(interpolate("{{A}} {{UNKNOWN}}", &[("A", "yes")]), "yes ");
        for name in ["review", "adversarial-review", "stop-review-gate"] {
            assert!(!template(name).is_empty(), "{name} template missing");
        }
        assert!(schema().contains("\"needs-attention\""));
        let out = parse(r#"{"verdict":"approve","summary":"fine","findings":[],"next_steps":[]}"#)
            .expect("valid");
        let text = render("review", "tree", &out, &RunFacts::default());
        assert!(text.contains("No findings."));
        assert!(
            text.ends_with("No findings.\n\n"),
            "no footer parts → empty footer"
        );
    }

    #[test]
    fn build_prompt_fills_every_placeholder() {
        let ctx = crate::git::ReviewContext {
            repo_root: "/repo".into(),
            branch: "main".into(),
            target: crate::git::Target::WorkingTree {
                label: "working tree diff".into(),
                explicit: false,
            },
            summary: String::new(),
            content: "## Git Status\n\n M a.rs".into(),
            changed_files: vec!["a.rs".into()],
            inline_diff: true,
            guidance: "Use the repository context below as primary evidence.".into(),
        };
        let p = build_prompt(Flavor::Adversarial, &ctx, Some("race conditions"));
        assert!(!p.contains("{{"), "unfilled placeholder in:\n{p}");
        assert!(p.contains("User focus: race conditions"));
        assert!(p.contains("## Git Status"));
        assert!(p.contains("\"line_start\""), "schema is embedded");
        let balanced = build_prompt(Flavor::Balanced, &ctx, None);
        assert!(!balanced.contains("{{"));
        assert!(balanced.contains("Target: working tree diff"));
    }
}
