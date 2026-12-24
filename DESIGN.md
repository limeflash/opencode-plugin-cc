# relay — design

A Claude Code plugin that drives the **opencode** CLI (`anomalyco/opencode`), at parity with
`openai/codex-plugin-cc` and beyond it, and the Codex CLI as a second engine (section 11). The runtime is one Rust binary, `relay-companion`;
the plugin's slash commands, subagent, skills and hooks all call it.

Everything marked *verified* below was checked live against opencode 1.19.6 and its source. opencode 2.x
(checked live with 2.5.1) is supported too; its differences are listed under "opencode 2.x" below.

## 1. Facts about opencode the design rests on

- `opencode run [message..] --format json` prints **JSONL**, one event per line, exit 0 on success,
  exit 1 on an `error` event. A piped stdin is read to its end and used as the message (appended to
  any message arguments); a TTY stdin is not read. *verified on 1.19.6*
- Events (all carry `type`, `timestamp`, `sessionID`; most carry `part`):
  - `step_start` — `part.messageID`.
  - `text` — `part.text`, `part.messageID`. **The answer is the text of the LAST assistant message
    only** (group `text` parts by `messageID`, take the last messageID that produced text). Concatenating
    every `text` event is wrong: a tool-using run yields `"I'll read the file first." + "42"`. *verified*
  - `tool_use` — `part.tool` (`read`, `write`, `edit`, `patch`, `bash`, `grep`, `glob`, `list`,
    `webfetch`, `task`, `todowrite`, …), `part.state.status` (`completed` | `error`),
    `part.state.input` (e.g. `filePath`, `command`, `pattern`), `part.state.error`, `part.state.title`.
  - `step_finish` — `part.reason` (`tool-calls` | `stop` | …), `part.tokens{total,input,output,reasoning,cache{read,write}}`, `part.cost` (USD, number).
  - `error` — `error.name`, `error.data.message`, `error.data.statusCode`.
  - Unknown event types must be ignored, never fatal.
- Flags of `opencode run`: `-m provider/model`, `--variant <effort>`, `--agent`, `-s <sessionID>`,
  `-c`, `--fork`, `--dir`, `--title`, `--file/-f`, `--auto`, `--pure` (no external plugins),
  `--attach <url>`. `-p` is `--password`, NOT prompt. Prompt is positional; pass it after `--`.
- **`--auto` absent does NOT mean read-only.** Without `--auto` the default agent still wrote a file
  and ran `touch` in a test. *verified* Read-only must be enforced by permission config.
- `OPENCODE_CONFIG_CONTENT` (env, JSON) is loaded *above* global, `OPENCODE_CONFIG`, and project
  `opencode.json` files; only MDM-managed settings outrank it. Permission rules are last-match-wins
  with deny evaluated first. *verified in packages/core/src/config.ts*
- With `{"permission":{"edit":"deny","bash":"deny"}}` the model is not even offered those tools. *verified*
- `opencode models` prints one `provider/model` per line. `opencode providers list` (alias `auth list`)
  shows credentials. Credentials live in `~/.local/share/opencode/auth.json` — never read it.
- Sessions persist; `opencode -s <id>` opens one in the TUI, `opencode run -s <id> msg` continues it.
- Install: `npm i -g opencode-ai` or `curl -fsSL https://opencode.ai/install | bash`.

## 2. Layout

```
plugins/relay/                  what Claude Code installs (nothing above it is shipped)
  .claude-plugin/plugin.json
  commands/*.md                    slash commands (thin: call the launcher)
  agents/*-rescue.md               forwarding subagents, one per engine
  skills/…                         runtime contract, result handling, prompting guide
  hooks/hooks.json                 SessionStart / SessionEnd / Stop
  prompts/*.md                     review, adversarial-review, stop-gate templates
  schemas/review-output.schema.json
  scripts/companion                POSIX launcher: finds or builds or downloads the binary
  companion/                       the Rust crate (inside the plugin dir so a plugin install can build it)
    Cargo.toml  src/…  tests/…
```

## 3. The binary: `relay-companion <subcommand> [args]`

Argument handling: slash commands pass `"$ARGUMENTS"` as ONE argv element. If argv after the
subcommand is exactly one element, split it shell-style (`shlex`); otherwise use argv as is.
A literal `--` ends options. Unknown `--flags` are an error with the usage line, not silently
part of the prompt — except for `ask`/`task`/`adversarial-review` where text after the first
positional is prompt text verbatim.

Global options on every subcommand: `--json` (machine output), `--cwd <dir>` / `-C`.

Exit codes: 0 ok; 1 runtime failure; 2 usage error; 3 opencode missing; 4 review verdict
`needs-attention` only when `--fail-on-findings` is passed.

### Subcommands

| sub | what |
|---|---|
| `setup [--enable-review-gate\|--disable-review-gate] [--default-model M] [--gate-model M] [--alias name=provider/model]… [--unalias name]` | report readiness; change config |
| `ask [--model M] [--effort E] [--file PATH]… <prompt>` | one-shot, read-only, **outside the repo** (temp dir) |
| `review [--base REF] [--scope auto\|working-tree\|branch] [--model M] [--effort E] [--background]` | balanced review of local git changes, read-only, structured |
| `adversarial-review [same] [focus…]` | challenge review, read-only, structured |
| `task [--write\|--read-only] [--worktree] [--resume-last\|--resume\|--session ID\|--fresh] [--fork] [--model M] [--effort E] [--agent A] [--background] [--prompt-file F] [prompt…]` | delegate work; stdin read if piped and no prompt |
| `task-worker --job-id ID` | internal: runs a queued background job |
| `task-resume-candidate` | JSON: is there a resumable session for this Claude session |
| `status [job-id] [--all] [--wait] [--timeout-ms N]` | jobs table / one job |
| `result [job-id]` | stored final output of a finished job |
| `cancel [job-id]` | kill a running job (process tree) |
| `models [filter]` | list models + configured aliases |
| `hook session-start\|session-end\|stop` | hook entry points, read hook JSON on stdin |

`--background` makes the companion enqueue a job and spawn a detached `task-worker`, printing the
job id at once. (Claude-side `run_in_background` is a separate mechanism the command docs may use.)

### Effort
`--effort` maps to `--variant`. Accept any non-empty string (providers differ); common values
`minimal low medium high max`.

### Model resolution (`model.rs`)
Order: explicit `--model` → (for gate: `gate_model`) → config `default_model` → none (opencode's
own configured default). A value containing `/` passes through untouched. Otherwise:
1. user alias from config;
2. list of `opencode models` (cached in state for 1 h; refresh on miss): exact match on the part after
   `/`; then unique substring match on the full id; several matches → error listing up to 10
   candidates and suggesting `--alias`. Never silently pick one of several.

## 4. Permission profiles (`permissions.rs`) — the safety core

Every opencode child gets `OPENCODE_CONFIG_CONTENT` set by us (merge: if the user's environment
already has `OPENCODE_CONFIG_CONTENT`, parse it and overlay our `permission` key on it; if it doesn't
parse, replace it).

- **ReadOnly** (ask, review, adversarial-review, stop gate, `task` without `--write`): define a
  throwaway primary agent with a random name per run (`occ-ro-<8 hex>`) and select it with
  `--agent <name>`:
  ```json
  {"agent":{"occ-ro-1a2b3c4d":{"mode":"primary","description":"relay-companion read-only",
    "permission":{"*":"deny","read":"allow","grep":"allow","glob":"allow","list":"allow",
      "external_directory":"deny"}}}}
  ```
  Why an agent and not top-level `permission`: top-level permission objects from all config layers are
  deep-merged as JSON before they become rules, so a user/project `{"bash":"allow"}` survives our
  `{"*":"deny"}` and bash runs (*verified*: write + bash executed). The agent allowlist held against
  `{"permission":"allow"}` globally and against a project file that redefines the same agent with
  `bash: allow` (*verified*). The random name stops a repo file from targeting it at all.
  Also keep top-level explicit denies as a second layer:
  `{"permission":{"bash":"deny","edit":"deny","webfetch":"deny","websearch":"deny","task":"deny","external_directory":"deny"}}`.
  No `--auto`. Also `--pure` (no external plugins) unless config `pure_readonly=false`.
  A user-requested `--agent` is ignored for ReadOnly runs (with a stderr note).
- **Write** (`task --write`): `{"permission":{"external_directory":"deny","edit":"allow","bash":"allow", "webfetch":"allow"}}` plus `--auto`.
  Writes stay inside the run directory.

Extra guard for ReadOnly runs inside the repo: snapshot `git status --porcelain=v1 -z` +
`git stash create`-free hash of tracked content (`git diff HEAD --binary | sha256`) before and after;
if anything changed, the result says so loudly (`WARNING: the read-only run changed files: …`) and the
job is marked `failed`. This turns "should be read-only" into "proven read-only for this run".

`ask` runs in a fresh temp dir (`tempfile::TempDir`, `--dir <tmp>`, cwd = tmp), env stripped of
`CLAUDE_PROJECT_DIR GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR`, plus ReadOnly profile;
`--file` paths are copied into the temp dir first (they are the only repo content it sees).

## 5. Running opencode (`opencode.rs`)

### opencode 2.x

The major version is read once per process from `opencode --version` (`1.19.6`, or `opencode v2.5.1`
from 2.x; unreadable counts as 1). What changed, *verified on 2.5.1*:

- A background service runs sessions by default. It does not see the client's
  `OPENCODE_CONFIG_CONTENT`, so the read-only agent "is not found". Every companion call to opencode 2
  passes `--standalone` (a private server for that process): `run`, `models` and `auth list`. Without it
  even `models` starts the service and leaves it running.
- `run` has no `--pure` (dropped), `--variant` (the effort rides on the model: `-m provider/model#high`;
  with no model the effort cannot be passed, and the companion says so) or `--dir` (the child's cwd is the
  directory, as with 1.x).
- `--log-level` takes lower case (`error`); with `--print-logs` the server still logs at INFO, so lines
  below WARN are not kept for error messages.
- `providers list` is gone: `auth list` prints `name  credential  source` columns.
- `run --archived` creates the session archived (`time.archived` set), hidden from opencode's session
  lists but still continued by `-s` (it stays archived). Used for ask, reviews and the stop gate, not for
  tasks, which the user may want to find again. `--fork` (also in 1.x) continues a copy of `-s <id>`:
  `task --fork` with `--resume-last`/`--session`.
- The JSON event stream is unchanged (`step_start`, `text`, `tool_use`, `step_finish`); an `error` event
  carries `error.message` (1.x: `error.data.message`).

`OPENCODE_BIN` env overrides the binary (tests use a fake). Build the command:
`opencode run --format json --print-logs --log-level ERROR [--pure] [-m M] [--variant E] [--agent A] [-s ID] [--auto] [--title T] --dir D`
with cwd = D, the prompt written to a piped stdin by its own thread, stdout piped, stderr piped (keep the
last 64 KiB in a ring buffer; at most its last 2 KiB become an error message). The prompt is never in
argv: an inline diff passes Windows' 32 767-character command line and Linux's 128 KiB per argument,
and argv is readable by every local user. opencode stays in the companion's process group, so a
Ctrl-C or a timeout signal sent to the group reaches it. On Windows, `opencode.exe` is looked up on
PATH, and an npm/pnpm `opencode.cmd` shim is followed to the `.exe` it launches: arguments to a `.cmd`
pass through `cmd.exe`.

stdout is read as bytes (a line that is not UTF-8 is converted lossily, not fatal); when it closes,
the run is still timed until opencode exits. Foreground progress is echoed to stderr only when it is a
terminal (or `RELAY_COMPANION_PROGRESS=1`): Claude Code reads stderr into its context.

Reader threads feed stdout lines and parsed stderr provider errors into one channel; the calling
thread consumes it and feeds each stdout line to `EventSink`:
- `session_id` (first seen), last assistant text (by messageID), list of tool calls
  `{tool, status, summary}` where summary = `title` or the key input (`filePath`, `command`, `pattern`),
  touched files (input `filePath`/`path` of `write`/`edit`/`patch` when completed), tokens & cost summed
  over `step_finish`, steps count, error message.
- Progress callback per event → job log line, e.g. `[12:03:04] read src/main.rs`, `bash: cargo test`,
  `step finished (tool-calls) 11k tok`.

Timeout: optional (none for task; the stop gate gets the hook's 900 s minus a 60 s margin, counted from
hook entry); on timeout kill the child tree and report. Quick probes (`--version`, `models`,
`providers list`) are bounded too, 30–60 s.

Provider stalls: when the model provider fails (spent quota, expired key, outage), `opencode run`
retries silently and emits **no JSON event** — the only trace is a `level=ERROR message="stream error"
error.error="…"` line in its log, hence `--print-logs --log-level ERROR`. Each such message is reported
once as `Progress::ProviderRetry` (job phase `provider-retry`); if there has been no progress for
`PROVIDER_STALL` (120 s) since the first error of the streak, the tree is killed and the run fails with
the provider's message. *verified on 1.19.6: an exhausted free quota otherwise hangs `run` forever.*
After any kill, stop waiting for EOF after 5 s (a stray pipe holder must not hang the companion).

Non-JSON lines on stdout are logged, not fatal. If the process exits non-zero with no `error` event,
use the stderr tail as the error.

## 6. Reviews (`review.rs`, `git.rs`)

Port the target selection of codex-plugin-cc `scripts/lib/git.mjs` exactly:
`--base REF` → branch mode; `--scope working-tree|branch|auto`; auto = working tree if dirty
(staged, unstaged or untracked) else branch vs detected default branch (`origin/HEAD`, then
main/master/trunk local or `origin/…`). Git is always run with argv, never a shell.

Context: inline the full diff when ≤ `max_inline_files` (default 12 — opencode models have big
contexts, codex used 2) and ≤ 256 KiB; else a summary (status, shortstat, changed files list) and the
guidance "inspect the diff yourself with read/grep tools" — note: bash (git) is denied in ReadOnly,
so the summary must list changed files with their paths so the model can `read` them. Untracked text
files ≤ 24 KiB are inlined; binaries/dirs/oversize skipped with a note.

**Secret redaction** (`secrets.rs`) on every prompt we send (ask prompt, review context, task prompt):
regex set for AWS `AKIA…`, GitHub `gh[pousr]_…`/`github_pat_…`, OpenAI `sk-…`/`sk-proj-…`, Anthropic
`sk-ant-…`, Google `AIza…`, Slack `xox[abpr]-…`, Stripe `sk_live_…`, private key blocks
`-----BEGIN … PRIVATE KEY-----…END`, JWT `eyJ…\.eyJ…\.…`, generic `(api[_-]?key|secret|token|password)\s*[:=]\s*['"]?[A-Za-z0-9_\-]{16,}`.
Replace the secret value with `[REDACTED:<kind>]`; report counts on stderr / in the result
(`2 secrets redacted before sending`). `--no-redact` disables.

Prompt: `prompts/review.md` or `prompts/adversarial-review.md` with `{{TARGET_LABEL}} {{USER_FOCUS}}
{{REVIEW_COLLECTION_GUIDANCE}} {{REVIEW_INPUT}} {{SCHEMA}}` (templates read from
`$CLAUDE_PLUGIN_ROOT/prompts` or `<exe>/../../prompts` fallbacks; compiled-in copies via
`include_str!` as the last fallback so the binary works standalone).

Output: the model must answer with JSON for `schemas/review-output.schema.json`
(verdict approve|needs-attention, summary, findings[severity,title,body,file,line_start,line_end,
confidence,recommendation], next_steps). Extraction: strip ``` fences, take the outermost `{…}`,
serde-deserialize, then validate (enums, line_start ≥ 1, line_end ≥ line_start, 0 ≤ confidence ≤ 1).
**On failure, repair once**: continue the same session (`-s <id>`, same profile) with
"Your previous answer was not valid JSON for the schema: <error>. Reply with only the corrected JSON."
If still invalid, render the raw text plus the parse error (job still `completed`, flagged).

Rendering (markdown): header `## opencode review — <target>` + model + verdict badge, summary,
findings sorted by severity (critical→low) then confidence desc as
`### [HIGH] title — path:start-end (confidence 0.8)` + body + `Recommendation: …`, then next steps,
then footer `tokens 12.3k · $0.004 · session ses_… · continue: opencode -s ses_…`.

## 7. Jobs and state (`state.rs`, `jobs.rs`)

State dir: `$CLAUDE_PLUGIN_DATA/state/<slug>-<sha256(realpath(workspace))[..16]>/`, fallback
`<tmp>/relay-companion/…`. Workspace root = `git rev-parse --show-toplevel` or cwd.
`state.json` = `{version:1, config:{…}, jobs:[JobSummary]}`; `jobs/<id>.json` full record; `jobs/<id>.log`.

Model preferences (`default_model`, `gate_model`, `aliases`, `models_cache`) are the user's, not the
workspace's: they live in `$CLAUDE_PLUGIN_DATA/config.json` (own lock `config.lock`, always taken after
a workspace lock) and are overlaid onto `config` by `Store::load`. A write changes only the preferences
`f` changed, so concurrent edits from other workspaces survive. While that file does not exist, the one
of the plugin's former name (`../opencode-limeflash-opencode/config.json`) is read instead. A workspace `state.json` from before the
split still supplies them until the user-wide file exists, and migrates on its first write.
`stop_review_gate` and `pure_readonly` stay per workspace. Listing order is newest *created* first; a
dead worker's `completed_at` is its last write, not the time the sweep noticed.

**Locking**: every read-modify-write of `state.json` holds an exclusive advisory lock on
`state.lock` (`fs4`), and writes go to a temp file + rename (atomic). Codex has neither.

Job record: id (`<kind>-<base36 time>-<6 random>`), kind (`ask|review|adversarial-review|task|stop-gate`),
title, summary (first 96 chars), status (`queued|running|completed|failed|cancelled`), phase,
session_id (Claude, from `RELAY_COMPANION_SESSION_ID`), opencode_session, model, write, worktree,
pid, log_file, created/started/updated/completed (RFC3339), tokens, cost, touched_files,
error, request (for workers), result {rendered, raw, parsed?}. Keep newest 50; prune deletes files of
dropped jobs.

**Liveness**: when listing, a `running`/`queued` job whose pid is not alive (unix `kill(pid,0)`,
windows `OpenProcess`) and whose record wasn't finalised becomes `failed` with "worker exited
unexpectedly" (codex leaves such jobs "running" forever).

Background: spawn `current_exe() task-worker --job-id ID --cwd WS` detached
(unix: `setsid` via `pre_exec`, stdio null; windows: `DETACHED_PROCESS|CREATE_NEW_PROCESS_GROUP`),
record its pid. The worker runs opencode in its own process group.

Cancel: mark cancelled under the state lock, only if the job is still active (a job that completed
meanwhile is left alone and reported as not running); a worker that finds its job cancelled before it
started does not run. Then, if the pid still runs one of our programs (command line or image name
mentions opencode or the companion's own file name), SIGTERM its tree, wait 3 s, SIGKILL; windows
`taskkill /PID n /T /F`. `session-end` cancels the session's jobs in parallel (its hook has 10 s).

`status` (no id): markdown table — id, kind, status, phase, elapsed, model, tokens/cost, summary — for
jobs of the current Claude session (all with `--all`), plus review-gate on/off. With id: full detail
+ last 20 log lines. `--wait`: poll every 1 s until terminal or timeout (default 240 s).
`result`: rendered result + touched files + `continue in opencode: opencode -s <id>` +
`resume here: /relay:opencode --resume`.

Resume: `--resume-last`/`--resume` picks the newest finished `task` of this Claude session with an
opencode_session (refuse if a task is still running); `--session ID` explicit.

## 8. `task --worktree` (isolation — beyond codex)

Requires git and `--write`. The base is a snapshot of the working tree, so opencode sees exactly what the
user sees: in a scratch index (`GIT_INDEX_FILE`) `read-tree HEAD`, `add -A` (honours `.gitignore`),
`write-tree`; if that equals `HEAD^{tree}` the base is `HEAD`, else `commit-tree` on top of `HEAD` (no
parent on an unborn branch). The user's index, files and refs are untouched. Then
`git worktree add -b relay/<job-id> <state>/worktrees/<job-id> <base>`, run opencode there, and
report the branch, the `--stat`, and how to take it: from a snapshot
`git diff --binary <base> relay/<job-id> | git apply` (only the task's edits); from a clean `HEAD`
also `merge` / `cherry-pick`; and `worktree remove --force` + `branch -D` to drop it. When opencode
changed nothing, the worktree and branch are removed automatically. Changes are auto-committed in the worktree branch
(`git add -A && git commit -m "<engine>: <summary>"`) so they survive worktree removal.

## 9. Hooks (`hook.rs`)

- `session-start`: append `export RELAY_COMPANION_SESSION_ID=…` (and `CLAUDE_PLUGIN_DATA`) to
  `$CLAUDE_ENV_FILE`, shell-quoted. Never fail the session: errors → stderr, exit 0.
- `session-end`: cancel this session's running jobs (process trees), keep finished ones (results stay
  readable). Exit 0 always.
- `stop`: if `config.stop_review_gate` is off → print note about running jobs (stderr) and exit 0.
  Otherwise if `stop_hook_active` in input is true → exit 0 (no loops). Run a ReadOnly opencode turn in
  the repo with `prompts/stop-review-gate.md` (`{{CLAUDE_RESPONSE_BLOCK}}` from
  `last_assistant_message`) plus the working-tree diff as context, timeout 900 s. First line `ALLOW:` →
  exit 0; `BLOCK: reason` → print `{"decision":"block","reason":"opencode stop-gate: reason"}`; anything
  else / failure → do not block, print a stderr note (a broken gate must not trap the user — codex
  blocks on failure, which strands sessions).
  Skip the gate when the working tree has no changes since the session start snapshot... simpler:
  skip when `git status --porcelain` is empty (nothing to review).

## 10. `setup`

JSON/markdown report: opencode found? path, `--version`; node/npm present (for install); providers
(`opencode providers list` output, names only — strip anything that looks like a key); configured
default model and aliases; gate on/off; actions taken; next steps (install command, `!opencode auth
login`, set a default model). `ready` = opencode present and ≥1 provider.

## 11. The Codex engine (`codex.rs`)

`--engine codex` on `ask`, `review`, `adversarial-review`, `task`; `image` always uses it. The engine is
stored on the request and the job (absent = opencode). Everything around the run is shared.

**`codex exec --json`, not `app-server`.** The app server is marked experimental and is one long-lived
process for all threads; a job here is one process that can be timed, killed and reported alone. `exec`
has `resume`, `fork` and an event at the start and the end of each command. What it lacks is a command's
output while it runs, which only the app server streams.

Verified with codex-cli 0.180.0 (Windows on CI, `windows.sandbox = "unelevated"`):

- `TEMP`/`TMP` of the process become writable roots, with rights granted on the whole tree. Hence
  `TempRoot`: one persistent directory per workspace. Every run holds a shared lock on `codex-tmp.lock`;
  emptying it needs the exclusive lock.
- Labels live in `$CODEX_HOME/cap_sid`, written without a lock. Four commands started together in a new
  folder lost writes in 4 of 10 runs, on a small and on a large project, and Codex still exited with 0.
  After `codex sandbox -P :workspace … cmd /c "exit 0"` alone: 0 of 10. Preparation now creates a
  probe directory to check that the sandbox can write; it runs one at a time (`codex-sandbox.lock`).
  The companion removes the probe and never writes `cap_sid`.
- Without `windows.sandbox` a `workspace-write` run is read-only, again with exit 0. The setting is
  passed on every run, and a write run whose edits were refused for that reason fails.
- Commands print in the code page of the console Codex runs in. A hidden console has the OEM one, where
  Cyrillic output turns into `?`. So Codex is started by `relay-companion codex-host <codex> …`, which
  sets its own hidden console to UTF-8 first (`chcp 65001`).
- `exec resume` and `exec fork` have no `--sandbox`; `-c sandbox_mode="…"` does the same.
- `--add-dir` exists on `exec` only; `-c sandbox_workspace_write.writable_roots=[…]` works on all three.
  `codex sandbox -P :workspace` ignores that setting, so with extra folders the preparing command runs
  under `sandbox_mode="workspace-write"` instead.
- There is no switch for all MCP servers. `mcp_servers={}` is merged and changes nothing, and
  `enabled=false` alone stops Codex from starting when a plugin brings the server. `--no-mcp` lists the
  servers and gives each a dummy transport with `enabled=false`; if listing fails, the run does not start.
- `turn.completed` counts the whole thread, so a resumed run's total includes the earlier ones.
- `transfer` is the one use of `codex app-server`: only its `externalAgentConfig/import` can import a
  Claude session. The report names the new thread; for a session that has not changed since the last
  import it is empty, and the id is in `$CODEX_HOME/external_agent_session_imports.json`.
- An image is stored as `$CODEX_HOME/generated_images/<thread id>/*.png`.

`.github/scripts/codex-sandbox-e2e.py` checks the sandbox part with the real CLI and a mock model.

## 12. Quality bar

- Rust 2021, MSRV 1.80, `#![forbid(unsafe_code)]` except the tiny unix `setsid`/`kill` shim (use the
  `nix` crate or `libc` in one module with a SAFETY comment).
- Deps (keep small): serde, serde_json, anyhow, thiserror, shlex, regex, sha2, hex, fs4, tempfile,
  time (formatting), rand (or getrandom), libc (unix) / windows-sys (windows). No async runtime, no clap
  (hand-written parser matching the codex flag grammar, with good errors).
- `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test` all clean.
- `src/verify` (tests only) goes beyond examples. Two small models explore every order of steps, with a
  crash between any two: the life of a background job (launcher, two workers, `cancel`, the sweep, reused
  pids) and three Codex runs sharing a temp directory. The decisions in them are the functions the
  program itself uses, so keep those free of I/O. Each model is also run with a safeguard removed and
  must notice. Random-input rules (`proptest`) cover quoting, redaction, merging settings and choosing
  processes to stop. Not covered: more processes than modelled, and what the system does with locks.
- Tests: unit tests for arg splitting, event parsing (fixtures in `tests/fixtures/*.jsonl` recorded
  from real opencode), last-message extraction, JSON extraction/validation, redaction, model resolution,
  state locking/pruning/liveness, permission JSON merge. Integration tests with a fake opencode
  (the `fake-opencode` test binary, `tests/support/fake_opencode.rs`, selected by `OPENCODE_BIN`, behaviour picked by env; runs on every OS) covering ask,
  review (valid JSON, invalid-then-repaired, invalid twice), task foreground/background/status/result/
  cancel, resume, worktree, stop hook allow/block/failure, read-only violation detection.
