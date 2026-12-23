<div align="center">

# opencode for Claude Code

**Get a second opinion from any model, without leaving Claude Code.**

Ask [opencode](https://opencode.ai) questions, have it review your diff, or hand it a whole task.
It can run read-only, in place, or in an isolated git worktree, on any provider and model opencode
supports.

[![CI](https://github.com/limeflash/opencode-plugin-cc/actions/workflows/ci.yml/badge.svg)](https://github.com/limeflash/opencode-plugin-cc/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/limeflash/opencode-plugin-cc?include_prereleases&sort=semver)](https://github.com/limeflash/opencode-plugin-cc/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust 1.89+](https://img.shields.io/badge/rust-1.89%2B-orange.svg)](plugins/opencode/companion/Cargo.toml)
![Platforms](https://img.shields.io/badge/platforms-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey.svg)

[Quick start](#quick-start) · [Commands](#commands) · [How it works](#how-it-works) ·
[Security](#security-model) · [Troubleshooting](#troubleshooting) · [Changelog](CHANGELOG.md)

</div>

---

## Why

- **Any model.** You can pick a different provider and model on every call. Aliases (`fast`, `glm`, …)
  and fuzzy names (`pickle`) mean you never type a full model id twice.
- **Reviews you can act on.** Each finding has a severity, `file:line`, confidence and a concrete
  recommendation. The output is validated against a schema, not free text.
- **Safe by construction.** Read-only runs get a tool allowlist that a hostile project config cannot
  widen. Every prompt has secrets redacted before it is sent. Write tasks can run in a separate worktree.
- **Built for long jobs.** Jobs run in the background with `/opencode:status`, `/opencode:result` and
  `/opencode:cancel`. Status shows tokens and cost per job. A run that stalls on a provider error stops
  with the reason instead of hanging.
- **One native binary.** A small Rust companion with no Node runtime. It is downloaded and verified
  automatically.

## Quick start

1. **Install opencode** (1.x or 2.x; the plugin detects which) and sign in to a provider:

   ```bash
   npm i -g opencode-ai
   ```

   ```bash
   opencode auth login
   ```

2. **Add the plugin** in Claude Code:

   ```
   /plugin marketplace add limeflash/opencode-plugin-cc
   /plugin install opencode@limeflash-opencode
   ```

3. **Check the setup and pick a default model:**

   ```
   /opencode:setup --default-model opencode/big-pickle
   ```

That's it. Try it:

```
/opencode:review
/opencode:ask what are the trade-offs of optimistic locking?
/opencode:rescue --worktree fix the flaky test in tests/api.rs
```

> [!NOTE]
> On first use the plugin downloads a prebuilt companion binary for your platform and checks its
> SHA-256. Supported platforms:
> - macOS (arm64, x86_64)
> - Linux (x86_64, arm64)
> - Windows (x86_64)
>
> If there is no prebuilt binary for your platform, it builds one with `cargo` (Rust 1.89+). You need
> Git for reviews and worktrees.

## Install in Codex

```
codex plugin marketplace add limeflash/opencode-plugin-cc
codex plugin add opencode@limeflash-opencode
```

In Codex the commands are skills: `$opencode-review`, `$opencode-rescue`, `$opencode-ask`, `$opencode-status`, and so on. Codex asks to run them outside its sandbox because opencode needs the network; the stop-time review gate and session tracking are Claude Code only.

## Commands

| Command | What it does |
|---|---|
| **`/opencode:review`** | Reviews your local changes. Returns structured findings: severity, `file:line`, confidence, recommendation. |
| **`/opencode:adversarial-review`** `[focus]` | Challenges the approach, design choices and assumptions, not only the lines. |
| **`/opencode:rescue`** `<task>` | Delegates an investigation or a fix. Writes in place by default. `--read-only` forbids writes; `--worktree` writes on a separate branch. |
| **`/opencode:codex`** `<task>` | The same with the Codex CLI. See [Codex as a second engine](#codex-as-a-second-engine). |
| **`/opencode:image`** `<what to draw>` | Makes or edits a picture with ChatGPT's image generation, through Codex. |
| **`/opencode:ask`** `<question>` | One-shot question in a throwaway directory, outside your repo. Attach files with `--file`. |
| **`/opencode:status`** `[id]` | Running and recent jobs: phase, elapsed time, model, tokens, cost. |
| **`/opencode:result`** `[id]` | The stored output of a finished job. |
| **`/opencode:cancel`** `[id]` | Stops a background job and its whole process tree. |
| **`/opencode:models`** `[filter]` | Models opencode can use, plus your aliases and default. |
| **`/opencode:setup`** | Health check, default model, aliases, stop-time review gate. |

<details>
<summary><b>Common flags</b></summary>

| Flag | Applies to | Meaning |
|---|---|---|
| `--model <m>` | all runs | `provider/model`, an alias, or a unique fragment of a model name |
| `--effort <variant>` | ask, review, rescue | provider reasoning-effort variant |
| `--background` / `--wait` | review, adversarial-review, rescue | run detached and check `/opencode:status`, or block until done |
| `--engine codex` | ask, reviews | use the Codex CLI instead of opencode |
| `--base <ref>`, `--scope auto\|working-tree\|branch` | reviews | what to review; `auto` picks uncommitted changes, else the branch against its base |
| `--resume` / `--fresh` | rescue | continue the last opencode session of this Claude session, or start over |
| `--fork` | rescue | continue a copy of the last session (try another way; the original stays as it was) |
| `--worktree` | rescue | isolate the change on branch `opencode/<job-id>` |
| `--file <path>` | ask | copy a file into the sandbox for opencode to read |

</details>

### Models and aliases

```
/opencode:setup --alias fast=opencode/deepseek-v4.1-flash-free --alias glm=zai-coding-plan/glm-5.2
/opencode:review --model fast
/opencode:models deepseek
```

The default model, gate model and aliases belong to **you, not the repository**. Set them once and they
apply in every project. For example, to make DeepSeek V4.1 Flash the default under a short name:
`/opencode:setup --alias ds=opencode/deepseek-v4.1-flash-free --default-model ds`, then
`--model ds` works in every command.

To review a branch that lives in another worktree, point the review there:
`/opencode:review --cwd <path to the worktree> --base origin/main`.

The rescue subagent itself (the thin Claude wrapper that forwards the task) runs on Haiku, which is
enough for forwarding. To run it on another Claude model, set `CLAUDE_CODE_SUBAGENT_MODEL_FORCE` in
your Claude Code settings. That forces one model for all subagents. A plain
`CLAUDE_CODE_SUBAGENT_MODEL` does not override a subagent's own `model:` line. This does not change
the opencode model doing the work.

### Codex as a second engine

Needs the [Codex CLI](https://github.com/openai/codex) (`npm i -g @openai/codex`, then `codex login`).
Jobs, status, results, cancelling, `--resume`, `--fork` and `--worktree` work the same way.

```
/opencode:codex fix the failing test in parser_test.go
/opencode:codex --effort medium --worktree add pagination to the orders API
/opencode:review --engine codex --base main
/opencode:image --out assets/logo.png a flat green lime on white
```

- **Model and effort are always explicit:** `gpt-6.1-terra` with `low`, unless the run or
  `/opencode:setup --codex-model … --codex-effort …` says otherwise. A Sol model has to be named in the
  run itself. After a failure the model is not changed; the error says which one failed.
- **Sandbox:** `read-only`, or `workspace-write` for write tasks. Never `danger-full-access`.
- **Its own temp directory.** Codex's Windows sandbox grants rights on the workspace and on all of
  `TEMP`, file by file, which takes minutes when `TEMP` is large. Each workspace has one small temp
  directory for Codex, emptied only when none of its Codex jobs is running.
- **Windows: the sandbox is prepared first.** Commands that start in parallel in a new folder overwrite
  each other's rights ([#67602](https://github.com/openai/codex/issues/67602),
  [#64271](https://github.com/openai/codex/issues/64271)): in our measurements 4 of 10 runs lost
  writes, and none after one command had run alone. The first time in a large folder takes longer.
- **Hung commands.** When a command gives no result for 10 minutes and nothing else happens, the run is
  stopped with the reason. Change the limit with `--command-timeout <seconds>` or
  `/opencode:setup --codex-command-timeout <seconds>`. Only the run's own processes are stopped.
- **Go and other tools.** The sandbox has no network. `GOPROXY=off` is the default, so a missing
  toolchain or module is an error at once instead of a wait; everything already downloaded works. Set
  your own with `--env NAME=VALUE` or, for every run, `/opencode:setup --codex-env NAME=VALUE`. Do not
  put secrets there: they are stored in plain text.

### Stop-time review gate

```
/opencode:setup --enable-review-gate
```

When Claude ends a turn that left uncommitted changes in this repository, opencode reviews that turn.
If it finds a real problem, it blocks the stop and gives the reason, so Claude fixes it first.

The gate fails open. If opencode is missing, times out or its provider is down, the stop goes through
with a note on stderr.

## How it works

```mermaid
flowchart LR
    CC["Claude Code<br/>/opencode:* commands, hooks"] -->|args| C["opencode-companion<br/>(Rust)"]
    C -->|"redacted prompt<br/>permission profile"| O["opencode run<br/>--format json"]
    O -->|JSONL events| C
    O -.->|error log| C
    C -->|"answer · findings · job state"| CC
    C --- S[("plugin data<br/>config · jobs · worktrees")]
```

The companion turns each command into an `opencode run` with a permission profile and a secret-redacted
prompt. It then reads opencode's event stream to track progress, tokens and cost, and takes the final
answer from it. Jobs are stored per repository and written under a lock, so hooks, background workers
and commands can run at the same time.

It works with opencode 1.x and 2.x and picks the right flags for each. With 2.x every run gets its own
private server (`--standalone`): the shared background service would not apply the companion's
permission profile, and the plugin never starts that service or leaves it running. Throwaway runs (ask,
reviews, the stop gate) are created archived, so they stay out of opencode's session list; they can still
be continued with `opencode -s <id>`.

## Security model

There is no OS sandbox. The guarantees are only as strong as opencode's own permission system,
so they are stated exactly.

<details open>
<summary><b>What each run is allowed to do</b></summary>

- **Read-only runs** (ask, reviews, the gate, `rescue --read-only`) get a generated opencode agent with
  a tool allowlist: `read`, `grep`, `glob`, `list`. Everything else is `deny`, including
  `external_directory`.
  - The allowlist is injected via `OPENCODE_CONFIG_CONTENT`, which outranks user and project config.
  - It was tested against hostile configs, including a project `opencode.json` that grants `bash` or
    redefines the agent.
  - A plain top-level `permission` deny would **not** be enough: opencode deep-merges it with a
    project's `allow`.
- **Read-only runs are double-checked.** The working tree is fingerprinted before and after. If anything
  changed, the result carries a warning listing the changed paths.
- **Write runs** (`rescue` by default) use `--auto`, with edits and bash allowed and
  `external_directory` denied.
- **`--worktree`** runs on branch `opencode/<job-id>` in a separate worktree.
  - It starts from a snapshot of your working tree: uncommitted and untracked files are included,
    ignored files are not. Your index, files and refs are never touched.
  - You get the exact command to apply opencode's edits. If nothing changed, the worktree and branch
    are removed.

</details>

<details>
<summary><b>Secret redaction</b></summary>

Before every prompt is sent (diffs, task text, and the Claude message given to the gate), the companion
redacts:
- private keys;
- AWS, GitHub, Anthropic, OpenAI, Google, Slack and Stripe keys;
- JWTs;
- `SECRET=…` / `password = "…"`-style assignments.

The output says how many secrets were redacted and of which kinds. Files that opencode opens itself with
its `read` tool are not redacted.

</details>

<details>
<summary><b>Process control</b></summary>

opencode runs in its own process group. Cancel and timeouts kill the whole tree, including grandchildren
that left the group. A pid is only signalled if it still looks like opencode, which guards against pid
reuse.

</details>

## Compared with openai/codex-plugin-cc

This plugin keeps codex-plugin-cc's command set, review schema, prompts and companion-plus-subagent
design. The table shows what it adds.

| | codex-plugin-cc | **this plugin** |
|---|:---:|:---:|
| Reviews, adversarial reviews, rescue, background jobs | ✅ | ✅ |
| Stop-time review gate | ✅ | ✅ |
| Any provider and model, aliases, fuzzy names | — | ✅ |
| Write tasks in an isolated worktree (with uncommitted work) | — | ✅ |
| Secret redaction of everything sent | — | ✅ |
| Tokens and cost per job | — | ✅ |
| Provider stall detection | — | ✅ |
| Codex on Windows without the shared `TEMP`, hung-command detection | — | ✅ |
| Image generation through ChatGPT | — | ✅ |
| Move a Claude session into Codex (`transfer`) | ✅ | — |
| Dead workers marked failed instead of "running" forever | — | ✅ |
| Runtime | Node | single Rust binary |

## Troubleshooting

<details>
<summary><b>"A command gave no result for …s, so this Codex run was stopped"</b></summary>

The error names the command. If it is just slow, raise the limit with `--command-timeout`. If it waits
for the network, it cannot finish in the sandbox: download what it needs first, outside Codex. The
session is kept, so `/opencode:codex --resume` continues it.

</details>

<details>
<summary><b>A run says "The model provider keeps failing …"</b></summary>

opencode retries provider errors silently: spent quota, expired key, outage. The companion shows the
error as it happens and stops after 2 minutes with no progress. To fix it, check the provider with
`opencode auth list` (`opencode providers list` on 1.x), or use another model (`--model`, `/opencode:setup --default-model`).

</details>

<details>
<summary><b>opencode uses a model I did not choose</b></summary>

If you have set no default model, opencode uses its own default from `~/.config/opencode`. Run
`/opencode:setup --default-model <provider/model>`. `/opencode:models` lists what is available.

</details>

<details>
<summary><b>Windows: Bash refuses to run ("the shell on Windows accepts", <code>CLAUDE_ENV_FILE</code>)</b></summary>

Claude Code runs every `SessionStart` hook's environment file before each Bash command. On Windows a
plugin that appends to that file on every resume, `/clear` and compaction eventually makes the command
longer than Windows allows, and Bash stops working for the whole session. Since 0.2.4 this plugin
rewrites its file instead of appending to it, but another plugin can still cause it.

The plugin then falls back to PowerShell. Its commands and the rescue subagent run
`scripts/companion.ps1`, the same launcher for Windows PowerShell 5.1 and PowerShell 7. It shares the
cached binary with the Bash launcher. Its hooks (session tracking, the stop-time review gate) still
need Git Bash. To clear the error itself, start a new session, or remove the long
`sessionstart-hook-*.sh` file of the plugin that grows it.

If PowerShell does not get the hook's session id, the plugin cannot tell this Claude session's jobs
apart. `/opencode:status` then lists every job in the repository, and `--resume` continues the newest one.

</details>

<details>
<summary><b>"opencode not found"</b></summary>

Install opencode with `npm i -g opencode-ai` and make sure it is on `PATH`. Alternatively, point
`OPENCODE_BIN` at the executable.

</details>

<details>
<summary><b>Where is my data?</b></summary>

| Path under `$CLAUDE_PLUGIN_DATA` | Contents |
|---|---|
| `config.json` | default model, gate model, aliases, model-list cache, Codex settings |
| `state/<repo>-<hash>/state.json` | review-gate switch, job summaries |
| `state/<repo>-<hash>/jobs/` | full job records and progress logs |
| `state/<repo>-<hash>/worktrees/` | `--worktree` checkouts |
| `state/<repo>-<hash>/codex-tmp/` | Codex's temp directory on Windows (elsewhere `codex-<hash>` in the system temp) |
| `bin/<version>/` | the companion binary |

</details>

<details>
<summary><b>I want to watch a run's progress</b></summary>

`/opencode:status <id>` shows the phase and the last log lines of any job. A foreground run prints its
progress only to a terminal, so it does not fill Claude's context. To see it anyway, set
`OPENCODE_COMPANION_PROGRESS=1`.

</details>

## Development

```bash
cd plugins/opencode/companion
cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo test
```

The crate lives in [`plugins/opencode/companion`](plugins/opencode/companion):
- no `unsafe`;
- unit tests per module;
- integration tests that drive the real binary against a scripted fake opencode.

Set `OPENCODE_COMPANION_BIN` to use your local build. CI runs on Linux, macOS and Windows, and a `v*` tag
publishes release binaries for every platform.

See [DESIGN.md](DESIGN.md) for the full specification and the verified opencode behaviour it relies on,
and [CONTRIBUTING.md](CONTRIBUTING.md) to get started.

## Credits

The review schema, prompts and command design are adapted from
[openai/codex-plugin-cc](https://github.com/openai/codex-plugin-cc) (Apache-2.0, see [NOTICE](NOTICE)).
Built on [opencode](https://github.com/anomalyco/opencode). Released under the [MIT license](LICENSE).
