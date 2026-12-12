#!/usr/bin/env bash
# lane: web
# deps: node,tsc
# red-case: login 丢掉 refresh_token / 续期失败不登出 / 事件流地址不从 auth.token 拼 / 落地页不写续期凭据 / 过期令牌返回负延迟 / 读不出 exp 不兜底 → 门必须红
# `check-web-token-refresh.sh` 的夹具：八个文件的精确接线 + 一个真跑的到期算术，按六种
# 坏法各剪一处。这一面的坏法是「15 分钟后屏幕不动」，所以接线与算术都必须实跑证明。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-token-refresh.sh"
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
    mkdir -p "${dir}/deploy/scripts" "${dir}/web/src/api" "${dir}/web/src/auth" \
        "${dir}/web/src/hooks" "${dir}/crates/cog-gateway/src/auth"
    cp "${gate}" "${dir}/deploy/scripts/check-web-token-refresh.sh"
    ln -s "${node_modules}" "${dir}/web/node_modules"
    cat >"${dir}/web/src/api/client.ts" <<'TS'
export async function refreshSession(refreshToken: string) {
  return api.post('/api/v1/auth/refresh', { refresh_token: refreshToken });
}

export async function login(user: string, pass: string) {
  const data: LoginResponse = await api.post('/api/v1/auth/login', { user, pass });
  return {
    accessToken: data.access_token,
    refreshToken: data.refresh_token,
  };
}

type LoginResponse = {
  access_token: string;
  refresh_token: string;
};
TS
    cat >"${dir}/web/src/auth/session.ts" <<'TS'
const REFRESH_KEY = 'cogneva_refresh_token';

export function readRefresh() {
  return localStorage.getItem(REFRESH_KEY);
}
TS
    cat >"${dir}/web/src/auth/tokenLifecycle.ts" <<'TS'
export const REFRESH_LEAD_MS = 60_000;
export const FALLBACK_REFRESH_MS = 30_000;

function decode(part: string): string {
  const b64 = part.replace(/-/g, '+').replace(/_/g, '/');
  const pad = b64.length % 4 === 0 ? '' : '='.repeat(4 - (b64.length % 4));
  return atob(b64 + pad);
}

export function tokenExpiryMs(token: string): number | null {
  const parts = token.split('.');
  if (parts.length !== 3) return null;
  try {
    const claims = JSON.parse(decode(parts[1]));
    return typeof claims.exp === 'number' ? claims.exp * 1000 : null;
  } catch {
    return null;
  }
}

export function nextRefreshDelayMs(expiry: number | null, now: number): number {
  if (expiry === null) return FALLBACK_REFRESH_MS;
  return Math.max(0, expiry - REFRESH_LEAD_MS - now);
}
TS
    cat >"${dir}/web/src/hooks/useAuth.ts" <<'TS'
import { refreshSession } from '@/api/client';
import { nextRefreshDelayMs, tokenExpiryMs } from '@/auth/tokenLifecycle';

export function useAuth() {
  const renew = useCallback(() => {
    if (!refreshToken) {
      signOut();
      return;
    }
    try {
      const next = refreshSession(refreshToken);
      setToken(next);
      schedule(nextRefreshDelayMs(tokenExpiryMs(next), Date.now()));
    } catch {
      signOut();
    }
  }, [refreshToken]);
  return { renew };
}
TS
    cat >"${dir}/web/src/hooks/useEventStream.ts" <<'TS'
export function useEventStream(options: { url: string }) {
  useEffect(() => {
    const ws = new WebSocket(options.url);
    return () => ws.close();
  }, [
    options.url,
  ]);
}
TS
    cat >"${dir}/web/src/App.tsx" <<'TSX'
export function App({ auth }: { auth: { token: string } }) {
  const url = `/ws?token=${auth.token}`;
  useEventStream({ url });
  return <div>{url.length}</div>;
}
TSX
    cat >"${dir}/crates/cog-gateway/src/auth/platform.rs" <<'RS'
fn login_landing_page(d: Landing) -> String {
    format!(
        r#"<script>
const REFRESH_KEY = 'cogneva_refresh_token';
localStorage.setItem(REFRESH_KEY, d.auth.refresh_token);
</script>"#
    )
}
RS
}

run_gate() { # <dir>
    bash "${1}/deploy/scripts/check-web-token-refresh.sh" "$1" 2>&1
}

# 1) 八处接线与算术都对 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "接线与算术都对 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) login 丢掉 refresh_token ⇒ 红。
tree="${work}/drop-refresh"
mk_tree "${tree}"
python3 - "${tree}/web/src/api/client.ts" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("    refreshToken: data.refresh_token,", "    // response carried refresh_token\n    refreshToken: null,")
open(p, "w").write(s)
PY
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'refreshToken: null' <<<"${out}" &&
    ok "丢掉续期凭据 ⇒ 红并点名" ||
    fail "丢掉续期凭据没有判红或没点名（rc=${rc}）：${out}"

# 3) 续期失败不登出 ⇒ 红。
tree="${work}/no-signout"
mk_tree "${tree}"
python3 - "${tree}/web/src/hooks/useAuth.ts" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("    } catch {\n      signOut();\n    }", "    } catch {\n      void 0;\n    }")
open(p, "w").write(s)
PY
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '续期失败分支没有登出' <<<"${out}" &&
    ok "失败不登出 ⇒ 红并点名" ||
    fail "失败不登出没有判红或没点名（rc=${rc}）：${out}"

# 4) 事件流地址不从 auth.token 拼 ⇒ 红。
tree="${work}/ws"
mk_tree "${tree}"
sed -i 's|const url = `/ws?token=${auth.token}`;|const url = `/ws?token=stale`;|' "${tree}/web/src/App.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'auth.token' <<<"${out}" &&
    ok "事件流不跟令牌 ⇒ 红并点名" ||
    fail "事件流不跟令牌没有判红或没点名（rc=${rc}）：${out}"

# 5) 落地页不写续期凭据 ⇒ 红。
tree="${work}/landing"
mk_tree "${tree}"
sed -i '/localStorage.setItem(REFRESH_KEY, d.auth.refresh_token);/d' \
    "${tree}/crates/cog-gateway/src/auth/platform.rs"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '只写访问令牌' <<<"${out}" &&
    ok "落地页缺凭据 ⇒ 红并点名" ||
    fail "落地页缺凭据没有判红或没点名（rc=${rc}）：${out}"

# 6) 过期令牌返回负延迟（而不是 0）⇒ 红。
tree="${work}/negative"
mk_tree "${tree}"
sed -i 's|  return Math.max(0, expiry - REFRESH_LEAD_MS - now);|  return expiry - REFRESH_LEAD_MS - now;|' \
    "${tree}/web/src/auth/tokenLifecycle.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '当场续期' <<<"${out}" &&
    ok "负延迟 ⇒ 红并点名" ||
    fail "负延迟没有判红或没点名（rc=${rc}）：${out}"

# 7) 读不出 exp 不兜底 ⇒ 红。
tree="${work}/no-fallback"
mk_tree "${tree}"
sed -i 's|  if (expiry === null) return FALLBACK_REFRESH_MS;|  if (expiry === null) return 0;|' \
    "${tree}/web/src/auth/tokenLifecycle.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '应走兜底间隔' <<<"${out}" &&
    ok "不兜底 ⇒ 红并点名" ||
    fail "不兜底没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-token-refresh.test: all checks passed"
