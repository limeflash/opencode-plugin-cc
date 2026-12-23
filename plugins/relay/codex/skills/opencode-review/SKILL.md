---
name: opencode-review
description: Run a read-only opencode code review of local git changes and return structured findings (severity, file:line, confidence, recommendation). Use when the user asks to review, critique or check their uncommitted or branch changes with opencode.
---

Find the plugin root: the folder that holds `scripts/companion`, three levels above this skill's folder (`<folder of this SKILL.md>/../../..`); always use its absolute path.

Raw arguments (pass them through unchanged as ONE argument): the text after `$opencode-review`.
Supported: `--base <ref>`, `--scope auto|working-tree|branch`, `--model <model|alias>`, `--effort <variant>`, `--cwd <dir>`, `--background`.

Review-only: do not fix issues, apply patches, or suggest that you are about to. Run the review and return its output verbatim.

Execution mode:
- If the arguments include `--background`, run with `--background` in the arguments.
- Otherwise estimate the size (`git status --short --untracked-files=all`, `git diff --shortstat --cached`, `git diff --shortstat`; with `--base <ref>`: `git diff --shortstat <ref>...HEAD`). Untracked files count as reviewable work. For a clearly tiny change (about 1–2 files) run in the foreground; for a larger change add `--background`.
- Only say there is nothing to review when the relevant scope is really empty.

Run (the raw arguments as ONE single-quoted word, each `'` inside written as `'\''`; never double quotes, which would expand `$(...)`, backticks, `"` and `\`). Put `--background` first inside the same quoted word when backgrounding, e.g. `review '--background <arguments>'`:

```bash
sh "<plugin root>/scripts/companion" review '<raw arguments>'
```

Escalation: run this command with escalated permissions (outside the Codex sandbox); justification: `opencode needs network access and its own data directory`.

Windows: if `sh` is not available, run in PowerShell instead (every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled: `'` → `''`, `’` → `’’`, …):
```powershell
& "<plugin root>/scripts/companion.ps1" review '<raw arguments>'
```

Output:
- Foreground: return stdout verbatim. Do not fix anything it reports.
- Background: report the job id and tell the user: "opencode review started in the background. Check `$opencode-status` for progress."
- For custom focus or a harder challenge, the user wants `$opencode-adversarial-review`.
