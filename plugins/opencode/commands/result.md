---
description: Show the stored final output of a finished opencode job
argument-hint: '[job-id]'
disable-model-invocation: true
allowed-tools: Bash(sh:*), PowerShell(& *companion.ps1*)
---

Raw arguments (opaque text; pass them through unchanged as ONE argument): `$ARGUMENTS`

Run once with Bash:
```bash
sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" result '<arguments>'
```
Wrap the raw arguments in single quotes and write every `'` inside as `'\''` (empty arguments: `''`).

Windows: if Bash is unavailable, or the Bash call fails because the shell set-up is too long (an
error that mentions `CLAUDE_ENV_FILE` or what "the shell on Windows accepts"), run the same command
once with the `PowerShell` tool instead:
```powershell
& "${CLAUDE_PLUGIN_ROOT}/scripts/companion.ps1" result '<arguments>'
```
In PowerShell the arguments are also ONE single-quoted word, but every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled (`'` → `''`, `’` → `’’`, …).

Present the full output. Do not summarise or condense it. Keep:
- job id, status, model, tokens and cost;
- the complete result: verdict, summary, findings, details, touched files, next steps;
- file paths and line numbers exactly as reported;
- error messages and parse errors;
- follow-up commands such as `opencode -s <session>` and `/opencode:rescue --resume`.

If it is a review, do not fix anything: ask the user which findings, if any, they want fixed.
