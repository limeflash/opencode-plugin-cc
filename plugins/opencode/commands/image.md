---
description: Make or edit a picture with ChatGPT's image generation, through the Codex CLI and its sign-in
argument-hint: "[--out <file>] [--image <file to work from>]... [--force] [--background] <what to draw>"
allowed-tools: Bash(sh:*), PowerShell(& *companion.ps1*), Read
---

Raw arguments (opaque text; pass them through unchanged as ONE argument):
`$ARGUMENTS`

If the arguments are empty, ask what to draw and stop.

Run, with a Bash timeout of 10 minutes:

```bash
sh "${CLAUDE_PLUGIN_ROOT}/scripts/companion" image '<raw arguments>'
```

Pass the text as ONE single-quoted word and write every `'` inside it as `'\''`.

Windows: if Bash is unavailable, or the call fails because the shell set-up is too long (an error that
mentions `CLAUDE_ENV_FILE` or what "the shell on Windows accepts"), run it once with `PowerShell`:
```powershell
& "${CLAUDE_PLUGIN_ROOT}/scripts/companion.ps1" image '<raw arguments>'
```
There every single-quote mark inside — `'`, `‘`, `’`, `‚` or `‛` — is doubled.

- Tell the user where the picture was saved, then open it with `Read` to check that it shows what was
  asked. Say so if it does not; do not make another one unasked, each one uses the user's ChatGPT limit.
- An existing file is replaced only with `--force`, and only when the user asked for that.
- If Codex is not installed, tell the user to run `!npm i -g @openai/codex` and then `!codex login`; if
  it is only not signed in, `!codex login`. Never ask for an API key.
