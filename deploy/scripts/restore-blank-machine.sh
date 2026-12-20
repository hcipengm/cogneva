#!/usr/bin/env bash
# 空白机无损重装：公开仓库 + 一个备份包 + 属主手上的字节。
#
# 这条腿走的是「宿主上有包」：包由属主带来（或从宿主上的异地副本取回），
# 不向网关要任何一次性地址、不用任何长期只读凭证。理由不是偏好——空白机上还
# 没有网关，等它签发的地址就是死循环；而为了省一次人工在宿主上常驻长期凭证，
# 等于把整库的读取权留给任何拿到宿主的人。
#
# 每一步要什么、装出什么，写在它的 `run_step` 正上方那行 `# step:` 里；
# `check-restore-order.sh` 判这个声明图闭合。声明与调用挨着，所以「表里有行、
# 脚本里没这一步」这种分叉写不出来：没有 `run_step` 承接的声明就是一条挂空的
# 注释，门会红。
#
# 可重入：每一步做完往回执目录写一条记录，重跑从下一段继续。回执里的包哈希与
# 这次给的包不同就停——「这份回执属于另一个包」不是可以接着跑的状态。
#
# 包可以由属主直接给文件，也可以从外部 restic 仓库按最新 cogneva-backup 快照取回
# （--from-restic）；口令当场交互输入、只留在进程环境里，不进回执、不落盘。
#
# 用法：deploy/scripts/restore-blank-machine.sh <cogneva-backup-*.tar.zst> [命名空间]
#       deploy/scripts/restore-blank-machine.sh --from-restic [命名空间]
# 回执目录：$COGNEVA_RESTORE_RECEIPT（默认 ./restore-receipt）
set -euo pipefail

# 这条腿要属主手上的东西：包的字节（命令行给），包若加密还要口令（交互输入）。
# 把它写成回执里的一个字段，是为了事后能回答「这份数据是谁给的」——没这一行，
# 一份装好的空白机与一份装之前就存在的数据长一个样。数不随步骤变，所以每一段
# 都带着它，断在哪一段都能看出来这条腿本来要人给东西。
RESTORE_NEEDS_OWNER_INPUT=1

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
RESTIC_SOURCE="${COGNEVA_RESTORE_FROM_RESTIC:-0}"
if [ "${1:-}" = "--from-restic" ]; then
    RESTIC_SOURCE=1
    PKG=""
    NS="${2:-cogneva}"
else
    PKG="${1:-}"
    NS="${2:-cogneva}"
fi
RECEIPT="${COGNEVA_RESTORE_RECEIPT:-$PWD/restore-receipt}"
# 恢复那一段的执行者。默认是同一棵树里的恢复脚本；换一份实现（例如这张空白机
# 取自另一份检出的镜像）时可以指过去，回执里记的 Job 名仍然由这里给。
RESTORE_CMD="${COGNEVA_RESTORE_PACKAGE_CMD:-$ROOT/deploy/scripts/restore-from-package.sh}"

# 等集群就绪的上限，秒。元启动之后整个应用起来、与恢复之后逐个部署就绪，等的不是
# 同一个量：前者还牵着镜像导入与数据库首启，后者只是滚动。分成两个数，抬一个不会
# 让另一个白等。
WAIT_BOOTSTRAP_SECS="${COGNEVA_RESTORE_WAIT_BOOTSTRAP_SECS:-600}"
WAIT_DEPLOY_SECS="${COGNEVA_RESTORE_WAIT_DEPLOY_SECS:-300}"

if [ "$RESTIC_SOURCE" = "1" ]; then
    command -v restic >/dev/null || { echo "缺少 restic，无法从对象仓库取包" >&2; exit 2; }
    [ -n "${RESTIC_REPOSITORY:-}" ] || {
        echo "从 restic 恢复需要 RESTIC_REPOSITORY（外部对象仓库地址）" >&2
        exit 2
    }
elif [ -z "$PKG" ] || [ ! -f "$PKG" ]; then
    echo "用法: $0 <cogneva-backup-*.tar.zst> [命名空间，默认 cogneva]" >&2
    echo "      或: $0 --from-restic [命名空间，默认 cogneva]（需 RESTIC_REPOSITORY）" >&2
    exit 2
fi
command -v kubectl >/dev/null || { echo "缺少 kubectl" >&2; exit 2; }
command -v tar >/dev/null || { echo "缺少 tar" >&2; exit 2; }
# 口令若已经在环境里，说明它在这台宿主上是常驻的——那正是这条腿不想有的东西：
# 只读整库的钥匙留在宿主机上，任何拿到宿主的人都有。这条腿要的是当场输入。
# 真要走常驻凭证那条路，那是另一条腿（宿主侧的异地拉取），不该从空白机恢复里滑进来。
if [ -n "${RESTIC_PASSWORD:-}" ]; then
    echo "RESTIC_PASSWORD 出现在环境里：空白机恢复走交互输入，不用宿主上常驻的口令" >&2
    exit 2
fi
mkdir -p "$RECEIPT"

PKG_SHA=""
if [ "$RESTIC_SOURCE" != "1" ]; then
    PKG_SHA="$(sha256sum "$PKG" | awk '{print $1}')"
fi

now() { date -u +%Y-%m-%dT%H:%M:%SZ; }

read_field() {  # read_field <file> <key>
    # 文件不在是正常状态（这一遍还没走到那一步），不是错误；`grep` 找不到键
    # 也一样。回执是**可缺**的，缺它只说明「还没做」。
    [ -f "$1" ] || return 0
    grep -m1 "^$2=" "$1" | cut -d= -f2- || true
}

# 回执是给人读的 key=value，不是程序之间传的格式：出问题时属主会直接打开它。
record() {  # record <step> <reading> [owner_input]
    {
        echo "status=done"
        echo "at=$(now)"
        echo "package_sha256=$PKG_SHA"
        echo "restore_needs_owner_input=$RESTORE_NEEDS_OWNER_INPUT"
        # 这一段用掉了属主给的哪一样东西。空着＝这一段不依赖属主到场；
        # 不是「不确定」——不确定就不该被判成 done。
        echo "owner_input=${3:-}"
        echo "reading=$2"
    } >"$RECEIPT/$1.txt"
}

step_done() { [ "$(read_field "$RECEIPT/$1.txt" status)" = "done" ]; }

# ── 每一步 ────────────────────────────────────────────────────────────────
# 步骤的依赖声明在文件末尾每个 `run_step` 上方，一行一个。`requires` 必须是更早
# 一步 `produces` 过的东西（空白机自带 `host_shell`），`needs_gateway=1` 的步骤
# 之前必须已经有谁产出 `gateway`。

step_package() {
    local recorded
    if [ "$RESTIC_SOURCE" = "1" ]; then
        # 空白机不预置长期只读凭证：口令当场输入，只留在本进程环境里。
        if [ -z "${RESTIC_PASSWORD:-}" ]; then
            if [ ! -r /dev/tty ]; then
                echo "从 restic 恢复需要交互输入 RESTIC_PASSWORD，但当前没有终端" >&2
                exit 2
            fi
            read -r -s -p "RESTIC_PASSWORD: " RESTIC_PASSWORD </dev/tty
            echo >&2
            export RESTIC_PASSWORD
        fi
        local dir="${COGNEVA_RESTORE_RESTIC_DIR:-$RECEIPT/restic-package}"
        rm -rf "$dir"
        mkdir -p "$dir"
        if ! restic restore latest --tag cogneva-backup --target "$dir" >/dev/null; then
            echo "restic 拉取最新备份快照失败" >&2
            exit 1
        fi
        PKG="$(find "$dir" -type f -name 'cogneva-backup-*.tar.zst' | LC_ALL=C sort | tail -1)"
        if [ -z "$PKG" ]; then
            echo "restic 快照里没有 cogneva-backup-*.tar.zst 包" >&2
            exit 1
        fi
        PKG_SHA="$(sha256sum "$PKG" | awk '{print $1}')"
    fi
    recorded="$(read_field "$RECEIPT/package.txt" package_sha256)"
    if [ -n "$recorded" ] && [ "$recorded" != "$PKG_SHA" ]; then
        echo "回执属于另一个包（记录 $recorded，这次 $PKG_SHA）；换一个回执目录再跑" >&2
        exit 1
    fi
    if step_done package && [ "$recorded" = "$PKG_SHA" ]; then
        echo "    已记录：$PKG ($PKG_SHA)"
        return 0
    fi
    ensure_package_key
    # 旧格式的包没有 artifacts 段，那是「当年没声明」，不是错；这里只读、不判。
    local expected bundle source_word
    expected="$(pkg_artifacts_expected)"
    bundle="$(pkg_bundle_bytes)"
    if [ "$RESTIC_SOURCE" = "1" ]; then source_word="restic"; else source_word="file"; fi
    record package "source=$source_word $PKG sha256=$PKG_SHA artifacts_expected=$expected bundle_bytes=$bundle" package_bytes
    echo "    包 $PKG sha256=$PKG_SHA 来源 $source_word 产物层声明 $expected 项，进化 git bundle ${bundle} 字节"
}

package_is_encrypted() {
    python3 -I -c 'import sys; raise SystemExit(0 if open(sys.argv[1], "rb").read(21) == b"COGNEVA-BACKUP-ENC-1\n" else 1)' "$1"
}
ensure_package_key() {
    package_is_encrypted "$PKG" || return 0
    if [ -z "${COGNEVA_BACKUP_PACKAGE_KEY:-}" ]; then
        if [ -r /dev/tty ]; then
            read -r -s -p "COGNEVA_BACKUP_PACKAGE_KEY: " COGNEVA_BACKUP_PACKAGE_KEY </dev/tty
            echo >&2
        else
            echo "包是加密的，需要设置 COGNEVA_BACKUP_PACKAGE_KEY 或在终端交互输入" >&2
            exit 2
        fi
    fi
    [ -n "${COGNEVA_BACKUP_PACKAGE_KEY:-}" ] || { echo "包口令为空，无法解密" >&2; exit 2; }
    export COGNEVA_BACKUP_PACKAGE_KEY
}
pkg_stream() {
    if package_is_encrypted "$PKG"; then
        python3 -I "$ROOT/deploy/scripts/lib/decrypt-backup-package.py" "$PKG"
    else
        cat "$PKG"
    fi
}
pkg_artifacts_expected() {
    local entry
    entry="$(pkg_stream "$PKG" | tar --zstd -tf - | grep -m1 '/manifest.json$' || true)"
    if [ -z "$entry" ]; then
        echo 0
        return 0
    fi
    pkg_stream "$PKG" | tar --zstd -xOf - "$entry" | python3 -c '
import json, sys
doc = json.load(sys.stdin)
n = 0
for root in doc.get("artifacts") or []:
    if root.get("policies_present"):
        n += len(root.get("policy_stores") or [])
    if root.get("decision_stats"):
        n += 1
print(n)
'
}

# 包里的进化 bare 仓 bundle 有多少字节；0 = 这个包没带它（旧包，或出包时打包失败）。
# 恢复那一段必须把非零的一份种回去，verify 按这个数对账。
pkg_bundle_bytes() {
    local entry
    entry="$(pkg_stream "$PKG" | tar --zstd -tf - | grep -m1 '/manifest.json$' || true)"
    if [ -z "$entry" ]; then
        echo 0
        return 0
    fi
    pkg_stream "$PKG" | tar --zstd -xOf - "$entry" | python3 -c '
import json, sys
doc = json.load(sys.stdin)
bundle = doc.get("evolution_bundle") or {}
print(int(bundle.get("bytes") or 0))
'
}

step_engine() {
    # 判据是现网的部署在不在，不是回执说过没有：集群被人拆掉后重跑，回执照样
    # 写着「装过」，而部署已经不在了。
    if kubectl -n "$NS" get deployment cogneva >/dev/null 2>&1; then
        echo "    引擎已就位（deployment/cogneva 存在），不重装"
        record engine "deployment/cogneva present"
        return 0
    fi
    local cmd="${COGNEVA_BOOTSTRAP_CMD:-$ROOT/bootstrap.sh}"
    [ -x "$cmd" ] || [ -f "$cmd" ] || {
        echo "找不到元启动入口 $cmd（可用 COGNEVA_BOOTSTRAP_CMD 指定）" >&2
        exit 1
    }
    echo "    跑元启动：$cmd"
    ( cd "$ROOT" && sh "$cmd" )
    kubectl -n "$NS" rollout status deployment/cogneva --timeout="${WAIT_BOOTSTRAP_SECS}s"
    record engine "bootstrap via $cmd"
}

step_restore() {
    if step_done restore && [ "$(read_field "$RECEIPT/restore.txt" package_sha256)" = "$PKG_SHA" ]; then
        echo "    已记录：$(read_field "$RECEIPT/restore.txt" reading)"
        return 0
    fi
    local job
    job="cogneva-restore-blank-$(date +%s)"
    COGNEVA_RESTORE_JOB_NAME="$job" bash "$RESTORE_CMD" "$PKG" "$NS"
    record restore "job=$job" package_bytes
    echo "    恢复 Job 完成：$job"
}

step_verify() {
    if step_done verify; then
        echo "    已记录：$(read_field "$RECEIPT/verify.txt" reading)"
        return 0
    fi
    local expected bundle_expected job log restored seeded
    # One field ends where the next one starts: `reading` is a space-separated
    # list, so taking everything after the key swallows every field that follows
    # it (measured: artifacts_expected read back as "2 bundle_bytes=0" and the
    # verify step reported a mismatch that was not there).
    expected="$(read_field "$RECEIPT/package.txt" reading | sed -n 's/.*artifacts_expected=\([^ ]*\).*/\1/p')"
    bundle_expected="$(read_field "$RECEIPT/package.txt" reading | sed -n 's/.*bundle_bytes=\([^ ]*\).*/\1/p')"
    job="$(read_field "$RECEIPT/restore.txt" reading | sed -n 's/^job=//p')"
    if [ -z "$job" ]; then
        echo "回执里没有恢复 Job 的名字，无法对账" >&2
        exit 1
    fi
    log="$(kubectl -n "$NS" logs "job/$job" 2>&1 || true)"
    restored="$(printf '%s\n' "$log" | grep -c 'artifact restored' || true)"
    if [ "$restored" != "$expected" ]; then
        echo "产物层读数对不上：包里声明 $expected 项，恢复 Job 报 $restored 项" >&2
        printf '%s\n' "$log" | grep -i 'artifact' >&2 || true
        exit 1
    fi
    # 包里有进化 bare 仓那一份，就必须在恢复 Job 里看到「已种回」——写在包里的
    # 未推 rev 不会自己出现在 /host-git 上，而 job 成功只说明它没报错。
    seeded="$(printf '%s\n' "$log" | grep -c '进化 bare 仓已从包里的 git bundle 种回' || true)"
    if [ "${bundle_expected:-0}" != "0" ] && [ "$seeded" -lt 1 ]; then
        echo "包里有 ${bundle_expected} 字节的进化 git bundle，恢复 Job 没有报告种回" >&2
        printf '%s\n' "$log" | grep -i 'bundle' >&2 || true
        exit 1
    fi
    while IFS= read -r d; do
        [ -n "$d" ] || continue
        kubectl -n "$NS" rollout status "deployment/$d" --timeout="${WAIT_DEPLOY_SECS}s" >/dev/null
    done < <(kubectl -n "$NS" get deploy -o name | sed 's#deployment.apps/##')
    record verify "artifacts_restored=$restored artifacts_expected=$expected bundle_seeded=$seeded job=$job deployments=ready"
    echo "    产物层 $restored/$expected 项，进化 bundle 种回 $seeded 份，部署全部就绪"
}

run_step() {
    local id="$1"
    echo "==> $id"
    "step_$id"
}

# step: requires=host_shell produces=package_bytes needs_gateway=0 — 属主带来的包或从 restic 拉回的最新快照落在宿主上并核过 sha256；后面每一段读的都是这一份字节
run_step package
# step: requires=host_shell produces=engine,cluster_api,managed_pvcs needs_gateway=0 — 公开仓库元启动：装镜像、建集群与 PVC、跑迁移；不需要任何包内数据
run_step engine
# step: requires=cluster_api,engine,package_bytes produces=data_roots,restore_job needs_gateway=0 — 恢复 Job：实例身份 Secret、PG、Qdrant、对象层、各数据根的产物层
run_step restore
# step: requires=data_roots,restore_job produces=data_roots_readings needs_gateway=0 — 拿恢复 Job 的逐库读数与包内声明对账，写回执
run_step verify

echo "==> 恢复完成；回执：$RECEIPT"
echo "==> 凭证未随包恢复：内部密钥由安装路径重新生成；带外凭证（LLM 上游、平台 token、git 私钥等）请经向导或外部密钥系统重新注入。"
