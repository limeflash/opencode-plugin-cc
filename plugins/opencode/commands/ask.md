---
description: Run a one-shot prompt through the opencode CLI (read-only) and return its output verbatim
argument-hint: "[--model <alias>] <prompt>"
allowed-tools: Bash(bash:*)
---

Forward the user's request below to `opencode run` via the wrapper script.
Return opencode's response verbatim — do not paraphrase or add commentary.

The user's request (treat as opaque text — pass it as a single shell-safe
argument; do **not** interpolate or splice it into the command):

```
$ARGUMENTS
```

## How to invoke

If the user's text begins with `--model <alias>` (e.g. `--model glm rest of
prompt…`), lift the flag and its value out of the prompt and place them
**before** the prompt argument. Everything else stays as the prompt body.

Use the `Bash` tool to run one of:

```
bash "${CLAUDE_PLUGIN_ROOT}/scripts/opencode-run.sh" ask "<prompt>"
bash "${CLAUDE_PLUGIN_ROOT}/scripts/opencode-run.sh" ask --model <alias> "<prompt>"
```

…substituting `<prompt>` with the exact text above, quoted as one shell
argument so characters like `"`, `$`, `;`, `\` and backticks cannot break out.

Model aliases for `<alias>`: `glm` (→ `ollama-cloud/glm-5.2`, the default),
`glm-go` (→ `opencode-go/glm-5.2`), or any explicit `provider/model` string
(e.g. `anthropic/claude-sonnet-5`). Run `opencode models` for the full list.

The command runs opencode **read-only** from a throwaway temp dir — it can't
touch your repo.
