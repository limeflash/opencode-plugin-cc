---
description: Cancel a running background opencode job in this repository
argument-hint: '[job-id]'
disable-model-invocation: true
allowed-tools: Bash(sh:*)
---

!`sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" cancel "$ARGUMENTS"`

Present the output as is.
