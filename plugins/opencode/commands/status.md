---
description: Show running and recent opencode jobs for this repository (tokens, cost, phase) and the review-gate state
argument-hint: '[job-id] [--wait] [--timeout-ms <ms>] [--all]'
disable-model-invocation: true
allowed-tools: Bash(sh:*), PowerShell(& *companion.ps1*)
---

Raw arguments (opaque text; pass them through unchanged as ONE argument): `$ARGUMENTS`

Run once with Bash:
```bash
sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" status '<arguments>'
```
Wrap the raw arguments in single quotes and write every `'` inside as `'\''` (empty arguments: `''`).

Windows: if Bash is unavailable, or the Bash call fails because the shell set-up is too long (an
error that mentions `CLAUDE_ENV_FILE` or what "the shell on Windows accepts"), run the same command
once with the `PowerShell` tool instead:
```powershell
& "${CLAUDE_PLUGIN_ROOT}/scripts/companion.ps1" status '<arguments>'
```
In PowerShell the arguments are also ONE single-quoted word, but every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled (`'` → `''`, `’` → `’’`, …).

Without a job id: present the output as one compact Markdown table of this session's jobs (all jobs with
`--all`). Keep job id, kind, status, phase, elapsed, model, tokens/cost, summary and follow-up commands.
No extra prose.

With a job id: present the full output; do not summarise it.
