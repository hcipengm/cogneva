#!/usr/bin/env bash
# lane: static
# red-case: 头名字面量在别处又写一遍 / 网关不读它 / 台账缺 task_id 加列或 INSERT / 运行时漏盖任务身份 → 门必须红
# `check-llm-task-wiring.sh` 的离线夹具：一棵只摆这道门读的那几个文件的最小 crates 树，
# 按四种坏法各剪一刀。这条轴的失败是「账照落、那一列空着」，所以「它看得见没接」必须被证明。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-llm-task-wiring.sh"
[ -f "${gate}" ] || { echo "FAIL: 门不在：${gate}" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
failures=0
fail() {
    echo "FAIL: $*" >&2
    failures=$((failures + 1))
}
ok() { echo "ok   - $1"; }

mk_tree() { # <dir> — 门读的每份文件各摆成它认的形状
    local dir="$1"
    mkdir -p "${dir}/crates/cog-core/src/contract" \
        "${dir}/crates/cog-gateway/src" \
        "${dir}/crates/cog-storage/src/postgres" \
        "${dir}/crates/cog-agent/src/agent_kernel"
    cat >"${dir}/crates/cog-core/src/contract/llm.rs" <<'RS'
pub const LLM_TASK_HEADER: &str = "x-cogneva-task";
RS
    cat >"${dir}/crates/cog-gateway/src/security_gateway.rs" <<'RS'
fn task_header(headers: &Headers) -> Option<String> {
    headers.get(cog_core::LLM_TASK_HEADER).cloned()
}
RS
    cat >"${dir}/crates/cog-core/src/contract/llm_call_event.rs" <<'RS'
pub struct LlmCall {
    pub task_id: Option<String>,
}
RS
    cat >"${dir}/crates/cog-core/src/contract/usage_ledger.rs" <<'RS'
fn as_call(&self) -> LlmCall {
    LlmCall {
        task_id: self.task.clone(),
    }
}
RS
    cat >"${dir}/crates/cog-core/src/contract/event_fact.rs" <<'RS'
fn task_id(&self) -> Option<String> {
    match self {
        EventPayload::LlmCall(call) => call.task_id.clone(),
        _ => None,
    }
}
RS
    cat >"${dir}/crates/cog-storage/src/postgres/event_log.rs" <<'RS'
const INSERT: &str = "INSERT INTO cogneva_event (event_id, task_id) VALUES ($1, $2)";
RS
    cat >"${dir}/crates/cog-agent/src/agent_kernel/runtime.rs" <<'RS'
async fn a(&self) {
    let opts = cog_core::ChatOptions {
        model: "m".into(),
    };
    self.stamp_task(&mut opts);
}
async fn b(&self) {
    let opts = cog_core::ChatOptions {
        model: "m".into(),
    };
    self.stamp_task(&mut opts);
}
RS
    cat >"${dir}/crates/cog-agent/src/producer.rs" <<'RS'
fn declare() {
    with_task("t-1");
}
RS
}

run_gate() { # <dir>
    bash "${gate}" "$1" 2>&1
}

# 1) 全接上 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "四段都接上 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 头名字面量在别处再写一遍 ⇒ 红并列出那一处。
tree="${work}/literal"
mk_tree "${tree}"
cat >"${tree}/crates/cog-agent/src/producer.rs" <<'RS'
fn declare() {
    with_task("t-1");
    let header = "x-cogneva-task";
}
RS
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '头名字面量' <<<"${out}" &&
    ok "字面量第二处 ⇒ 红并列出" ||
    fail "重复字面量没有判红或没列出（rc=${rc}）：${out}"

# 3) 网关不读它 ⇒ 红。
tree="${work}/gateway"
mk_tree "${tree}"
cat >"${tree}/crates/cog-gateway/src/security_gateway.rs" <<'RS'
fn task_header(headers: &Headers) -> Option<String> {
    headers.get("x-unrelated").cloned()
}
RS
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有以 LLM_TASK_HEADER 取名' <<<"${out}" &&
    ok "网关不读 ⇒ 红并点名" ||
    fail "网关不读没有判红或没点名（rc=${rc}）：${out}"

# 4) 调用事实缺 task_id 字段 ⇒ 红。
tree="${work}/no-field"
mk_tree "${tree}"
cat >"${tree}/crates/cog-core/src/contract/llm_call_event.rs" <<'RS'
pub struct LlmCall {
    pub model: String,
}
RS
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有 task_id 字段' <<<"${out}" &&
    ok "调用事实缺 task_id 字段 ⇒ 红并点名" ||
    fail "缺 task_id 字段没有判红或没点名（rc=${rc}）：${out}"

# 4b) 事件表 INSERT 缺 task_id 列 ⇒ 红。
tree="${work}/no-event-column"
mk_tree "${tree}"
cat >"${tree}/crates/cog-storage/src/postgres/event_log.rs" <<'RS'
const INSERT: &str = "INSERT INTO cogneva_event (event_id, writer) VALUES ($1, $2)";
RS
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '列清单里没有 task_id' <<<"${out}" &&
    ok "事件表列清单缺 task_id ⇒ 红并点名" ||
    fail "事件表列清单缺 task_id 没有判红或没点名（rc=${rc}）：${out}"

# 5) 运行时漏盖一处 ⇒ 红（2 处构造、1 处 stamp）。
tree="${work}/unstamped"
mk_tree "${tree}"
python3 - "${tree}/crates/cog-agent/src/agent_kernel/runtime.rs" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("    self.stamp_task(&mut opts);\n}\n", "}\n", 1)
open(p, "w").write(s)
PY
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '漏盖的那条路径' <<<"${out}" &&
    ok "漏盖一处 ⇒ 红并点名" ||
    fail "漏盖没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "llm-task-wiring.test: all checks passed"
