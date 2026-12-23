---
description: Run an opencode review that challenges the implementation approach, design choices and assumptions
argument-hint: '[--wait|--background] [--engine codex] [--base <ref>] [--scope auto|working-tree|branch] [--model <model|alias>] [focus ...]'
disable-model-invocation: true
allowed-tools: Read, Glob, Grep, Bash(sh:*), PowerShell(& *companion.ps1*), Bash(git:*), AskUserQuestion
---

Run an adversarial opencode review through the companion. It questions the chosen approach, the
design, the tradeoffs and the assumptions — not just a stricter pass over defects.

Raw slash-command arguments:
`$ARGUMENTS`

Core constraint:
- Review-only. Do not fix issues, apply patches, or suggest that you are about to.
- Return opencode's output verbatim. Do not weaken the adversarial framing or rewrite the focus text.

Execution mode: same rules as `/opencode:review` —
- `--wait` → foreground, `--background` → background, without asking.
- Otherwise size the change (`git status --short --untracked-files=all`, `git diff --shortstat --cached`,
  `git diff --shortstat`, or `git diff --shortstat <base>...HEAD`), recommend waiting only for a tiny
  change (about 1–2 files), and ask once with `AskUserQuestion`: `Wait for results` / `Run in background`,
  recommended first with ` (Recommended)`.

Foreground:
```bash
sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" adversarial-review '<arguments without --wait>'
```
Pass the arguments as ONE single-quoted word (escape each `'` inside as `'\''`); never use double quotes, which would expand `$(...)`, backticks, `"` and `\` in the user's text. `--wait` is Claude-side only: drop it before forwarding.
Return stdout verbatim. Do not fix anything it reports.

Windows: if Bash is unavailable, or the Bash call fails because the shell set-up is too long (an
error that mentions `CLAUDE_ENV_FILE` or what "the shell on Windows accepts"), run the same command
once with the `PowerShell` tool instead:
```powershell
& "${CLAUDE_PLUGIN_ROOT}/scripts/companion.ps1" adversarial-review '<arguments without --wait>'
```
In PowerShell the arguments are also ONE single-quoted word, but every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled (`'` → `''`, `’` → `’’`, …).

Background: run the same command (Bash, or PowerShell as above) in a normal foreground Bash call (do NOT use `run_in_background`) with
`adversarial-review '--background <arguments>'`. `--background` must come FIRST, before any focus text:
everything after the first free word is focus text, so a `--background` there is ignored and the run
stays in the foreground. The companion starts its own tracked worker and returns a job id at
once. Report the job id and tell the user: "opencode adversarial review started in the background.
Check `/opencode:status` for progress."
