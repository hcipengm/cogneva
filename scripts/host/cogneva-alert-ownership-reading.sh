#!/usr/bin/env bash
# reading: producer=alert_ownership
# reading: series=cogneva_alert_ownership_firing,cogneva_alert_ownership_measured,cogneva_alert_ownership_unowned=verdict,cogneva_alert_ownership_unowned_rule=error
# reading: note=可观测与告警面·告警的**归属**腿：正 firing 的这一行答不答得出该谁动。同族的 `alert_attention` 判「进了表有没有人接」、`alert_sighting` 判「写者还在不在看」，两条都以「这一行说的是真的」为前提，没有一条问「该谁看」。2026-10-23 实测：表里正 firing 十一行、`acknowledged_at` 全空、最老一行开了 5550 分钟，而 `last_seen_at` 都在半分钟内——写者还在看，是人没看，而系统里没有任何一个数说得出该叫谁。判据读两跳，缺一不可：这一行带没带面（`alerts.labels::jsonb->>'cogneva_io_face'`，由规则自己申报、随行抄进表），以及那个面在面主表里有没有人（`owner` 列）。两跳分开存，是因为换人时不该有任何一条规则需要改。三种无主分开数，因为修法完全不同：`no_face` 给规则补标签、`face_unknown` 改拼错的面名、`owner_vacant` 走缺位那套派人——合成一个数会让两边都以为对方在处理。判据按**行**不按规则：同一条规则可以在两个标签集上各开一行。读不到另算：PG 不通、名册读不了、行解析不了 ⇒ 一条序列都不印、退 3，避免「每家都有人管」与「读不出来」同形
# 可观测与告警面·告警的**归属**腿：正 firing 的这一行，答不答得出该谁动。
#
# 为什么需要这一格：告警链有五环——读数、产出者、消费者、判据、归谁。前四环各有机器可读
# 的答案，第五环没有。2026-10-23 的那张表说明缺的是什么：正 firing 十一行、`acknowledged_at`
# 全空、最老一行开了 5550 分钟，而 `last_seen_at` 都在半分钟内——写者一直在看，是人没看。
# 缺的不是一条更响的提醒：人来读的时候只能靠记性，而读者恰恰是缺的那一环。
#
# 判据读两件事，它们缺一不可：
#   1. **这一行带没带面**：`alerts.cogneva_io_face`（真列；写者随行写它。列还空着的
#      老行在过渡期回落到 `labels` 文本，部署之后回落永不命中）。这一格由规则自己申报
#      （PrometheusRule 上的标签随行整份抄进表），所以它是「这条规则判的是哪个面」的
#      正本，不是事后补的一张连接表。
#   2. **这个面在名册上有没有人**：面主表里那一行的 `owner` 列。面是规则的性质，人是会变
#      的配置——两跳分开存，换人时不该有任何一条规则需要改。
#
# 三种无主必须分开，因为修法完全不同：
#   - `no_face`     规则没申报面 ⇒ 给那条规则加标签（chart 里那两百多条今天全在这一档）；
#   - `face_unknown` 申报了一个名册上没有的面 ⇒ 拼错了或那个面已经没了，改标签；
#   - `owner_vacant` 面在名册上但面主一格是空的 ⇒ 这是缺位，走缺位那套（具名、限期、派活），
#                    不是改标签能解决的。
# 合成一个数会让「补标签」与「派人」两件事在读数上同形，于是两边都以为对方在处理。
#
# 判据按**行**而不是按规则：同一条规则可以在两个标签集上各开一行，按规则名聚合会把
# 「三件事没人管」读成「一件事」。
#
# 读不到与不好是两件事：读不回来（PG 不通、名册读不了、行解析不了）⇒ 一条序列都不印、
# 退 3。聚合器把 0 与 1 都算「跑成了」，所以红必须是一条序列——缺席必须长得像缺席。
#
# 序列：
#   cogneva_alert_ownership_measured              这一拍有没有读到（1＝读到）
#   cogneva_alert_ownership_firing                表里正 firing 的行数（判词的分母）
#   cogneva_alert_ownership_unowned               其中答不出该谁动的行数（判词）
#   cogneva_alert_ownership_unowned_rule{rule,reason}  那几行点名，值恒为 1
#
# 用法：
#   bash scripts/host/cogneva-alert-ownership-reading.sh                # key=value 多行
#   bash scripts/host/cogneva-alert-ownership-reading.sh --prometheus   # 文本暴露格式
# 退出码：0 绿（每一行都答得出该谁动）/ 1 红 / 2 用法不对 / 3 读不到。
#
# 注入（只替掉「从哪儿读」，不替掉任何一条判据）：
#   COGNEVA_ALERT_OWNERSHIP_ROWS     表里的 firing 行，每行 `rule|face`（face 可为空）
#   COGNEVA_ALERT_OWNERSHIP_ROSTER   面主表路径，默认走 `scripts/faces-table.sh` 的平台投影
set -uo pipefail

case "${1:-}" in
  ""|--key-value|--prometheus) ;;
  *)
    echo "usage: $0 [--key-value|--prometheus]" >&2
    exit 2
    ;;
esac

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [ -n "${COGNEVA_ALERT_OWNERSHIP_ROSTER:-}" ]; then
  roster="$COGNEVA_ALERT_OWNERSHIP_ROSTER"
else
  # shellcheck source=../faces-table.sh
  source "$HERE/../faces-table.sh"
  faces_table_resolve
  roster="$FACE_TABLE_PATH"
fi

NS="${COGNEVA_NS:-cogneva}"
kubectl_bin="${COGNEVA_KUBECTL:-kubectl}"
kubectl_sudo="${COGNEVA_KUBECTL_SUDO:-}"
if [ -z "$kubectl_sudo" ]; then
  if sudo -n true 2>/dev/null; then kubectl_sudo=1; else kubectl_sudo=0; fi
fi
kube() { # $1…= 子命令；stdout 给调用者，stderr 丢掉（失败的形状由调用者判）
  if [ "$kubectl_sudo" = 1 ]; then sudo -n "$kubectl_bin" "$@"; else "$kubectl_bin" "$@"; fi
}

unreadable() {
  printf 'alert-ownership reading: %s\n' "$*" >&2
  exit 3
}

[ -r "$roster" ] || unreadable "cannot read the face roster: $roster"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# ── 表：正 firing 的行，连同它们的面标签 ───────────────────────────────────
# 面标签由规则自己带（PrometheusRule 上的 `cogneva_io_face`，镜像整份抄进 `labels`），
# 所以这里读的是规则的原话，不是读者替它猜的。
if [ -n "${COGNEVA_ALERT_OWNERSHIP_ROWS+x}" ]; then
  printf '%s\n' "$COGNEVA_ALERT_OWNERSHIP_ROWS" >"$work/rows.txt"
else
  kube -n "$NS" exec postgres-0 -- psql -U cog_user -d cogneva -A -F'|' -t -c \
    "select a.rule, coalesce(a.cogneva_io_face, a.labels::jsonb->>'cogneva_io_face', '')
       from alerts a
      where a.state = 'firing'
      order by a.rule;" >"$work/rows.txt" 2>"$work/err" ||
    unreadable "cannot read the alerts table: $(head -1 "$work/err" 2>/dev/null)"
fi
# 空文件是合法答案（表里一条 firing 都没有），与读失败不同形：读失败由上面那条 `||` 兜住，
# 走到这里就说明 psql 自己说成功了——那么没有行就是没有行，不该印成「读不到」。

python3 -I - "$work/rows.txt" "$roster" "${1:-}" <<'PY'
import sys

rows_path, roster_path = sys.argv[1], sys.argv[2]
mode = sys.argv[3]


def unread(what):
    print("alert-ownership reading: " + what, file=sys.stderr)
    sys.exit(3)


# 面 → 人：名册一行一个面。列（TAB 分隔，无表头）：face kind owner deputy …
# 只取第 1 列（面名）与第 3 列（面主）。空的 owner 是一个**具名缺位**，不是没这一行：
# 两者在读数上必须分开，否则「添上这一行」与「派个人」会被当成同一个修法。
owners = {}
for line in open(roster_path, encoding="utf-8", errors="replace"):
    if not line.strip() or line.lstrip().startswith("#"):
        continue
    cells = line.rstrip("\n").split("\t")
    if len(cells) < 3:
        unread("face roster row has fewer than 3 columns: %r" % line[:80])
    face, owner = cells[0].strip(), cells[2].strip()
    if not face:
        continue
    owners[face] = owner
if not owners:
    unread("face roster %s is empty, so this beat judged nothing" % roster_path)

rows, unparsable = [], 0
for line in open(rows_path, encoding="utf-8", errors="replace"):
    line = line.strip()
    if not line:
        continue
    # 面名里不会有竖线；从右切一刀，规则名里万一有也不受影响。
    rule, sep, face = line.rpartition("|")
    if not sep:
        rule, face = face, ""
    rule, face = rule.strip(), face.strip()
    if not rule:
        unparsable += 1
        continue
    rows.append((rule, face))
if unparsable:
    unread("%d unparsable firing row(s)" % unparsable)

firing = len(rows)
unowned = []
for rule, face in rows:
    if not face:
        unowned.append((rule, "no_face"))
    elif face not in owners:
        unowned.append((rule, "face_unknown"))
    elif not owners[face]:
        unowned.append((rule, "owner_vacant"))

# 按 (规则, 理由) 去重：同一族的三行无主是一条要修的事，不是三条。
named = sorted(set(unowned))

values = [
    ("measured", 1,
     "Whether this beat could read the firing rows and the face roster."),
    ("firing", firing,
     "Rows in the alerts table that are firing right now."),
    ("unowned", len(unowned),
     "Firing rows whose alert answers no face, a face the roster does not list, or a face with no owner."),
]

if mode == "--prometheus":
    for name, value, help_text in values:
        print("# HELP cogneva_alert_ownership_%s %s" % (name, help_text))
        print("# TYPE cogneva_alert_ownership_%s gauge" % name)
        print("cogneva_alert_ownership_%s %s" % (name, value))
    if named:
        print("# HELP cogneva_alert_ownership_unowned_rule A firing rule with nobody to call, by why nobody can be named.")
        print("# TYPE cogneva_alert_ownership_unowned_rule gauge")
        for rule, reason in named:
            esc = rule.replace("\\", "\\\\").replace('"', '\\"')
            print('cogneva_alert_ownership_unowned_rule{rule="%s",reason="%s"} 1'
                  % (esc, reason))
else:
    print(" ".join("%s=%s" % (name, value) for name, value, _ in values))
    for rule, reason in named:
        print("unowned_rule=%s:%s" % (rule, reason))

sys.exit(1 if unowned else 0)
PY
rc=$?
case "$rc" in
  0) exit 0 ;;
  1) exit 1 ;;
  *) unreadable "the verdict step exited $rc" ;;
esac
