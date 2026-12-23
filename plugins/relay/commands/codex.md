---
description: Delegate a task, a diagnosis or follow-up work to the Codex CLI as a tracked job
argument-hint: "[--background|--wait] [--resume|--fresh] [--fork] [--read-only] [--worktree] [--effort <low|medium|high>] [--model <model>] [--env NAME=VALUE] [--command-timeout <seconds>] [--cwd <dir>] [--add-dir <dir>] [--no-mcp] [what Codex should do]"
allowed-tools: Bash(sh:*), PowerShell(& *companion.ps1*), AskUserQuestion, Agent
---

Invoke the `relay:codex-rescue` subagent with the `Agent` tool
(`subagent_type: "relay:codex-rescue"`), forwarding the raw user request as its prompt.
It is a subagent, not a skill. The final user-visible response must be the subagent's output verbatim.

Raw user request:
$ARGUMENTS

If the request is empty, ask what Codex should do, and stop.

- Always run the subagent in the foreground and leave `--background` and `--wait` in the request: the
  companion runs a background task itself, and the subagent returns its job id.
- If the request has `--resume`, `--fresh` or `--fork`, do not ask about sessions. Otherwise check:

```bash
sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" task-resume-candidate --engine codex --json
```
(On Windows, if Bash is unavailable or fails with a `CLAUDE_ENV_FILE` / command-line length error, run
`& "${CLAUDE_PLUGIN_ROOT}/scripts/companion.ps1" task-resume-candidate --engine codex --json` with the
`PowerShell` tool, and tell the subagent that Bash does not work in this session.)

- `"available": true` → use `AskUserQuestion` once: `Continue current Codex thread` /
  `Start a new Codex thread`, with ` (Recommended)` on the one that fits the request, listed first.
  Continue → add `--resume`; new → add `--fresh`.
- `"available": false` → add `--fresh`.
- If a run fails, show the reason. Do not rerun it with another model or effort unless the user says so.
- Progress, results and cancelling are the same as for opencode: `/relay:status`,
  `/relay:result`, `/relay:cancel`.
