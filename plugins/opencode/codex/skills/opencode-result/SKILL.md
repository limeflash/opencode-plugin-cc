---
name: opencode-result
description: Show the stored final output of a finished opencode job (verdict, summary, findings, details, touched files, next steps). Use when the user asks for the result of an opencode job.
---

Find the plugin root: the folder that holds `scripts/companion`, three levels above this skill's folder (`<folder of this SKILL.md>/../../..`); always use its absolute path.

Raw arguments (pass them through unchanged as ONE argument): the text after `$opencode-result`.
Supported: `[job-id]`, `--cwd <dir>`.

Run once (wrap the raw arguments in single quotes and write every `'` inside as `'\''`; empty arguments: `''`):

```bash
sh "<plugin root>/scripts/companion" result '<arguments>'
```

Escalation: run this command with escalated permissions (outside the Codex sandbox); justification: `opencode needs network access and its own data directory`.

Windows: if `sh` is not available, run in PowerShell instead (every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled: `'` → `''`, `’` → `’’`, …):
```powershell
& "<plugin root>/scripts/companion.ps1" result '<arguments>'
```

Present the full output. Do not summarise or condense it. Keep:
- job id, status, model, tokens and cost;
- the complete result: verdict, summary, findings, details, touched files, next steps;
- file paths and line numbers exactly as reported;
- error messages and parse errors;
- follow-up commands such as `opencode -s <session>` and `$opencode-rescue --resume`.

If it is a review, do not fix anything: ask the user which findings, if any, they want fixed.
