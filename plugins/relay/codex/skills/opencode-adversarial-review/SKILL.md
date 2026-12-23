---
name: opencode-adversarial-review
description: Run a read-only opencode review that challenges the implementation approach, design choices, tradeoffs and assumptions behind local git changes. Use when the user wants a harder, design-level critique rather than a defect check.
---

Find the plugin root: the folder that holds `scripts/companion`, three levels above this skill's folder (`<folder of this SKILL.md>/../../..`); always use its absolute path.

Raw arguments (pass them through unchanged as ONE argument): the text after `$opencode-adversarial-review`.
Supported: `--base <ref>`, `--scope auto|working-tree|branch`, `--model <model|alias>`, `--effort <variant>`, `--cwd <dir>`, `--background`, plus optional focus text.

Review-only: do not fix issues, apply patches, or suggest that you are about to. It questions the chosen approach, the design, the tradeoffs and the assumptions — not just a stricter pass over defects. Return opencode's output verbatim; do not weaken the adversarial framing or rewrite the focus text.

Execution mode:
- `--background` in the arguments → run in the background.
- Otherwise size the change (`git status --short --untracked-files=all`, `git diff --shortstat --cached`, `git diff --shortstat`; with `--base <ref>`: `git diff --shortstat <ref>...HEAD`). Untracked files count as reviewable work. Run in the foreground for a clearly tiny change (about 1–2 files); add `--background` for a larger change.
- Only say there is nothing to review when the relevant scope is really empty.

Run (the raw arguments as ONE single-quoted word, each `'` inside written as `'\''`; never double quotes, which would expand `$(...)`, backticks, `"` and `\`). Put `--background` FIRST inside the same quoted word when backgrounding, before any focus text — everything after the first free word is focus text, so a `--background` there is ignored and the run stays in the foreground: `adversarial-review '--background <arguments>'`.

```bash
sh "<plugin root>/scripts/companion" adversarial-review '<raw arguments>'
```

Escalation: run this command with escalated permissions (outside the Codex sandbox); justification: `opencode needs network access and its own data directory`.

Windows: if `sh` is not available, run in PowerShell instead (every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled: `'` → `''`, `’` → `’’`, …):
```powershell
& "<plugin root>/scripts/companion.ps1" adversarial-review '<raw arguments>'
```

Output:
- Foreground: return stdout verbatim. Do not fix anything it reports.
- Background: report the job id and tell the user: "opencode adversarial review started in the background. Check `$opencode-status` for progress."
