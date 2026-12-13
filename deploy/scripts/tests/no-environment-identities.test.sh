#!/usr/bin/env bash
# lane: static
# A tree may carry shapes and protocol constants, never an environment
# identity. A host name, a site label, a real address, a static PV or a
# discovery rung that reads a local file is an identity: it breaks when the
# scenario changes and it leaks the deployment. Derive identities from cluster
# state/readings, or persist them in the event-stream database.
set -u
cd "$(git rev-parse --show-toplevel)" || exit 2
# No naming scheme and no known address ranges here: those are the current
# environment, not the rule. Real names/IPs are caught by the measured gate
# (no-measured-environment-identities.test.sh, self-hosted), which derives the
# set from kubectl/easytier at run time. This local gate only rejects shapes.
static_pv_pat='kind:[[:space:]]*PersistentVolume$'
affinity_pat='kubernetes\.io/hostname,[[:space:]]*operator:[[:space:]]*In,[[:space:]]*values:'
sites_pat='^[[:space:]]+cacheSites:[[:space:]]*$'
conf_rung='rancher/k3s/config\.yaml'
fail=0
while IFS= read -r f; do
  hits=$(grep -nE "$static_pv_pat|$affinity_pat|$sites_pat" "$f" 2>/dev/null || true)
  if [ -n "$hits" ]; then printf '%s\n%s\n' "$f" "$hits"; fail=1; fi
done < <(git ls-files)
if grep -nE "$conf_rung" crates/bootstrap/src/discovery.rs >/dev/null 2>&1; then
  echo "crates/bootstrap/src/discovery.rs: discovery reads a local k3s config file"
  fail=1
fi
if [ "$fail" -ne 0 ]; then
  echo
  echo "环境身份必须推导或持久化，不能写进树里。" >&2
  exit 1
fi

# 注入自检：一个门只在「当前这棵树恰好干净」时被读到绿，等于没人判过它。伪造一份
# 测量读集（nodes JSON + 本机 hostname/ip 桩），把列表外的 hostname 与 IP 注入三处
# ——真实清单、注释、夹具——测量门必须红且逐一点名；把同一批位置换成合法占位，必须
# 绿（注释与夹具的拼写不得误报）；读集缺失必须 4（量不到不是相等）。全程用桩，不碰
# 集群，因此这一格仍然是 lane=static。
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/bin" "$work/tree"
cat >"$work/bin/hostname" <<'SH'
#!/usr/bin/env bash
echo fixture-host
SH
cat >"$work/bin/ip" <<'SH'
#!/usr/bin/env bash
echo '2: eth-fixture inet 203.0.113.77/24 brd 203.0.113.255 scope global eth-fixture'
SH
cat >"$work/bin/easytier-cli" <<'SH'
#!/usr/bin/env bash
exit 1
SH
cat >"$work/bin/kubectl" <<'SH'
#!/usr/bin/env bash
exit 1
SH
chmod +x "$work/bin/hostname" "$work/bin/ip" "$work/bin/easytier-cli" "$work/bin/kubectl"
cat >"$work/nodes.json" <<'JSON'
{"items":[{"metadata":{"name":"injected-host-7f3a","labels":{"cogneva.io/site":"fixture-site","kubernetes.io/hostname":"injected-host-7f3a"}},"status":{"addresses":[{"type":"InternalIP","address":"198.51.100.42"}]}}]}
JSON
run_measured() { # $1 = 扫描清单；$2 = nodes JSON 或空
  COGNEVA_NODES_JSON="$2" \
    COGNEVA_EASYTIER_PEERS='' \
    COGNEVA_SCAN_FILES="$1" \
    PATH="$work/bin:$PATH" \
    bash deploy/scripts/tests/no-measured-environment-identities.test.sh
}
printf 'metadata:\n  name: injected-host-7f3a\n' >"$work/tree/manifest.yaml"
printf '# the node injected-host-7f3a serves fixture-site\nname: x\n' >"$work/tree/comment.yaml"
printf 'const ADDRESS: &str = "198.51.100.42";\n' >"$work/tree/fixture_test.rs"
printf '%s\n' "$work/tree/manifest.yaml" "$work/tree/comment.yaml" "$work/tree/fixture_test.rs" >"$work/injected.list"
injected_out="$(run_measured "$work/injected.list" "$work/nodes.json" 2>&1)"
injected_status=$?
if [ "$injected_status" -ne 1 ]; then
  printf '注入的三处身份没有让测量门变红（退出码 %s）：%s\n' "$injected_status" "$injected_out" >&2
  fail=1
else
  for f in manifest.yaml comment.yaml fixture_test.rs; do
    case "$injected_out" in
    *"$work/tree/$f:"*) ;;
    *)
      printf '测量门红了，但没有点名注入位置 %s：%s\n' "$f" "$injected_out" >&2
      fail=1
      ;;
    esac
  done
fi
printf 'metadata:\n  name: example.com\n' >"$work/tree/manifest.yaml"
printf '# placeholder 192.0.2.9 is TEST-NET-1, not this environment\nname: x\n' >"$work/tree/comment.yaml"
printf 'const HOST: &str = "example.com";\n' >"$work/tree/fixture_test.rs"
clean_out="$(run_measured "$work/injected.list" "$work/nodes.json" 2>&1)"
clean_status=$?
if [ "$clean_status" -ne 0 ]; then
  printf '合法占位（example.com / TEST-NET）被误报为环境身份（退出码 %s）：%s\n' "$clean_status" "$clean_out" >&2
  fail=1
fi
unjudged_out="$(run_measured "$work/injected.list" '' 2>&1)"
unjudged_status=$?
if [ "$unjudged_status" -ne 4 ]; then
  printf '读集缺失时测量门没有退 4（退出码 %s）：%s\n' "$unjudged_status" "$unjudged_out" >&2
  fail=1
fi
if [ "$fail" -ne 0 ]; then
  exit 1
fi

echo "PASS: no environment identity in the tracked tree"
