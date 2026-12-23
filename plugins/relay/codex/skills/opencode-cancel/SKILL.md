---
name: opencode-cancel
description: Cancel a running background opencode job in this repository. Use when the user wants to stop a background opencode review or rescue task.
---

Find the plugin root: the folder that holds `scripts/companion`, three levels above this skill's folder (`<folder of this SKILL.md>/../../..`); always use its absolute path.

Raw arguments (pass them through unchanged as ONE argument): the text after `$opencode-cancel`.
Supported: `[job-id]`, `--cwd <dir>`.

Run once (wrap the raw arguments in single quotes and write every `'` inside as `'\''`; empty arguments: `''`):

```bash
sh "<plugin root>/scripts/companion" cancel '<arguments>'
```

Escalation: run this command with escalated permissions (outside the Codex sandbox); justification: `opencode needs network access and its own data directory`.

Windows: if `sh` is not available, run in PowerShell instead (every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled: `'` → `''`, `’` → `’’`, …):
```powershell
& "<plugin root>/scripts/companion.ps1" cancel '<arguments>'
```

Present the output as is.
