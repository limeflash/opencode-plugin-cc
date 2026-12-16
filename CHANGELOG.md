# Changelog

## 0.2.0 (unreleased)

A rewrite. The Bash wrapper is replaced by `opencode-companion`, a Rust binary that the plugin downloads
(with a SHA-256 check) or builds on first use.

### Added

- Commands:
  - `/opencode:review` and `/opencode:adversarial-review`: structured findings validated against the
    review schema;
  - `/opencode:rescue` with a thin forwarding subagent, plus `/opencode:status`, `/opencode:result` and
    `/opencode:cancel` for background jobs;
  - `/opencode:models` and `/opencode:setup`.
- Background jobs with a progress log, phase, tokens and cost per job. A job whose worker died is marked
  failed instead of staying "running".
- Resuming an opencode session (`--resume`, `--fresh`, `--session`).
- `--worktree` for write tasks:
  - opencode works on its own branch, starting from a snapshot of your working tree (uncommitted and
    untracked files included);
  - you get exact apply/merge commands;
  - the worktree is removed when nothing changed.
- Stop-time review gate (`/opencode:setup --enable-review-gate`), per repository.
- Model aliases, fuzzy model names and a user-wide default model and gate model.
- Secret redaction of every prompt, diff and Claude message before it is sent.
- Stall detection: provider errors that opencode retries silently are shown live. A run with no
  progress for 2 minutes after such an error is stopped with the provider's message.
- Session hooks: SessionStart, SessionEnd and Stop.
- CI on Linux, macOS and Windows; release builds for 5 targets.

### Changed

- Read-only runs use a generated agent with an allowlist of tools (`read`, `grep`, `glob`, `list`)
  injected through `OPENCODE_CONFIG_CONTENT`. The M0 approach of omitting `--auto` was not read-only:
  opencode still runs write and bash tools without it.
- The answer is the text of the final assistant message only. M0 concatenated every text event.

### Removed

- `scripts/opencode-run.sh` and the hard-coded `glm` aliases. Define your own aliases with
  `/opencode:setup --alias`.

## 0.1.0

- M0: `/opencode:ask` through a shell wrapper.
