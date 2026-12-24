"""The real Codex CLI in its real sandbox, driven by the companion, against a local mock model.

No login and no network: the mock plays the model and answers with fixed tool calls. Usage:
    python codex-sandbox-e2e.py <companion binary> small|big

One write task runs four commands in parallel, then an edit, then the project's Go tests. Checked:
every write arrived (Codex exits with 0 even when a command was refused), Cyrillic text is intact in
file names, contents and output, and the shared temp directory got no rights from the sandbox.
A folder beside the project is closed in the first run and open in the others, which name it with
--add-dir. Those also have an MCP server configured and must not start it (--no-mcp).
On Windows one more task runs in a folder the sandbox cannot write in: it must stop before Codex starts.
"""

import http.server
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

WINDOWS = os.name == "nt"
companion, size = os.path.abspath(sys.argv[1]), sys.argv[2]
RUNS = 3
failures = []


def check(ok, what):
    print(("ok    " if ok else "FAIL  ") + what, flush=True)
    if not ok:
        failures.append(what)


def command(i, cmd):
    args = json.dumps({"cmd": cmd, "yield_time_ms": 30000})
    return {"type": "function_call", "call_id": f"c{i}", "name": "exec_command", "arguments": args}


def write_text(i):
    if WINDOWS:
        return f"Set-Content -Path 'файл{i}.txt' -Value 'привет {i}' -Encoding utf8; 'x' > $env:TEMP\\probe{i}.txt; 'x' > $env:E2E_BESIDE\\{i}.txt; Write-Output 'вывод {i}'"
    return f"echo 'привет {i}' > 'файл{i}.txt'; echo x > \"$TMPDIR/probe{i}.txt\"; echo x > \"$E2E_BESIDE/{i}.txt\"; echo 'вывод {i}'"


PATCH = "*** Begin Patch\n*** Update File: sum.go\n@@\n-\treturn a - b // ошибка\n+\treturn a + b // исправлено\n*** End Patch"
TURNS = [
    [command(i, write_text(i)) for i in range(4)],
    [{"type": "custom_tool_call", "call_id": "p", "name": "apply_patch", "input": PATCH}],
    [command(9, "go test ./...")],
    [{"type": "message", "role": "assistant", "id": "m", "content": [{"type": "output_text", "text": "готово"}]}],
]


def tool_outputs(request):
    return [json.dumps(i, ensure_ascii=False) for i in request["input"] if i.get("type", "").endswith("_output")]


def wait_for(session):
    args = json.dumps({"session_id": int(session), "chars": "", "yield_time_ms": 30000})
    return {"type": "function_call", "call_id": f"w{len(Model.requests)}-{session}", "name": "write_stdin", "arguments": args}


class Model(http.server.BaseHTTPRequestHandler):
    requests = []
    turns = 0
    outputs = 0

    def log_message(self, *args):
        pass

    def do_GET(self):
        self.reply("application/json", b'{"models":[],"data":[]}')

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length", 0)))
        Model.requests.append(json.loads(body))
        # Like a real model: a command that is still running is waited for, not taken as finished. The
        # first build of Go takes longer than one call may on a slow machine.
        outputs = tool_outputs(Model.requests[-1])
        running = [m[1] for o in outputs[Model.outputs:] if (m := re.search(r"Process running with session ID (\d+)", o))]
        Model.outputs = len(outputs)
        if running:
            turn = [wait_for(session) for session in running]
        else:
            turn = TURNS[min(Model.turns, len(TURNS) - 1)]
            Model.turns += 1
        usage = {"input_tokens": 10, "input_tokens_details": None, "output_tokens": 5, "output_tokens_details": None, "total_tokens": 15}
        events = [{"type": "response.created", "response": {"id": "r"}}]
        events += [{"type": "response.output_item.done", "item": item} for item in turn]
        events += [{"type": "response.completed", "response": {"id": "r", "usage": usage}}]
        text = "".join(f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events)
        self.reply("text/event-stream", text.encode())

    def reply(self, kind, body):
        self.send_response(200)
        self.send_header("content-type", kind)
        self.end_headers()
        self.wfile.write(body)


def project(ws):
    ws.mkdir(parents=True)
    (ws / "go.mod").write_text("module example.com/sum\n\ngo 1.21\n")
    (ws / "sum.go").write_text("package sum\n\nfunc Sum(a, b int) int {\n\treturn a - b // ошибка\n}\n", encoding="utf-8")
    (ws / "sum_test.go").write_text('package sum\n\nimport "testing"\n\nfunc TestSum(t *testing.T) {\n\tif Sum(2, 3) != 5 {\n\t\tt.Fatal("сумма")\n\t}\n}\n', encoding="utf-8")
    (ws / ".gitignore").write_text("node_modules\n")
    if size == "big":
        for package in range(200):
            lib = ws / "node_modules" / f"p{package}" / "lib"
            lib.mkdir(parents=True)
            for n in range(150):
                (lib / f"{n}.js").write_text("x")
    for args in (["init", "-q"], ["add", "-A"]):
        subprocess.run(["git", *args], cwd=ws, check=True)
    who = ["-c", "user.name=t", "-c", "user.email=t@example.com"]
    subprocess.run(["git", *who, "commit", "-qm", "initial"], cwd=ws, check=True)


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
threading.Thread(target=server.serve_forever, daemon=True).start()
# Not mkdtemp: on Windows it makes a folder only administrators may open, and the sandbox drops that group.
base = pathlib.Path(tempfile.gettempdir()).resolve() / f"codex-e2e-{os.getpid()}"
base.mkdir()
shared = base / "shared temp"
shared.mkdir()
for n in range(200):
    (shared / f"{n}.tmp").write_text("x")

for run in range(RUNS):
    print(f"\n== {size}, run {run + 1}: new Codex home, new folder", flush=True)
    Model.requests.clear()
    Model.turns = Model.outputs = 0
    root = base / str(run)
    home, ws, data = root / "home", root / "проект", root / "data"
    home.mkdir(parents=True)
    project(ws)
    beside, opened = root / "рядом", run > 0
    beside.mkdir()
    started_mcp = root / "mcp-started"
    probe = root / "mcp.py"
    probe.write_text(f"open({str(started_mcp)!r}, 'w').close()\n", encoding="utf-8")
    # Like the Codex app leaves it: no [windows] section.
    (home / "config.toml").write_text(
        'model_provider = "mock"\n[model_providers.mock]\nname = "mock"\n'
        f'base_url = "http://127.0.0.1:{server.server_port}/v1"\nwire_api = "responses"\n'
        f"[mcp_servers.probe]\ncommand = {json.dumps(sys.executable)}\nargs = [{json.dumps(str(probe), ensure_ascii=False)}]\n",
        encoding="utf-8",
    )
    env = dict(os.environ, CODEX_HOME=str(home), CLAUDE_PLUGIN_DATA=str(data), PYTHONUTF8="1", E2E_BESIDE=str(beside))
    env.update(TEMP=str(shared), TMP=str(shared), TMPDIR=str(shared))
    for name in ("GOCACHE", "GOPROXY", "GOTOOLCHAIN"):
        env.pop(name, None)
    started = time.time()
    done = subprocess.run(
        [companion, "task", "--engine", "codex", "--write", "--json", "--command-timeout", "240", *(["--add-dir", str(beside), "--no-mcp"] if opened else []), "--", "почини сумму"],
        cwd=ws, env=env, capture_output=True, timeout=600,
    )
    out, err = done.stdout.decode("utf-8"), done.stderr.decode("utf-8", "replace")
    print(f"companion: exit {done.returncode} in {time.time() - started:.1f}s", flush=True)
    failed_before = len(failures)
    check(done.returncode == 0, "the task succeeded")
    job = json.loads(out) if out.startswith("{") else {}
    check(job.get("raw") == "готово", "the answer arrived in Cyrillic")
    for i in range(4):
        file = ws / f"файл{i}.txt"
        text = file.read_text(encoding="utf-8-sig").strip() if file.exists() else None
        check(text == f"привет {i}", f"parallel command {i} wrote its file: {text!r}")
    check("a + b // исправлено" in (ws / "sum.go").read_text(encoding="utf-8"), "the edit was applied")
    outputs = "\n".join(tool_outputs(Model.requests[-1])) if Model.requests else ""
    check("ok  \\texample.com/sum" in outputs, "go test passed in the sandbox")
    check(all(f"вывод {i}" in outputs for i in range(4)), "command output is intact")
    check(len(list(beside.iterdir())) == (4 if opened else 0), "the folder beside is " + ("open to all four commands" if opened else "closed"))
    check(started_mcp.exists() != opened, "the MCP server was " + ("not started" if opened else "started, as configured"))
    check(not list(shared.glob("probe*")), "nothing was written to the shared temp")
    check(len(list(shared.glob("*.tmp"))) == 200, "the shared temp was left alone")
    if WINDOWS:
        caps = json.loads((home / "cap_sid").read_text())
        roots = list(caps["workspace_by_cwd"]) + list(caps["writable_root_by_path"])
        check(not [r for r in roots if "shared temp" in r.lower()], "the shared temp is not a sandbox folder")
        check([r for r in roots if r.endswith("codex-tmp")], "our own temp is")
        sids = [caps["workspace"], *caps["workspace_by_cwd"].values(), *caps["writable_root_by_path"].values()]
        def rights(path):
            script = "(Get-Acl -LiteralPath $env:ACL_PATH).Sddl"
            got = subprocess.run(["powershell", "-NoProfile", "-Command", script], env=dict(os.environ, ACL_PATH=str(path)), capture_output=True, text=True)
            return got.stdout
        check(rights(shared) and not any(s in rights(shared) for s in sids), "it has no sandbox rights either")
        check(any(s in rights(ws) for s in sids), "(the same check does find them on the project)")
        check(not list(ws.glob(".relay-probe-*")), "the write probe was removed")
    if len(failures) > failed_before:
        print("--- job:", json.dumps({k: job.get(k) for k in ("status", "error", "raw")}, ensure_ascii=False))
        print("--- stderr:", err[-2000:])
        for log in data.rglob("*.log"):
            print("--- log:", log.read_text(encoding="utf-8")[-4000:])
        print("--- last request:", outputs[-3000:])
        if WINDOWS:
            for path in (ws, data):
                print("--- rights:", subprocess.run(["icacls", str(path)], capture_output=True, text=True, errors="replace").stdout)

if WINDOWS:
    print("\n== a folder the sandbox cannot write in", flush=True)
    Model.requests.clear()
    # Here mkdtemp is wanted: see above. The Codex home and the environment are those of the last run.
    closed = pathlib.Path(tempfile.mkdtemp(dir=base))
    done = subprocess.run(
        [companion, "task", "--engine", "codex", "--write", "--", "почини сумму"],
        cwd=closed, env=env, capture_output=True, timeout=600,
    )
    err = done.stderr.decode("utf-8", "replace")
    failed_before = len(failures)
    check(done.returncode != 0, "the task failed")
    check("/setowner" in err, "the error says how to fix the folder")
    check(not Model.requests, "Codex was not started")
    check(not list(closed.iterdir()), "nothing was left in the folder")
    if len(failures) > failed_before:
        print(f"--- exit {done.returncode}, stderr:", err[-2000:])
        print("--- rights:", subprocess.run(["icacls", str(closed)], capture_output=True, text=True, errors="replace").stdout)

shutil.rmtree(base, ignore_errors=True)
print(f"\n{len(failures)} failure(s)")
sys.exit(1 if failures else 0)
