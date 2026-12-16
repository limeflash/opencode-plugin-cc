---
description: Show running and recent opencode jobs for this repository (tokens, cost, phase) and the review-gate state
argument-hint: '[job-id] [--wait] [--timeout-ms <ms>] [--all]'
disable-model-invocation: true
allowed-tools: Bash(sh:*)
---

!`sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" status "$ARGUMENTS"`

Without a job id: present the output as one compact Markdown table of this session's jobs (all jobs with
`--all`). Keep job id, kind, status, phase, elapsed, model, tokens/cost, summary and follow-up commands.
No extra prose.

With a job id: present the full output; do not summarise it.
