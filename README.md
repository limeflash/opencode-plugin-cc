<div align="center">

<p><img src="assets/cover.webp" width="100%" alt="relay: hand work from Claude Code to other coding agents"></p>

[![CI](https://img.shields.io/github/actions/workflow/status/limeflash/relay-cc/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/limeflash/relay-cc/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/limeflash/relay-cc?style=flat-square&color=D96433)](https://github.com/limeflash/relay-cc/releases)
![Platforms](https://img.shields.io/badge/macOS%20%C2%B7%20Linux%20%C2%B7%20Windows-1F5C5E?style=flat-square)
[![License: MIT](https://img.shields.io/badge/license-MIT-1F5C5E?style=flat-square)](LICENSE)

**[Quick start](#quick-start)** · **[Commands](#commands)** · **[Codex](#codex-as-a-second-engine)** ·
**[How it works](#how-it-works)** · **[Security](#security-model)** · **[Troubleshooting](#troubleshooting)**

</div>

Stay in Claude Code and give a question, a review or a whole task to another agent. The work runs as a
tracked job, in the background if you like, and the answer comes back into your session.

```
/relay:review                                          a second opinion on your diff
/relay:codex fix the failing test in parser_test.go    a task for Codex
/relay:opencode --worktree try the new parser          a task on its own branch
/relay:image --out logo.png a flat green lime          a picture from ChatGPT
```

| Engine | Models | Sign-in |
|---|---|---|
| [**opencode**](https://opencode.ai) | any of its 75+ providers, local models too | your provider accounts |
| [**OpenAI Codex**](https://github.com/openai/codex) | GPT, image generation | your ChatGPT account |

One of them is enough.

<sub>Formerly `opencode-plugin-cc`. [How to move](#moving-from-opencode-plugin-cc).</sub>

## Why

| You get | Because |
|---|---|
| **Any model** | Pick a provider and model on every call. Aliases (`fast`, `glm`) and fuzzy names (`pickle`) save you from typing full model ids. |
| **Reviews you can act on** | Each finding has a severity, `file:line`, confidence and a recommendation, checked against a schema. |
| **Safe by construction** | Read-only runs cannot be widened by a hostile project config. Secrets are redacted from every prompt. Write tasks can run in a separate worktree. |
| **Built for long jobs** | Status with tokens and cost, results, cancelling, resuming. A run that stalls stops and says why. |
| **Works on Windows** | Codex's sandbox is prepared first and gets its own temp folder, so parallel commands keep their write access. |
| **One native binary** | A small Rust companion, no Node runtime. Downloaded and verified automatically. |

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
   /plugin marketplace add limeflash/relay-cc
   /plugin install relay@limeflash
   ```

3. **Check the setup and pick a default model:**

   ```
   /relay:setup --default-model opencode/big-pickle
   ```

That's it. Try it:

```
/relay:review
/relay:ask what are the trade-offs of optimistic locking?
/relay:opencode --worktree fix the flaky test in tests/api.rs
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

> [!TIP]
> Only want Codex? Skip opencode: see [Codex as a second engine](#codex-as-a-second-engine).

## Install in Codex

```
codex plugin marketplace add limeflash/relay-cc
codex plugin add relay@limeflash
```

In Codex the commands are skills: `$opencode-review`, `$opencode-rescue`, `$opencode-ask`, `$opencode-status`, and so on. Codex asks to run them outside its sandbox because opencode needs the network; the stop-time review gate and session tracking are Claude Code only.

## Commands

| Command | What it does |
|---|---|
| **`/relay:review`** | Reviews your local changes. Returns structured findings: severity, `file:line`, confidence, recommendation. |
| **`/relay:adversarial-review`** `[focus]` | Challenges the approach, design choices and assumptions, not only the lines. |
| **`/relay:opencode`** `<task>` | Delegates an investigation or a fix. Writes in place by default. `--read-only` forbids writes; `--worktree` writes on a separate branch. |
| **`/relay:codex`** `<task>` | The same with the Codex CLI. See [Codex as a second engine](#codex-as-a-second-engine). |
| **`/relay:image`** `<what to draw>` | Makes or edits a picture with ChatGPT's image generation, through Codex. |
| **`/relay:ask`** `<question>` | One-shot question in a throwaway directory, outside your repo. Attach files with `--file`. |
| **`/relay:status`** `[id]` | Running and recent jobs: phase, elapsed time, model, tokens, cost. |
| **`/relay:result`** `[id]` | The stored output of a finished job. |
| **`/relay:cancel`** `[id]` | Stops a background job and its whole process tree. |
| **`/relay:transfer`** | Copies this Claude session into a Codex thread, to go on with `codex resume`. Warns if it contains keys: Codex reads the file as it is. |
| **`/relay:models`** `[filter]` | Models opencode can use, plus your aliases and default. |
| **`/relay:setup`** | Health check, default model, aliases, stop-time review gate. |

<details>
<summary><b>Common flags</b></summary>

| Flag | Applies to | Meaning |
|---|---|---|
| `--model <m>` | all runs | `provider/model`, an alias, or a unique fragment of a model name |
| `--effort <variant>` | ask, review, tasks | provider reasoning-effort variant |
| `--background` / `--wait` | reviews, tasks | run detached and check `/relay:status`, or block until done |
| `--engine codex` | ask, reviews | use the Codex CLI instead of opencode |
| `--base <ref>`, `--scope auto\|working-tree\|branch` | reviews | what to review; `auto` picks uncommitted changes, else the branch against its base |
| `--resume` / `--fresh` | tasks | continue the engine's last session of this Claude session, or start over |
| `--fork` | tasks | continue a copy of the last session (try another way; the original stays as it was) |
| `--worktree` | tasks | isolate the change on branch `relay/<job-id>` |
| `--file <path>` | ask | copy a file into the sandbox for opencode to read |

</details>

### Models and aliases

```
/relay:setup --alias fast=opencode/deepseek-v4.1-flash-free --alias glm=zai-coding-plan/glm-5.2
/relay:review --model fast
/relay:models deepseek
```

The default model, gate model and aliases belong to **you, not the repository**. Set them once and they
apply in every project. For example, to make DeepSeek V4.1 Flash the default under a short name:
`/relay:setup --alias ds=opencode/deepseek-v4.1-flash-free --default-model ds`, then
`--model ds` works in every command.

To review a branch that lives in another worktree, point the review there:
`/relay:review --cwd <path to the worktree> --base origin/main`.

The subagents themselves (thin Claude wrappers that forward a task) run on Haiku, which is
enough for forwarding. To run it on another Claude model, set `CLAUDE_CODE_SUBAGENT_MODEL_FORCE` in
your Claude Code settings. That forces one model for all subagents. A plain
`CLAUDE_CODE_SUBAGENT_MODEL` does not override a subagent's own `model:` line. This does not change
the model doing the work.

### Codex as a second engine

Needs the [Codex CLI](https://github.com/openai/codex) (`npm i -g @openai/codex`, then `codex login`).
Jobs, status, results, cancelling, `--resume`, `--fork` and `--worktree` work the same way.

```
/relay:codex fix the failing test in parser_test.go
/relay:codex --effort medium --worktree add pagination to the orders API
/relay:review --engine codex --base main
/relay:image --out assets/logo.png a flat green lime on white
```

- **Model and effort are always explicit:** `gpt-6.1-terra` with `low`, unless the run or
  `/relay:setup --codex-model … --codex-effort …` says otherwise. A Sol model has to be named in the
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
  `/relay:setup --codex-command-timeout <seconds>`. Only the run's own processes are stopped.
- **Another folder.** A write task may change only its workspace. `--add-dir <folder>` opens one more
  for that run (repeat it for several). A folder that contains `TEMP`, Codex's own settings or the
  plugin's data is refused. Changes made there are not in the list of changed files.
- **MCP servers.** Codex starts the ones from its own settings, and they work outside the sandbox.
  `--no-mcp` runs a task without them and without ChatGPT connectors.
- **Go and other tools.** The sandbox has no network. `GOPROXY=off` is the default, so a missing
  toolchain or module is an error at once instead of a wait; everything already downloaded works. Set
  your own with `--env NAME=VALUE` or, for every run, `/relay:setup --codex-env NAME=VALUE`. Do not
  put secrets there: they are stored in plain text.

### Stop-time review gate

```
/relay:setup --enable-review-gate
```

When Claude ends a turn that left uncommitted changes in this repository, opencode reviews that turn.
If it finds a real problem, it blocks the stop and gives the reason, so Claude fixes it first.

The gate fails open. If opencode is missing, times out or its provider is down, the stop goes through
with a note on stderr.

## How it works

```mermaid
flowchart LR
    CC["Claude Code<br/>/relay:* commands, hooks"] -->|args| C["relay-companion<br/>(Rust)"]
    C -->|"redacted prompt<br/>permission profile"| O["opencode run<br/>--format json"]
    O -->|JSONL events| C
    O -.->|error log| C
    C -->|"redacted prompt<br/>sandbox mode"| X["codex exec<br/>--json"]
    X -->|JSONL events| C
    C -->|"answer · findings · job state"| CC
    C --- S[("plugin data<br/>config · jobs · worktrees")]
```

The companion turns each command into an `opencode run` with a permission profile, or a `codex exec` in
its sandbox, with a secret-redacted prompt. It then reads the event stream to track progress, tokens and cost, and takes the final
answer from it. Jobs are stored per repository and written under a lock, so hooks, background workers
and commands can run at the same time.

It works with opencode 1.x and 2.x and picks the right flags for each. With 2.x every run gets its own
private server (`--standalone`): the shared background service would not apply the companion's
permission profile, and the plugin never starts that service or leaves it running. Throwaway runs (ask,
reviews, the stop gate) are created archived, so they stay out of opencode's session list; they can still
be continued with `opencode -s <id>`.

## Security model

Codex runs in its own OS sandbox, `read-only` or `workspace-write`. For opencode there is no OS sandbox:
the guarantees are only as strong as its permission system, so they are stated exactly below.

<details open>
<summary><b>What each opencode run is allowed to do</b></summary>

- **Read-only runs** (ask, reviews, the gate, `/relay:opencode --read-only`) get a generated opencode agent with
  a tool allowlist: `read`, `grep`, `glob`, `list`. Everything else is `deny`, including
  `external_directory`.
  - The allowlist is injected via `OPENCODE_CONFIG_CONTENT`, which outranks user and project config.
  - It was tested against hostile configs, including a project `opencode.json` that grants `bash` or
    redefines the agent.
  - A plain top-level `permission` deny would **not** be enough: opencode deep-merges it with a
    project's `allow`.
- **Read-only runs are double-checked.** The working tree is fingerprinted before and after. If anything
  changed, the result carries a warning listing the changed paths.
- **Write runs** (`/relay:opencode` by default) use `--auto`, with edits and bash allowed and
  `external_directory` denied.
- **`--worktree`** runs on branch `relay/<job-id>` in a separate worktree.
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
| Reviews, adversarial reviews, delegated tasks, background jobs | ✅ | ✅ |
| Stop-time review gate | ✅ | ✅ |
| Move a Claude session into Codex (`transfer`) | ✅ | ✅ |
| Any provider and model, aliases, fuzzy names | — | ✅ |
| Write tasks in an isolated worktree (with uncommitted work) | — | ✅ |
| Secret redaction of everything sent | — | ✅ |
| Tokens and cost per job | — | ✅ |
| Provider stall detection | — | ✅ |
| Codex on Windows without the shared `TEMP`, hung-command detection | — | ✅ |
| Image generation through ChatGPT | — | ✅ |
| Dead workers marked failed instead of "running" forever | — | ✅ |
| Runtime | Node | single Rust binary |

## Troubleshooting

<details>
<summary><b>"A command gave no result for …s, so this Codex run was stopped"</b></summary>

The error names the command. If it is just slow, raise the limit with `--command-timeout`. If it waits
for the network, it cannot finish in the sandbox: download what it needs first, outside Codex. The
session is kept, so `/relay:codex --resume` continues it.

</details>

<details>
<summary><b>A run says "The model provider keeps failing …"</b></summary>

opencode retries provider errors silently: spent quota, expired key, outage. The companion shows the
error as it happens and stops after 2 minutes with no progress. To fix it, check the provider with
`opencode auth list` (`opencode providers list` on 1.x), or use another model (`--model`, `/relay:setup --default-model`).

</details>

<details>
<summary><b>opencode uses a model I did not choose</b></summary>

If you have set no default model, opencode uses its own default from `~/.config/opencode`. Run
`/relay:setup --default-model <provider/model>`. `/relay:models` lists what is available.

</details>

<details>
<summary><b>Windows: Bash refuses to run ("the shell on Windows accepts", <code>CLAUDE_ENV_FILE</code>)</b></summary>

Claude Code runs every `SessionStart` hook's environment file before each Bash command. On Windows a
plugin that appends to that file on every resume, `/clear` and compaction eventually makes the command
longer than Windows allows, and Bash stops working for the whole session. Since 0.2.4 this plugin
rewrites its file instead of appending to it, but another plugin can still cause it.

The plugin then falls back to PowerShell. Its commands and subagents run
`scripts/companion.ps1`, the same launcher for Windows PowerShell 5.1 and PowerShell 7. It shares the
cached binary with the Bash launcher. Its hooks (session tracking, the stop-time review gate) still
need Git Bash. To clear the error itself, start a new session, or remove the long
`sessionstart-hook-*.sh` file of the plugin that grows it.

If PowerShell does not get the hook's session id, the plugin cannot tell this Claude session's jobs
apart. `/relay:status` then lists every job in the repository, and `--resume` continues the newest one.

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

`/relay:status <id>` shows the phase and the last log lines of any job. A foreground run prints its
progress only to a terminal, so it does not fill Claude's context. To see it anyway, set
`RELAY_COMPANION_PROGRESS=1`.

</details>

## Moving from opencode-plugin-cc

The plugin was renamed in 0.3.0. Install it once under the new name and remove the old one:

```
/plugin marketplace add limeflash/relay-cc
/plugin install relay@limeflash
/plugin uninstall opencode@limeflash-opencode
/plugin marketplace remove limeflash-opencode
/reload-plugins
```

Run `/relay:setup` before you uninstall the old one: that is when your default model, gate model and
aliases are copied over. The stop-time review gate is set per repository; turn it on again where you
use it. Old jobs are not carried over.

| Before | Now |
|---|---|
| `/opencode:rescue` | `/relay:opencode` |
| any other `/opencode:<name>` | `/relay:<name>` |
| `OPENCODE_COMPANION_BIN`, `OPENCODE_COMPANION_PROGRESS` | `RELAY_COMPANION_…` (the old names still work) |
| worktree branch `opencode/<job-id>` | `relay/<job-id>` |

## Development

```bash
cd plugins/relay/companion
cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo test
```

The crate lives in [`plugins/relay/companion`](plugins/relay/companion):
- no `unsafe`;
- unit tests per module;
- integration tests that drive the real binary against a scripted fake opencode.

Set `RELAY_COMPANION_BIN` to use your local build. CI runs on Linux, macOS and Windows, and a `v*` tag
publishes release binaries for every platform.

See [DESIGN.md](DESIGN.md) for the full specification and the verified opencode behaviour it relies on,
and [CONTRIBUTING.md](CONTRIBUTING.md) to get started.

## Credits

The review schema, prompts and command design are adapted from
[openai/codex-plugin-cc](https://github.com/openai/codex-plugin-cc) (Apache-2.0, see [NOTICE](NOTICE)).
Built on [opencode](https://github.com/anomalyco/opencode). Released under the [MIT license](LICENSE).
