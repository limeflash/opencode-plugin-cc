---
description: Check that opencode is installed and signed in, set the default model and aliases, and toggle the stop-time review gate
argument-hint: '[--enable-review-gate|--disable-review-gate] [--default-model <m>] [--gate-model <m>] [--alias <name>=<provider/model>] [--unalias <name>] [--codex-model <m>] [--codex-effort <e>] [--codex-env NAME=VALUE] [--codex-unset-env NAME] [--codex-command-timeout <seconds>]'
allowed-tools: Bash(sh:*), PowerShell(& *companion.ps1*), Bash(npm:*), AskUserQuestion
---

Raw arguments (opaque text; pass them through unchanged as ONE argument): `$ARGUMENTS`

Run once with Bash (the arguments and `--json` go in ONE quoted word; the companion splits it itself):
```bash
sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" setup '<arguments> --json'
```
Wrap the raw arguments in single quotes and write every `'` inside as `'\''` (empty arguments: `'--json'`).

Windows: if Bash is unavailable, or the Bash call fails because the shell set-up is too long (an
error that mentions `CLAUDE_ENV_FILE` or what "the shell on Windows accepts"), run the same command
once with the `PowerShell` tool instead:
```powershell
& "${CLAUDE_PLUGIN_ROOT}/scripts/companion.ps1" setup '<arguments> --json'
```
In PowerShell the arguments are also ONE single-quoted word, but every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled (`'` → `''`, `’` → `’’`, …).

If the result says opencode is not installed and npm is available:
- Use `AskUserQuestion` once: `Install opencode (Recommended)` / `Skip for now`.
- On install, run `npm install -g opencode-ai`, then rerun the setup command above.

If opencode is installed or npm is missing, do not ask about installing.
(Without npm the user can install with `curl -fsSL https://opencode.ai/install | bash`.)

Output:
- Present the final setup report readably: readiness, opencode version and path, providers, default
  model, aliases, review gate, Codex (optional: a missing Codex is not a problem), actions taken, next
  steps.
- If no provider is signed in, keep the guidance to run `!opencode auth login` (the `!` runs it in the
  user's terminal; never ask for or handle API keys yourself).
