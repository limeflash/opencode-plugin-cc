//! Markdown for status, single-job status, result, cancel and task output.

use crate::jobs::{Job, Kind, Status};

fn status_word(status: Status) -> &'static str {
    match status {
        Status::Queued => "queued",
        Status::Running => "running",
        Status::Completed => "completed",
        Status::Failed => "failed",
        Status::Cancelled => "cancelled",
    }
}

fn kind_word(kind: Kind) -> &'static str {
    match kind {
        Kind::Ask => "ask",
        Kind::Review => "review",
        Kind::AdversarialReview => "adversarial-review",
        Kind::Task => "task",
        Kind::StopGate => "stop-gate",
    }
}

fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace('\n', " ")
}

fn usage_cell(job: &Job) -> String {
    if job.tokens.total == 0 && job.cost == 0.0 {
        return "-".into();
    }
    format!("{} · ${:.4}", tokens_short(job.tokens.total), job.cost)
}

fn job_elapsed(job: &Job) -> String {
    let start = job.started_at.as_deref().unwrap_or(&job.created_at);
    let end = if job.status.is_active() {
        None
    } else {
        job.completed_at.as_deref().or(Some(&job.updated_at))
    };
    elapsed(start, end)
}

/// Table of jobs: id | kind | status | phase | elapsed | model | tokens/cost | summary, then the
/// review-gate line and follow-up hints. Empty → "No opencode jobs yet for this session."
pub fn status_table(jobs: &[Job], gate_enabled: bool) -> String {
    let gate = format!("Review gate: {}.", if gate_enabled { "on" } else { "off" });
    if jobs.is_empty() {
        return format!("No opencode jobs yet for this session.\n\n{gate}\n");
    }
    let mut text = String::from(
        "| id | kind | status | phase | elapsed | model | tokens / cost | summary |\n\
         |---|---|---|---|---|---|---|---|\n",
    );
    for job in jobs {
        text.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} |\n",
            cell(&job.id),
            kind_word(job.kind),
            status_word(job.status),
            cell(job.phase.as_deref().unwrap_or("-")),
            job_elapsed(job),
            cell(job.model.as_deref().unwrap_or("default")),
            usage_cell(job),
            cell(&job.summary),
        ));
    }
    text.push_str(&format!(
        "\n{gate}\n\nDetails: `/opencode:status <id>` · result: `/opencode:result <id>` · stop: `/opencode:cancel <id>`\n"
    ));
    text
}

/// One job in detail plus the last `log_tail` lines of its log.
pub fn job_detail(job: &Job, log_tail: &[String]) -> String {
    let mut text = format!("## {} — {}\n\n", job.title, job.id);
    let mut status = status_word(job.status).to_owned();
    if let Some(phase) = job.phase.as_deref().filter(|p| !p.is_empty()) {
        status.push_str(&format!(" ({phase})"));
    }
    text.push_str(&format!("- Status: {status}\n"));
    text.push_str(&format!("- Kind: {}\n", kind_word(job.kind)));
    text.push_str(&format!("- Elapsed: {}\n", job_elapsed(job)));
    text.push_str(&format!(
        "- Model: {}\n",
        job.model.as_deref().unwrap_or("default")
    ));
    text.push_str(&format!(
        "- Mode: {}\n",
        if job.write { "write" } else { "read-only" }
    ));
    if let Some(session) = &job.opencode_session {
        text.push_str(&format!("- opencode session: {session}\n"));
    }
    if job.tokens.total > 0 || job.cost != 0.0 {
        text.push_str(&format!(
            "- Usage: {} tokens · ${:.4}\n",
            tokens_short(job.tokens.total),
            job.cost
        ));
    }
    if let Some(wt) = &job.worktree {
        text.push_str(&format!(
            "- Worktree: {} (branch {})\n",
            wt.path.display(),
            wt.branch
        ));
    }
    if !job.touched_files.is_empty() {
        text.push_str(&format!(
            "- Touched files: {}\n",
            job.touched_files.join(", ")
        ));
    }
    if let Some(error) = &job.error {
        text.push_str(&format!("- Error: {error}\n"));
    }
    if !job.summary.is_empty() {
        text.push_str(&format!("- Summary: {}\n", job.summary));
    }
    if !log_tail.is_empty() {
        text.push_str("\n### Log\n\n```\n");
        for line in log_tail {
            text.push_str(line);
            text.push('\n');
        }
        text.push_str("```\n");
    }
    if job.status.is_active() {
        text.push_str(&format!("\nCancel with `/opencode:cancel {}`.\n", job.id));
    } else if job.status != Status::Cancelled {
        text.push_str(&format!("\nFull output: `/opencode:result {}`.\n", job.id));
    }
    text
}

/// The `— <model> · <tokens> tok · $<cost>` footer line.
pub fn footer(model: Option<&str>, tokens: u64, cost: f64) -> String {
    format!(
        "— {} · {} tok · ${:.4}",
        model.unwrap_or("default"),
        tokens_short(tokens),
        cost
    )
}

/// Stored result + touched files + `continue in opencode: opencode -s <id>` + `/opencode:rescue --resume`.
pub fn result(job: &Job) -> String {
    let mut text = String::new();
    let rendered = job
        .result
        .as_ref()
        .map(|r| r.rendered.trim())
        .unwrap_or_default();
    if !rendered.is_empty() {
        text.push_str(rendered);
        text.push_str("\n\n");
    }
    if let Some(error) = &job.error {
        if job.status == Status::Failed {
            text.push_str(&format!("Job failed: {error}\n\n"));
        }
    }
    if rendered.is_empty() && job.error.is_none() {
        text.push_str(&format!(
            "(no output stored for {} job {})\n\n",
            status_word(job.status),
            job.id
        ));
    }
    if !job.touched_files.is_empty() {
        text.push_str("Touched files:\n");
        for file in &job.touched_files {
            text.push_str(&format!("- {file}\n"));
        }
        text.push('\n');
    }
    let is_review = matches!(job.kind, Kind::Review | Kind::AdversarialReview);
    if !is_review && (job.tokens.total > 0 || job.cost != 0.0 || job.model.is_some()) {
        text.push_str(&footer(job.model.as_deref(), job.tokens.total, job.cost));
        text.push('\n');
    }
    if let Some(session) = &job.opencode_session {
        if !rendered.contains(&format!("opencode -s {session}")) {
            text.push_str(&format!("continue in opencode: opencode -s {session}\n"));
        }
        if job.kind == Kind::Task {
            text.push_str("resume here: /opencode:rescue --resume\n");
        }
    }
    text.trim_end().to_owned() + "\n"
}

pub fn cancelled(job: &Job) -> String {
    format!(
        "Cancelled {} ({}). Partial output, if any, stays in `/opencode:status {}`.\n",
        job.id, job.title, job.id
    )
}

/// "12.3k" style.
pub fn tokens_short(n: u64) -> String {
    if n < 1_000 {
        n.to_string()
    } else if n < 999_950 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    }
}

fn parse_time(stamp: &str) -> Option<time::OffsetDateTime> {
    time::OffsetDateTime::parse(stamp, &time::format_description::well_known::Rfc3339).ok()
}

/// "2m 05s" between two RFC3339 stamps (end None → now).
pub fn elapsed(start: &str, end: Option<&str>) -> String {
    let Some(start) = parse_time(start) else {
        return "-".into();
    };
    let end = match end {
        Some(e) => match parse_time(e) {
            Some(t) => t,
            None => return "-".into(),
        },
        None => time::OffsetDateTime::now_utc(),
    };
    let secs = (end - start).whole_seconds().max(0);
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_and_time_formats() {
        assert_eq!(tokens_short(950), "950");
        assert_eq!(tokens_short(12_345), "12.3k");
        assert_eq!(tokens_short(2_500_000), "2.5M");
        let a = "2026-01-01T00:00:00Z";
        assert_eq!(elapsed(a, Some("2026-01-01T00:00:45Z")), "45s");
        assert_eq!(elapsed(a, Some("2026-01-01T00:02:05Z")), "2m 05s");
        assert_eq!(elapsed(a, Some("2026-01-01T01:03:30Z")), "1h 03m");
        assert_eq!(elapsed("junk", None), "-");
    }

    #[test]
    fn empty_table() {
        assert!(status_table(&[], true).contains("No opencode jobs yet"));
    }
}
