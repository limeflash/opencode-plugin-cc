---
description: Ask opencode a one-shot question (read-only, runs outside your repo) and return its answer verbatim
argument-hint: "[--engine codex] [--model <model|alias>] [--effort <variant>] [--file <path>]... <question>"
allowed-tools: Bash(sh:*), PowerShell(& *companion.ps1*)
---

Run the question through the opencode companion and return its answer.

Raw arguments (opaque text; pass them through unchanged as ONE argument):
`$ARGUMENTS`

If the arguments are empty, ask the user what to ask opencode and stop.

Run:

```bash
sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" ask '<raw arguments>'
```

Pass the user's text as ONE argument without letting the shell touch it: wrap the whole raw argument
string in single quotes and write every `'` inside it as `'\''` (never double quotes: `$(...)`,
backticks, `"` and `\` would be expanded or mangled).

Windows: if Bash is unavailable, or the Bash call fails because the shell set-up is too long (an
error that mentions `CLAUDE_ENV_FILE` or what "the shell on Windows accepts"), run the same command
once with the `PowerShell` tool instead:
```powershell
& "${CLAUDE_PLUGIN_ROOT}/scripts/companion.ps1" ask '<raw arguments>'
```
In PowerShell the arguments are also ONE single-quoted word, but every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled (`'` → `''`, `’` → `’’`, …).

Rules:
- Return the command's stdout verbatim. Do not paraphrase, summarise or add commentary.
- opencode runs in a throwaway temp directory with a read-only tool allowlist: it cannot see or
  change the repository. Files the user names with `--file` are copied in for it to read.
- With `--engine codex` the Codex CLI answers instead, in its read-only sandbox (it can still read
  files elsewhere on the disk).
- If the output says opencode is missing or has no provider, tell the user to run `/opencode:setup`.
