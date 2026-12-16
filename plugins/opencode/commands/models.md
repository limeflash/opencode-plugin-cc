---
description: List the models opencode can use here, plus your aliases and default model
argument-hint: '[filter]'
disable-model-invocation: true
allowed-tools: Bash(sh:*)
---

!`sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" models "$ARGUMENTS"`

Present the output as is. To set a default or an alias the user runs
`/opencode:setup --default-model <provider/model>` or `/opencode:setup --alias <name>=<provider/model>`.
