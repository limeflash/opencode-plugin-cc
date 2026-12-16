---
name: opencode-result-handling
description: How to present opencode companion output (reviews, tasks, job results) back to the user
user-invocable: false
---

# Presenting opencode output

- Keep the structure the companion printed: verdict, summary, findings, next steps, footer.
- Review findings stay ordered by severity; keep file paths and line ranges exactly.
- Keep evidence boundaries: if opencode marked something as an inference or uncertain, say so.
- No findings → say that plainly, with at most one line of residual risk.
- If opencode edited files, say so and list the touched files the companion reported. For a
  `--worktree` run, repeat the branch name and the merge / drop commands.
- If the companion reports a read-only violation (files changed during a read-only run), surface it
  first and prominently.
- If a run failed, show the most useful error lines and stop. Do not attempt the task yourself in its place.
- If setup or sign-in is missing, point to `/opencode:setup`; never handle API keys.
- CRITICAL: after presenting review findings, STOP. Do not change code. Ask the user which findings,
  if any, they want fixed.
