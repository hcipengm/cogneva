#!/usr/bin/env bash
# lane: web
# deps: node,tsc
# red-case: 纯折叠读帧里的时间 / 到达记录在提前返回之后 / 状态条没有自己的钟 / 有活而静说成空闲 / 时长说法不对 / 阈值不高于实测静默 → 门必须红
# `check-web-live-pulse.sh` 的夹具：一个按「到达」计数的纯模块 + 分派位置 + 状态条接线，
# 按六种坏法各剪一处。这一面的失败是「断流与空闲同形」，所以判词与阈值都必须真跑。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-live-pulse.sh"
[ -f "${gate}" ] || { echo "FAIL: 门不在：${gate}" >&2; exit 1; }
root="$(git rev-parse --show-toplevel)"
node_modules="${COGNEVA_WEB_NODE_MODULES:-${root}/web/node_modules}"
[ -x "${node_modules}/.bin/tsc" ] || {
    echo "没判：web/node_modules/.bin/tsc 不在（${node_modules}）；这一格在装过依赖的 web 作业里判"
    exit 4
}

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
failures=0
fail() {
    echo "FAIL: $*" >&2
    failures=$((failures + 1))
}
ok() { echo "ok   - $1"; }

mk_tree() { # <dir>
    local dir="$1"
    mkdir -p "${dir}/deploy/scripts" "${dir}/web/src/store" "${dir}/web/src/hooks" "${dir}/web/src/shell"
    cp "${gate}" "${dir}/deploy/scripts/check-web-live-pulse.sh"
    ln -s "${node_modules}" "${dir}/web/node_modules"
    cat >"${dir}/web/src/store/livePulse.ts" <<'TS'
export const PULSE_STALE_MS = 900_000;
const WINDOW_MS = 60_000;
const COLORS = { ok: 'var(--ok)', warn: 'var(--warn)', mute: 'var(--muted)' };

export const EMPTY_PULSE = { total: 0, firstAtMs: null, lastAtMs: null, recent: [] as number[] };

export function foldArrival(p: typeof EMPTY_PULSE, at: number) {
  if (!Number.isFinite(at)) return p;
  const recent = [...p.recent, at].filter((t) => t > at - WINDOW_MS);
  return {
    total: p.total + 1,
    firstAtMs: p.firstAtMs ?? at,
    lastAtMs: Math.max(p.lastAtMs ?? at, at),
    recent,
  };
}

export function framesPerMinute(p: typeof EMPTY_PULSE, now: number) {
  return p.recent.filter((t) => t > now - WINDOW_MS).length;
}

export function humanAge(ms: number) {
  if (ms < 1000) return '刚刚';
  if (ms < 60_000) return `${Math.floor(ms / 1000)} 秒前`;
  return `${Math.floor(ms / 60_000)} 分前`;
}

function verdict(tone: 'ok' | 'warn' | 'mute', text: string, title: string) {
  return { tone, color: COLORS[tone], text, title };
}

export function pulseVerdict(
  p: typeof EMPTY_PULSE,
  now: number,
  status: string,
  inflight?: number | null,
) {
  if (status === 'closed') return verdict('warn', '已断开', '连接已断开，检查网关');
  if (status === 'connecting') return verdict('warn', '连接中', '正在建立连接');
  if (status === 'error') return verdict('warn', '连不上', '连接失败');
  const busy = typeof inflight === 'number' ? inflight : null;
  if (p.total === 0) {
    if (busy !== null && busy > 0) {
      return verdict('warn', `${busy} 条活没干完，一帧都没到`, '有活而一帧没到，按断流处理');
    }
    if (busy === 0) return verdict('mute', '平台空闲，还没有一帧', '一条没做完的活都没有');
    return verdict('mute', '已连接，还没有一帧', '连接正常，还没有事件到达');
  }
  const age = now - (p.lastAtMs ?? now);
  if (age >= PULSE_STALE_MS) {
    const ageText = humanAge(age);
    if (busy !== null && busy > 0) {
      return verdict('warn', `${busy} 条活没干完，最近一帧在${ageText}`, `有活而全静，这是断流：最近一帧在${ageText}`);
    }
    if (busy === 0) return verdict('mute', `平台空闲，最近一帧在${ageText}`, '一条没做完的活都没有，空闲是正常的');
    return verdict('warn', `最近一帧在${ageText}`, `不知有没有活，按可能断流处理：最近一帧在${ageText}`);
  }
  const count = framesPerMinute(p, now);
  const sinceFirst = now - (p.firstAtMs ?? now);
  if (sinceFirst < WINDOW_MS) {
    return verdict('ok', `刚 ${Math.floor(sinceFirst / 1000)} 秒来了 ${count} 帧`, '窗口还没走满，只报实数');
  }
  return verdict('ok', `最近一分钟 ${count} 帧/分`, '连接正常');
}
TS
    cat >"${dir}/web/src/hooks/useEventStream.ts" <<'TS'
import { noteArrival } from '@/store/livePulse';

export function useEventStream(event: { type: string }) {
  noteArrival(Date.now());
  if (event.type === 'message_update' || event.type === 'heartbeat') {
    return null;
  }
  return event;
}
TS
    cat >"${dir}/web/src/shell/StatusBar.tsx" <<'TSX'
export function StatusBar({ o, connectionStatus }: Props) {
  const pulse = useLivePulseStore((state) => state.pulse);
  const now = useNow(1000);
  const inflight = (o.active_tasks ?? 0) + (o.queued_tasks ?? 0);
  const stream = pulseVerdict(pulse, now, connectionStatus, inflight);
  return <span tone={stream.color}>{stream.text}</span>;
}
TSX
}

run_gate() { # <dir>
    bash "${1}/deploy/scripts/check-web-live-pulse.sh" "$1" 2>&1
}

# 1) 整条链接好 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "整条链接好 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 纯折叠读帧里的时间 ⇒ 红。
tree="${work}/timestamp"
mk_tree "${tree}"
sed -i 's|const WINDOW_MS = 60_000;|const WINDOW_MS = 60_000;\nconst _seen = (e: any) => e.timestamp;|' \
    "${tree}/web/src/store/livePulse.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '在读帧里的时间' <<<"${out}" &&
    ok "读帧时间 ⇒ 红并点名" ||
    fail "读帧时间没有判红或没点名（rc=${rc}）：${out}"

# 3) 到达记录在提前返回之后 ⇒ 红。
tree="${work}/order"
mk_tree "${tree}"
python3 - "${tree}/web/src/hooks/useEventStream.ts" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("  noteArrival(Date.now());\n", "")
s = s.replace("  return event;", "  return event;\n  noteArrival(Date.now());".replace("  return", "  //"))
s = s.replace("  // event;\n  noteArrival(Date.now());", "  return event;\n  noteArrival(Date.now());")
open(p, "w").write(s)
PY
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '到达记录在提前返回之后' <<<"${out}" &&
    ok "到达记录在后 ⇒ 红并点名" ||
    fail "到达记录在后没有判红或没点名（rc=${rc}）：${out}"

# 4) 状态条没有自己的钟 ⇒ 红。
tree="${work}/clock"
mk_tree "${tree}"
sed -i 's/  const now = useNow(1000);/  const now = Date.now();/' "${tree}/web/src/shell/StatusBar.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有自己的钟' <<<"${out}" &&
    ok "没有钟 ⇒ 红并点名" ||
    fail "没有钟没有判红或没点名（rc=${rc}）：${out}"

# 5) 有活而静说成空闲 ⇒ 红。
tree="${work}/busy-idle"
mk_tree "${tree}"
sed -i "s/    if (busy !== null \&\& busy > 0) {\n      return verdict('warn', \`\${busy} 条活没干完，最近一帧在\${ageText}\`/XX/" \
    "${tree}/web/src/store/livePulse.ts"
python3 - "${tree}/web/src/store/livePulse.ts" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("    if (busy !== null && busy > 0) {\n      return verdict('warn', `${busy} 条活没干完，最近一帧在${ageText}`",
              "    if (false) {\n      return verdict('warn', `${busy} 条活没干完，最近一帧在${ageText}`")
open(p, "w").write(s)
PY
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '有活而全静要说清有几条活' <<<"${out}" &&
    ok "有活说空闲 ⇒ 红并点名" ||
    fail "有活说空闲没有判红或没点名（rc=${rc}）：${out}"

# 6) 时长说法不对 ⇒ 红。
tree="${work}/human"
mk_tree "${tree}"
sed -i 's/  return `${Math.floor(ms \/ 60_000)} 分前`;/  return `${Math.floor(ms \/ 1000)} 秒前`;/' \
    "${tree}/web/src/store/livePulse.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '两分多' <<<"${out}" &&
    ok "时长说法错 ⇒ 红并点名" ||
    fail "时长说法错没有判红或没点名（rc=${rc}）：${out}"

# 7) 阈值不高于实测静默 ⇒ 红。
tree="${work}/threshold"
mk_tree "${tree}"
sed -i 's/export const PULSE_STALE_MS = 900_000;/export const PULSE_STALE_MS = 600_000;/' \
    "${tree}/web/src/store/livePulse.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '正常静默会被读成断流' <<<"${out}" &&
    ok "阈值过低 ⇒ 红并点名" ||
    fail "阈值过低没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-live-pulse.test: all checks passed"
