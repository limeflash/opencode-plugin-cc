# opencode-plugin-cc

Use the [opencode](https://opencode.ai) CLI from **Claude Code** — one-shot
prompts to any of opencode's 75+ providers (including **GLM 5.2**), read-only,
without leaving your editor.

> **Status: early (M0).** One working command, `/opencode:ask`. Read-only,
> dogfooded on GLM 5.2. The architecture is lifted from the hardened
> [antigravity-plugin-cc](https://github.com/limeflash/antigravity-plugin-cc);
> more commands are on the roadmap below.

## Install

```
/plugin marketplace add limeflash/opencode-plugin-cc
```

Requires `opencode` (`npm i -g opencode-ai`) and Node, plus at least one
provider configured (`opencode auth login`).

## Use

```
/opencode:ask What is 6 times 7?
/opencode:ask --model glm Summarize the tradeoffs of optimistic locking
```

Model aliases: `glm` → `ollama-cloud/glm-5.2` (default), `glm-go` →
`opencode-go/glm-5.2`, or any explicit `provider/model`
(e.g. `anthropic/claude-sonnet-5`). Run `opencode models` for the full list.

## Read-only guarantee

`/opencode:ask` runs opencode **from a throwaway temp dir** (`--dir` + cwd,
repo-locating env stripped, `--auto` off) — opencode has no path to write into
your repo. Verified: 0 repo changes when run from inside a git repo. opencode
has no OS sandbox flag, so this is by-construction isolation (same tier as
antigravity-plugin-cc on native Windows).

## Roadmap

- [x] `/opencode:ask` — read-only one-shot (GLM 5.2 and any provider)
- [ ] `/opencode:review`, `/opencode:adversarial-review` — diff review
- [ ] `/opencode:rescue` (+ status/result/cancel) — write-capable, job-controlled
- [ ] `/opencode:scrape`, `/opencode:doc-to-md` — read-only, SSRF/path-guarded
- [ ] Native Windows PowerShell entry; secret-scan on the prompt; tests + CI

## Credits

Architecture and (planned) hardened guard libs are adapted from
[limeflash/antigravity-plugin-cc](https://github.com/limeflash/antigravity-plugin-cc).
Built on [sst/opencode](https://github.com/sst/opencode). MIT.
