#!/usr/bin/env bash
# principle: feedback_a_check_that_cannot_run_must_not_answer_absent
# principle: feedback_a_copied_closed_set_reveals_additions_but_not_redefinitions
# 面名形状读数的夹具：四处形状各写偏一个都要红并点名、面册里折不动的面要红并点名、
# 读不到要报「量不出来」而不是绿。
#
# 为什么值得单独一格：这条读数存在的理由是「面册与转写表在私有仓、形状的另外两处
# 在公开仓，没有别的东西会把它们放在一起比」。若它的失败方向写反了（折不动不算差异、
# 或解析不到时当相等），它自己就成了下一处静默漂移。每一格都从一个正确样本出发，
# 只改一处。
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
READING="$HERE/cogneva-face-block-reading.sh"

pass=0
fail=0
report() { # $1 = 实际，$2 = 期望，$3 = 名字
    if [ "$1" = "$2" ]; then
        printf 'ok    %s\n' "$3"
        pass=$((pass + 1))
    else
        printf 'FAIL  %s\n      实际=%s\n      期望=%s\n' "$3" "$1" "$2" >&2
        fail=$((fail + 1))
    fi
}

[ -x "$READING" ] || { printf 'FAIL  读数器不可执行：%s\n' "$READING" >&2; exit 1; }

work="$(mktemp -d)" || exit 3
trap 'rm -rf "$work"' EXIT

SHAPE='^[a-z][a-z0-9_]{0,63}$'
REL_CONTRACT="crates/cog-core/src/contract/change_ledger.rs"
REL_MIGRATIONS="crates/cog-storage/migrations/postgres"

mk_tree() { # $1 = 树根；$2 = Rust 常量里的形状（缺省正确那个）；$3 = 迁移里的形状
    local root="$1" rust="${2:-$SHAPE}" sql="${3:-$SHAPE}"
    mkdir -p "$root/$(dirname "$REL_CONTRACT")" "$root/$REL_MIGRATIONS"
    {
        echo 'impl ChangeBlock {'
        echo "    pub const SHAPE: &str = \"$rust\";"
        echo '}'
    } >"$root/$REL_CONTRACT"
    {
        echo 'CREATE OR REPLACE FUNCTION change_ledger_block(sources jsonb) RETURNS text AS $$'
        echo "  SELECT CASE WHEN entry->>'block' ~ '$sql' THEN entry->>'block' ELSE 'none' END;"
        echo '$$ LANGUAGE sql IMMUTABLE;'
        echo "ALTER TABLE change_ledger ADD CONSTRAINT change_ledger_block_shape CHECK (block ~ '$sql');"
        echo "ALTER TABLE change_ledger_declared ADD CONSTRAINT change_ledger_declared_block_shape CHECK (block ~ '$sql');"
    } >"$root/$REL_MIGRATIONS/087_probe.up.sql"
    # 更早的一条也定义折账函数：比的是**最新**那条，老的不该把读数带偏。
    {
        echo 'CREATE OR REPLACE FUNCTION change_ledger_block(sources jsonb) RETURNS text AS $$'
        echo "  SELECT CASE WHEN entry->>'block' IN ('tasks','delivery') THEN entry->>'block' ELSE 'none' END;"
        echo '$$ LANGUAGE sql IMMUTABLE;'
    } >"$root/$REL_MIGRATIONS/078_old.up.sql"
}

mk_scripts() { # $1 = 目录；$2… = 别名对 "名:字面量"；形状由 $SHAPE 给，除非环境里另给
    local dir="$1"; shift
    local intake_shape="${INTAKE_SHAPE:-$SHAPE}" projection_shape="${PROJECTION_SHAPE:-$SHAPE}"
    mkdir -p "$dir"
    {
        printf 'FACE_SHAPE = re.compile(r"%s")\n' "$intake_shape"
        echo 'BLOCK_ALIASES = {'
        for pair in "$@"; do
            printf '    "%s": "%s",\n' "${pair%%:*}" "${pair##*:}"
        done
        echo '}'
    } >"$dir/declare.py"
    printf 'FACE_SHAPE = re.compile(r"%s")\n' "$projection_shape" >"$dir/projection.py"
}

mk_faces() { # $1 = 文件；$2… = "面名:kind" 行
    : >"$1"
    for row in "$@"; do
        printf '%s\t%s\t-\n' "${row%%:*}" "${row##*:}" >>"$1"
    done
}

run() { # $@ = 给读数器的环境
    set +e
    OUT="$(env "$@" bash "$READING" 2>&1)"
    RC=$?
    set -e
}

# 1. 四处同形、每个面都折得出 ⇒ 绿，且把四处形状都印出来（读数要能被人自己再核一遍）。
#    最后一格是没登记过的 ASCII 面名：账自己长出新面，不需要改代码，也不需要加转写。
mk_tree "$work/t1"; mk_faces "$work/f1.tsv" "任务管理:face" "商用交付:face" "infra_probe_face:face"
mk_scripts "$work/s1" "任务管理:tasks" "商用交付:delivery"
run COGNEVA_TREE="$work/t1" FACES_TSV="$work/f1.tsv" \
    INTAKE_PY="$work/s1/declare.py" PROJECTION_PY="$work/s1/projection.py"
report "$RC" 0 "四处同形：退出码"
case "$OUT" in *"face_block_shape_agrees=yes"*) report yes yes "四处同形：判词";; *) report "$OUT" yes "四处同形：判词";; esac
case "$OUT" in *"face_block_rust_shape=$SHAPE"*) report yes yes "四处同形：印出 Rust 那一份";; *) report "$OUT" yes "四处同形：印出 Rust 那一份";; esac
case "$OUT" in *"face_block_sql_shape=$SHAPE"*) report yes yes "四处同形：印出 SQL 那一份";; *) report "$OUT" yes "四处同形：印出 SQL 那一份";; esac
case "$OUT" in *"face_block_unmapped=-"*) report yes yes "四处同形：没有折不动的面";; *) report "$OUT" yes "四处同形：没有折不动的面";; esac

# 2. 面册里有一个面折不动（转写表漏了它）⇒ 红并点名——这正是 2026-10-24 之前的形状。
mk_tree "$work/t2"; mk_faces "$work/f2.tsv" "任务管理:face" "可评估:face"
mk_scripts "$work/s2" "任务管理:tasks"
run COGNEVA_TREE="$work/t2" FACES_TSV="$work/f2.tsv" \
    INTAKE_PY="$work/s2/declare.py" PROJECTION_PY="$work/s2/projection.py"
report "$RC" 1 "面折不动：退出码"
case "$OUT" in *"face_block_unmapped=可评估"*) report yes yes "面折不动：点名可评估";; *) report "$OUT" yes "面折不动：点名可评估";; esac

# 3. 转写表把中文面名折到一个当不了列值的名字 ⇒ 红，且与「漏了这个面」分开报
#    （一个是补一行，一个是改一行）。
mk_tree "$work/t3"; mk_faces "$work/f3.tsv" "可评估:face"
mk_scripts "$work/s3" "可评估:Eval"
run COGNEVA_TREE="$work/t3" FACES_TSV="$work/f3.tsv" \
    INTAKE_PY="$work/s3/declare.py" PROJECTION_PY="$work/s3/projection.py"
report "$RC" 1 "折到形状外：退出码"
case "$OUT" in *"face_block_out_of_shape=可评估->Eval"*) report yes yes "折到形状外：点名";; *) report "$OUT" yes "折到形状外：点名";; esac
case "$OUT" in *"face_block_unmapped=-"*) report yes yes "折到形状外：不算漏面";; *) report "$OUT" yes "折到形状外：不算漏面";; esac

# 4. 投影那一份形状写偏了一个字符 ⇒ 红并点名那一份。判据比的是形状本身，不看谁写着
#    「面名」两个字：一个面名过得了这三处、过不了那一处，就是申报被退回或者折账失败。
mk_tree "$work/t4"; mk_faces "$work/f4.tsv" "任务管理:face"
PROJECTION_SHAPE='^[a-z][a-z0-9_]{0,31}$' mk_scripts "$work/s4" "任务管理:tasks"
run COGNEVA_TREE="$work/t4" FACES_TSV="$work/f4.tsv" \
    INTAKE_PY="$work/s4/declare.py" PROJECTION_PY="$work/s4/projection.py"
report "$RC" 1 "投影形状不同：退出码"
case "$OUT" in *"face_block_shape_differs_projection=^[a-z][a-z0-9_]{0,31}\$"*) report yes yes "投影形状不同：点名投影";; *) report "$OUT" yes "投影形状不同：点名投影";; esac
case "$OUT" in *"face_block_shape_agrees=no"*) report yes yes "投影形状不同：判词是不同";; *) report "$OUT" yes "投影形状不同：判词是不同";; esac

# 5. Rust 那一份形状写偏 ⇒ 也红。四处一视同仁，没有一处是「正本所以不比」。
mk_tree "$work/t5" '^[a-z][a-z0-9_]{0,63}$' >/dev/null
MAKE_RUST="$work/t5/$REL_CONTRACT"
sed -i 's/{0,63}/{0,64}/' "$MAKE_RUST"
mk_faces "$work/f5.tsv" "任务管理:face"
mk_scripts "$work/s5" "任务管理:tasks"
run COGNEVA_TREE="$work/t5" FACES_TSV="$work/f5.tsv" \
    INTAKE_PY="$work/s5/declare.py" PROJECTION_PY="$work/s5/projection.py"
report "$RC" 1 "Rust 形状不同：退出码"
case "$OUT" in *"face_block_shape_differs_rust="*) report yes yes "Rust 形状不同：点名 Rust";; *) report "$OUT" yes "Rust 形状不同：点名 Rust";; esac

# 6. 横切线不是面：kind=cross 的行没有转写也不许判红（判据按 kind 取行，不按名字）。
mk_tree "$work/t6"; mk_faces "$work/f6.tsv" "任务管理:face" "读数正确性:cross"
mk_scripts "$work/s6" "任务管理:tasks"
run COGNEVA_TREE="$work/t6" FACES_TSV="$work/f6.tsv" \
    INTAKE_PY="$work/s6/declare.py" PROJECTION_PY="$work/s6/projection.py"
report "$RC" 0 "横切线不算面：退出码"

# 7. 缺树 ⇒ 「量不出来」（2），不拿缺树读成相等；形如「Rust 与 SQL 那两处今天不在判」。
mk_faces "$work/f7.tsv" "任务管理:face"
mk_scripts "$work/s7" "任务管理:tasks"
run COGNEVA_TREE="$work/no-such-tree" FACES_TSV="$work/f7.tsv" \
    INTAKE_PY="$work/s7/declare.py" PROJECTION_PY="$work/s7/projection.py"
report "$RC" 2 "缺树：退出码"
case "$OUT" in *"量不出来"*) report yes yes "缺树：判词说量不出来";; *) report "$OUT" 量不出来 "缺树：判词说量不出来";; esac

# 8. 面册里一行 kind=face 都没有 ⇒ 同样量不出来（空面册不等于没有漂移）。
mk_tree "$work/t8"; : >"$work/f8.tsv"
mk_scripts "$work/s8" "任务管理:tasks"
run COGNEVA_TREE="$work/t8" FACES_TSV="$work/f8.tsv" \
    INTAKE_PY="$work/s8/declare.py" PROJECTION_PY="$work/s8/projection.py"
report "$RC" 2 "空面册：退出码"
case "$OUT" in *"no kind=face rows"*) report yes yes "空面册：点名缺什么";; *) report "$OUT" yes "空面册：点名缺什么";; esac

# 9. 缺其中一份（例如投影脚本改名了）⇒ 量不出来，不许把「读不到」读成「相等」。
mk_tree "$work/t9"; mk_faces "$work/f9.tsv" "任务管理:face"
mk_scripts "$work/s9" "任务管理:tasks"
run COGNEVA_TREE="$work/t9" FACES_TSV="$work/f9.tsv" \
    INTAKE_PY="$work/s9/declare.py" PROJECTION_PY="$work/s9/no-such.py"
report "$RC" 2 "缺一份副本：退出码"
case "$OUT" in *"face_block_unmeasured"*) report yes yes "缺一份副本：判词说量不出来";; *) report "$OUT" yes "缺一份副本：判词说量不出来";; esac

# 10. 最新那条迁移不再定义折账函数（被挪到别的迁移里，或者写法变了）⇒ 量不出来，
#     不许拿一条老的、还带着名单的迁移顶上。
mk_tree "$work/t10"; rm "$work/t10/$REL_MIGRATIONS/087_probe.up.sql"
mk_faces "$work/f10.tsv" "任务管理:face"
mk_scripts "$work/s10" "任务管理:tasks"
run COGNEVA_TREE="$work/t10" FACES_TSV="$work/f10.tsv" \
    INTAKE_PY="$work/s10/declare.py" PROJECTION_PY="$work/s10/projection.py"
report "$RC" 2 "迁移里没有形状：退出码"
case "$OUT" in *"量不出来"*) report yes yes "迁移里没有形状：判词说量不出来";; *) report "$OUT" 量不出来 "迁移里没有形状：判词说量不出来";; esac

printf '\ncogneva-face-block-reading: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
