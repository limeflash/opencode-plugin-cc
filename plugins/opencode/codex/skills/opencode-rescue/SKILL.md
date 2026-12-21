---
name: opencode-rescue
description: Delegate an investigation, a bug fix, a diagnosis or a substantial coding task to opencode on another model family (GLM, Kimi, DeepSeek, Qwen, local models…). Use when the user asks opencode to investigate or fix something, or wants a second implementation or root-cause pass.
---

Find the plugin root: the folder that holds `scripts/companion`, three levels above this skill's folder (`<folder of this SKILL.md>/../../..`); always use its absolute path. Forward the request in one `task` call; do not inspect the repository, solve the task yourself, poll status, fetch results, cancel jobs or summarise output.

Raw request: the text after `$opencode-rescue`. If it is empty, ask what opencode should investigate or fix and stop. Strip the routing flags below from the task text; preserve the rest apart from them.

Routing flags:
- `--read-only`: no `--write`, and drop `--worktree`. Otherwise add `--write`, unless the request only asks for review, diagnosis or research without edits. Never pass `--read-only` to `task`.
- `--worktree`: pass it only together with `--write` (isolated git worktree on a new branch, user's checkout untouched). If the run is read-only, read-only wins: drop `--worktree` and mention that in one short line after the output.
- `--model <value>`, `--effort <value>`: pass through; leave both unset unless the user asked for them.
- `--background`: pass `--background` to `task` (tracked job, returns a job id at once). `--wait`: strip it (foreground). Neither, and the task is long and open-ended: add `--background`; small bounded tasks stay in the foreground.
- `--resume` → add `--resume-last` (no question). `--fresh` → add no resume flag (no question).
- `--fork` → add `--resume-last --fork` (a copy of the previous session; the original stays as it was); never with `--fresh`.
- Otherwise (no `--resume`, `--fresh` or `--fork`), run `sh "<plugin root>/scripts/companion" task-resume-candidate --json` with the same escalation. If it reports `"available": true`, ask the user in plain text (end your turn; no tool question) whether to continue the current opencode session or start a new one: continue → `--resume-last`, new → `--fresh`. If `"available": false`, do not ask; add `--fresh` and never add `--resume-last`.

Build exactly one `task` call:
- If the task text contains any of `$`, a backtick, `"`, `\`, `'` or a newline, pass it through a single-quoted heredoc with a delimiter that does not occur in the text:

```bash
sh "<plugin root>/scripts/companion" task <flags> --prompt-file - <<'OPENCODE_TASK'
<task text>
OPENCODE_TASK
```

- Otherwise pass it in plain single quotes after `--`:
```bash
sh "<plugin root>/scripts/companion" task <flags> -- '<task text>'
```

Escalation: run this command (and `task-resume-candidate`) with escalated permissions (outside the Codex sandbox); justification: `opencode needs network access and its own data directory`.

Windows: if `sh` is not available, run in PowerShell instead. Every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled (`'` → `''`, `’` → `’’`, …), and the string may span several lines. Nothing inside single quotes is expanded, so `$`, backticks, double quotes, `%` and newlines need no escaping:
```powershell
'<task text, every single-quote mark doubled>' | & "<plugin root>/scripts/companion.ps1" task <flags> --prompt-file -
```

Output:
- Return the companion's stdout exactly as is, no commentary before or after. If the call fails or opencode cannot be invoked, return the error output as is.
- If the output says opencode is missing or has no provider, tell the user to run `opencode auth login` (or `$opencode-setup`).
