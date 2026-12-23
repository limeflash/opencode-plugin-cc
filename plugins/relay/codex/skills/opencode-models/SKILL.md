---
name: opencode-models
description: List the models opencode can use here, plus your aliases and default model. Use when the user asks which models or providers are available through opencode.
---

Find the plugin root: the folder that holds `scripts/companion`, three levels above this skill's folder (`<folder of this SKILL.md>/../../..`); always use its absolute path.

Raw arguments (pass them through unchanged as ONE argument): the text after `$opencode-models` (an optional filter).
Supported: `[filter]`, `--cwd <dir>`.

Run once (wrap the raw arguments in single quotes and write every `'` inside as `'\''`; empty arguments: `''`):

```bash
sh "<plugin root>/scripts/companion" models '<arguments>'
```

Escalation: run this command with escalated permissions (outside the Codex sandbox); justification: `opencode needs network access and its own data directory`.

Windows: if `sh` is not available, run in PowerShell instead (every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled: `'` → `''`, `’` → `’’`, …):
```powershell
& "<plugin root>/scripts/companion.ps1" models '<arguments>'
```

Present the output as is. To set a default or an alias the user runs `$opencode-setup --default-model <provider/model>` or `$opencode-setup --alias <name>=<provider/model>`.
