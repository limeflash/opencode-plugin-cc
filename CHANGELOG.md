# Changelog

## 0.3.2 — 2026-12-24

### Fixed

- `task` accepts `--read-only`, which is already its default, instead of stopping on it. Together with
  `--write` it is refused.
- The refusal of `--env TMP=…` (also `TEMP`, `TMPDIR`, `CODEX_HOME`) now says what to do instead: set the
  variable in the environment that relay is started from.

## 0.3.1 — 2026-12-24

### Fixed

- The log of a Codex job no longer has an empty `exec` line after each command.
- On Windows, stop a Codex write task with instructions when the sandbox cannot write in the workspace.

## 0.3.0 — 2026-12-23

### Changed: the plugin is now called `relay`

It drives more than opencode now, so `opencode-plugin-cc` became `relay-cc`. Install it once under the
new name; the README says how to move.

- `/opencode:rescue` is `/relay:opencode`; every other `/opencode:<name>` is `/relay:<name>`.
- The default model, gate model and aliases of the old installation are used until you change them.
- Isolated worktrees are on branches `relay/<job-id>`.
- `RELAY_COMPANION_BIN` and `RELAY_COMPANION_PROGRESS` replace `OPENCODE_COMPANION_…`; the old names work.

### Added

- Codex CLI as a second engine: `/relay:codex` for tasks, `--engine codex` for `ask`, `review` and
  `adversarial-review`. It shares jobs, status, results, cancelling, resume, fork and worktrees with
  opencode, whose behaviour is unchanged.
- On Windows a Codex run no longer hands the shared `TEMP` to the sandbox, prepares the sandbox before
  commands start in parallel (they lost write access otherwise), and always passes `windows.sandbox`.
- A Codex command that gives no result for 10 minutes stops the run and is named in the error.
- `--env`, `--command-timeout` and the matching `/relay:setup --codex-…` settings.
- `--add-dir` opens another folder to a Codex write task, `--no-mcp` runs it without MCP servers.
- `/relay:transfer` copies the current Claude session into a Codex thread.
- `/relay:image`: pictures from ChatGPT's image generation through Codex's sign-in.

### Changed

- A "Model unavailable" error now says what to do: pick a model from `/relay:models`, or declare it in opencode's config.

### Fixed

- A job whose worker died is marked failed even when another program has got its process id since.
- Cancelling a job whose worker has just died also stops the opencode or Codex it started (macOS, Linux).

## 0.2.5 — 2026-12-21

### Added

- OpenAI Codex CLI support: a `.codex-plugin` manifest, an `.agents/plugins/marketplace.json` marketplace and Codex skills (`$opencode-review`, `$opencode-adversarial-review`, `$opencode-ask`, `$opencode-rescue`, `$opencode-status`, `$opencode-result`, `$opencode-cancel`, `$opencode-models`, `$opencode-setup`) that wrap the same companion launcher.

### Fixed

- PowerShell: typographic single quotes (`‘`, `’`, `‚`, `‛`) also end a string, so every single-quote mark in the arguments is doubled, not only `'`.
- PowerShell: task text goes in a plain single-quoted string piped in, not a here-string, which any line starting with `'@` (or `’@`) ends early.
- `adversarial-review`: `--background` must come first, before any focus text, where it was read as focus text and the review ran in the foreground.
- The rescue heredoc example no longer hard-codes `--write` (`task <flags> --prompt-file -`).
- `/opencode:setup` passes the raw arguments in single quotes, so the shell no longer expands `$`, backticks or `\` in them.
- The PowerShell launcher deletes its prompt temp file on every exit path, and install cleanup removes a partial `.build-ps-*` file.
- Both launchers share the install lock safely: another launcher's lock is taken over only after 30 minutes, a dead owner's at once, a pid-less one after 30 seconds, and each removes the lock only if it still owns it.
- The `SessionStart` hook rewrites `CLAUDE_ENV_FILE` through a temp file and rename, so a reader never sees a half-written file.

## 0.2.4 — 2026-12-18

### Fixed

- The `SessionStart` hook no longer appends to `CLAUDE_ENV_FILE`. SessionStart runs again on every
  resume, `/clear` and compaction, and Claude Code runs that file before each Bash command, so on
  Windows the file grew until Bash refused to run in the session. The hook now rewrites the file with
  one line per variable and keeps other lines as they are.
- On Windows, output read through PowerShell is decoded as UTF-8, not the console code page.

### Added

- `scripts/companion.ps1`, a PowerShell launcher (Windows PowerShell 5.1 and PowerShell 7) with the
  same download, checksum, build and lock steps as `scripts/companion`. The rescue subagent
  (`tools: Bash, PowerShell`) and every command fall back to it when Bash is missing or refuses to
  run. Task text goes in through a single-quoted here-string, so `$`, backticks, quotes, `%` and
  newlines arrive unchanged.
- Windows CI checks the PowerShell launcher under 5.1 and 7: argument round-trip, piped prompt text,
  and download, checksum and cache of the released binary.
- README: Windows troubleshooting, a `ds` alias example, reviewing a branch in another worktree, and
  how to override the rescue subagent's model.

## 0.2.3 — 2026-12-17

### Fixed

- With opencode 2.x the token count showed `0 tok`: 2.x reports only the parts (input, output,
  reasoning, cache), not a total, so the total is now their sum.

## 0.2.2 — 2026-12-17

### Added

- `/opencode:rescue --fork` (`task --fork` with `--resume-last` or `--session`): continue a copy of the
  previous opencode session, leaving the original as it was.
- With opencode 2.x, ask, reviews and the stop gate create archived sessions, so they stay out of your
  opencode session list (they can still be continued with `opencode -s`).
- opencode 2.x support, alongside 1.x: the companion reads the version and uses `--standalone`,
  `model#variant`, lower-case log levels and `auth list` with 2.x. Without `--standalone` a 2.x run went
  through the shared background service, which ignores the companion's read-only agent.

### Fixed

- Secrets: private keys cut off before their `END` line, `Authorization: Bearer/Basic` values, URL
  passwords, Slack webhooks, `--api-key value` flags, `TOKEN=…` in the middle of a line, quoted secrets
  with spaces and short `API_KEY` values are redacted. `token = session_token` in code no longer is, and a
  token in an assignment is counted once.
- Tool summaries in a job's log are redacted before they are cut to 200 characters.
- A second worker for a finished job (a duplicate spawn, a manual rerun) no longer runs it again.
- When a background worker dies, the opencode it started is stopped too, instead of going on editing.
- A cancel can no longer bring back a job that was pruned meanwhile; a corrupt user config is kept aside
  (`config.json.corrupt`) instead of being silently replaced.
- Cancel no longer accepts a sibling binary (`…/opencode-companion-old`) as ours, and kills helpers
  started during its grace period.
- `--help` inside a prompt is prompt text; only a missing opencode is reported as "not installed".
- A `--worktree` task that fails before opencode starts removes its worktree and branch.
- Reviews: a repository without a local default branch compares with `origin/<branch>`; file names with
  tabs, newlines or quotes are tracked exactly; a huge diff is no longer read whole into memory; edits
  inside nested repositories and a root file named `HEAD` no longer hide changes from the read-only guard.
- Worktree instructions quote paths with spaces; a sparse checkout says that uncommitted edits were left
  out.
- `/opencode:setup --default-model …` (and every other valued setup flag) failed with "unknown option".
- Commands pass your text to the companion single-quoted, so `$(…)`, backticks and quotes reach opencode
  as typed instead of being run or mangled by the shell; `/opencode:rescue` uses a quoted heredoc for such
  text.
- `/opencode:review --background` uses the companion's own tracked job; `/opencode:rescue` no longer adds
  `--resume-last` when there is nothing to resume, and drops `--worktree` from a read-only run.
- Launcher: Windows on ARM downloads the x64 binary instead of failing; concurrent first runs no longer
  share one download folder; a stalled installer is waited for 30 s, not 5. The SessionStart hook allows
  10 minutes, enough for a first install.
- Release workflow: the tag is checked before the platform builds; build jobs get a read-only token.

## 0.2.1 — 2026-12-17

### Fixed

- Prompts reach opencode through stdin, not the command line: a review with a large diff failed to start
  on Windows (32 767-character limit) and past 128 KiB on Linux, and argv was visible to `ps`.
- Windows:
  - the launcher accepts the downloaded binary: the checksum it computed carried a stray `\` when the
    data folder's path had backslashes (always, on Windows), so every download was refused;
  - and unpacks it: GNU tar mangled paths with a drive letter (`C:\…`);
  - `--background` returns at once: the worker used to inherit the companion's stdout, so Claude Code
    waited for the whole job;
  - the npm `opencode.cmd` shim is followed to the real `opencode.exe`;
  - liveness checks no longer mark a running job dead when `tasklist` cannot answer;
  - cancel checks that a pid still runs opencode or the companion, judged by the program and not by
    its arguments (on Unix too);
  - `/opencode:setup` finds `npm.cmd`;
  - unquoted Windows paths in arguments keep their backslashes.
- Ctrl-C or a timeout now reaches opencode as well (it shares the companion's process group).
- A read-only run is failed only when opencode itself reports a write. Files edited by you meanwhile
  are listed as a note, and only the files that actually changed are named.
- The stop gate's timeout counts from hook entry and ends before Claude Code's own limit.
- Cancel no longer overwrites a job that completed at the same moment, and a job cancelled while queued
  does not start.
- Snapshots never read FIFOs, devices or symlink targets; a run no longer hangs on such untracked files.
- The companion's git calls ignore `GIT_DIR`, `GIT_WORK_TREE` and similar variables, so they always act
  on the repository they run in.
- Secret redaction covers lowercase and YAML assignments, short passwords and quoted passphrases. It now
  also applies to job logs and worktree commit messages. `ask --file` refuses a binary file rather than
  sending it unredacted.
- A failed `--worktree` run still says where its branch is.
- A corrupt `state.json` is kept as `state.json.corrupt` instead of being overwritten, and state writes
  are synced to disk.
- `--prompt-file` is read relative to `--cwd`.
- Launcher:
  - takes over an install lock left by a killed install instead of waiting 10 minutes;
  - installs a source build atomically;
  - bounds downloads with timeouts;
  - stops on Ctrl-C instead of carrying on with the next install step;
  - no longer leaves the download archive behind.
- The crate ships its own `Cargo.lock` and release profile, so a build from source by the launcher is
  locked and optimised.

### Changed

- Foreground runs no longer echo progress to stderr unless it is a terminal: Claude Code read every
  line into its context. Set `OPENCODE_COMPANION_PROGRESS=1` to see it anyway.
- Errors quote at most the last 2 KiB of opencode's stderr.
- Quick probes (`opencode --version`, `models`, `providers list`) give up after 30–60 s.
- The integration tests use a Rust test double instead of a shell script and run on Windows too. CI
  checks the launcher's download and source build on all three platforms.

## 0.2.0 — 2026-12-16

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
