---
description: Run an opencode review that challenges the implementation approach, design choices and assumptions
argument-hint: '[--wait|--background] [--base <ref>] [--scope auto|working-tree|branch] [--model <model|alias>] [focus ...]'
disable-model-invocation: true
allowed-tools: Read, Glob, Grep, Bash(sh:*), Bash(git:*), AskUserQuestion
---

Run an adversarial opencode review through the companion. It questions the chosen approach, the
design, the tradeoffs and the assumptions — not just a stricter pass over defects.

Raw slash-command arguments:
`$ARGUMENTS`

Core constraint:
- Review-only. Do not fix issues, apply patches, or suggest that you are about to.
- Return opencode's output verbatim. Do not weaken the adversarial framing or rewrite the focus text.

Execution mode: same rules as `/opencode:review` —
- `--wait` → foreground, `--background` → background, without asking.
- Otherwise size the change (`git status --short --untracked-files=all`, `git diff --shortstat --cached`,
  `git diff --shortstat`, or `git diff --shortstat <base>...HEAD`), recommend waiting only for a tiny
  change (about 1–2 files), and ask once with `AskUserQuestion`: `Wait for results` / `Run in background`,
  recommended first with ` (Recommended)`.

Foreground:
```bash
sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" adversarial-review "$ARGUMENTS"
```
Return stdout verbatim. Do not fix anything it reports.

Background:
```typescript
Bash({
  command: `sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" adversarial-review "$ARGUMENTS"`,
  description: "opencode adversarial review",
  run_in_background: true
})
```
Then tell the user: "opencode adversarial review started in the background. Check `/opencode:status` for progress."
