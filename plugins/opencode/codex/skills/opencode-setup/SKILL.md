---
name: opencode-setup
description: Check that opencode is installed and signed in, and set the default model and aliases. Use when the user runs setup, when opencode is missing or has no provider, or to change the default model.
---

Find the plugin root: the folder that holds `scripts/companion`, three levels above this skill's folder (`<folder of this SKILL.md>/../../..`); always use its absolute path.

Raw arguments: the text after `$opencode-setup`.
Supported: `--default-model <model|alias>`, `--alias <name>=<provider/model>`, `--unalias <name>`, `--cwd <dir>` (`--enable-review-gate` / `--disable-review-gate` only affect Claude Code sessions).

Run once (the arguments and `--json` go in ONE single-quoted word; the companion splits it itself, and each `'` inside is written as `'\''`; empty arguments: `'--json'`):

```bash
sh "<plugin root>/scripts/companion" setup '<arguments> --json'
```

Escalation: run this command with escalated permissions (outside the Codex sandbox); justification: `opencode needs network access and its own data directory`.

Windows: if `sh` is not available, run in PowerShell instead (every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled: `'` → `''`, `’` → `’’`, …):
```powershell
& "<plugin root>/scripts/companion.ps1" setup '<arguments> --json'
```

If the result says opencode is not installed and npm is available, ask the user in plain text whether to install opencode with `npm install -g opencode-ai`; on yes, run that (escalated: it needs the network) and rerun the setup command above. Without npm the user can install with `curl -fsSL https://opencode.ai/install | bash`.

Output:
- Present the final setup report readably: readiness, opencode version and path, providers, default model, aliases, review gate, actions taken, next steps.
- If no provider is signed in, tell the user to run `opencode auth login` themselves. Never ask for or handle API keys.
