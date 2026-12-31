#!/usr/bin/env bash
# 把宿主构建出的镜像分发到集群发布的每一个 registry 端点。
#
# `cogneva-registry-sites` 是节点 bootstrap 写 registries.yaml 时读取的同一张
# 端点表。换版脚本从这里发现 writer 与站点 cache，不猜站点名，也不抄 NodePort。
#
# 调用方保证 kubectl / buildah / curl / python3 在 PATH 上。

# 单次 registry 探测/查询的超时与轮询间隔：运维参数由环境覆盖，默认值只在这里声明。
REGISTRY_PROBE_TIMEOUT_SECS="${COGNEVA_REGISTRY_PROBE_TIMEOUT_SECS:-3}"
REGISTRY_PROBE_INTERVAL_SECS="${COGNEVA_REGISTRY_PROBE_INTERVAL_SECS:-2}"
REGISTRY_MANIFEST_TIMEOUT_SECS="${COGNEVA_REGISTRY_MANIFEST_TIMEOUT_SECS:-15}"

registry_site_endpoints() { # <namespace>；输出 <site>\t<host:port>\t<is-writer>
  local namespace="$1" json
  json="$(kubectl -n "$namespace" get configmap cogneva-registry-sites -o json --ignore-not-found)" || return 1
  [ -n "$json" ] || return 0
  printf '%s' "$json" | python3 -c '
import json, sys
data = json.load(sys.stdin).get("data") or {}
writer = str(data.get("writerSite") or "").strip()
for site in sorted(data):
    raw = str(data.get(site) or "").strip().rstrip("/")
    if not raw.startswith(("http://", "https://")):
        continue
    endpoint = raw.split("://", 1)[1]
    if endpoint:
        print("%s\t%s\t%d" % (site, endpoint, 1 if site == writer else 0))
'
}

registry_wait_endpoint() { # <endpoint> <wait-seconds>
  local endpoint="$1" wait_secs deadline
  wait_secs="$2"
  deadline=$((SECONDS + wait_secs))
  until curl -fsS --max-time "$REGISTRY_PROBE_TIMEOUT_SECS" "http://${endpoint}/v2/" >/dev/null 2>&1; do
    if [ "$SECONDS" -ge "$deadline" ]; then
      echo "registry endpoint 未就绪：${endpoint}" >&2
      return 1
    fi
    sleep "$REGISTRY_PROBE_INTERVAL_SECS"
  done
}

registry_tag_digest() { # <endpoint> <tag>
  curl -sf --max-time "$REGISTRY_MANIFEST_TIMEOUT_SECS" \
    -H 'Accept: application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json' \
    "http://${1}/v2/cogneva/manifests/${2}" | python3 -c '
import json, sys
print(json.load(sys.stdin)["config"]["digest"].rsplit(":", 1)[-1])
'
}

registry_seed_endpoints() { # <source-ref> <tag> <expected-digest> <wait-seconds> <endpoints>
  local source_ref="$1" tag="$2" expected="$3" wait_secs="$4" endpoints="$5"
  local site endpoint is_writer digest
  while IFS=$'\t' read -r site endpoint is_writer; do
    [ -n "$endpoint" ] || continue
    registry_wait_endpoint "$endpoint" "$wait_secs" || return 1
    if [ "$is_writer" != 1 ]; then
      buildah push --tls-verify=false "$source_ref" "${endpoint}/cogneva:${tag}" || return 1
    fi
    digest="$(registry_tag_digest "$endpoint" "$tag" || true)"
    if [ "$digest" != "$expected" ]; then
      echo "registry ${endpoint} 的 ${tag} digest 不符（期望 ${expected:0:12}，实际 ${digest:0:12}）" >&2
      return 1
    fi
    echo "    ${site} registry 已就绪（${endpoint}，${digest:0:12}）"
  done <<<"$endpoints"
}

registry_promote_endpoints() { # <source-ref> <expected-digest> <wait-seconds> <endpoints>
  local source_ref="$1" expected="$2" wait_secs="$3" endpoints="$4"
  local site endpoint digest
  while IFS=$'\t' read -r site endpoint _; do
    [ -n "$endpoint" ] || continue
    registry_wait_endpoint "$endpoint" "$wait_secs" || return 1
    buildah push --tls-verify=false "$source_ref" "${endpoint}/cogneva:local" || return 1
    digest="$(registry_tag_digest "$endpoint" local || true)"
    if [ "$digest" != "$expected" ]; then
      echo "registry ${endpoint} 的 :local digest 不符（期望 ${expected:0:12}，实际 ${digest:0:12}）" >&2
      return 1
    fi
    echo "    ${site} registry :local 已晋级（${endpoint}，${digest:0:12}）"
  done <<<"$endpoints"
}
