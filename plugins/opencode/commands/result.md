---
description: Show the stored final output of a finished opencode job
argument-hint: '[job-id]'
disable-model-invocation: true
allowed-tools: Bash(sh:*)
---

!`sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" result "$ARGUMENTS"`

Present the full output. Do not summarise or condense it. Keep:
- job id, status, model, tokens and cost;
- the complete result: verdict, summary, findings, details, touched files, next steps;
- file paths and line numbers exactly as reported;
- error messages and parse errors;
- follow-up commands such as `opencode -s <session>` and `/opencode:rescue --resume`.

If it is a review, do not fix anything: ask the user which findings, if any, they want fixed.
