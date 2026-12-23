---
name: opencode-status
description: Show running and recent opencode background jobs for this repository (kind, status, phase, elapsed, model, tokens, cost, summary) or the full details of one job. Use to check progress of background opencode reviews or rescue tasks.
---

Find the plugin root: the folder that holds `scripts/companion`, three levels above this skill's folder (`<folder of this SKILL.md>/../../..`); always use its absolute path.

Raw arguments (pass them through unchanged as ONE argument): the text after `$opencode-status`.
Supported: `[job-id]`, `--wait`, `--timeout-ms <ms>`, `--all`, `--cwd <dir>`.

Run once (wrap the raw arguments in single quotes and write every `'` inside as `'\''`; empty arguments: `''`):

```bash
sh "<plugin root>/scripts/companion" status '<arguments>'
```

Escalation: run this command with escalated permissions (outside the Codex sandbox); justification: `opencode needs network access and its own data directory`.

Windows: if `sh` is not available, run in PowerShell instead (every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled: `'` → `''`, `’` → `’’`, …):
```powershell
& "<plugin root>/scripts/companion.ps1" status '<arguments>'
```

Output:
- Without a job id: present the output as one compact Markdown table of the repository's jobs (Codex sessions are not told apart). Keep job id, kind, status, phase, elapsed, model, tokens/cost, summary and follow-up commands. No extra prose.
- With a job id: present the full output; do not summarise it.
