---
description: Run an opencode code review of your local git changes (read-only, structured findings)
argument-hint: '[--wait|--background] [--base <ref>] [--scope auto|working-tree|branch] [--model <model|alias>] [--effort <variant>]'
disable-model-invocation: true
allowed-tools: Read, Glob, Grep, Bash(sh:*), Bash(git:*), AskUserQuestion
---

Run an opencode review through the companion.

Raw slash-command arguments:
`$ARGUMENTS`

Core constraint:
- This command is review-only. Do not fix issues, apply patches, or suggest that you are about to.
- Your only job is to run the review and return its output verbatim.

Execution mode:
- If the arguments include `--wait`, run in the foreground without asking.
- If they include `--background`, run in the background without asking.
- Otherwise estimate the size first:
  - working tree: `git status --short --untracked-files=all`, `git diff --shortstat --cached`, `git diff --shortstat`;
  - with `--base <ref>`: `git diff --shortstat <ref>...HEAD`.
  - Untracked files count as reviewable work.
  - Recommend waiting only for a clearly tiny change (about 1–2 files); otherwise recommend background.
  - Then use `AskUserQuestion` once with two options, the recommended one first with ` (Recommended)`:
    `Wait for results` and `Run in background`.
- Only say there is nothing to review when the relevant scope is really empty.

Foreground:
```bash
sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" review "$ARGUMENTS"
```
Return stdout verbatim. Do not fix anything it reports.

Background:
```typescript
Bash({
  command: `sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" review "$ARGUMENTS"`,
  description: "opencode review",
  run_in_background: true
})
```
Do not wait for it. Tell the user: "opencode review started in the background. Check `/opencode:status` for progress."

Notes:
- `--wait`/`--background` stay in the arguments; the companion ignores them.
- For custom focus or a harder challenge, the user wants `/opencode:adversarial-review`.
