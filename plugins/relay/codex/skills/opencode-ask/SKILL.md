---
name: opencode-ask
description: Ask opencode a one-shot question with any provider or model and return its answer verbatim. Use for design trade-offs, second opinions or general questions that do not need repository access; attach files with --file.
---

Find the plugin root: the folder that holds `scripts/companion`, three levels above this skill's folder (`<folder of this SKILL.md>/../../..`); always use its absolute path.

Raw arguments (opaque text; pass them through unchanged as ONE argument): the text after `$opencode-ask`.
Supported: `--model <model|alias>`, `--effort <variant>`, `--file <path>` (repeatable), `--cwd <dir>`, then the question.

If the arguments are empty, ask the user what to ask opencode and stop.

Run (the user's text as ONE single-quoted word, each `'` inside written as `'\''`; never double quotes, which would expand `$(...)`, backticks, `"` and `\`):

```bash
sh "<plugin root>/scripts/companion" ask '<raw arguments>'
```

Escalation: run this command with escalated permissions (outside the Codex sandbox); justification: `opencode needs network access and its own data directory`.

Windows: if `sh` is not available, run in PowerShell instead (every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled: `'` → `''`, `’` → `’’`, …):
```powershell
& "<plugin root>/scripts/companion.ps1" ask '<raw arguments>'
```

Rules:
- Return the command's stdout verbatim. Do not paraphrase, summarise or add commentary.
- opencode runs in a throwaway temp directory with a read-only tool allowlist: it cannot see or change the repository. Files the user names with `--file` are copied in for it to read.
- If the output says opencode is missing or has no provider, tell the user to run `opencode auth login` (or `$opencode-setup`).
