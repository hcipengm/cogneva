#!/usr/bin/env bash
# lane: static
# principle: feedback_a_census_needs_a_source_outside_itself
# check-backup-coverage.sh 判的是「渲染产物里每一个被工作负载挂载的 PVC 都有去处」：
# 要么被备份 CronJob 挂走（随包），要么在 values 的 backup.coverage.notCarried 里
# 登记一句判词。它曾经还判第三件事（数据根一级子目录逐个分类），那一条已经搬进
# 代码：
#   - 判词在 `crates/cogneva/src/backup.rs` 的 `DATA_ROOT_SUBDIRS`；
#   - 判据在 `crates/cogneva/tests/data_root_subdirs.rs`（普查面从代码、配置、渲染物
#     数出来，不是登记表自己当普查面——那样的判据恒真）。
# 这个测试用例都是「漏一个卷、挂一块没人用的卷、判词缺席/打架」的变体。
#
# 用例：
#   1. 真树 -> 绿；
#   2. 工作负载挂了 claim，备份 Job 没挂也没判词 -> 红，点名那个 claim；
#   3. 备份 Job 挂了一块没有任何工作负载使用的 claim -> 红；
#   4. 备份 CronJob 一个数据根都没挂 -> 红（空不是绿）；
#   5. 没有任何工作负载挂到数据目录 -> 红（空不是绿）；
#   6. 判词表登记了「不随包」的卷，备份没挂 -> 绿（判词是合法出处）；
#   7. 判词表登记了「不随包」、备份又挂了 -> 红（两个出处打架）。
#   8. 判词挂在 profile 而不是全局 values -> 绿（多站独有的卷按 profile 登记）。
# red-case: 挂了卷但备份没挂且没有判词 / 备份挂了一块没人用的卷 / 判词与挂载打架 → 红并点名 claim
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
fail() { echo "FAIL: $*"; exit 1; }

command -v python3 >/dev/null || { echo "缺少依赖：python3" >&2; exit 2; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

# 判词表从渲染器的 batch.rs 读：夹具把语义相同的最小片段写进副本的源码路径。
set_verdicts() { # <claim> <kind> [profile-push-claim profile-push-kind]
  mkdir -p "${work}/root/crates/cogneva/src/render"
  {
    printf 'const COVERAGE_COMMON: &[(&str, &str)] = &[\n'
    printf '    ("%s", "%s"),\n' "$1" "$2"
    printf '];\n'
    if [ -n "${3:-}" ]; then
      cat <<YAML
fn coverage_hash(profile: Profile) -> String {
    let mut entries: Vec<(&str, &str)> = COVERAGE_COMMON.to_vec();
    if profile == Profile::Multi {
        entries.push(("$3", "$4"));
    }
    entries.sort_by_key(|(name, _)| *name);
    String::new()
}
YAML
    fi
  } > "${work}/root/crates/cogneva/src/render/batch.rs"
}

# 门禁读渲染物与判词表两处；副本里两处都要有，但可以很小——判据只有「工作负载
# 卷声明」与「备份 CronJob 的卷声明」两张集合，加上渲染器源码里的判词登记。
mirror() {
  rm -rf "${work}/root"
  mkdir -p "${work}/root/deploy/rendered/k3s-single" \
           "${work}/root/deploy/assets/files" \
           "${work}/root/deploy/scripts"
  cp "${repo}/deploy/scripts/check-backup-coverage.sh" "${work}/root/deploy/scripts/"
  cp "${repo}/deploy/assets/files/cogneva.json" "${work}/root/deploy/assets/files/"
  cat > "${work}/root/deploy/rendered/k3s-single/app.yaml" <<'YAML'
kind: Deployment
metadata: {name: demo}
spec:
  template:
    spec:
      containers: [{name: app, volumeMounts: [{name: v, mountPath: /var/lib/cogneva-data}]}]
      volumes: [{name: v, persistentVolumeClaim: {claimName: cogneva-data-pvc}}]
YAML
  cat > "${work}/root/deploy/rendered/k3s-single/backup.yaml" <<'YAML'
kind: CronJob
metadata: {name: cogneva-backup}
spec:
  jobTemplate:
    spec:
      template:
        spec:
          containers: [{name: backup, volumeMounts: [{name: b, mountPath: /var/lib/cogneva-data}]}]
          volumes: [{name: b, persistentVolumeClaim: {claimName: cogneva-data-pvc}}]
YAML
}

run_gate() { bash "${work}/root/deploy/scripts/check-backup-coverage.sh" "${work}/root" 2>&1; }

# 1) 真树绿
mirror
out="$(run_gate)" || fail "真树应当绿，实际红：${out}"
grep -q "备份挂载" <<<"${out}" || fail "绿时没有报出备份挂载面：${out}"

# 2) 工作负载挂了 claim，备份 Job 没挂也没判词
mirror
cat > "${work}/root/deploy/rendered/k3s-single/backup.yaml" <<'YAML'
kind: CronJob
metadata: {name: cogneva-backup}
spec:
  jobTemplate:
    spec:
      template:
        spec:
          containers: [{name: backup, volumeMounts: [{name: b, mountPath: /var/lib/cogneva-data}]}]
          volumes: [{name: b, persistentVolumeClaim: {claimName: some-other-pvc}}]
YAML
out="$(run_gate)" && fail "漏挂的 claim 应当红，实际绿：${out}"
grep -q "cogneva-data-pvc" <<<"${out}" || fail "红时没有点名漏挂的 claim：${out}"

# 3) 备份 Job 挂了一块没人用的卷
mirror
cat > "${work}/root/deploy/rendered/k3s-single/backup.yaml" <<'YAML'
kind: CronJob
metadata: {name: cogneva-backup}
spec:
  jobTemplate:
    spec:
      template:
        spec:
          # 两个容器各挂一块卷：一块是工作负载用的，一块没有任何工作负载用过。
          # 判据按 claim 判，所以第二块必须真的挂进容器才算数——只是声明在
          # volumes 里不算，那不是「备份了它」。
          containers:
            - {name: backup, volumeMounts: [{name: b, mountPath: /var/lib/cogneva-data}]}
            - {name: stray, volumeMounts: [{name: u, mountPath: /var/lib/cogneva-data}]}
          volumes:
            - {name: b, persistentVolumeClaim: {claimName: cogneva-data-pvc}}
            - {name: u, persistentVolumeClaim: {claimName: nobody-uses-me}}
YAML
out="$(run_gate)" && fail "没人用的备份卷应当红，实际绿：${out}"
grep -q "nobody-uses-me" <<<"${out}" || fail "红时没有点名那块卷：${out}"

# 4) 备份 CronJob 一个数据根都没挂
mirror
cat > "${work}/root/deploy/rendered/k3s-single/backup.yaml" <<'YAML'
kind: CronJob
metadata: {name: cogneva-backup}
spec:
  jobTemplate:
    spec:
      template:
        spec:
          containers: [{name: backup}]
          volumes: []
YAML
out="$(run_gate)" && fail "备份 Job 没有挂到数据目录应当红，实际绿：${out}"
grep -q "没有挂到数据目录" <<<"${out}" || fail "红时没有说是备份没挂：${out}"

# 5) 没有任何工作负载挂到数据目录
mirror
cat > "${work}/root/deploy/rendered/k3s-single/app.yaml" <<'YAML'
kind: Deployment
metadata: {name: demo}
spec:
  template:
    spec:
      containers: [{name: app}]
      volumes: []
YAML
out="$(run_gate)" && fail "没有任何工作负载挂数据目录应当红，实际绿：${out}"
grep -q "没有任何工作负载挂到数据目录" <<<"${out}" || fail "红时没有说是空数据根：${out}"

# 6) 判词表登记了「不随包」的卷，备份没挂 -> 绿
mirror
set_verdicts cache-pvc discardable
cat > "${work}/root/deploy/rendered/k3s-single/app.yaml" <<'YAML'
kind: Deployment
metadata: {name: demo}
spec:
  template:
    spec:
      containers:
        - name: app
          volumeMounts:
            - {name: v, mountPath: /var/lib/cogneva-data}
            - {name: c, mountPath: /cache}
      volumes:
        - {name: v, persistentVolumeClaim: {claimName: cogneva-data-pvc}}
        - {name: c, persistentVolumeClaim: {claimName: cache-pvc}}
YAML
out="$(run_gate)" || fail "登记了判词的卷应当绿，实际红：${out}"
grep -q "cache-pvc" <<<"${out}" || fail "绿时没有报出判词面：${out}"

# 7) 判词表登记了「不随包」、备份又挂了 -> 红（两个出处打架）
mirror
set_verdicts cogneva-data-pvc discardable
out="$(run_gate)" && fail "登记与挂载打架应当红，实际绿：${out}"
grep -q "cogneva-data-pvc" <<<"${out}" || fail "红时没有点名打架的卷：${out}"

# 8) 多站独有的缓存卷判词挂在 coverage_hash 的 Profile::Multi 分支上；
#    门必须像渲染器那样在 k3s-multi 那一跑把它读出来，缺它时红。
mirror
mv "${work}/root/deploy/rendered/k3s-single" "${work}/root/deploy/rendered/k3s-multi"
cat > "${work}/root/deploy/rendered/k3s-multi/app.yaml" <<'YAML'
kind: Deployment
metadata: {name: demo}
spec:
  template:
    spec:
      containers:
        - name: app
          volumeMounts:
            - {name: v, mountPath: /var/lib/cogneva-data}
            - {name: c, mountPath: /cache}
      volumes:
        - {name: v, persistentVolumeClaim: {claimName: cogneva-data-pvc}}
        - {name: c, persistentVolumeClaim: {claimName: cache-pvc}}
YAML
out="$(run_gate)" && fail "multi 判词缺席时应当红，实际绿：${out}"
grep -q "cache-pvc" <<<"${out}" || fail "红时没有点名缺判词的卷：${out}"
set_verdicts cogneva-data-pvc discardable cache-pvc discardable
# 用假判词表时 cogneva-data-pvc 与挂载冲突；把全局表改成空表只留 multi push。
cat > "${work}/root/crates/cogneva/src/render/batch.rs" <<'RS'
const COVERAGE_COMMON: &[(&str, &str)] = &[];
fn coverage_hash(profile: Profile) -> String {
    let mut entries: Vec<(&str, &str)> = COVERAGE_COMMON.to_vec();
    if profile == Profile::Multi {
        entries.push(("cache-pvc", "discardable"));
    }
    entries.sort_by_key(|(name, _)| *name);
    String::new()
}
RS
out="$(run_gate)" || fail "multi 分支登记了判词应当绿，实际红：${out}"
grep -q "cache-pvc" <<<"${out}" || fail "绿时没有报出 multi 判词面：${out}"

# 9) StatefulSet 的 volumeClaimTemplates 也是持久卷声明：登记按模板族
#    `<模板>-<StatefulSet>`（实际 PVC 名再带序号），缺判词要红、有判词才绿。
mirror
cat > "${work}/root/deploy/rendered/k3s-single/app.yaml" <<'YAML'
kind: StatefulSet
metadata: {name: demo}
spec:
  template:
    spec:
      containers:
        - name: app
          volumeMounts:
            - {name: v, mountPath: /var/lib/cogneva-data}
            - {name: d, mountPath: /data}
      volumes:
        - {name: v, persistentVolumeClaim: {claimName: cogneva-data-pvc}}
  volumeClaimTemplates:
    - metadata: {name: data}
      spec: {accessModes: [ReadWriteOnce], resources: {requests: {storage: 1Gi}}}
YAML
out="$(run_gate)" && fail "StatefulSet 卷模板没有判词应当红，实际绿：${out}"
grep -q "data-demo" <<<"${out}" || fail "红时没有点名卷模板族 data-demo：${out}"
set_verdicts data-demo discardable
out="$(run_gate)" || fail "StatefulSet 卷模板登记判词后应当绿，实际红：${out}"
grep -q "data-demo" <<<"${out}" || fail "绿时没有报出卷模板族的判词：${out}"

echo "backup-coverage: 9 个用例全绿"
