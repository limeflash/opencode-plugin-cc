---
description: List the models opencode can use here, plus your aliases and default model
argument-hint: '[filter]'
disable-model-invocation: true
allowed-tools: Bash(sh:*), PowerShell(& *companion.ps1*)
---

Raw arguments (opaque text; pass them through unchanged as ONE argument): `$ARGUMENTS`

Run once with Bash:
```bash
sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" models '<arguments>'
```
Wrap the raw arguments in single quotes and write every `'` inside as `'\''` (empty arguments: `''`).

Windows: if Bash is unavailable, or the Bash call fails because the shell set-up is too long (an
error that mentions `CLAUDE_ENV_FILE` or what "the shell on Windows accepts"), run the same command
once with the `PowerShell` tool instead:
```powershell
& "${CLAUDE_PLUGIN_ROOT}/scripts/companion.ps1" models '<arguments>'
```
In PowerShell the arguments are also ONE single-quoted word, but every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled (`'` → `''`, `’` → `’’`, …).

Present the output as is. To set a default or an alias the user runs
`/opencode:setup --default-model <provider/model>` or `/opencode:setup --alias <name>=<provider/model>`.
