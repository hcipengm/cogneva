#!/usr/bin/env bash
# lane: static
# `read-ci-red.sh` 的离线标本：假代理按路径回 GitHub 的 JSON，判的是这条读回的形状。
#
# 钉四条：没有红 ⇒ 0；有红 ⇒ 1 并逐条印 job／step 与日志尾巴；没有这条 rev 的运行 ⇒ 3；
# 响应形状不认识 ⇒ 3。日志取不到时印一行“不当作这一 job 通过”，退出码仍是 1。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
script="${repo}/deploy/scripts/read-ci-red.sh"
[ -f "$script" ] || { echo "FAIL: 脚本不在：$script" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

python3 - "$work" <<'PY' &
import http.server, json, socketserver, sys, pathlib
work = pathlib.Path(sys.argv[1])
RUNS_RED = {"workflow_runs": [{"id": 11, "name": "CI", "conclusion": "failure", "status": "completed"}]}
RUNS_GREEN = {"workflow_runs": [{"id": 12, "name": "CI", "conclusion": "success", "status": "completed"}]}
RUNS_NOLOG = {"workflow_runs": [{"id": 13, "name": "CI", "conclusion": "failure", "status": "completed"}]}
RUNS_PENDING = {"workflow_runs": [{"id": 14, "name": "CI", "conclusion": None, "status": "in_progress"}]}
JOBS = {"jobs": [
    {"id": 21, "name": "Test", "conclusion": "success", "steps": []},
    {"id": 22, "name": "Entry Scripts Lint", "conclusion": "failure", "steps": [
        {"name": "Ensure promtool", "conclusion": "failure"},
        {"name": "Entry scripts", "conclusion": "skipped"}]},
]}
JOBS_NOLOG = {"jobs": [{"id": 23, "name": "Windows", "conclusion": "failure", "steps": [
    {"name": "bootstrap.ps1", "conclusion": "failure"}]}]}
LOG = "line one\npromtool-fetch: 解包失败\n  tar: Not found in archive\n"

class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        path = self.path.split("?")[0]
        if path.endswith("/runs/13/jobs"):
            body, code = JOBS_NOLOG, 200
        elif "/actions/runs/" in path and path.endswith("/jobs"):
            body, code = JOBS, 200
        elif path.endswith("/actions/jobs/23/logs"):
            body, code = {"message": "no log"}, 404
        elif path.endswith("/actions/jobs/22/logs"):
            body, code = LOG, 200
        elif path.endswith("/actions/runs"):
            q = self.path.split("?", 1)[1] if "?" in self.path else ""
            sha = ""
            for part in q.split("&"):
                if part.startswith("head_sha="):
                    sha = part.split("=", 1)[1]
            if sha.startswith("a"):
                body, code = RUNS_GREEN, 200
            elif sha.startswith("c"):
                body, code = {"workflow_runs": []}, 200
            elif sha.startswith("d"):
                body, code = "not json", 200
            elif sha.startswith("e"):
                body, code = RUNS_NOLOG, 200
            elif sha.startswith("f"):
                body, code = RUNS_PENDING, 200
            else:
                body, code = RUNS_RED, 200
        else:
            body, code = {"message": "nope"}, 404
        if isinstance(body, dict) and "workflow_runs" in body:
            for r in body["workflow_runs"]:
                r["head_sha"] = sha
        raw = body if isinstance(body, str) else json.dumps(body)
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(raw.encode())

    def log_message(self, *a):
        pass

with socketserver.TCPServer(("127.0.0.1", 0), H) as srv:
    (work / "port").write_text(str(srv.server_address[1]))
    srv.serve_forever()
PY
server_pid=$!
trap 'kill "$server_pid" 2>/dev/null; rm -rf "$work"' EXIT
for _ in $(seq 1 50); do [ -s "$work/port" ] && break; sleep 0.1; done
port="$(cat "$work/port" 2>/dev/null || true)"
[ -n "$port" ] || { echo "FAIL: 假代理没起来" >&2; exit 1; }

# 40 位十六进制：脚本会用本机仓解析短 sha；夹具用不可能命中的全文，让服务端按首字母分流。
a="$(printf 'a%.0s' $(seq 1 40))"; b="$(printf 'b%.0s' $(seq 1 40))"
c="$(printf 'c%.0s' $(seq 1 40))"; d="$(printf 'd%.0s' $(seq 1 40))"
e="$(printf 'e%.0s' $(seq 1 40))"; f="$(printf 'f%.0s' $(seq 1 40))"
run() { COGNEVA_CI_BASE="http://127.0.0.1:${port}" COGNEVA_CI_REPO=o/r bash "$script" "$@" 2>&1; }

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  - %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL  - %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
  printf 'FAIL  - %s\n        期望含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -20 >&2; fail=$((fail + 1)); fi; }

out="$(run "$a")"; rc=$?
ck_rc "没有红 ⇒ 0" 0 "$rc"
ck_has "说清没有红" "已结束运行没有失败的" "$out"

out="$(run "$b")"; rc=$?
ck_rc "有红 ⇒ 1" 1 "$rc"
ck_has "点名失败的 job" "Entry Scripts Lint" "$out"
ck_has "点名失败的那一步" "Ensure promtool" "$out"
ck_has "印日志尾巴" "Not found in archive" "$out"

out="$(run "$c")"; rc=$?
ck_rc "没有这条 rev 的运行 ⇒ 3" 3 "$rc"
ck_has "说清是没读到" "没读到" "$out"

out="$(run "$d")"; rc=$?
ck_rc "形状不认识 ⇒ 3" 3 "$rc"

# 运行还没结束：不是绿，也不是红。
out="$(run "$f")"; rc=$?
ck_rc "运行没结束 ⇒ 3" 3 "$rc"
ck_has "说清没结论" "没结论，不是绿" "$out"

# 日志取不到：退出码仍是 1（有红），但明确说这一 job 不能当通过。
out="$(run "$e")"; rc=$?
ck_rc "有红但日志取不到 ⇒ 1" 1 "$rc"
ck_has "说清日志没取到就不当通过" "不当作这一 job 通过" "$out"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
