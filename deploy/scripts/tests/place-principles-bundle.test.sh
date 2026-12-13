#!/usr/bin/env bash
# lane: static
# 投放那一步的夹具：签名、放进对象存储、印三格。
#
# 判的是三件事：印出的 sha256 是**载荷**的（不是密封信封的——两个值不同，拿错一个
# 启动时验不过）；包装不进去或没读回就不印三格（命令退 0 不等于对象在）；签名脚本
# 失败时点名它、而不是把一份没签的包当成包。
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PLACE="$HERE/../place-principles-bundle.sh"
[ -x "$PLACE" ] || { printf 'FAIL  投放脚本不可执行：%s\n' "$PLACE" >&2; exit 1; }

pass=0 fail=0
report() { # $1 实际，$2 期望，$3 名字
    if [ "$1" = "$2" ]; then printf 'ok    %s\n' "$3"; pass=$((pass + 1));
    else printf 'FAIL  %s\n      实际=%s\n      期望=%s\n' "$3" "$1" "$2" >&2; fail=$((fail + 1)); fi
}

work="$(mktemp -d)" || exit 3
trap 'rm -rf "$work"' EXIT

printf '{"version":1,"built_at":"x","principles":[]}\n' >"$work/payload.json"
printf 'not-a-key\n' >"$work/key.pem"

# 假签名脚本：--print-public 印公钥；否则把载荷包一层写到 --out。
cat >"$work/seal.py" <<'PY'
import json, sys
args = sys.argv[1:]
if "--print-public" in args:
    print("cHVibGljLWtleQ==")
    raise SystemExit(0)
out = args[args.index("--out") + 1]
payload = args[args.index("--payload") + 1]
with open(payload, "rb") as f:
    data = f.read()
with open(out, "w", encoding="utf-8") as f:
    json.dump({"alg": "ed25519", "key_id": "k", "payload": data.decode(), "signature": "s"}, f)
PY

# 假 cogneva：只在对象 key 不以 fail- 开头时印出那两格。
cat >"$work/cogneva" <<'SH'
#!/usr/bin/env bash
[ "$1" = "put-object" ] || exit 9
[ -r "$2" ] || exit 8
case "$3" in fail-*) echo "upload refused" >&2; exit 7 ;; esac
printf 'key=%s sha256=%s bytes=1 stored=fake://%s\n' "$3" 0 "$3"
SH
chmod +x "$work/cogneva"

run() { set +e; OUT="$(bash "$PLACE" "$@" 2>&1)"; RC=$?; set -e; }

run --payload "$work/payload.json" --key "$work/key.pem" --key-id k \
    --seal "$work/seal.py" --cogneva "$work/cogneva" --object-key principles/bundle.json
report "$RC" 0 "投放成功：退出码"
want_sha="$(sha256sum "$work/payload.json" | cut -d' ' -f1)"
case "$OUT" in *"COGNEVA_PRINCIPLE_BUNDLE_SHA256=$want_sha"*) report yes yes "sha256 是载荷的，不是信封的";; *) report "${OUT:-空}" sha "sha256 是载荷的，不是信封的";; esac
case "$OUT" in *"COGNEVA_PRINCIPLE_BUNDLE_KEY=principles/bundle.json"*) report yes yes "key 是投放的那一格";; *) report "$OUT" key "key 是投放的那一格";; esac
case "$OUT" in *"COGNEVA_PRINCIPLE_BUNDLE_PUBKEY=cHVibGljLWtleQ=="*) report yes yes "公钥原样印出";; *) report "$OUT" pub "公钥原样印出";; esac

run --payload "$work/payload.json" --key "$work/key.pem" --key-id k \
    --seal "$work/seal.py" --cogneva "$work/cogneva" --object-key fail-bundle
report "$RC" 1 "装不进去：退出码"
case "$OUT" in *"COGNEVA_PRINCIPLE_BUNDLE_KEY="*) report has-env none "装不进去：不印三格";; *) report none none "装不进去：不印三格";; esac

run --payload "$work/payload.json" --key "$work/key.pem" --key-id k
report "$RC" 2 "缺签名脚本：退出码"

printf 'import sys\nsys.stderr.write("签名坏了\\n")\nsys.exit(1)\n' >"$work/bad.py"
run --payload "$work/payload.json" --key "$work/key.pem" --key-id k \
    --seal "$work/bad.py" --cogneva "$work/cogneva"
report "$RC" 1 "签名失败：退出码"
case "$OUT" in *"签名失败"*) report yes yes "签名失败：点名";; *) report "$OUT" 签名失败 "签名失败：点名";; esac

# 只要环境值（不投放）：仍要算载荷摘要，且不调用 cogneva。
cat >"$work/cogneva-refuse" <<'SH'
#!/usr/bin/env bash
exit 5
SH
chmod +x "$work/cogneva-refuse"
run --payload "$work/payload.json" --key "$work/key.pem" --key-id k \
    --seal "$work/seal.py" --cogneva "$work/cogneva-refuse" --print-env-only
report "$RC" 0 "只印环境：退出码"
case "$OUT" in *"COGNEVA_PRINCIPLE_BUNDLE_SHA256=$want_sha"*) report yes yes "只印环境：sha 是载荷的";; *) report "$OUT" sha "只印环境：sha 是载荷的";; esac

printf '\nplace-principles-bundle: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
