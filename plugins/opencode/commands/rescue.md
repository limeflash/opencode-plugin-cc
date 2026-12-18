---
description: Delegate an investigation, a fix, or follow-up work to opencode through the rescue subagent
argument-hint: "[--background|--wait] [--resume|--fresh] [--fork] [--read-only] [--worktree] [--model <model|alias>] [--effort <variant>] [what opencode should do]"
allowed-tools: Bash(sh:*), PowerShell(& *companion.ps1*), AskUserQuestion, Agent
---

Invoke the `opencode:opencode-rescue` subagent with the `Agent` tool
(`subagent_type: "opencode:opencode-rescue"`), forwarding the raw user request as its prompt.
It is a subagent, not a skill: never call `Skill(opencode:opencode-rescue)` or `Skill(opencode:rescue)`
(the latter re-enters this command and hangs the session).
The final user-visible response must be the subagent's output verbatim.

Raw user request:
$ARGUMENTS

If the request is empty, ask what opencode should investigate or fix, and stop.

Execution mode:
- `--background` → run the subagent in the background; `--wait` → foreground; neither → foreground.
  These two flags are Claude-side only: they are not part of the task text.
- If the request has `--resume` or `--fresh`, do not ask; the user already chose.
- Otherwise check for a resumable opencode session from this Claude session:

```bash
sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" task-resume-candidate --json
```
(On Windows, if Bash is unavailable or fails with a `CLAUDE_ENV_FILE` / command-line length error, run
`& "${CLAUDE_PLUGIN_ROOT}/scripts/companion.ps1" task-resume-candidate --json` with the `PowerShell`
tool instead, and tell the subagent that Bash does not work in this session.)

- If it reports `"available": true`, use `AskUserQuestion` once:
  `Continue current opencode session` / `Start a new opencode session`.
  Put continue first with ` (Recommended)` when the request reads like a follow-up ("continue",
  "keep going", "apply the top fix", "dig deeper"); otherwise put new first.
  Continue → add `--resume`; new → add `--fresh`.
- If it reports `"available": false`, do not ask; add `--fresh` to the forwarded request and tell the
  subagent there is no resume candidate (it must not add `--resume-last`).

Operating rules:
- The subagent only forwards: one `task` call, stdout returned as is.
- Do not ask it to inspect files, poll status, fetch results, cancel jobs or summarise.
- Keep `--model`, `--effort`, `--read-only`, `--worktree`, `--resume`, `--fresh`, `--fork` in the forwarded request.
- `--fork` means "try another way from where it left off": it implies `--resume` (skip the question above)
  and continues a copy of the previous opencode session, leaving the original as it was.
- If the output says opencode is missing or has no provider, tell the user to run `/opencode:setup`.
