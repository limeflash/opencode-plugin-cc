---
name: opencode-runtime
description: Internal contract for calling the opencode companion runtime from the opencode-rescue subagent
user-invocable: false
---

# opencode runtime

Use only inside the `opencode:opencode-rescue` subagent.

Helper:
- `sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" task [flags] -- '<task text>'`
  (double quotes do not protect `$`, backticks, `"`, `\`; if the text has any of those, `'` or a newline,
  use `task [flags] --prompt-file - <<'OPENCODE_TASK'` with a delimiter absent from the text)
- PowerShell (Windows, when Bash is unavailable or refuses to run because the `CLAUDE_ENV_FILE`
  set-up is too long): `scripts/companion.ps1` is the same launcher. Pipe the text in a single-quoted
  here-string, which expands nothing; its closing `'@` must start a line:
  `@'` ⏎ `<task text>` ⏎ `'@ | & "${CLAUDE_PLUGIN_ROOT}/scripts/companion.ps1" task [flags] --prompt-file -`
  Plain flag values may also go after the script path in single quotes (`''` for a `'` inside).

Flags `task` understands:
- `--write` — opencode may edit files and run commands in the repository (default for rescue).
  Without it the run is read-only: a throwaway agent that can only read, grep, glob and list.
- `--worktree` — with `--write`: run in an isolated git worktree on branch `opencode/<job-id>`;
  the result explains how to merge or drop it.
- `--resume-last` — continue the newest finished opencode session from this Claude session.
- `--session <id>` — continue a specific opencode session.
- `--fork` — with `--resume-last` or `--session`: continue a copy of that session, not the session itself.
- `--model <provider/model|alias>`, `--effort <variant>` — only when the user asked.
- `--background` — run as a tracked job and return its id at once.
- `--prompt-file <path|->` — read the task text from a file or stdin.

Rules:
- One `task` call per handoff. Never call `review`, `adversarial-review`, `status`, `result` or `cancel`.
- Strip Claude-side flags (`--background`/`--wait` from the user, `--resume`, `--fresh`, `--read-only`)
  from the task text and map them as the subagent instructions say.
- Do not inspect the repository or solve the task yourself. Return stdout exactly as is.
