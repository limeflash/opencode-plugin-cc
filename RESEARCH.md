# opencode-plugin-cc — research & design spec

> **Historical (M0 research, opencode 1.17).** Superseded by [DESIGN.md](DESIGN.md), which is the
> current specification and records behaviour re-verified on opencode 1.19. Two claims below turned
> out wrong and are corrected inline:
> - Omitting `--auto` does **not** make a run read-only; opencode still runs write and bash tools.
>   Read-only now uses a generated agent with a tool allowlist (DESIGN.md §4).
> - The answer is not the concatenation of all `text` events, only the text of the last assistant
>   message.

**Goal.** A Claude Code plugin that drives the **opencode** CLI (`sst/opencode`)
the same way `agy` (antigravity-plugin-cc) drives the Antigravity CLI: read-only
`/opencode:ask` / `review` / `adversarial-review` / `scrape` / `doc-to-md`, plus a
write-capable `/opencode:rescue` with job control — all cross-platform (Bash +
Node companion + PowerShell) with the same read-only guarantee and
secret/SSRF/path guards.

**Why opencode specifically.** opencode is an open-source terminal coding agent
that speaks **75+ providers** through the AI SDK + models.dev. That means one
plugin gives Claude Code a delegate that can run on **GLM 5.2 (Z.AI)**,
Claude, GPT, Gemini, local models, etc. — pick the model per call. GLM 5.2 is
the headline motivation (cheap, strong at long-horizon agentic coding).

> Status: **research only.** This doc is meant to be handed to a fresh session
> to implement. Facts marked ⚠️ VERIFY must be confirmed live (run the command)
> before coding against them, exactly like we did for `agy` #76.

---

## 1. What opencode gives us (verified from official docs)

`opencode run "<prompt>"` — non-interactive: processes the prompt, prints the
result to stdout, exits. This is the analogue of `agy --print`.

**Exact `opencode run` flags** (from https://opencode.ai/docs/cli/):

| Flag | Short | Meaning | Our use |
|---|---|---|---|
| `--model` | `-m` | `provider/model` | per-call model, e.g. `zhipuai/glm-5.2` |
| `--format` | — | `default` \| `json` (raw JSON events) | **capture: use `json`** |
| `--dir` | — | directory to run in | **read-only lever: point at a temp dir** |
| `--agent` | — | named agent | optional (map review/ask to agents) |
| `--continue` | `-c` | continue last session | resume support |
| `--session` | `-s` | session id to continue | resume support |
| `--fork` | — | fork session on continue | — |
| `--attach` | — | attach to a running `opencode serve` | perf: skip MCP cold-boot |
| `--file` | `-f` | attach file(s) to the message | doc-to-md staging |
| `--variant` | — | provider reasoning-effort variant | optional |
| `--auto` | — | "auto-approve permissions not explicitly denied" | see §3 |
| `--title` `--share` `--dir` `--port` `--username`/`-u` `--password`/`-p` | | session/server/basic-auth | mostly N/A |

> ⚠️ Gotcha vs agy: here **`-p` = `--password`** and **`-f` = `--file`** (NOT
> print/prompt). Prompt is the positional arg. Don't copy agy's flag habits.

Top-level commands: `serve`, `auth`, `models`, `mcp`, `agent`, `plugin`,
`session`, `stats`, `export`, `import`, `github`, `pr`, `web`, `acp`, `upgrade`,
`uninstall`, `debug`, `db`. Useful ones: `opencode models` (list available →
powers `/opencode:models`), `opencode auth login` (provider setup → powers
`/opencode:setup`), `opencode serve` + `--attach` (optional speed-up).

---

## 2. Output capture — SIMPLER than agy (no #76)

agy needed a stdout/transcript dance because `--print` swallowed non-TTY stdout
(#76). opencode has **`--format json`**, which emits structured events. Plan:

```
opencode run --dir <TMP> --format json -m <model> "<prompt>"
```

Parse the JSON event stream for the **final assistant text** and print it.

- ⚠️ VERIFY the exact JSON event schema by running
  `opencode run --format json "say hi"` and inspecting: is it JSONL (one event
  per line) or one JSON doc? Which event type / field holds the final assistant
  message text (likely something like `{type:"message"|"text", role:"assistant",
  ...}` or a terminal `{type:"done"|"result"}` with the text)? Implement a small
  `lib/opencode-output.mjs` that reads stdout and returns the final text, with a
  fallback to the human `default` format if json parsing yields nothing.
- ⚠️ VERIFY there is no non-TTY hang (agy blocked on stdin). Pipe `</dev/null`
  and capture stdout to a file, same as the agy wrapper, as a precaution.
- Because output is structured, the **transcript-scraping fallback from agy is
  not needed** — delete that whole layer. Keep only: run → read stdout(JSON) →
  extract final text.

---

## 3. Read-only guarantee (the important part)

Like agy `--print`, **`opencode run` auto-approves tool calls** in non-interactive
use ("all permissions are auto-approved for the session"), so absence of a flag
does NOT make it read-only. Two independent mechanisms, use BOTH:

1. **Temp-dir isolation (primary, same as agy 0.6.2).** Run opencode with
   `--dir <throwaway-temp>` AND spawn it with `cwd = <temp>`, and strip
   repo-location env (`CLAUDE_PROJECT_DIR`, `GIT_*`). The user's repo is never
   opencode's working dir, never passed, never in env → it has no path to write
   there. This is the load-bearing guarantee. Reuse agy's model verbatim.
2. **Permission deny / tool exclusion (defense in depth).** opencode has a
   `permission` config (per-tool `allow|ask|deny`) and per the community docs a
   tool-restriction flag. ⚠️ VERIFY the current mechanism in this opencode
   version:
   - Does `opencode run` accept `--excludedTools write,edit,bash,patch` /
     `--allowedTools`? (Listed in some community docs, NOT in the official CLI
     flag table above — may be renamed/removed. Confirm with `opencode run --help`.)
   - Or set `permission: { edit: "deny", bash: "deny", write: "deny", webfetch:
     "allow", read: "allow" }` in an opencode.json placed INSIDE the temp dir
     (opencode reads project config from its `--dir`). This is the robust path
     if the flags don't exist.
   For read-only commands, deny `write`/`edit`/`patch`/`bash` and allow only
   `read`/`grep`/`glob`/`list`/`webfetch`. Belt (temp-dir) + suspenders (deny).

`/opencode:rescue` (write-capable) intentionally runs in the real repo with
writes allowed + `--auto`, guarded by clean-tree check + post-run diff +
worktree `--isolate` — identical to agy rescue. Keep `--dangerously-skip-permissions`
(opencode has it too) only there.

---

## 4. GLM 5.2 / Z.AI setup

Primary path (simplest, recommended for `/opencode:setup`):
1. Get a key at the Z.AI API console (https://z.ai/manage-apikey/apikey-list).
2. `opencode auth login` → choose **Z.AI** (pay-as-you-go) or **Z.AI Coding
   Plan** (subscription) → paste the key. opencode stores it in its own auth
   store (not our concern; we never handle the raw key — good for the secret
   guard boundary).
3. Select the model with `-m` per call, e.g. `-m zhipuai/glm-5.2`.
   ⚠️ VERIFY the exact provider/model id with `opencode models | grep -i glm`
   (could be `zhipuai/glm-5.2`, `z.ai/glm-5.2`, or a coding-plan alias; the
   default was recently bumped to GLM-4.7, so 5.2 must be selected explicitly).

Fallback path (custom OpenAI-compatible provider) if native Z.AI isn't offered
in this version — add to `opencode.json`:
```jsonc
{
  "provider": {
    "zai": {
      "npm": "@ai-sdk/openai-compatible",
      "options": { "baseURL": "https://api.z.ai/api/paas/v4" },   // ⚠️ VERIFY base URL
      "models": { "glm-5.2": { "name": "GLM 5.2" } }
    }
  }
}
```
Key via `ZHIPU_API_KEY` / `ZAI_API_KEY` env (⚠️ VERIFY the var opencode reads).

Plugin convenience: `/opencode:ask --model glm "<prompt>"` with a small alias map
(`glm` → `zhipuai/glm-5.2`, `sonnet` → `anthropic/claude-sonnet-5`, etc.), mirroring
agy's `resolve_model_alias`.

---

## 5. Architecture — reuse ~80% of agy

Copy the agy plugin skeleton and swap the CLI-invocation layer.

**Reuse almost verbatim** (copy from `limeflash/antigravity-plugin-cc`):
- Repo scaffold: `.claude-plugin/marketplace.json`, `plugins/opencode/.claude-plugin/plugin.json`, `package.json`, CI (`.github/workflows/ci.yml`), `.gitattributes` (eol=lf), CONTRIBUTING, SECURITY, NOTICE, CHANGELOG format.
- `lib/secrets.mjs` — secret scanner. **Add Z.AI/GLM key patterns** (Z.AI keys, `ZHIPU_*`) alongside the existing sk-ant/github_pat/etc.
- `lib/inputguard.mjs` — SSRF + path deny-list for `/opencode:scrape` and `/opencode:doc-to-md` (unchanged; already hardened for IPv6/nip.io/UNC/TOCTOU).
- `lib/tracked-jobs.mjs`, `lib/state.mjs`, `lib/git.mjs`, job-control commands (rescue/status/result/cancel), background jobs, worktree isolation.
- PowerShell entry (`opencode-run.ps1`) structure, `Get-NodeResult`, arg-quoting.
- Read-only temp-dir model + env-strip.
- vitest + bats + shellcheck test harness.

**Rewrite** (the CLI seam):
- `scripts/opencode-run.sh` — replaces agy invocation with
  `opencode run --dir <tmp> --format json -m <model> "<prompt>"` and JSON output
  parsing. Drop the transcript.mjs fallback entirely (json is reliable).
- `lib/opencode-output.mjs` — new; parse `--format json` → final assistant text.
- Model alias map for opencode's `provider/model` ids.
- `/opencode:setup` — check `opencode` on PATH + `opencode auth list`; offer
  install (`npm i -g opencode-ai` or the official installer) and Z.AI login.
- `/opencode:models` — wrap `opencode models`.

---

## 6. Command surface

Same shape as agy (`/opencode:` namespace):
- `/opencode:ask <prompt> [--model glm]` — one-shot, read-only.
- `/opencode:review [--base <ref>]`, `/opencode:adversarial-review` — diff review, read-only (staged copies).
- `/opencode:delegate`, `/opencode:research` — subagent delegation.
- `/opencode:rescue` (+ `:status` `:result` `:cancel`) — write-capable, job-controlled.
- `/opencode:scrape <url>`, `/opencode:doc-to-md <path>` — read-only, guarded.
- `/opencode:setup`, `/opencode:models`, `/opencode:help`.
- (Optional) `/opencode:serve` — start/stop a background `opencode serve` and
  make the other commands `--attach` to it for speed.

---

## 7. Security guards
- **Secret scan** the prompt + any staged diff/file before sending to opencode
  (reuse `secrets.mjs`; add Z.AI/Zhipu key shapes). We never touch the raw
  provider key — opencode's own auth store holds it.
- **SSRF / path** guards on scrape URL + doc-to-md path (reuse `inputguard.mjs`).
- **Read-only** = temp-dir + (deny writes). Document the honest guarantee levels
  exactly like agy's SECURITY.md (OS-hard on macOS/Linux/WSL via opencode's own
  sandbox if it has one — ⚠️ VERIFY; by-construction on native Windows).
- ⚠️ VERIFY whether opencode has an OS sandbox (`--sandbox`?) like agy; if yes,
  layer it on the read-only commands.

---

## 8. Open questions — RESOLVED (verified live on opencode 1.17.20)
1. ✅ `--format json` = **JSONL**, one event/line. Answer = ~~concat `part.text`
   from `{type:"text"}` events~~ the text of the last `messageID` only. `{type:"step_finish"}` carries `reason:"stop"` +
   tokens/cost; `{type:"error"}` carries `error.data.message`. Capture is ~1 line.
2. ✅ **No** `--excludedTools`/`--allowedTools` flag. Tool restriction is the
   `permission` config in opencode.json. ~~**`--auto` defaults FALSE** → writes are
   not auto-approved without it.~~ **Wrong (re-verified on 1.19):** without `--auto`
   opencode still wrote files and ran bash. A top-level `permission` deny is also not
   enough (project config deep-merges `allow` over it); see DESIGN.md §4.
3. ✅ No non-TTY hang. `</dev/null` fine, exit 0.
4. ✅ GLM 5.2 = **`ollama-cloud/glm-5.2`** or **`opencode-go/glm-5.2`** (also
   `ollama-cloud/glm-5`, `glm-4.7`). No Z.AI login needed if you hold opencode-go
   / ollama-cloud creds. Verified end-to-end.
5. ✅ **No** `--sandbox` flag → no OS-hard layer; read-only is by-construction
   (temp-dir) only. Same honest tier as agy on native Windows, everywhere.
6. ✅ Install `npm i -g opencode-ai` (1.17.20). Auth in
   `~/.local/share/opencode/auth.json` (`opencode auth login`/`list`); config `opencode.json`.

**M0 built & dogfooded** in `plugins/opencode/`: `/opencode:ask` runs opencode
read-only from a temp dir with `--format json` and captures `part.text`. Live:
GLM 5.2 → "42", `glm-go` → "Paris", read-only held (0 repo changes when run from
inside a repo). Bug fixed: EXIT-trap referenced a function-local temp dir.

## 9. Milestones
- **M0** — scaffold repo `limeflash/opencode-plugin-cc` from the agy skeleton; CI green; `/opencode:setup` + `/opencode:ask` (json capture) working on one provider.
- **M1** — GLM 5.2 end-to-end via `-m`; model alias map; `/opencode:models`.
- **M2** — read-only hardening (temp-dir + deny-writes), review/adversarial-review with staged diffs, secret/SSRF/path guards, tests.
- **M3** — job control (`rescue`/status/result/cancel, background), PowerShell entry, cross-platform validation (Windows/WSL/macOS), dogfood.
- **M4** — scrape/doc-to-md, docs, first release.

## 10. Naming / repo
- New standalone repo `limeflash/opencode-plugin-cc` (non-fork from day one).
- Marketplace: `/plugin marketplace add limeflash/opencode-plugin-cc`, plugin id `opencode`.
- Independent project; no lineage from agy needed beyond "shares its hardened
  guard libs," but a short credit to the agy plugin as the architectural
  template is fair.
