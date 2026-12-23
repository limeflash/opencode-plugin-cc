//! relay-companion: the runtime behind the relay plugin for Claude Code.
//!
//! The contract is DESIGN.md at the repository root. Module map:
//! - [`args`]: raw `$ARGUMENTS` splitting and flag parsing
//! - [`opencode`]: building and running `opencode run --format json`, parsing its JSONL events
//! - [`codex`]: the second engine, `codex exec --json`, and what its Windows sandbox needs
//! - [`permissions`]: read-only / write permission profiles passed via `OPENCODE_CONFIG_CONTENT`
//! - [`process`]: process groups, detached workers, killing trees, liveness
//! - [`secrets`]: redaction of credentials before anything is sent to a model
//! - [`state`] / [`jobs`]: per-workspace locked state, job records, background jobs
//! - [`model`]: model aliases and resolution against `opencode models`
//! - [`git`] / [`review`] / [`worktree`]: review targets and context, structured reviews, isolated runs
//! - [`render`], [`setup`], [`hook`], [`cli`]: user-facing output, setup report, hooks, dispatch

#![cfg_attr(test, allow(clippy::unwrap_used))]

pub mod args;
pub mod cli;
pub mod codex;
pub mod git;
pub mod hook;
pub mod jobs;
pub mod model;
pub mod opencode;
pub mod permissions;
pub mod process;
pub mod render;
pub mod review;
pub mod secrets;
pub mod setup;
pub mod state;
#[cfg(test)]
mod verify;
pub mod worktree;

/// Exit codes shared by every subcommand.
pub mod exit {
    pub const OK: i32 = 0;
    pub const FAILURE: i32 = 1;
    pub const USAGE: i32 = 2;
    pub const OPENCODE_MISSING: i32 = 3;
    pub const FINDINGS: i32 = 4;
}

/// Env var the SessionStart hook exports with the Claude Code session id.
pub const SESSION_ID_ENV: &str = "RELAY_COMPANION_SESSION_ID";

/// Current time as RFC 3339 UTC, the timestamp format of every record.
pub fn now_rfc3339() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}
