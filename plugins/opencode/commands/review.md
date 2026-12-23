---
description: Run an opencode code review of your local git changes (read-only, structured findings)
argument-hint: '[--wait|--background] [--engine codex] [--base <ref>] [--scope auto|working-tree|branch] [--model <model|alias>] [--effort <variant>]'
disable-model-invocation: true
allowed-tools: Read, Glob, Grep, Bash(sh:*), PowerShell(& *companion.ps1*), Bash(git:*), AskUserQuestion
---

Run an opencode review through the companion.

Raw slash-command arguments:
`$ARGUMENTS`

Core constraint:
- This command is review-only. Do not fix issues, apply patches, or suggest that you are about to.
- Your only job is to run the review and return its output verbatim.

Execution mode:
- If the arguments include `--wait`, run in the foreground without asking.
- If they include `--background`, run in the background without asking.
- Otherwise estimate the size first:
  - working tree: `git status --short --untracked-files=all`, `git diff --shortstat --cached`, `git diff --shortstat`;
  - with `--base <ref>`: `git diff --shortstat <ref>...HEAD`.
  - Untracked files count as reviewable work.
  - Recommend waiting only for a clearly tiny change (about 1–2 files); otherwise recommend background.
  - Then use `AskUserQuestion` once with two options, the recommended one first with ` (Recommended)`:
    `Wait for results` and `Run in background`.
- Only say there is nothing to review when the relevant scope is really empty.

Foreground (`--wait` or chosen "Wait"):
```bash
sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" review '<arguments without --wait>'
```
Pass the arguments as ONE single-quoted word (escape each `'` inside as `'\''`); never use double quotes, which would expand `$(...)`, backticks, `"` and `\` in the user's text. `--wait` is Claude-side only: drop it before forwarding.
Return stdout verbatim. Do not fix anything it reports.

Windows: if Bash is unavailable, or the Bash call fails because the shell set-up is too long (an
error that mentions `CLAUDE_ENV_FILE` or what "the shell on Windows accepts"), run the same command
once with the `PowerShell` tool instead:
```powershell
& "${CLAUDE_PLUGIN_ROOT}/scripts/companion.ps1" review '<arguments without --wait>'
```
In PowerShell the arguments are also ONE single-quoted word, but every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled (`'` → `''`, `’` → `’’`, …).

Background (`--background` or chosen "Run in background"): run the same command (Bash, or PowerShell as above) in a normal foreground
Bash call (do NOT use `run_in_background`) with `review '--background <arguments>'` (`--background` first). The companion starts its
own tracked worker and returns a job id at once. Report the job id and tell the user:
"opencode review started in the background. Check `/opencode:status` for progress."

Notes:
- The companion ignores `--wait`; `--background` is handled by the companion itself.
- For custom focus or a harder challenge, the user wants `/opencode:adversarial-review`.
