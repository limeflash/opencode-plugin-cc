#!/usr/bin/env bash
# opencode-run.sh — read-only /opencode:* commands (M0: ask).
#
# Read-only guarantee: opencode runs FROM a throwaway temp dir (--dir + cwd),
# the repo is never its dir / cwd / env, and --auto is NOT passed (writes are
# not auto-approved). opencode has no OS sandbox flag, so the temp-dir is the
# guard — same model as agy 0.6.2.
# ponytail: temp-dir + no --auto only; add an opencode.json permission-deny
#   block (edit/bash: deny) as belt-and-suspenders once the exact keys are
#   confirmed against the installed opencode version.
set -euo pipefail

# Cleanup as a guarded global: the EXIT trap fires after cmd_ask's frame is
# gone, so `tmp` must be a global that always exists (set -u) — a function-local
# would be unbound at trap time.
tmp=""
cleanup() { [ -n "${tmp:-}" ] && rm -rf "$tmp"; return 0; }
trap cleanup EXIT

resolve_model() {
  case "$1" in
    ""|glm|glm-5.2) echo "ollama-cloud/glm-5.2" ;;   # default
    glm-go)         echo "opencode-go/glm-5.2" ;;
    *)              echo "$1" ;;                       # explicit provider/model
  esac
}

cmd_ask() {
  local model=""
  if [ "${1:-}" = "--model" ]; then model="$2"; shift 2; fi
  model="$(resolve_model "$model")"
  local prompt="${1:-}"
  [ -n "$prompt" ] || { echo "error: ask requires a prompt argument" >&2; exit 64; }
  command -v opencode >/dev/null 2>&1 || { echo "error: opencode not found. Install: npm i -g opencode-ai" >&2; exit 127; }
  command -v node >/dev/null 2>&1 || { echo "error: this command needs Node.js (JSON output capture)." >&2; exit 127; }

  tmp="$(mktemp -d)" || { echo "error: could not create temp dir" >&2; exit 1; }
  local dir_arg="$tmp"
  command -v cygpath >/dev/null 2>&1 && dir_arg="$(cygpath -w "$tmp")"

  local out="$tmp/out.jsonl"
  # READ-ONLY run: from temp dir, --dir temp, no --auto, repo-locating env stripped.
  ( cd "$tmp" && env -u CLAUDE_PROJECT_DIR -u GIT_DIR -u GIT_WORK_TREE -u GIT_INDEX_FILE -u GIT_COMMON_DIR \
      opencode run --dir "$dir_arg" --format json -m "$model" "$prompt" \
      </dev/null >"$out" 2>"$tmp/err" ) || true

  # Capture: --format json is JSONL; the answer is part.text from {type:"text"}
  # events (concat). {type:"error"} carries the failure message.
  local answer
  answer="$(node -e '
    const fs=require("fs");
    const lines=fs.readFileSync(process.argv[1],"utf8").split(/\r?\n/).filter(Boolean);
    const out=[]; let err="";
    for(const l of lines){let e;try{e=JSON.parse(l)}catch{continue}
      if(e.type==="text"&&e.part&&typeof e.part.text==="string")out.push(e.part.text);
      else if(e.type==="error")err=(e.error&&e.error.data&&e.error.data.message)||(e.error&&e.error.name)||"error";
    }
    if(out.length){process.stdout.write(out.join(""))}
    else{process.stderr.write(err||"no answer");process.exit(1)}
  ' "$out" 2>"$tmp/nerr")" || {
    echo "error: opencode returned no answer — $(cat "$tmp/nerr" 2>/dev/null); $(head -1 "$tmp/err" 2>/dev/null)" >&2
    exit 1
  }
  printf '%s\n' "$answer"
}

sub="${1:-help}"; shift || true
case "$sub" in
  ask)            cmd_ask "$@" ;;
  help|-h|--help) echo "opencode-run.sh ask [--model <alias>] <prompt>  (aliases: glm, glm-go, or provider/model)" ;;
  *)              echo "error: unknown subcommand '$sub'" >&2; exit 64 ;;
esac
