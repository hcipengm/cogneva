//! Generated observability stack assets — owned by the typed renderer.
//! Do not hand-edit rendered manifests; change the declarative definitions and re-render.

use super::ObservabilityFile;

pub(super) const FILES: &[ObservabilityFile] = &[
    ObservabilityFile {
        path: r#"tests/15-prometheusrule-alert-mirror.test.yaml"#,
        contents: r#"# promtool 规则单测：告警镜像那四条判词**真的会 firing**。
#
# 为什么要有这一层：那四条规则全是一个形状——`max(<一个 gauge>) > 0` 加一个 `for:`
# ——而形状对不代表会响。把界写成 `>= 0`、把 `for:` 写成 `15y`、把 `max` 漏掉写成
# `sum(...) > 0`（多实例下永远不是 0）在 `check-alert-rule-subjects.sh` 与
# `check-alert-rule-join-shape.sh` 眼里都合法，而它们永远不会亮。这里让 Prometheus
# 自己的规则引擎跑一遍：先造序列，断言「界之前不许响、界之后必须响」，每一条都带一格
# 反向证据。
#
# 跑法：bash deploy/scripts/test-acceptance-census-alert-rules.sh \
#         deploy/observability/manifests/15-prometheusrule-host-readings.yaml \
#         deploy/observability/tests/15-prometheusrule-alert-mirror.test.yaml
#       （本地没有 promtool 时那个跑者会从 apt 取一份到临时目录，取不到就退 3——
#        看不了不是一致）
#
# `rule_files` 这一行由跑者重写：promtool 只认裸的 `groups:`，不认 PrometheusRule 这个
# CRD。它从**清单本身**抽出 `spec.groups` 再改指过去——规则只有一份，测试读的就是它。
rule_files:
  - ../manifests/15-prometheusrule-host-readings.yaml

evaluation_interval: 1m

tests:
  # 一、清单没上集群：`unapplied=1` 一直为真，`for: 2h` 之前不许响。
  # 反向证据在前半格（1h55m 仍是空），正向在 2h 之后。给两小时是因为观测面的 apply
  # 与一次滚动同量级——刚 apply 完就红，等于把正常节奏报成故障。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_mirror_unapplied'
        values: '1x200'
    alert_rule_test:
      - eval_time: 115m
        alertname: CognevaAlertMirrorUnapplied
        exp_alerts: []
      - eval_time: 125m
        alertname: CognevaAlertMirrorUnapplied
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "可观测与告警"

  # 二、负对照：`unapplied` 一直是 0（其余序列再热闹也不关它的事）⇒ 全程不许响。
  # 没有这一格，把界写成 `>= 0` 也能过上面那一格。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_mirror_unapplied'
        values: '0x200'
      - series: 'cogneva_alert_mirror_missing'
        values: '3x200'
    alert_rule_test:
      - eval_time: 195m
        alertname: CognevaAlertMirrorUnapplied
        exp_alerts: []

  # 三、配置没生效：`for: 30m`，25 分钟时还不许响，35 分钟时必须在响。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_mirror_unconfigured'
        values: '1x60'
    alert_rule_test:
      - eval_time: 25m
        alertname: CognevaAlertMirrorUnconfigured
        exp_alerts: []
      - eval_time: 35m
        alertname: CognevaAlertMirrorUnconfigured
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "可观测与告警"

  # 四、抄漏了：缺口在第 10 拍才出现，`for: 15m` ⇒ 25m 才该亮；20m 时是 pending，不许响。
  # 「先 0 后 2」而不是「从头就是 2」：从头为真测不到 `for:` 真的在等。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_mirror_missing'
        values: '0x10 2x60'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaAlertMirrorMissing
        exp_alerts: []
      - eval_time: 30m
        alertname: CognevaAlertMirrorMissing
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "可观测与告警"
      # 同一份输入下另外三条不许跟着响：一个缺口不说明配置没生效，也不说明清单没上集群。
      - eval_time: 30m
        alertname: CognevaAlertMirrorUnapplied
        exp_alerts: []
      - eval_time: 30m
        alertname: CognevaAlertMirrorUnconfigured
        exp_alerts: []

  # 五、停住了：行还在、时钟停在第 60 拍，`for: 15m` ⇒ 70m 是 pending，80m 才响。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_mirror_stale_rows'
        values: '0x60 3x60'
    alert_rule_test:
      - eval_time: 70m
        alertname: CognevaAlertMirrorRowsStale
        exp_alerts: []
      - eval_time: 80m
        alertname: CognevaAlertMirrorRowsStale
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "可观测与告警"

  # 六、账本不是全集：上游规则在响、选择器看不见它。`for: 1h` ⇒ 55m 还不许响，65m 必须响。
  # 这一格与「抄漏了」的差别只在读数上（`unmirrored` 对 `missing`），在规则形状上一样，
  # 所以同样要钉住边界的**两侧**。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_mirror_unmirrored_firing'
        values: '1x130'
      - series: 'cogneva_alert_mirror_unmirrored_measured'
        values: '1x130'
    alert_rule_test:
      - eval_time: 55m
        alertname: CognevaAlertMirrorUnmirrored
        exp_alerts: []
      - eval_time: 65m
        alertname: CognevaAlertMirrorUnmirrored
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "可观测与告警"
      # 全集读得到的时候，读不到那一格不许跟着响。
      - eval_time: 65m
        alertname: CognevaAlertMirrorUnmirroredUnreadable
        exp_alerts: []

  # 七、全集读不到：`unmirrored_measured=0` 而 `unmirrored_firing=0`——后一个 0 是「没读到」，
  # 不是「没有」。把两条规则写成同一个形状（都判 firing > 0）就会在这里读成绿。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_mirror_unmirrored_measured'
        values: '0x60'
      - series: 'cogneva_alert_mirror_unmirrored_firing'
        values: '0x60'
    alert_rule_test:
      - eval_time: 10m
        alertname: CognevaAlertMirrorUnmirroredUnreadable
        exp_alerts: []
      - eval_time: 20m
        alertname: CognevaAlertMirrorUnmirroredUnreadable
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "可观测与告警"
      # 反过来：读不到那一格亮了，并不等于「有未镜像的告警」。
      - eval_time: 20m
        alertname: CognevaAlertMirrorUnmirrored
        exp_alerts: []

  # 八、两个视图分歧：写者与读数对「谁在响」各说各的。`for: 15m`，10 分钟时不响、20 分钟响；
  # 同一份输入下 `missing` 一直是 0——2026-10-26 的形状就是「缺口读 0 而告警在响」，这一格
  # 证的正是「缺口为 0 不能顶替分歧」。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_mirror_views'
        values: '0x10 1x60'
      - series: 'cogneva_alert_mirror_missing'
        values: '0x200'
      - series: 'cogneva_alert_mirror_views_measured'
        values: '1x200'
      - series: 'cogneva_alert_mirror_configured'
        values: '1x200'
    alert_rule_test:
      - eval_time: 10m
        alertname: CognevaAlertMirrorViewsDisagree
        exp_alerts: []
      - eval_time: 30m
        alertname: CognevaAlertMirrorViewsDisagree
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "可观测与告警"
      # 分歧在响，不代表缺了行；两条判词说的是两件事。
      - eval_time: 30m
        alertname: CognevaAlertMirrorMissing
        exp_alerts: []
      # 量到了的时候，「读不到」那一格不许跟着响。
      - eval_time: 30m
        alertname: CognevaAlertMirrorViewsUnreadable
        exp_alerts: []

  # 九、写者那一面读不到：`views_measured=0` 时 `views` 也是 0，那个 0 是没比过。
  # 正对照 ＋ 负对照：镜像没配（`configured=0`）时这一条不响，那一档归 Unconfigured。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_mirror_views_measured'
        values: '0x200'
      - series: 'cogneva_alert_mirror_views'
        values: '0x200'
      - series: 'cogneva_alert_mirror_configured'
        values: '1x200'
    alert_rule_test:
      - eval_time: 10m
        alertname: CognevaAlertMirrorViewsUnreadable
        exp_alerts: []
      - eval_time: 20m
        alertname: CognevaAlertMirrorViewsUnreadable
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "可观测与告警"
      # 读不到不等于有分歧：`views` 的 0 不许在这里被读成绿，也不许被读成红。
      - eval_time: 20m
        alertname: CognevaAlertMirrorViewsDisagree
        exp_alerts: []

  - interval: 1m
    input_series:
      - series: 'cogneva_alert_mirror_views_measured'
        values: '0x200'
      - series: 'cogneva_alert_mirror_configured'
        values: '0x200'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaAlertMirrorViewsUnreadable
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/15-prometheusrule-build-containment.test.yaml"#,
        contents: r#"# promtool 规则单测：构建闸外那两条判词**真的会 firing**，而且**只在它要抓的局面里**。
#
# 为什么要有这一层：两条规则的表达式都是 `max(<布尔读数>) == 1`——一个只取值 0/1 的旗子。
# 这种形状在结构门上与「恒真」「恒假」完全同形，三种坏法全都过得了：
#   * `== 1` 写成 `>= 0`（恒真）：宿主没被压着的时候也响，常亮把这条告警变成噪声；
#   * `for:` 写成 `15y`：永远够不着，规则从此不响，而结构门看不出；
#   * 去掉 `max()`：每台报信者各响一条——同一次事故变成 N 条告警，且 `job`／`instance`
#     进了身份，两台的「同一件事」被拆成两件。
# 这里让 Prometheus 自己的规则引擎跑一遍，每一格都带一份反向证据。
#
# 反向证据分三种，因为「什么时候不该响」有三种：
#   * 宿主没被压着（读数是 0）——常态，不是「这一条先别响」；
#   * 还没跑满 `for:` 的时长——短命的闸外构建撞上忙碌时段是常态，喊它就是把常亮换个长度；
#   * 这一族序列整条缺席——生产者没跑或读不到。缺席不是 0：这一跑什么都没量，
#     那是「宿主读数整条不见」那一族的事，不是这两条的。
#
# 跑法：bash deploy/scripts/test-acceptance-census-alert-rules.sh \
#         deploy/observability/manifests/15-prometheusrule-host-readings.yaml \
#         deploy/observability/tests/15-prometheusrule-build-containment.test.yaml
#
# `rule_files` 这一行由跑者重写：promtool 只认裸的 `groups:`，不认 PrometheusRule 这个
# CRD。它从**清单本身**抽出 `spec.groups` 再改指过去——规则只有一份，测试读的就是它。
rule_files:
  - ../manifests/15-prometheusrule-host-readings.yaml

evaluation_interval: 1m

tests:
  # 一、宿主被压着，闸外还有构建 ⇒ `for: 30m` 之前不响，之后必须响。
  # 两片报信者同时报 1：这正是 `max()` 进没进表达式的分界——去掉 `max()` 会响两条，
  # 而这一格只认一条。
  - interval: 1m
    input_series:
      - series: 'build_containment_saturated_uncontained{job="cogneva-host-readings",instance="cogneva"}'
        values: '1x200'
      - series: 'build_containment_saturated_uncontained{job="cogneva-host-readings",instance="cogneva-peer"}'
        values: '1x200'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaBuildOutsideTheGate
        exp_alerts: []
      - eval_time: 45m
        alertname: CognevaBuildOutsideTheGate
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "资源管理"

  # 二、负对照：宿主没被压着（读数是 0，闸外有构建但机器够用）。这一格抓的是界被写成
  # `>= 0`——没有它，「今天不忙」与「永远在响」在夹具上分不开。
  - interval: 1m
    input_series:
      - series: 'build_containment_saturated_uncontained{job="cogneva-host-readings",instance="cogneva"}'
        values: '0x200'
    alert_rule_test:
      - eval_time: 60m
        alertname: CognevaBuildOutsideTheGate
        exp_alerts: []

  # 三、负对照：这一族序列整条缺席。缺席不等于 1，也不等于 0：这一跑什么都没量。
  - interval: 1m
    input_series:
      - series: 'build_containment_builds{containment="inside",job="cogneva-host-readings",instance="cogneva"}'
        values: '1x200'
    alert_rule_test:
      - eval_time: 60m
        alertname: CognevaBuildOutsideTheGate
        exp_alerts: []

  # 四、构建在 slice 里，但那个 slice 没有配额 ⇒ `for: 10m` 之前不响，之后必须响。
  # 同样带两片报信者，理由同上。
  - interval: 1m
    input_series:
      - series: 'build_containment_slice_unbounded{job="cogneva-host-readings",instance="cogneva"}'
        values: '1x200'
      - series: 'build_containment_slice_unbounded{job="cogneva-host-readings",instance="cogneva-peer"}'
        values: '1x200'
    alert_rule_test:
      - eval_time: 5m
        alertname: CognevaBuildSliceUnbounded
        exp_alerts: []
      - eval_time: 20m
        alertname: CognevaBuildSliceUnbounded
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "资源管理"

  # 五、负对照：slice 有配额（读数是 0）。抓的是同一件事：界被写成 `>= 0`。
  - interval: 1m
    input_series:
      - series: 'build_containment_slice_unbounded{job="cogneva-host-readings",instance="cogneva"}'
        values: '0x200'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaBuildSliceUnbounded
        exp_alerts: []

  # 六、负对照：这一族序列整条缺席，理由同第三格。
  - interval: 1m
    input_series:
      - series: 'build_containment_slice_builds{job="cogneva-host-readings",instance="cogneva"}'
        values: '2x200'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaBuildSliceUnbounded
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/15-prometheusrule-eval-arm.test.yaml"#,
        contents: r#"# promtool 规则单测：评测臂那两条判词**真的会 firing**，而且**只在它要抓的局面里**。
#
# 为什么要有这一层：这两条规则读的是两条此前没有消费者的读数（`eval_judged_cases`、
# `eval_bench_cases`）。没有这一层，它们与「写了一个永远不响的表达式」在读数上完全一样：
# 把 `changes(...) == 0` 写成 `>= 0`（恒真）、把 `for:` 写成 `15y`、把比值界写成 `>= 0`，
# 结构门全都绿。这里让 Prometheus 自己的规则引擎跑一遍，每一格都带一份反向证据。
#
# 反向证据分几种，因为「什么时候不该响」有几种：
#   * 池子关着（`eval_pool_available=0`）——已知原因，不是新故障（但只对第一条规则成立：
#     `CognevaEvalArmNoRowsInDays` 故意不看池子，见第七格的注释）；
#   * 已判数在涨——它在干活；
#   * 用例数为 0——那个比值是 0/0，不是「一个都没丢」；
#   * 题判完了（`remaining=0`）——不涨是对的；
#   * 读数自己死了（`host_reading_producer_up=0`）——读的是死读数，要修的不是评测臂。
#
# 跑法：bash deploy/scripts/test-acceptance-census-alert-rules.sh \
#         deploy/observability/manifests/15-prometheusrule-host-readings.yaml \
#         deploy/observability/tests/15-prometheusrule-eval-arm.test.yaml
#
# `rule_files` 这一行由跑者重写：promtool 只认裸的 `groups:`，不认 PrometheusRule 这个
# CRD。它从**清单本身**抽出 `spec.groups` 再改指过去——规则只有一份，测试读的就是它。
rule_files:
  - ../manifests/15-prometheusrule-host-readings.yaml

evaluation_interval: 1m

tests:
  # 一、池开着、还差着题、24 小时一题没涨 ⇒ `for: 1h` 之后必须响。
  - interval: 1m
    input_series:
      - series: 'eval_pool_available'
        values: '1x200'
      - series: 'eval_judged_remaining'
        values: '193x200'
      - series: 'eval_judged_cases'
        values: '5x200'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaEvalJudgedStalled
        exp_alerts: []
      - eval_time: 90m
        alertname: CognevaEvalJudgedStalled
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "商用交付"

  # 二、负对照：池子关着。不涨是已知原因（`verdict=blocked-on-pool` 自己说了），
  # 报它等于把已知状况当新故障——2026-10-22 起到 11-04 池子实测关了八天。
  - interval: 1m
    input_series:
      - series: 'eval_pool_available'
        values: '0x200'
      - series: 'eval_judged_remaining'
        values: '193x200'
      - series: 'eval_judged_cases'
        values: '5x200'
    alert_rule_test:
      - eval_time: 90m
        alertname: CognevaEvalJudgedStalled
        exp_alerts: []

  # 三、负对照：已判数每分钟 +1。这一格抓的是 `changes(...) == 0` 被写成恒真——没有它，
  # 「在涨」与「停住」在夹具上分不开。
  - interval: 1m
    input_series:
      - series: 'eval_pool_available'
        values: '1x200'
      - series: 'eval_judged_remaining'
        values: '193x200'
      - series: 'eval_judged_cases'
        values: '0+1x200'
    alert_rule_test:
      - eval_time: 90m
        alertname: CognevaEvalJudgedStalled
        exp_alerts: []

  # 四、归不到基准的用例超过一成 ⇒ `for: 2h` 之后必须响，之前不许响。
  - interval: 1m
    input_series:
      - series: 'eval_bench_cases'
        values: '10x200'
      - series: 'eval_bench_unattributed'
        values: '3x200'
    alert_rule_test:
      - eval_time: 90m
        alertname: CognevaEvalBenchCasesUnattributed
        exp_alerts: []
      - eval_time: 150m
        alertname: CognevaEvalBenchCasesUnattributed
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "可评估"

  # 五、负对照：一条都归得上（0/10）。这一格抓的是比值界被写成 `>= 0`。
  - interval: 1m
    input_series:
      - series: 'eval_bench_cases'
        values: '10x200'
      - series: 'eval_bench_unattributed'
        values: '0x200'
    alert_rule_test:
      - eval_time: 150m
        alertname: CognevaEvalBenchCasesUnattributed
        exp_alerts: []

  # 六、负对照：这一段还没跑过（用例数 0，`eval_bench_unattributed` 缺席）。0/0 不是
  # 「一个都没丢」，这一格不许响。
  - interval: 1m
    input_series:
      - series: 'eval_bench_cases'
        values: '0x200'
    alert_rule_test:
      - eval_time: 150m
        alertname: CognevaEvalBenchCasesUnattributed
        exp_alerts: []

  # 七、还差着题、判过用例整整三天一题没涨、读数活着 ⇒ 三天之前不许响，之后必须响。
  # 这一格用的是「从没判出过任何一题」那种形状（`eval_judged_cases` 一直是 0）：
  # `eval_last_progress_age_seconds` 在这时是缺席的，判据只有 `changes(...[24h])`
  # 一条路——它必须自己也盖得住这一种。
  - interval: 1m
    input_series:
      - series: 'host_reading_producer_up{producer="eval_evidence"}'
        values: '1x4500'
      - series: 'eval_judged_remaining'
        values: '198x4500'
      - series: 'eval_judged_cases'
        values: '0x4500'
    alert_rule_test:
      - eval_time: 48h
        alertname: CognevaEvalArmNoRowsInDays
        exp_alerts: []
      - eval_time: 74h
        alertname: CognevaEvalArmNoRowsInDays
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "商用交付"

  # 八、负对照：已判数在涨。这一格抓的是「拿池子开没开来当条件」的写法被删掉之后，
  # `changes(...) == 0` 跟着被写成恒真——那样「在涨」也会被报成三天没动。
  - interval: 1m
    input_series:
      - series: 'host_reading_producer_up{producer="eval_evidence"}'
        values: '1x4500'
      - series: 'eval_judged_remaining'
        values: '198x4500'
      - series: 'eval_judged_cases'
        values: '0+1x4500'
    alert_rule_test:
      - eval_time: 74h
        alertname: CognevaEvalArmNoRowsInDays
        exp_alerts: []

  # 九、负对照：读数本身死了（生产者每拍都没跑成）。这时「没在涨」读的是一份死掉的
  # 读数，要修的是读数、不是评测臂；这一格抓的是在场证明那一叶被删掉。
  - interval: 1m
    input_series:
      - series: 'host_reading_producer_up{producer="eval_evidence"}'
        values: '0x4500'
      - series: 'eval_judged_remaining'
        values: '198x4500'
      - series: 'eval_judged_cases'
        values: '0x4500'
    alert_rule_test:
      - eval_time: 74h
        alertname: CognevaEvalArmNoRowsInDays
        exp_alerts: []

  # 十、负对照：题判完了（`remaining=0`）。这时不涨是对的，与第一条规则同一个理由。
  - interval: 1m
    input_series:
      - series: 'host_reading_producer_up{producer="eval_evidence"}'
        values: '1x4500'
      - series: 'eval_judged_remaining'
        values: '0x4500'
      - series: 'eval_judged_cases'
        values: '198x4500'
    alert_rule_test:
      - eval_time: 74h
        alertname: CognevaEvalArmNoRowsInDays
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/15-prometheusrule-face-consumers.test.yaml"#,
        contents: r#"# promtool 规则单测：`CognevaFaceFirstReadingUnread` 真的会 firing，而且只在它要抓的局面里。
#
# 为什么要有这一层：这条规则读的是「每一面的第一条读数有没有读者」那个计数，而这个计数
# 今天恰好是 0——一个恒不成立的表达式与一条「今天没问题」的规则，在结构门上完全同形。
# 把界写成 `>= 0`（恒真）、把 `for:` 写成 `15y`（永不亮）、把 `max()` 去掉（报信者的
# 标签进了身份、一台机器一个告警），三种坏法都过得了结构门。这里让 Prometheus 自己的
# 规则引擎跑一遍，每一格带一份反向证据。
#
# 反向证据分三种：
#   * 没有面缺读者（0/13）——常态，不是「这一条先别响」；
#   * 这一族序列整条缺席——生产者没跑或读不到。缺席不是 0：缺席说明这一跑什么都没量，
#     而「没量」由 `CognevaHostReadingSeriesVanished` 按账本判，不是这一条的事；
#   * 多个实例同时报（一台 1、一台 0）——判的仍是「有没有面缺读者」，不是「几台机器缺」。
#
# 跑法：bash deploy/scripts/test-acceptance-census-alert-rules.sh \
#         deploy/observability/manifests/15-prometheusrule-host-readings.yaml \
#         deploy/observability/tests/15-prometheusrule-face-consumers.test.yaml
#
# `rule_files` 这一行由跑者重写：promtool 只认裸的 `groups:`，不认 PrometheusRule 这个
# CRD。它从**清单本身**抽出 `spec.groups` 再改指过去——规则只有一份，测试读的就是它。
rule_files:
  - ../manifests/15-prometheusrule-host-readings.yaml

evaluation_interval: 1m

tests:
  # 一、有面无读者 ⇒ `for: 2h` 之前不响，之后必须响。输入带上真序列的两片报信者标签
  # （`job`／`instance`），因为「它们进没进身份」正是这格要钉的其中一件事。
  - interval: 1m
    input_series:
      - series: 'face_first_reading_consumers_unread{job="cogneva-host-readings",instance="cogneva"}'
        values: '1x200'
    alert_rule_test:
      - eval_time: 90m
        alertname: CognevaFaceFirstReadingUnread
        exp_alerts: []
      - eval_time: 150m
        alertname: CognevaFaceFirstReadingUnread
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "读数正确性"

  # 二、负对照：每一面都有读者（0/13）。这一格抓的是界被写成 `>= 0`——没有它，
  # 「今天没问题」与「永远在响」在夹具上分不开。
  - interval: 1m
    input_series:
      - series: 'face_first_reading_consumers_unread{job="cogneva-host-readings",instance="cogneva"}'
        values: '0x200'
    alert_rule_test:
      - eval_time: 150m
        alertname: CognevaFaceFirstReadingUnread
        exp_alerts: []

  # 三、负对照：这一族序列整条缺席（生产者没跑／读不到）。缺席不等于 0，也不等于缺口：
  # 这一格抓的是「用 `absent()` 或默认 0 把那件事补出来」的写法——那样一次抓取失败
  # 会被报成「有面缺读者」，而真正该报的是「这一跑没量」。
  - interval: 1m
    input_series:
      - series: 'face_first_reading_consumers_faces{job="cogneva-host-readings",instance="cogneva"}'
        values: '13x200'
    alert_rule_test:
      - eval_time: 150m
        alertname: CognevaFaceFirstReadingUnread
        exp_alerts: []

  # 四、两片报信者各报一个数（一台 1、一台 0）⇒ 仍然只响**一条**，且只带声明的那三个
  # 标签。这一格抓的是把 `max()` 去掉：去掉之后要么响两条、要么把 `instance`／`job`
  # 带进身份，两种都在这里红。
  - interval: 1m
    input_series:
      - series: 'face_first_reading_consumers_unread{job="cogneva-host-readings",instance="cogneva"}'
        values: '1x200'
      - series: 'face_first_reading_consumers_unread{job="cogneva-host-readings",instance="cogneva-2"}'
        values: '0x200'
    alert_rule_test:
      - eval_time: 150m
        alertname: CognevaFaceFirstReadingUnread
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "读数正确性"

  # 五、有面的首读数没有生产者 ⇒ `for: 30m` 之前不响，之后必须响。这一条与上面那条是一对
  # 相反方向的缺口（一个没读者、一个没生产者），2026-11-04 评测读数搬走时响的该是这一条。
  - interval: 1m
    input_series:
      - series: 'face_first_reading_consumers_unregistered{job="cogneva-host-readings",instance="cogneva"}'
        values: '1x200'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaFaceFirstReadingUnregistered
        exp_alerts: []
      - eval_time: 40m
        alertname: CognevaFaceFirstReadingUnregistered
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "读数正确性"

  # 六、负对照：每一面的首读数都有人认领（0/13）。抓的是界被写成 `>= 0`——没有这一格，
  # 「今天没有缺口」与「永远在响」在夹具上分不开。
  - interval: 1m
    input_series:
      - series: 'face_first_reading_consumers_unregistered{job="cogneva-host-readings",instance="cogneva"}'
        values: '0x200'
    alert_rule_test:
      - eval_time: 40m
        alertname: CognevaFaceFirstReadingUnregistered
        exp_alerts: []

  # 七、负对照：这一族序列整条缺席（生产者没跑／读不到）。缺席不是 0，也不等于缺口：
  # 抓的是用 `absent()` 或默认 0 把那件事补出来的写法——那样一次抓取失败会被报成
  # 「有面没有生产者」，而真正该报的是「这一跑没量」。
  - interval: 1m
    input_series:
      - series: 'face_first_reading_consumers_faces{job="cogneva-host-readings",instance="cogneva"}'
        values: '13x200'
    alert_rule_test:
      - eval_time: 40m
        alertname: CognevaFaceFirstReadingUnregistered
        exp_alerts: []

  # 八、两片报信者各报一个数（一台 1、一台 0）⇒ 仍然只响一条，身份里不带 `job`／`instance`。
  - interval: 1m
    input_series:
      - series: 'face_first_reading_consumers_unregistered{job="cogneva-host-readings",instance="cogneva"}'
        values: '1x200'
      - series: 'face_first_reading_consumers_unregistered{job="cogneva-host-readings",instance="cogneva-2"}'
        values: '0x200'
    alert_rule_test:
      - eval_time: 40m
        alertname: CognevaFaceFirstReadingUnregistered
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "读数正确性"
"#,
    },
    ObservabilityFile {
        path: r#"tests/15-prometheusrule-host-credential-backup-disk.test.yaml"#,
        contents: r#"# 凭证面、备份面与盘余量那十一格告警的证明，用 promtool 的真引擎跑真表达式。
#
# 输入取自现网真实读数（2026-10-29 20:2x 读 Prometheus）：凭证面 source=host 周期
# 21600 s／年龄 5332 s、source=live 周期 1800 s／年龄 865 s，两路 aligned=1、
# unreadable=0、measured=1；备份包 owner_uid=1001、age 30904 s、reading_state{ok}=1；
# 根盘 margin 207.7 天、trigger_line_readable=1。会响的格只把该动的那个数推过界。
#
# 三条「不响」的格不只是凑数：`Stale` 与 `Drift` 都做除法／多路 `on(source)` 连接，
# 写坏的典型是在健康数据上恒响（连接键打错、`and` 写成 `or`）；`OwnerWrong` 判的是
# `!= 1001`，而「序列不在」与「等于 1001」在它上面同为静默——静格把这一条钉在
# 「序列在且正确」上，缺席那一面由别的门管。
rule_files:
  - rules.yaml
evaluation_interval: 1m
tests:
  - name: 凭证面年龄超过周期六倍会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_credential_surface_age_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '130000x40'
      - series: 'cogneva_host_credential_surface_period_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '21600x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostCredentialSurfaceStale
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              source: host
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 安全与凭证

  - name: 凭证面两路都在周期内不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_credential_surface_age_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '5332x40'
      - series: 'cogneva_host_credential_surface_period_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '21600x40'
      - series: 'cogneva_host_credential_surface_age_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="live"}'
        values: '865x40'
      - series: 'cogneva_host_credential_surface_period_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="live"}'
        values: '1800x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostCredentialSurfaceStale
        exp_alerts: []

  - name: 有判词但某一源读不出周期会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_credential_surface_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '1x40'
      - series: 'cogneva_host_credential_surface_period_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '21600x40'
      - series: 'cogneva_host_credential_surface_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="live"}'
        values: '1x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostCredentialSurfaceCadenceUnknown
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              source: live
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 安全与凭证

  - name: 两源周期都读得出来时不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_credential_surface_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '1x40'
      - series: 'cogneva_host_credential_surface_period_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '21600x40'
      - series: 'cogneva_host_credential_surface_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="live"}'
        values: '1x40'
      - series: 'cogneva_host_credential_surface_period_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="live"}'
        values: '1800x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostCredentialSurfaceCadenceUnknown
        exp_alerts: []

  - name: 凭证面从没跑成过会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_credential_surface_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostCredentialSurfaceNeverRan
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              source: host
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 安全与凭证

  - name: 凭证面跑成过就不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_credential_surface_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '1x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostCredentialSurfaceNeverRan
        exp_alerts: []

  - name: 判成不一致（aligned=0 而读得到）会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_credential_surface_aligned{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '0x40'
      - series: 'cogneva_host_credential_surface_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '1x40'
      - series: 'cogneva_host_credential_surface_unreadable{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostCredentialSurfaceDrift
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              source: host
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 安全与凭证

  - name: 现网那一拍（两源都对齐）不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_credential_surface_aligned{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '1x40'
      - series: 'cogneva_host_credential_surface_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '1x40'
      - series: 'cogneva_host_credential_surface_unreadable{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '0x40'
      - series: 'cogneva_host_credential_surface_aligned{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="live"}'
        values: '1x40'
      - series: 'cogneva_host_credential_surface_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="live"}'
        values: '1x40'
      - series: 'cogneva_host_credential_surface_unreadable{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="live"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostCredentialSurfaceDrift
        exp_alerts: []

  - name: 判不出来（unreadable=1）会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_credential_surface_unreadable{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '1x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostCredentialSurfaceUnreadable
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              source: host
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 安全与凭证

  - name: 读得到时不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_credential_surface_unreadable{instance="cogneva",job="cogneva-host-readings",node="cogneva",source="host"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostCredentialSurfaceUnreadable
        exp_alerts: []

  - name: 备份包属主不是 1001 会响（恢复那天才暴露）
    interval: 1m
    input_series:
      - series: 'cogneva_backup_package_owner_uid{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaBackupPackageOwnerWrong
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 持久化存储

  - name: 现网那一拍（owner 1001）不会响
    interval: 1m
    input_series:
      - series: 'cogneva_backup_package_owner_uid{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1001x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaBackupPackageOwnerWrong
        exp_alerts: []

  - name: 备份包读不到会响
    interval: 1m
    input_series:
      - series: 'cogneva_backup_package_reading_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",state="unreadable"}'
        values: '1x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaBackupPackageUnreadable
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              state: unreadable
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 持久化存储

  - name: 没有备份包会响
    interval: 1m
    input_series:
      - series: 'cogneva_backup_package_reading_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",state="empty"}'
        values: '1x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaBackupPackageMissing
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              state: empty
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 持久化存储

  - name: 现网那一拍（state=ok）两条都不响
    interval: 1m
    input_series:
      - series: 'cogneva_backup_package_reading_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",state="ok"}'
        values: '1x40'
      - series: 'cogneva_backup_package_reading_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",state="unreadable"}'
        values: '0x40'
      - series: 'cogneva_backup_package_reading_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",state="empty"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaBackupPackageUnreadable
        exp_alerts: []
      - eval_time: 30m
        alertname: CognevaBackupPackageMissing
        exp_alerts: []

  - name: 备份包超过 26 小时会响
    interval: 1m
    input_series:
      - series: 'cogneva_backup_package_age_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '100000x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaBackupPackageStale
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 持久化存储

  - name: 现网那一拍（8.6 小时前那一份）不会响
    interval: 1m
    input_series:
      - series: 'cogneva_backup_package_age_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '30904x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaBackupPackageStale
        exp_alerts: []

  - name: 余量已经为负会响（离触发线已经过去）
    interval: 1m
    input_series:
      - series: 'disk_trend_days_to_trigger_margin{instance="cogneva",job="cogneva-host-readings",mountpoint="/",node="cogneva"}'
        values: '-5x60'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaHostDiskRunwayShort
        exp_alerts:
          - exp_labels:
              mountpoint: /
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 资源泄漏与长稳

  - name: 现网那一拍（余量 207.7 天）不会响
    interval: 1m
    input_series:
      - series: 'disk_trend_days_to_trigger_margin{instance="cogneva",job="cogneva-host-readings",mountpoint="/",node="cogneva"}'
        values: '207.7x160'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaHostDiskRunwayShort
        exp_alerts: []

  - name: 触发线读不出来会响
    interval: 1m
    input_series:
      - series: 'disk_trend_trigger_line_readable{instance="cogneva",job="cogneva-host-readings",mountpoint="/",node="cogneva"}'
        values: '0x160'
    alert_rule_test:
      - eval_time: 150m
        alertname: CognevaHostDiskTriggerLineUnreadable
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 资源泄漏与长稳

  - name: 触发线读得出来不会响
    interval: 1m
    input_series:
      - series: 'disk_trend_trigger_line_readable{instance="cogneva",job="cogneva-host-readings",mountpoint="/",node="cogneva"}'
        values: '1x160'
    alert_rule_test:
      - eval_time: 150m
        alertname: CognevaHostDiskTriggerLineUnreadable
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/15-prometheusrule-host-nvme.test.yaml"#,
        contents: r#"# 宿主 NVMe 那七条规则的证明，用 promtool 的真引擎跑真表达式。
#
# 这七条原来只在另一棵树的那份夹具里有格，本仓的 `check-alert-rule-proof.sh`
# 因此把它们记在欠账基线里——那份基线是「本仓没有证明」，不是「证明不了」。
# 这里把格搬到本仓，基线就能划掉七行：跨仓依赖少一条，别人改这一族时不必等
# 另一棵树先动。那边那份仍留着，是独立写的第二份标本。
#
# 输入取自现网真实读数（2026-10-29 20:0x 读 Prometheus）：wear_headroom_pct 60.74、
# percentage_used 12、lead_days 90、written_bytes_per_day 1.44e12、wear_rate 0.303、
# devices 1 / readable 1 / replacements_total 0 / media_errors 0。会响的格里把该动的
# 那个数推过阈值，其余照现场放。
rule_files:
  - rules.yaml
evaluation_interval: 1m
tests:
  - name: 余量为负会响（磨到自己导出的界之外）
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_wear_headroom_pct{device="nvme0",source="derived"}'
        values: '-5x180'
    alert_rule_test:
      - eval_time: 2h
        alertname: CognevaHostNvmeWearHigh
        exp_alerts:
          - exp_labels:
              device: nvme0
              source: derived
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "资源管理"
  - name: 余量还够不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_wear_headroom_pct{device="nvme0",source="derived"}'
        values: '5x180'
    alert_rule_test:
      - eval_time: 2h
        alertname: CognevaHostNvmeWearHigh
        exp_alerts: []
  - name: 窗口写入速率压过终生平均两倍、折成磨损也够，会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_written_bytes_total{device="nvme0"}'
        values: '40000000000000+2083333333x500'
      - series: 'cogneva_host_nvme_written_bytes_per_day{device="nvme0"}'
        values: '1000000000000x500'
      - series: 'cogneva_host_nvme_wear_rate_pct_per_day{device="nvme0"}'
        values: '0.27x500'
    alert_rule_test:
      - eval_time: 8h
        alertname: CognevaHostNvmeWearAccelerating
        exp_alerts:
          - exp_labels:
              device: nvme0
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "资源管理"
  - name: 同样在写、只是没比自己的平均值快，不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_written_bytes_total{device="nvme0"}'
        values: '40000000000000+2083333333x500'
      - series: 'cogneva_host_nvme_written_bytes_per_day{device="nvme0"}'
        values: '4000000000000x500'
      - series: 'cogneva_host_nvme_wear_rate_pct_per_day{device="nvme0"}'
        values: '0.27x500'
    alert_rule_test:
      - eval_time: 8h
        alertname: CognevaHostNvmeWearAccelerating
        exp_alerts: []
  - name: 比自己的平均值快两倍，但折成磨损还够不上事故，不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_written_bytes_total{device="nvme0"}'
        values: '40000000000000+2083333333x500'
      - series: 'cogneva_host_nvme_written_bytes_per_day{device="nvme0"}'
        values: '1000000000000x500'
      - series: 'cogneva_host_nvme_wear_rate_pct_per_day{device="nvme0"}'
        values: '0.005x500'
    alert_rule_test:
      - eval_time: 8h
        alertname: CognevaHostNvmeWearAccelerating
        exp_alerts: []

  # 这一格是回归护栏：磨损百分比在窗口里进了一格（8→9），写入速率却仍是一生平均。
  # 旧表达式（`deriv(percentage_used[6h]) * 86400 > rate * 2`）在这一格上会响——那一响
  # 是计数器的分辨率，不是载荷变化。改读字节计数器之后它必须静。
  - name: 磨损百分比进了一格、写入速率没变，不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_percentage_used{device="nvme0"}'
        values: '8x300 9x200'
      - series: 'cogneva_host_nvme_written_bytes_total{device="nvme0"}'
        values: '40000000000000+694444444x500'
      - series: 'cogneva_host_nvme_written_bytes_per_day{device="nvme0"}'
        values: '1000000000000x500'
      - series: 'cogneva_host_nvme_wear_rate_pct_per_day{device="nvme0"}'
        values: '0.27x500'
    alert_rule_test:
      - eval_time: 8h
        alertname: CognevaHostNvmeWearAccelerating
        exp_alerts: []
  - name: 介质错误会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_media_errors_total{device="nvme0"}'
        values: '1x40'
      - series: 'cogneva_host_nvme_critical_warning{device="nvme0"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 40m
        alertname: CognevaHostNvmeHealthWarning
        exp_alerts:
          - exp_labels:
              device: nvme0
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "资源管理"
  - name: 两块都健康不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_media_errors_total{device="nvme0"}'
        values: '0x40'
      - series: 'cogneva_host_nvme_critical_warning{device="nvme0"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 40m
        alertname: CognevaHostNvmeHealthWarning
        exp_alerts: []
  - name: 有一块盘读不出来会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_devices'
        values: '2x70'
      - series: 'cogneva_host_nvme_readable'
        values: '1x70'
    alert_rule_test:
      - eval_time: 70m
        alertname: CognevaHostNvmeUnreadable
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "资源管理"
  - name: 全读得到不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_devices'
        values: '2x70'
      - series: 'cogneva_host_nvme_readable'
        values: '2x70'
    alert_rule_test:
      - eval_time: 70m
        alertname: CognevaHostNvmeUnreadable
        exp_alerts: []
  - name: 换盘计数涨了会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_replacements_total{device="nvme0"}'
        values: '0x30 1x120'
    alert_rule_test:
      - eval_time: 2h
        alertname: CognevaHostNvmeReplacementDetected
        exp_alerts:
          - exp_labels:
              device: nvme0
              severity: info
              cogneva_io_managed: "true"
              cogneva_io_face: "资源管理"
  - name: 计数不动不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_replacements_total{device="nvme0"}'
        values: '0x150'
    alert_rule_test:
      - eval_time: 2h
        alertname: CognevaHostNvmeReplacementDetected
        exp_alerts: []
  - name: 换盘计数回落会响（基线被重置）
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_replacements_total{device="nvme0"}'
        values: '3x30 0x90'
    alert_rule_test:
      - eval_time: 60m
        alertname: CognevaHostNvmeBaselineLost
        exp_alerts:
          - exp_labels:
              device: nvme0
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "资源管理"
  - name: 计数只增不减时不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_replacements_total{device="nvme0"}'
        values: '2x150'
    alert_rule_test:
      - eval_time: 2h
        alertname: CognevaHostNvmeBaselineLost
        exp_alerts: []
  - name: 提前期钉得太短会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_lead_days'
        values: '7x150'
    alert_rule_test:
      - eval_time: 2h
        alertname: CognevaHostNvmeLeadTimeTooShort
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "资源管理"
  - name: 提前期在默认的 90 天不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_nvme_lead_days'
        values: '90x150'
    alert_rule_test:
      - eval_time: 2h
        alertname: CognevaHostNvmeLeadTimeTooShort
        exp_alerts: []

  # A6：5 分钟窗口里 util>50% 的占比。计数器每 15 秒一拍，每 5 分钟里
  # 3 分钟满负荷（+15 秒/拍）、2 分钟空闲（+0），所以任一 5 分钟窗口的
  # 占比都在 50% 以上，超过 20% 的界；`for: 5m` 后仍然越界，应当响。
  - name: NVMe 5 分钟 util>50% 占比超过 20% 会响
    interval: 15s
    input_series:
      - series: 'node_disk_io_time_seconds_total{job="node-exporter",instance="node-a",node="node-a",device="nvme0n1"}'
        values: '0 15 30 45 60 75 90 105 120 135 150 165 180 180 180 180 180 180 180 180 180 195 210 225 240 255 270 285 300 315 330 345 360 360 360 360 360 360 360 360 360 375 390 405 420 435 450 465 480 495 510 525 540 540 540 540 540 540 540 540 540'
    alert_rule_test:
      - eval_time: 15m
        alertname: CognevaHostNvmeUtilOverBudget
        exp_alerts:
          - exp_labels:
              node: node-a
              device: nvme0n1
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "资源管理"

  # 同一族在空闲盘上不能常亮：计数器不动，rate=0，占比 0，没有告警。
  - name: NVMe 一直空闲不会响
    interval: 15s
    input_series:
      - series: 'node_disk_io_time_seconds_total{job="node-exporter",instance="node-a",node="node-a",device="nvme0n1"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 15m
        alertname: CognevaHostNvmeUtilOverBudget
        exp_alerts: []

  # ── cogneva-host-readings：产出者自己没了 ─────────────────────────────────
  # 有读数在抓取面上一条序列都没有：这一族此前只有「抓取目标掉了吗」的判据，
  # 而「目标都在、其中一条读数指着的指标根本没人产」是另一种断法——它的读数就是
  # 面板上一条零线，与「一切正常」同形。判词带的是条数，逐条的名字在
  # `reading_producer_missing` 上（另两格钉它）。
"#,
    },
    ObservabilityFile {
        path: r#"tests/15-prometheusrule-host-target-gc.test.yaml"#,
        contents: r#"# 宿主构建缓存回收器那六条规则的证明，用 promtool 的真引擎跑真表达式。
#
# 输入取自现网真实读数（2026-10-29 20:1x 读 Prometheus）：周期 1800 s、年龄 1229 s、
# measured 1、script_committed 1、outcome{below_trigger}=1 而其余五个 outcome 都是 0、
# 已用 52% / 触发 70% / 地板 50%。会响的格只把该动的那个数推过界，其余照现场放。
#
# 「不响」的格在这里不是凑数：这六条里有三条（Stale / CadenceUnknown / FloorUnreachable）
# 的表达式含减法、除法或 `unless`，这一类写坏的典型不是恒假，而是**在健康数据上也响**——
# 分母缺席、连接键对不上、`unless` 写成 `and` 都会这样。只有静格能把它们分出来。
rule_files:
  - rules.yaml
evaluation_interval: 1m
tests:
  - name: 年龄超过周期的六倍会响（回收器停了）
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_age_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '12600x40'
      - series: 'cogneva_host_target_gc_period_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1800x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostTargetGcStale
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 资源泄漏与长稳

  - name: 年龄在周期的六倍以内不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_age_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1229x40'
      - series: 'cogneva_host_target_gc_period_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1800x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostTargetGcStale
        exp_alerts: []

  - name: 有测量但读不出周期会响（节拍判不了）
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostTargetGcCadenceUnknown
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 资源泄漏与长稳

  - name: 周期读得出来时不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x40'
      - series: 'cogneva_host_target_gc_period_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1800x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostTargetGcCadenceUnknown
        exp_alerts: []

  - name: 从没跑成过会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostTargetGcNeverRan
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 资源泄漏与长稳

  - name: 跑成过就不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x80'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostTargetGcNeverRan
        exp_alerts: []

  - name: 脚本身份立不住会响（拒绝释放）
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_script_committed{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x100'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaHostTargetGcScriptUnverified
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 资源泄漏与长稳

  - name: 脚本与 HEAD 逐字节相等时不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_script_committed{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x100'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaHostTargetGcScriptUnverified
        exp_alerts: []

  - name: 有进程认不出属主会响（整轮不释放）
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_outcome{instance="cogneva",job="cogneva-host-readings",node="cogneva",outcome="probe_failed"}'
        values: '1x100'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaHostTargetGcProbeFailed
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              outcome: probe_failed
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 资源泄漏与长稳

  - name: 现网那一拍（below_trigger 亮、其余五档都 0）不会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_outcome{instance="cogneva",job="cogneva-host-readings",node="cogneva",outcome="below_trigger"}'
        values: '1x100'
      - series: 'cogneva_host_target_gc_outcome{instance="cogneva",job="cogneva-host-readings",node="cogneva",outcome="probe_failed"}'
        values: '0x100'
      - series: 'cogneva_host_target_gc_outcome{instance="cogneva",job="cogneva-host-readings",node="cogneva",outcome="floor_unreachable"}'
        values: '0x100'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaHostTargetGcProbeFailed
        exp_alerts: []
      - eval_time: 75m
        alertname: CognevaHostTargetGcFloorUnreachable
        exp_alerts: []

  - name: 廉价三档走完仍在地板之上会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_outcome{instance="cogneva",job="cogneva-host-readings",node="cogneva",outcome="floor_unreachable"}'
        values: '1x100'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaHostTargetGcFloorUnreachable
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              outcome: floor_unreachable
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 资源泄漏与长稳

  - name: 连续六小时每一趟都被构建挡住会响
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_left_alone{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '2x400'
    alert_rule_test:
      - eval_time: 6h
        alertname: CognevaHostTargetGcLockedOutByBuilders
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 资源泄漏与长稳

  - name: 被挡住但还没满六小时不响
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_left_alone{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '2x400'
    alert_rule_test:
      - eval_time: 5h
        alertname: CognevaHostTargetGcLockedOutByBuilders
        exp_alerts: []

  - name: 中间有一拍够得到树，连续段被打断，不响
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_left_alone{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '2x200 0x20 2x200'
    alert_rule_test:
      - eval_time: 6h
        alertname: CognevaHostTargetGcLockedOutByBuilders
        exp_alerts: []

  - name: 这一格是 NaN（那一趟没看）时也不响
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_left_alone{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: 'NaN+0x400'
    alert_rule_test:
      - eval_time: 6h
        alertname: CognevaHostTargetGcLockedOutByBuilders
        exp_alerts: []

  - name: 这一格整条缺席（老聚合器／老数据）时也不响
    interval: 1m
    input_series:
      - series: 'cogneva_host_target_gc_left_alone{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '_x400'
    alert_rule_test:
      - eval_time: 6h
        alertname: CognevaHostTargetGcLockedOutByBuilders
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/15-prometheusrule-readings-plane.test.yaml"#,
        contents: r#"# 读数面那十条规则的证明，用 promtool 的真引擎跑真表达式。
#
# 输入取自现网真实读数（2026-10-29 20:2x 读 Prometheus）：47 个生产者的
# `host_reading_producer_up` 是 1、`host_spin` 那一条是 0；`alert_bound_band` 的
# `producer_unreadable` 是 1（其余 0）；`reading_producer_absent`=0、
# `host_reading_series_undeclared`=0、`host_reading_series_vanished`=0、
# `cogneva_verdict_series_unread`=0 与 `ceiling`=0、`reading_witness_unresolved`=0、
# `tasks_publishers_agree`=1、`cogneva_refusal_redispatch_state{state="idle_no_runs"}`=1。
# 上面两条为 1／为 0 的那两格是现网此刻的真事，直接拿来当「会响」的样本——不是编出来的。
#
# 每一条都配一格「不响」：这一族里九条判的是 `== 0`／`> 0`／`A > B`，写坏的典型是在
# 健康数据上恒响（比较号写反、`and` 漏掉半边、把 ceiling 写成常数），恒响的代价是整条
# 告警被静音，包括它本该报的那一次。
rule_files:
  - rules.yaml
evaluation_interval: 1m
tests:
  - name: 生产者这一拍没跑成会响（现网 host_spin 此刻就是这样）
    interval: 1m
    input_series:
      - series: 'host_reading_producer_up{instance="cogneva",job="cogneva-host-readings",node="cogneva",producer="host_spin"}'
        values: '0x30'
      - series: 'host_reading_producer_up{instance="cogneva",job="cogneva-host-readings",node="cogneva",producer="acceptance_census"}'
        values: '1x30'
    alert_rule_test:
      - eval_time: 25m
        alertname: CognevaHostReadingProducerDown
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              producer: host_spin
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 读数正确性

  - name: 生产者都跑成了不会响
    interval: 1m
    input_series:
      - series: 'host_reading_producer_up{instance="cogneva",job="cogneva-host-readings",node="cogneva",producer="host_spin"}'
        values: '1x30'
      - series: 'host_reading_producer_up{instance="cogneva",job="cogneva-host-readings",node="cogneva",producer="acceptance_census"}'
        values: '1x30'
    alert_rule_test:
      - eval_time: 25m
        alertname: CognevaHostReadingProducerDown
        exp_alerts: []

  - name: 生产者活着但上游读不到会响（现网 alert_bound_band 此刻就是这样）
    interval: 1m
    input_series:
      - series: 'host_reading_producer_unreadable{instance="cogneva",job="cogneva-host-readings",node="cogneva",producer="alert_bound_band"}'
        values: '1x40'
      - series: 'host_reading_producer_unreadable{instance="cogneva",job="cogneva-host-readings",node="cogneva",producer="backup_package"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostReadingProducerUnreadable
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              producer: alert_bound_band
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 读数正确性

  - name: 上游读得到时不会响
    interval: 1m
    input_series:
      - series: 'host_reading_producer_unreadable{instance="cogneva",job="cogneva-host-readings",node="cogneva",producer="alert_bound_band"}'
        values: '0x40'
      - series: 'host_reading_producer_unreadable{instance="cogneva",job="cogneva-host-readings",node="cogneva",producer="backup_package"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaHostReadingProducerUnreadable
        exp_alerts: []

  - name: 有判词却一条序列都没人发会响
    interval: 1m
    input_series:
      - series: 'reading_producer_absent{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '2x50'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaReadingProducerAbsent
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 读数正确性

  - name: 现网那一拍（缺席 0）不会响
    interval: 1m
    input_series:
      - series: 'reading_producer_absent{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x50'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaReadingProducerAbsent
        exp_alerts: []

  - name: 抓取目标掉了会响
    interval: 1m
    input_series:
      - series: 'up{instance="cogneva",job="cogneva-host-readings"}'
        values: '0x25'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaHostReadingsEndpointDown
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 读数正确性

  - name: 抓取目标在的时候不会响
    interval: 1m
    input_series:
      - series: 'up{instance="cogneva",job="cogneva-host-readings"}'
        values: '1x25'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaHostReadingsEndpointDown
        exp_alerts: []

  - name: 有人加了没登记的序列会响
    interval: 1m
    input_series:
      - series: 'host_reading_series_undeclared{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaHostReadingSeriesUndeclared
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 读数正确性

  - name: 现网那一拍（没登记 0）不会响
    interval: 1m
    input_series:
      - series: 'host_reading_series_undeclared{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaHostReadingSeriesUndeclared
        exp_alerts: []

  - name: 登记过的那一条这一拍没印会响
    interval: 1m
    input_series:
      - series: 'host_reading_series_vanished{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaHostReadingSeriesVanished
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 读数正确性

  - name: 现网那一拍（消失 0）不会响
    interval: 1m
    input_series:
      - series: 'host_reading_series_vanished{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaHostReadingSeriesVanished
        exp_alerts: []

  - name: 没有读者的判词涨过承认的欠账会响
    interval: 1m
    input_series:
      - series: 'cogneva_verdict_series_unread{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x80'
      - series: 'cogneva_verdict_series_ceiling{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaVerdictSeriesUnread
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 读数正确性

  - name: 现网那一拍（0 与上限 0）不会响
    interval: 1m
    input_series:
      - series: 'cogneva_verdict_series_unread{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x80'
      - series: 'cogneva_verdict_series_ceiling{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaVerdictSeriesUnread
        exp_alerts: []

  # 树内写法普查判红了，而且红了半小时以上：这一格守的是「判词有读者」。没有这一条时，
  # 三扇门红了也没有任何规则按它动手，与「这一拍没量」在读数面上同形。
  - name: 写法普查判红半小时会响
    interval: 1m
    input_series:
      - series: 'principle_style_verdict{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x80'
      - series: 'principle_style_gate_failures{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x80'
      - series: 'principle_style_gates_judged{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '3x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaPrincipleStyleGateRed
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 原则管理

  # 现网那一拍：判词 0，三扇门都跑了。这一格守的是「不常红」——判词写法改成 `>= 0`
  # 或 `absent(...)` 这类永远成立的形状时，它就会红。
  - name: 写法普查全绿不会响
    interval: 1m
    input_series:
      - series: 'principle_style_verdict{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x80'
      - series: 'principle_style_gate_failures{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x80'
      - series: 'principle_style_gates_judged{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '3x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaPrincipleStyleGateRed
        exp_alerts: []

  # 判词刚红：只持续了两分钟。这一格守着那半小时的保持——去掉 `for`，同一个夹具在 3m
  # 上就会亮，而那正是「半个提交的中间态把一条判词顶成告警」的来源。
  - name: 写法普查刚红两分钟不会响
    interval: 1m
    input_series:
      - series: 'principle_style_verdict{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x1 1x79'
      - series: 'principle_style_gate_failures{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x1 1x79'
      - series: 'principle_style_gates_judged{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '3x80'
    alert_rule_test:
      - eval_time: 3m
        alertname: CognevaPrincipleStyleGateRed
        exp_alerts: []

  # 退场理由名单两侧不同步，持续半小时以上。
  - name: 退场理由名单不同步半小时会响
    interval: 1m
    input_series:
      - series: 'retire_reasons_contract_drift{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x80'
      - series: 'retire_reasons_contract_values{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '5x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaRetireReasonsContractDrift
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 变更管理

  # 现网那一拍：两侧一致。
  - name: 退场理由名单一致不会响
    interval: 1m
    input_series:
      - series: 'retire_reasons_contract_drift{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x80'
      - series: 'retire_reasons_contract_values{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '5x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaRetireReasonsContractDrift
        exp_alerts: []

  - name: 有判词没有决定可做会响
    interval: 1m
    input_series:
      - series: 'reading_witness_unresolved{instance="cogneva",job="cogneva-host-readings",node="cogneva",readout="reading_witness_unresolved"}'
        values: '1x50'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaReadingWitnessUnresolved
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              readout: reading_witness_unresolved
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 读数正确性

  - name: 现网那一拍（0）不会响
    interval: 1m
    input_series:
      - series: 'reading_witness_unresolved{instance="cogneva",job="cogneva-host-readings",node="cogneva",readout="reading_witness_unresolved"}'
        values: '0x50'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaReadingWitnessUnresolved
        exp_alerts: []

  # 自足表的声明点到不存在的名字。`max()` 去掉抓取者身份维，标签只剩规则自己的三个。
  - name: 自足表点到空名字会响
    interval: 1m
    input_series:
      - series: 'cogneva_declared_identifiers_missing{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x50'
      - series: 'cogneva_declared_identifiers_checked{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '10x50'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaDeclaredIdentifiersMissing
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 读数正确性

  - name: 自足表这一拍名字都解析得到不会响
    interval: 1m
    input_series:
      - series: 'cogneva_declared_identifiers_missing{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x50'
      - series: 'cogneva_declared_identifiers_checked{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '10x50'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaDeclaredIdentifiersMissing
        exp_alerts: []

  - name: 两份发布者名单不一致会响
    interval: 1m
    input_series:
      - series: 'tasks_publishers_agree{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x50'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaTasksPublishersDisagree
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 任务管理

  - name: 现网那一拍（一致）不会响
    interval: 1m
    input_series:
      - series: 'tasks_publishers_agree{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x50'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaTasksPublishersDisagree
        exp_alerts: []

  # 两张「被拒形状 → 原则」表对不上。`max()` 把抓取者的身份维去掉，所以这一格的标签
  # 只剩规则自己的那三个——另两格（宿主读数那一族）证明的是同一个表达式，那一头也按同一
  # 个形状写。
  - name: 两张形状表有分歧会响
    interval: 1m
    input_series:
      - series: 'cogneva_shape_parity_differs{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x50'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaShapeParityDiffers
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 变更管理

  - name: 两张形状表这一刻对得上不会响
    interval: 1m
    input_series:
      - series: 'cogneva_shape_parity_differs{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x50'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaShapeParityDiffers
        exp_alerts: []

  - name: 拒绝却没把动作交回去会响
    interval: 1m
    input_series:
      - series: 'cogneva_refusal_redispatch_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",state="turn_off"}'
        values: '1x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaRefusalRedispatchBroken
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              state: turn_off
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 任务管理

  - name: 现网那一拍（idle_no_runs 不在点名的那三个状态里）不会响
    interval: 1m
    input_series:
      - series: 'cogneva_refusal_redispatch_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",state="idle_no_runs"}'
        values: '1x40'
      - series: 'cogneva_refusal_redispatch_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",state="turn_off"}'
        values: '0x40'
      - series: 'cogneva_refusal_redispatch_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",state="below_bar"}'
        values: '0x40'
      - series: 'cogneva_refusal_redispatch_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",state="refused_no_redispatch"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaRefusalRedispatchBroken
        exp_alerts: []

  # 一拍比它声明的周期慢。样本就是 2026-10-30 12:46 那次实测：一拍 134 秒、周期 60 秒、
  # 每个生产者都跑成了（`producer_up` 全 1）——四条旧规则一条都不亮，所以这一格必须自己亮。
  - name: 一拍 134 秒而周期写的是 60 秒会响（慢，不是死）
    interval: 1m
    input_series:
      - series: 'host_reading_beat_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '134x30'
      - series: 'host_reading_beat_period_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '60x30'
      - series: 'host_reading_served_age_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '30x30'
    alert_rule_test:
      - eval_time: 25m
        alertname: CognevaHostReadingsBeatOverBudget
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 读数正确性
      # 同一份输入下「表还新」⇒ 停更那条不许跟着响。两条规则喂同一份数据时，写坏的
      # 典型是一起亮，那样人只看得到第一条、永远学不到第二条在判什么。
      - eval_time: 25m
        alertname: CognevaHostReadingsServedStale
        exp_alerts: []

  - name: 一拍 45 秒（并发之后实测）不会响
    interval: 1m
    input_series:
      - series: 'host_reading_beat_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '45x30'
      - series: 'host_reading_beat_period_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '60x30'
    alert_rule_test:
      - eval_time: 25m
        alertname: CognevaHostReadingsBeatOverBudget
        exp_alerts: []

  - name: 拍长冻住而表在变旧会响（刷新线程卡死）
    interval: 1m
    input_series:
      # 卡死之后没有任何一拍完成，`beat_seconds` 停在最后一个健康值上：这一条喂的就是
      # 「拍长看着正常」，所以只有年龄那条能亮。
      - series: 'host_reading_beat_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '45x40'
      - series: 'host_reading_beat_period_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '60x40'
      - series: 'host_reading_served_age_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '30x10 121x30'
    alert_rule_test:
      - eval_time: 25m
        alertname: CognevaHostReadingsServedStale
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 读数正确性
      - eval_time: 25m
        alertname: CognevaHostReadingsBeatOverBudget
        exp_alerts: []

  - name: 健康的一拍（45 秒、表 30 秒）两条都不响
    interval: 1m
    input_series:
      - series: 'host_reading_beat_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '45x30'
      - series: 'host_reading_beat_period_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '60x30'
      - series: 'host_reading_served_age_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '30x30'
    alert_rule_test:
      - eval_time: 25m
        alertname: CognevaHostReadingsServedStale
        exp_alerts: []

  # `up == 0` 一直压着两种成因。这一格喂「被自己人挤死」：`up` 是 0（序列停更），
  # 但它没崩——聚合器按下过这一拍的上限。两条规则必须一格亮一格不亮，否则分开它就没意义。
  - name: 撞上限的那一条只算被挤死，不算崩了
    interval: 1m
    input_series:
      - series: 'host_reading_producer_up{instance="cogneva",job="cogneva-host-readings",node="cogneva",producer="face_four_rings"}'
        values: '0x30'
      - series: 'host_reading_producer_capped{instance="cogneva",job="cogneva-host-readings",node="cogneva",producer="face_four_rings"}'
        values: '1x30'
    alert_rule_test:
      - eval_time: 25m
        alertname: CognevaHostReadingProducerDown
        exp_alerts: []
      - eval_time: 25m
        alertname: CognevaHostReadingProducerCapped
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              producer: face_four_rings
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 读数正确性

  # 反向：真崩了（`capped` 是 0）时只有「崩了」那条亮。少了这一格，把 `unless`
  # 写反（写成 `and`，或把 `== 1` 写成 `== 0`）也会让上一格全绿。
  - name: 真崩了的时候只有「崩了」那条亮
    interval: 1m
    input_series:
      - series: 'host_reading_producer_up{instance="cogneva",job="cogneva-host-readings",node="cogneva",producer="host_spin"}'
        values: '0x30'
      - series: 'host_reading_producer_capped{instance="cogneva",job="cogneva-host-readings",node="cogneva",producer="host_spin"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 25m
        alertname: CognevaHostReadingProducerCapped
        exp_alerts: []
      - eval_time: 25m
        alertname: CognevaHostReadingProducerDown
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              producer: host_spin
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 读数正确性

  # 业务侧有一个在用的角色带超权位、且没有预案认领 ⇒ 响。这是降权做完之后最要紧的
  # 那一条判据：角色悄悄换回超权角色时，读数照样是一格值，只有这条规则会喊。
  - name: 业务角色超权且没人认领会响
    interval: 1m
    input_series:
      - series: 'cogneva_db_role_workload_roles_superuser_unplanned{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x30'
    alert_rule_test:
      - eval_time: 25m
        alertname: CognevaWorkloadDatabaseRoleOverPrivileged
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: critical
              cogneva_io_managed: "true"
              cogneva_io_face: 安全与凭证

  # 现网的形状：演练那条腿按设计超权（`superuser` 是 1），而它被预案认领、`unplanned` 落 0
  # ⇒ 不响。少了这一格，把判据写成总数（`..._superuser > 0`）也照样让上一格全绿——而那样
  # 写的规则在降权做完之后仍然常红，最后会被静音掉，连同它本该报的那一次。
  - name: 只剩按设计超权的演练腿不会响
    interval: 1m
    input_series:
      - series: 'cogneva_db_role_workload_roles_superuser{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x30'
      - series: 'cogneva_db_role_workload_roles_superuser_planned{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x30'
      - series: 'cogneva_db_role_workload_roles_superuser_unplanned{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 25m
        alertname: CognevaWorkloadDatabaseRoleOverPrivileged
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/15-prometheusrule-remaining-faces-long.test.yaml"#,
        contents: r#"# 剩下那批里 `for` 很长（≥1h）的两条（拆分普查没量到、十环无判据），单独成一份。
#
# 为什么分开：这两格要跑到第 25 小时，而 promtool 每一个台阶都会把整组规则算一遍，
# 于是这一份的耗时随视界线性长（69 条 × 300 阶）。放在一起会把「跑一遍全部夹具」
# 从几秒抬到一分钟，而受益的只有这两条；单独成一份，谁改到这两条才付这份钱。
#
# 输入取自现网真实读数（2026-10-29 20:3x 读 Prometheus）：文件拆分普查这一拍量到 1、未答 0，
# 六列表里 conn 与 slot 都是 green、原则载体落地缺口 0、十环三格 0、告警回写四格 0、
# A2A 三格 0／0／1、快车道 30 秒、产品占比 0.722、记忆预算余量 625、
# `must_green_flake_repeat_verdict=1`、面名三格 0。会响的格只把该动的那个数推过界。
#
# 其中 `CognevaMustGreenFlakeRepeat` 的「会响」格用的是**此刻的真值**：现网判词就是 1，
# 告警正在响（host-tests.test.sh 在窗口里假红四次）。拿真事当样本，比编一个 1 更诚实。
#
# 这一批里多数规则的身体是 `X > 0`，看起来平凡；配静格不是为了形式——`> 0` 写成 `< 0`、
# 或把 `max()` 换成裸子串，都会让它在健康数据上长亮，而长亮的告警等于没有告警。
rule_files:
  - rules.yaml
evaluation_interval: 1m
tests:
  - name: 拆分普查这一拍没量到会响
    interval: 5m
    input_series:
      - series: 'cogneva_file_axis_census_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x320'
    alert_rule_test:
      - eval_time: 1500m
        alertname: CognevaFileAxisCensusUnread
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 变更管理

  - name: 现网那一拍（量到了 1）不会响
    interval: 5m
    input_series:
      - series: 'cogneva_file_axis_census_measured{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x320'
    alert_rule_test:
      - eval_time: 1500m
        alertname: CognevaFileAxisCensusUnread
        exp_alerts: []

  - name: 有环压根没有判据会响
    interval: 5m
    input_series:
      - series: 'e2e_ten_rings_unchecked{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x320'
    alert_rule_test:
      - eval_time: 1500m
        alertname: CognevaE2eRingNoCheck
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 端到端演练

  - name: 现网那一拍（无判据 0）不会响
    interval: 5m
    input_series:
      - series: 'e2e_ten_rings_unchecked{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x320'
    alert_rule_test:
      - eval_time: 1500m
        alertname: CognevaE2eRingNoCheck
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/15-prometheusrule-remaining-faces.test.yaml"#,
        contents: r#"# 剩下二十二条托管告警规则的证明，用 promtool 的真引擎跑真表达式。
#
# 输入取自现网真实读数（2026-10-29 20:3x 读 Prometheus）：文件拆分普查这一拍量到 1、未答 0，
# 六列表里 conn 与 slot 都是 green、原则载体落地缺口 0、十环三格 0、告警回写四格 0、
# A2A 三格 0／0／1、快车道 30 秒、产品占比 0.722、记忆预算余量 625、
# `must_green_flake_repeat_verdict=1`、面名三格 0。会响的格只把该动的那个数推过界。
#
# 其中 `CognevaMustGreenFlakeRepeat` 的「会响」格用的是**此刻的真值**：现网判词就是 1，
# 告警正在响（host-tests.test.sh 在窗口里假红四次）。拿真事当样本，比编一个 1 更诚实。
#
# 这一批里多数规则的身体是 `X > 0`，看起来平凡；配静格不是为了形式——`> 0` 写成 `< 0`、
# 或把 `max()` 换成裸子串，都会让它在健康数据上长亮，而长亮的告警等于没有告警。
rule_files:
  - rules.yaml
evaluation_interval: 1m
tests:
  - name: 拆分普查有文件没答过会响
    interval: 1m
    input_series:
      - series: 'cogneva_file_axis_census_unanswered{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x140'
    alert_rule_test:
      - eval_time: 135m
        alertname: CognevaFileAxisCensusUnanswered
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 变更管理

  - name: 现网那一拍（没答 0）不会响
    interval: 1m
    input_series:
      - series: 'cogneva_file_axis_census_unanswered{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x140'
    alert_rule_test:
      - eval_time: 135m
        alertname: CognevaFileAxisCensusUnanswered
        exp_alerts: []

  - name: 部署副本数与清单不一致会响
    interval: 1m
    input_series:
      - series: 'cogneva_deployment_replica_drift{instance="cogneva",job="cogneva-host-readings",node="cogneva",deployment="cogneva-evolution"}'
        values: '1x20'
    alert_rule_test:
      - eval_time: 18m
        alertname: CognevaDeploymentReplicaDrift
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              deployment: cogneva-evolution
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 资源管理

  - name: 部署副本数对齐不会响
    interval: 1m
    input_series:
      - series: 'cogneva_deployment_replica_drift{instance="cogneva",job="cogneva-host-readings",node="cogneva",deployment="cogneva-evolution"}'
        values: '0x20'
    alert_rule_test:
      - eval_time: 18m
        alertname: CognevaDeploymentReplicaDrift
        exp_alerts: []

  - name: 六列表的 conn 列红了会响
    interval: 1m
    input_series:
      - series: 'resource_six_column_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",column="conn",state="red"}'
        values: '1x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaResourceSixColumnConnExhausted
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              column: conn
              state: red
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 资源管理

  - name: 现网那一拍（conn green）不会响
    interval: 1m
    input_series:
      - series: 'resource_six_column_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",column="conn",state="green"}'
        values: '1x30'
      - series: 'resource_six_column_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",column="conn",state="red"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaResourceSixColumnConnExhausted
        exp_alerts: []

  - name: 六列表的 slot 列红了会响（某次准入放过了界）
    interval: 1m
    input_series:
      - series: 'resource_six_column_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",column="slot",state="red"}'
        values: '1x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaResourceSixColumnSlotOverAdmitted
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              column: slot
              state: red
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 资源管理

  - name: 现网那一拍（slot green）不会响
    interval: 1m
    input_series:
      - series: 'resource_six_column_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",column="slot",state="green"}'
        values: '1x30'
      - series: 'resource_six_column_state{instance="cogneva",job="cogneva-host-readings",node="cogneva",column="slot",state="red"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaResourceSixColumnSlotOverAdmitted
        exp_alerts: []

  - name: 载体说了已落地而账上没有那一行会响
    interval: 1m
    input_series:
      - series: 'principle_carriers_slug_no_landing{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaPrincipleSlugNoLanding
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 原则管理

  - name: 现网那一拍（缺口 0）不会响
    interval: 1m
    input_series:
      - series: 'principle_carriers_slug_no_landing{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaPrincipleSlugNoLanding
        exp_alerts: []

  - name: 十环里有环不合格会响
    interval: 1m
    input_series:
      - series: 'e2e_ten_rings_failed_settled{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaE2eRingFailed
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 端到端演练

  - name: 现网那一拍（不合格 0）不会响
    interval: 1m
    input_series:
      - series: 'e2e_ten_rings_failed_settled{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaE2eRingFailed
        exp_alerts: []

  - name: 十环里有环读不到输入会响
    interval: 1m
    input_series:
      - series: 'e2e_ten_rings_unread{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaE2eRingUnread
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 端到端演练

  - name: 现网那一拍（读不到 0）不会响
    interval: 1m
    input_series:
      - series: 'e2e_ten_rings_unread{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaE2eRingUnread
        exp_alerts: []

  - name: 进了表没人接会响
    interval: 1m
    input_series:
      - series: 'cogneva_alert_attention_unattended{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaAlertUnattended
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 可观测与告警

  - name: 现网那一拍（没人接 0）不会响
    interval: 1m
    input_series:
      - series: 'cogneva_alert_attention_unattended{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaAlertUnattended
        exp_alerts: []

  - name: 行还开着但写者早就不看了会响
    interval: 1m
    input_series:
      - series: 'cogneva_alert_sighting_unsighted{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaAlertUnsighted
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 可观测与告警

  - name: 现网那一拍（孤儿 0）不会响
    interval: 1m
    input_series:
      - series: 'cogneva_alert_sighting_unsighted{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaAlertUnsighted
        exp_alerts: []

  - name: 正在响的行归不到人会响
    interval: 1m
    input_series:
      - series: 'cogneva_alert_ownership_unowned{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaAlertFiringUnowned
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 可观测与告警

  - name: 现网那一拍（无主 0）不会响
    interval: 1m
    input_series:
      - series: 'cogneva_alert_ownership_unowned{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaAlertFiringUnowned
        exp_alerts: []

  - name: 一条规则在刷表会响
    interval: 1m
    input_series:
      - series: 'cogneva_alert_traffic_noisy{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x35'
    alert_rule_test:
      - eval_time: 25m
        alertname: CognevaAlertAccountNoisy
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 可观测与告警

  - name: 现网那一拍（没有刷表的规则）不会响
    interval: 1m
    input_series:
      - series: 'cogneva_alert_traffic_noisy{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x35'
    alert_rule_test:
      - eval_time: 25m
        alertname: CognevaAlertAccountNoisy
        exp_alerts: []

  - name: 对端面漂移了会响
    interval: 1m
    input_series:
      - series: 'a2a_conformance_drift_cells{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '2x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaA2aConformanceDrifted
        exp_alerts:
          - exp_labels:
              instance: cogneva
              job: cogneva-host-readings
              node: cogneva
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 通信

  - name: 现网那一拍（漂移 0）不会响
    interval: 1m
    input_series:
      - series: 'a2a_conformance_drift_cells{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaA2aConformanceDrifted
        exp_alerts: []

  - name: 对端连第一步都走不到会响
    interval: 1m
    input_series:
      - series: 'a2a_reach_defect{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaA2aDiscoveryClosed
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 通信

  - name: 现网那一拍（名片可达）不会响
    interval: 1m
    input_series:
      - series: 'a2a_reach_defect{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaA2aDiscoveryClosed
        exp_alerts: []

  - name: 上游套件说名片不合规会响
    interval: 1m
    input_series:
      - series: 'a2a_tck_conformant{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaA2aTckDrifted
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 通信

  - name: 现网那一拍（套件全过）不会响
    interval: 1m
    input_series:
      - series: 'a2a_tck_conformant{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaA2aTckDrifted
        exp_alerts: []

  - name: 快车道中位数超过一分钟会响
    interval: 1m
    input_series:
      - series: 'commit_fast_lane_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '120x50'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaCommitFastLaneSlow
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 变更管理

  - name: 现网那一拍（30 秒）不会响
    interval: 1m
    input_series:
      - series: 'commit_fast_lane_seconds{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '30x50'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaCommitFastLaneSlow
        exp_alerts: []

  - name: 产品占比掉到一半以下会响
    interval: 1m
    input_series:
      - series: 'product_commit_share{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0.3x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaProductCommitShareLow
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 变更管理

  - name: 现网那一拍（0.722）不会响
    interval: 1m
    input_series:
      - series: 'product_commit_share{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0.722x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaProductCommitShareLow
        exp_alerts: []

  - name: 记忆预算用超会响
    interval: 1m
    input_series:
      - series: 'brain_budget_remaining{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '-5x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaMemoryBudgetOver
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 原则管理

  - name: 现网那一拍（余量 625）不会响
    interval: 1m
    input_series:
      - series: 'brain_budget_remaining{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '625x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaMemoryBudgetOver
        exp_alerts: []

  - name: 同一驱动者在窗口里重复假红会响（现网此刻就是）
    interval: 1m
    input_series:
      - series: 'must_green_flake_repeat_verdict{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaMustGreenFlakeRepeat
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 原则管理

  - name: 窗口里没有重复假红时不会响
    interval: 1m
    input_series:
      - series: 'must_green_flake_repeat_verdict{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x80'
    alert_rule_test:
      - eval_time: 75m
        alertname: CognevaMustGreenFlakeRepeat
        exp_alerts: []

  - name: 载体挂了正本不认的面名会响
    interval: 1m
    input_series:
      - series: 'face_symmetry_unknown{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaFaceNameUnknownToTheTable
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 可观测与告警

  - name: 现网那一拍（不认的面名 0）不会响
    interval: 1m
    input_series:
      - series: 'face_symmetry_unknown{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaFaceNameUnknownToTheTable
        exp_alerts: []

  - name: 有面一条规则都没有会响
    interval: 1m
    input_series:
      - series: 'face_symmetry_uncovered_excess{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaFaceWithoutAnyRule
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 可观测与告警

  - name: 现网那一拍（无规则的面数不超）不会响
    interval: 1m
    input_series:
      - series: 'face_symmetry_uncovered_excess{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaFaceWithoutAnyRule
        exp_alerts: []

  - name: 面表本身读不出来会响
    interval: 1m
    input_series:
      - series: 'face_symmetry_invalid{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '1x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaFaceTableUnreadable
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 可观测与告警

  - name: 现网那一拍（面表可读）不会响
    interval: 1m
    input_series:
      - series: 'face_symmetry_invalid{instance="cogneva",job="cogneva-host-readings",node="cogneva"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaFaceTableUnreadable
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/17-prometheusrule-acceptance-census.test.yaml"#,
        contents: r#"# promtool 规则单测：验收普查那四条告警**真的会 firing**，不是「表达式算出来非零」。
#
# 为什么必须有这一层：两条结构门（subjects / join-shape）只看表达式的形状，一条把
# `for:` 写成 `for: 15y` 或者把窗口写成 `[0m]` 的规则在它们眼里完全合法，而它永远不会
# 亮。这里用 Prometheus 自己的规则引擎跑一遍：先造序列，再断言告警从「空」走到
# 「pending」再走到「firing」，并且每个方向都有一格反向证据（该不亮的时候确实没亮）。
#
# 跑法：bash deploy/scripts/test-acceptance-census-alert-rules.sh
#       （本地没有 promtool 时它会从 apt 取一份到临时目录，取不到就退 3——看不了不是一致）
#
# `rule_files` 这一行由跑的人重写：promtool 只认裸的 `groups:` 文件，不认 PrometheusRule
# 这个 CRD（`apiVersion`/`spec` 都会判成未知字段）。所以 `deploy/scripts/test-acceptance-
# census-alert-rules.sh` 从**清单本身**把 `spec.groups` 抽到临时文件再改指过去——规则
# 只有一份，测试读的就是它。
rule_files:
  - ../manifests/17-prometheusrule-acceptance-census.yaml

evaluation_interval: 1m

tests:
  # 一、规格在说谎：stale 从 0 跳到 2，`for: 15m` 之前必须是空，之后必须 firing。
  # 反向证据在同一格里：20m 时还要是空（这条规则不是「一有数就响」）。
  # 两条红都在自己那片干净路径上（`own_scope_clean`），所以压制条件不成立。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_items{verdict="stale"}'
        values: '0x15 2x40'
      - series: 'cogneva_acceptance_items{verdict="ok"}'
        values: '80x60'
      - series: 'cogneva_acceptance_age_seconds'
        values: '30x60'
      - series: 'cogneva_acceptance_stale_causes{cause="own_scope_clean"}'
        values: '0x15 2x45'
      - series: 'cogneva_acceptance_stale_causes{cause="own_scope_dirty"}'
        values: '0x60'
      - series: 'cogneva_acceptance_stale_causes{cause="own_scope_unknown"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 10m
        alertname: CognevaAcceptanceSpecStale
        exp_alerts: []
      - eval_time: 20m
        alertname: CognevaAcceptanceSpecStale
        exp_alerts: []
      - eval_time: 40m
        alertname: CognevaAcceptanceSpecStale
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "落地≠生效"
              verdict: stale
      # 同一份输入下另外两条不许响：一份 stale 读数不代表读数不见了、也不代表它停了。
      - eval_time: 40m
        alertname: CognevaAcceptanceCensusAbsent
        exp_alerts: []
      - eval_time: 40m
        alertname: CognevaAcceptanceCensusOld
        exp_alerts: []

  # 二、负对照：stale 一直是 0（其余判词再多也不红），这条规则全程不许响。
  # 没有这一格，把表达式写成 `>= 0` 也能过上面那一格。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_items{verdict="stale"}'
        values: '0x60'
      - series: 'cogneva_acceptance_items{verdict="pending"}'
        values: '11x60'
      - series: 'cogneva_acceptance_items{verdict="unjudged"}'
        values: '24x60'
      - series: 'cogneva_acceptance_age_seconds'
        values: '30x60'
    alert_rule_test:
      - eval_time: 55m
        alertname: CognevaAcceptanceSpecStale
        exp_alerts: []

  # 三、读数整条不见了：序列先有（前十拍，0 条 stale），然后**停了**。
  # 最后一拍在 10m，窗口 35m ＋ for 5m ⇒ 50m 才该亮；30m 时不许亮。
  # 这一格必须「先有后无」：一条从头到尾都没有的序列在合成世界里一开始就满足
  # `absent_over_time`，那样测不到「停了多久才算停」。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_items{verdict="stale"}'
        values: '0x10 _x50'
      - series: 'cogneva_acceptance_present'
        values: '1x10 _x50'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaAcceptanceCensusAbsent
        exp_alerts: []
      - eval_time: 55m
        alertname: CognevaAcceptanceCensusAbsent
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "落地≠生效"

  # 四、读数还在但不更新：年龄越过 1800 秒，`for: 10m` 之后亮；越过之前不亮。
  # 这一格是「停产的 beat 一直发最后一行」的唯一证据——另外两条对它都是哑的。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_items{verdict="stale"}'
        values: '0x60'
      - series: 'cogneva_acceptance_age_seconds'
        values: '300x25 2000x35'
    alert_rule_test:
      - eval_time: 25m
        alertname: CognevaAcceptanceCensusOld
        exp_alerts: []
      - eval_time: 45m
        alertname: CognevaAcceptanceCensusOld
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "落地≠生效"

  # 五、规格说它已落、判据却说不出话：`landed_unjudgeable` 从 0 跳到 3，`for: 30m` 之前
  # 必须是空，之后必须 firing。反向证据在这一格里有两条：20m 时还空（不是一有数就响），
  # 以及同一份输入下 `stale` 不许跟着响（判据说不出话不是判据说不过）。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_landed_unjudgeable'
        values: '0x10 3x40'
      - series: 'cogneva_acceptance_items{verdict="ok"}'
        values: '80x50'
      - series: 'cogneva_acceptance_age_seconds'
        values: '30x50'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaAcceptanceLandedUnjudgeable
        exp_alerts: []
      - eval_time: 45m
        alertname: CognevaAcceptanceLandedUnjudgeable
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "落地≠生效"
      - eval_time: 45m
        alertname: CognevaAcceptanceSpecStale
        exp_alerts: []

  # 六、负对照：`landed_unjudgeable` 一直是 0，这条规则全程不许响。
  # 没有这一格，把表达式写成 `>= 0` 也能过上面那一格。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_landed_unjudgeable'
        values: '0x60'
      - series: 'cogneva_acceptance_age_seconds'
        values: '30x60'
    alert_rule_test:
      - eval_time: 55m
        alertname: CognevaAcceptanceLandedUnjudgeable
        exp_alerts: []

  # 七、`CognevaAcceptanceCensusOld` 要分得清「正在跑」与「没跑成」。一趟普查现在可以
  # 合法地跑一个多小时（2026-10-27 实测 3623 秒，历史最长 2593），年龄越过 1800 秒时
  # 刷新**正在跑**不许响——不修这一格，每一趟合法的普查都会自己叫一次（00:08 真响过）。
  # 反向证据在同一格里：年龄一样、`running` 为 0 的那一刻必须仍然 firing。
  # 第四条用例（上面那格）没有 `running` 这条序列，它同样必须 firing——生产者漏发新格时
  # 的代价只能是多响一次，不是永久静音。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_items{verdict="stale"}'
        values: '0x60'
      - series: 'cogneva_acceptance_age_seconds'
        values: '2000x60'
      - series: 'cogneva_acceptance_refresh_running_seconds'
        values: '0x20 2400x40'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaAcceptanceCensusOld
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "落地≠生效"
      - eval_time: 45m
        alertname: CognevaAcceptanceCensusOld
        exp_alerts: []

  # 八、豁免必须有上界：一把卡死的锁会一直「正在跑」，没有上界时这套豁免会顺便把这条
  # 规则永久关掉。超过 5400 秒（90 分钟）就不再豁免。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_items{verdict="stale"}'
        values: '0x60'
      - series: 'cogneva_acceptance_age_seconds'
        values: '2000x60'
      - series: 'cogneva_acceptance_refresh_running_seconds'
        values: '6000x60'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaAcceptanceCensusOld
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "落地≠生效"

  # 九、每一条红都落在**它自己读的那片路径**的未提交改动上 ⇒ 不响。
  # 这是这条规则唯一的静音条件，也是它存在的理由：三条会话同写一棵树，别人正在飞的改动
  # 会被普查读成「规格与代码对不上」，等他们提交完那几条自己就消失了。没有这一格，把
  # 压制条件整段删掉、或者把 `cause=~` 写成永远为真的正则，两种改法都能过上面所有格。
  # 反向证据是同一条序列在第十格里换成 `clean` 就必须响。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_items{verdict="stale"}'
        values: '2x60'
      - series: 'cogneva_acceptance_stale_causes{cause="own_scope_clean"}'
        values: '0x60'
      - series: 'cogneva_acceptance_stale_causes{cause="own_scope_dirty"}'
        values: '2x60'
      - series: 'cogneva_acceptance_stale_causes{cause="own_scope_unknown"}'
        values: '0x60'
      - series: 'cogneva_acceptance_age_seconds'
        values: '30x60'
    alert_rule_test:
      - eval_time: 40m
        alertname: CognevaAcceptanceSpecStale
        exp_alerts: []

  # 十、成因是 `unknown`（取不出这条判据读的路径）⇒ 照响。判不了成因不是清白：2026-10-29
  # 那两条真实的红（deploy-admission A8、resource-ledger-service A1）scope 就是取不出来的，
  # 把它们压下去等于把真矛盾一起压掉。这一格和第九格只差一个 `cause` 的取值，所以它同时
  # 是「压制只对 dirty 生效」的反向证据。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_items{verdict="stale"}'
        values: '2x60'
      - series: 'cogneva_acceptance_stale_causes{cause="own_scope_clean"}'
        values: '0x60'
      - series: 'cogneva_acceptance_stale_causes{cause="own_scope_dirty"}'
        values: '0x60'
      - series: 'cogneva_acceptance_stale_causes{cause="own_scope_unknown"}'
        values: '2x60'
      - series: 'cogneva_acceptance_age_seconds'
        values: '30x60'
    alert_rule_test:
      - eval_time: 40m
        alertname: CognevaAcceptanceSpecStale
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "落地≠生效"
              verdict: stale

  # 十一、成因那一族整条缺席 ⇒ 照响。旧快照、生产者换版、或者哪天普查把这格停了，这几种
  # 情况下「没有成因序列」与「没有红落在干净路径上」长得一模一样；把缺席读成干净就是这套
  # 系统反复栽过的那个形状。宁可多响一次，不可永久静音。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_items{verdict="stale"}'
        values: '2x60'
      - series: 'cogneva_acceptance_age_seconds'
        values: '30x60'
    alert_rule_test:
      - eval_time: 40m
        alertname: CognevaAcceptanceSpecStale
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "落地≠生效"
              verdict: stale
"#,
    },
    ObservabilityFile {
        path: r#"tests/20-prometheusrule-process-census.test.yaml"#,
        contents: r#"# promtool 规则单测：进程采集器那两条告警**真的会 firing**。
#
# 为什么要有这一层：两条结构门只看表达式形状，一条把 `for:` 写成 `15y`、把窗口写成
# `[0m]` 的规则在它们眼里完全合法，而它永远不会亮。这里让 Prometheus 自己的规则引擎
# 跑一遍：先造序列，断言「界之前不许响、界之后必须响」，每条都带一格反向证据。
#
# 跑法：bash deploy/scripts/test-acceptance-census-alert-rules.sh \
#         deploy/observability/manifests/20-prometheusrule-process-census.yaml \
#         deploy/observability/tests/20-prometheusrule-process-census.test.yaml
#
# `rule_files` 由跑者重写：promtool 只认裸的 `groups:`，不认 PrometheusRule 这个 CRD。
rule_files:
  - ../manifests/20-prometheusrule-process-census.yaml

evaluation_interval: 1m

tests:
  # 一、采集器 Pod 起来了、也在报：两条都不许响。
  # 这是整份夹具的负对照——没有它，「永远响」与「判对了」在读数上一样。
  - interval: 1m
    input_series:
      - series: 'kube_daemonset_status_number_ready{namespace="cogneva",daemonset="cogneva-process-census"}'
        values: '1x200'
      - series: 'kube_daemonset_status_desired_number_scheduled{namespace="cogneva",daemonset="cogneva-process-census"}'
        values: '1x200'
      - series: 'cogneva_process_report_ingest_total{outcome="accepted",node="node-a"}'
        values: '0+60x200'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaProcessCensusDown
        exp_alerts: []
      - eval_time: 30m
        alertname: CognevaProcessCensusSilent
        exp_alerts: []

  # 二、采集器一个都没起来：`for: 10m` 之前不许响，之后必须响。
  - interval: 1m
    input_series:
      - series: 'kube_daemonset_status_number_ready{namespace="cogneva",daemonset="cogneva-process-census"}'
        values: '0x200'
      - series: 'kube_daemonset_status_desired_number_scheduled{namespace="cogneva",daemonset="cogneva-process-census"}'
        values: '1x200'
    alert_rule_test:
      - eval_time: 5m
        alertname: CognevaProcessCensusDown
        exp_alerts: []
      - eval_time: 15m
        alertname: CognevaProcessCensusDown
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 可观测与告警
              # 两边都 `max by (namespace, daemonset)`：KSM 自己的 Pod 名不在结果里。
              namespace: cogneva
              daemonset: cogneva-process-census
            # 这里不断言注释：promtool 不展开模板，`{{ $value }}` 一律渲染成空串，
            # 断言注释只会断言到「模板没跑」，而不是「模板写对了」。注释的正确性由
            # 部署后的第一次真 firing 验。
      # 一条上报序列都没有时，按节点的 `increase` 判不动——那条规则不许用「0」冒充
      # 「没有」。
      - eval_time: 15m
        alertname: CognevaProcessCensusSilent
        exp_alerts: []

  # 三、两台节点，一台还在报、一台停了：只有停了的那台该响。
  # 这一格同时是负对照——活着的 node-a 计数一直在长，`increase == 0` 对它不成立。
  - interval: 1m
    input_series:
      - series: 'kube_daemonset_status_number_ready{namespace="cogneva",daemonset="cogneva-process-census"}'
        values: '1x200'
      - series: 'kube_daemonset_status_desired_number_scheduled{namespace="cogneva",daemonset="cogneva-process-census"}'
        values: '1x200'
      - series: 'cogneva_process_report_ingest_total{outcome="accepted",node="node-a"}'
        values: '0+60x200'
      - series: 'cogneva_process_report_ingest_total{outcome="accepted",node="node-b"}'
        values: '40x200'
    alert_rule_test:
      # 停下来的头几分钟还不该响：一次网关滚动也会让这一格断一分钟上下。
      - eval_time: 5m
        alertname: CognevaProcessCensusSilent
        exp_alerts: []
      - eval_time: 40m
        alertname: CognevaProcessCensusSilent
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 可观测与告警
              # `max by (node)` 只留聚合键：告警行上不会有 `outcome`。
              node: node-b
      # Pod 是好的，就不许报「没在跑」。
      - eval_time: 40m
        alertname: CognevaProcessCensusDown
        exp_alerts: []

  # 四、旧形状的网关：上报计数根本没有 `node` 这一维。
  # 采集器的 Pod 好好地在跑，这条规则必须**不响**——它在这时判不动，判不动就不许喊。
  # 假警的代价见清单文件头：2026-10-27 那次 `absent(node!="")` 就是这么响的。
  - interval: 1m
    input_series:
      - series: 'kube_daemonset_status_number_ready{namespace="cogneva",daemonset="cogneva-process-census"}'
        values: '1x200'
      - series: 'kube_daemonset_status_desired_number_scheduled{namespace="cogneva",daemonset="cogneva-process-census"}'
        values: '1x200'
      - series: 'cogneva_process_report_ingest_total{outcome="accepted"}'
        values: '0+60x200'
      - series: 'cogneva_process_report_ingest_total{outcome="refused"}'
        values: '0x200'
    alert_rule_test:
      - eval_time: 40m
        alertname: CognevaProcessCensusSilent
        exp_alerts: []
      - eval_time: 40m
        alertname: CognevaProcessCensusDown
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/21-prometheusrule-build-cache.test.yaml"#,
        contents: r#"# promtool 规则单测：构建缓存那两条判词**真的会 firing**。
#
# 为什么要有这一层：两条规则都长成「一个 gauge 比一个界」的形状，而形状对不代表会响。
# 把 `unmet > 0` 写成 `>= 0`（序列一直在、值一直是 0）、把拍距的倍数写成 `0 *`
# （只要有数就响）、把 `for:` 写成 `15y`——这三种改法在结构门眼里全都合法，而它们分别
# 意思是「永远响」「永远不响」。这里让 Prometheus 自己的规则引擎跑一遍：先造序列，断言
# 「界之前不许响、界之后必须响」，每一格都带反向证据。
#
# 第二条规则的第二格是这份夹具里最重要的一格：它把两份缓存放在同一份输入里，一份的
# 拍距长、一份的拍距短，越界的秒数相同。判它俩配不配得上，只能靠标签配对——那一格因此
# 也是「`max by (job, dir)` 两侧真的按同一组标签配对」的证据，而结构门判不了这件事。
#
# 跑法：bash deploy/scripts/test-acceptance-census-alert-rules.sh \
#         deploy/observability/manifests/21-prometheusrule-build-cache.yaml \
#         deploy/observability/tests/21-prometheusrule-build-cache.test.yaml
rule_files:
  - ../manifests/21-prometheusrule-build-cache.yaml

evaluation_interval: 1m

tests:
  # 一、够不着：`unmet_bytes` 一直是正的，`for: 15m` 之前空、之后 firing。
  # 反向证据在前半格——刚越界就响，等于把「还没轮到下一趟」报成「够不着」。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_target_unmet_bytes{job="cogneva-evolution",dir="1:1"}'
        values: '1x40'
    alert_rule_test:
      - eval_time: 14m
        alertname: CognevaBuildCacheCapUnmet
        exp_alerts: []
      - eval_time: 16m
        alertname: CognevaBuildCacheCapUnmet
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "资源管理"
              job: cogneva-evolution
              dir: "1:1"

  # 二、够不着的负对照：`unmet_bytes` 一直是 0（缓存刚好在界上），全程不许响。
  # 没有这一格，把界写成 `>= 0` 也能过上面那一格。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_target_unmet_bytes{job="cogneva-evolution",dir="1:1"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaBuildCacheCapUnmet
        exp_alerts: []

  # 三、连续越界：拍距 300 秒，越界秒数每分钟涨 60，第 30 分钟越过 1800，再等 `for: 15m`
  # ⇒ 第 45 分钟整亮。第 44 分钟它还在 pending，不许响。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_target_over_cap_seconds{job="cogneva-evolution",dir="1:1"}'
        values: '0+60x50'
      - series: 'cogneva_build_target_scan_interval_seconds{job="cogneva-evolution",dir="1:1"}'
        values: '300x51'
    alert_rule_test:
      - eval_time: 44m
        alertname: CognevaBuildCacheOverCap
        exp_alerts: []
      - eval_time: 46m
        alertname: CognevaBuildCacheOverCap
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "资源管理"
              job: cogneva-evolution
              dir: "1:1"

  # 四、界的负对照：越界秒数一直小于六倍拍距，涨到 1700 就停住 ⇒ 全程不许响。
  # 这一格钉的是「界不是 > 0」：只要写成 `over_cap_seconds > 0`，它第 1 分钟就亮了。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_target_over_cap_seconds{job="cogneva-evolution",dir="1:1"}'
        values: '1700x60'
      - series: 'cogneva_build_target_scan_interval_seconds{job="cogneva-evolution",dir="1:1"}'
        values: '300x61'
    alert_rule_test:
      - eval_time: 60m
        alertname: CognevaBuildCacheOverCap
        exp_alerts: []

  # 五、两份缓存、同样越界 1000 秒、拍距不同：长拍距那份（六倍 = 1800）仍然是清白的，
  # 短拍距那份（六倍 = 360）早该亮。同一份输入里两格一起断言，才排得掉「拿全局最小拍距
  # 去配所有缓存」那种写法——它会把第一份也报红。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_target_over_cap_seconds{job="cogneva-evolution",dir="1:1"}'
        values: '1000x50'
      - series: 'cogneva_build_target_scan_interval_seconds{job="cogneva-evolution",dir="1:1"}'
        values: '300x51'
      - series: 'cogneva_build_target_over_cap_seconds{job="cogneva-sandbox-executor",dir="2:2"}'
        values: '1000x50'
      - series: 'cogneva_build_target_scan_interval_seconds{job="cogneva-sandbox-executor",dir="2:2"}'
        values: '60x51'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaBuildCacheOverCap
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "资源管理"
              job: cogneva-sandbox-executor
              dir: "2:2"

  # A5：claim-store 的 buildah 分片按节点求和后，必须变成一条带
  # `dir="buildah:<node>"` / `layer="buildah"` 的 build-target 序列。两片
  # 1000+2000 是同一节点上的两个 part，输出只应有一条 3000 的序列。
  - interval: 1m
    input_series:
      - series: 'cogneva_image_store_bytes{store="buildah",part="overlay",node="node-a"}'
        values: '1000x10'
      - series: 'cogneva_image_store_bytes{store="buildah",part="storage",node="node-a"}'
        values: '2000x10'
    promql_expr_test:
      - expr: 'cogneva_build_target_bytes{layer="buildah"}'
        eval_time: 10m
        exp_samples:
          - labels: 'cogneva_build_target_bytes{dir="buildah:node-a",layer="buildah",node="node-a"}'
            value: 3000
"#,
    },
    ObservabilityFile {
        path: r#"tests/22-prometheusrule-code-debt.test.yaml"#,
        contents: r#"# promtool 规则单测：代码欠账那一条判词**真的会 firing**，而且只在它该响的时候响。
#
# 为什么要有这一层：`max (cogneva_code_debt_rows) > 0` 这种「一个 gauge 比一个界」的形状，
# 结构门只能判出「这条读了那序列」；形状对不代表会响。把界写成 `>= 0`（序列一直在、值常是 0）、
# 把 `for:` 去掉（一拍抖动就报）、把 `max` 写成 `min`（一台读得干净的宿主替全队把嘴捂上）、
# 把判据换成 `changes()`（值一变就把计时清零）——四种改法在结构门眼里全都合法，而它们分别
# 意思是「永远响」「不值得报的也报」「永远不响」「一直有人在改登记表就永远不响」。
#
# 界是 0 行：登记表与树不一致的每一行都是一次没做的决定，两种修法都在同一处文件里，
# 没有「等它自己好」的那一档。所以这份夹具的反向证据都不是「差一点越界」，而是
# 「界上是 0 时不许响」与「越上去之后不许自己安静下来」。
#
# 跑法：bash deploy/scripts/test-acceptance-census-alert-rules.sh \
#         deploy/observability/manifests/22-prometheusrule-code-debt.yaml \
#         deploy/observability/tests/22-prometheusrule-code-debt.test.yaml
rule_files:
  - ../manifests/22-prometheusrule-code-debt.yaml

evaluation_interval: 1m

tests:
  # 一、真不一致：`rows` 一直是 1，`for: 30m` 之前空、之后 firing。
  # 反向证据在前半格——刚读到不一致就响，等于把「有人正在补那一行登记」报成事故。
  - interval: 1m
    input_series:
      - series: 'cogneva_code_debt_rows{instance="host-a:9101"}'
        values: '1x45'
    alert_rule_test:
      - eval_time: 29m
        alertname: CognevaCodeDebtRowDisagreesWithTree
        exp_alerts: []
      - eval_time: 31m
        alertname: CognevaCodeDebtRowDisagreesWithTree
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "变更管理"

  # 二、一致的负对照：`rows` 一直是 0，全程不许响。没有这一格，界写成 `>= 0`
  # 也能过上面那一格——而那种写法在树与登记表一致的时候照样常亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_code_debt_rows{instance="host-a:9101"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: CognevaCodeDebtRowDisagreesWithTree
        exp_alerts: []

  # 三、一拍的抖动：不一致只出现 10 分钟、随后一直是 0。
  # 第 5 分钟那一格钉的是 `for:` 本身——把 `for:` 去掉（或写成 0m）它当场就亮了，而
  # 「有人正在改那一行登记表」正是读数短暂非零的常态。第 60 分钟那一格钉的是「补完了就安静」：
  # 告警不是一次性的，回到 0 之后不许再响。
  - interval: 1m
    input_series:
      - series: 'cogneva_code_debt_rows{instance="host-a:9101"}'
        values: '1x10 0x51'
    alert_rule_test:
      - eval_time: 5m
        alertname: CognevaCodeDebtRowDisagreesWithTree
        exp_alerts: []
      - eval_time: 60m
        alertname: CognevaCodeDebtRowDisagreesWithTree
        exp_alerts: []

  # 四、两台宿主读数不同：一台 0、一台 2，同一份输入里一起断言。判据必须取最坏的那台
  # ——写成 `min` 的话，只要还有一台读得干净就永远安静，而那台干净的可能根本没在判这棵树。
  - interval: 1m
    input_series:
      - series: 'cogneva_code_debt_rows{instance="host-a:9101"}'
        values: '0x45'
      - series: 'cogneva_code_debt_rows{instance="host-b:9101"}'
        values: '2x45'
    alert_rule_test:
      - eval_time: 31m
        alertname: CognevaCodeDebtRowDisagreesWithTree
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "变更管理"

  # 五、越界之后行数自己变了（3 行补到只剩 1 行）但一直没回到 0：计数一动手就重新等
  # 30 分钟的写法（`changes()` / `resets()` 那一类）会让「有人在慢慢补」永远不报警，
  # 而这里要的恰恰是「只要还没补完就一直响」。第 31 分钟必须已经 firing。
  - interval: 1m
    input_series:
      - series: 'cogneva_code_debt_rows{instance="host-a:9101"}'
        values: '3x21 1x25'
    alert_rule_test:
      - eval_time: 31m
        alertname: CognevaCodeDebtRowDisagreesWithTree
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "变更管理"

  # 六、树是脏的那一格不进判据（正方向）：`tree_dirty` 为 1、`rows` 也为 1 时照样要响。
  # 脏树不是免责声明——不一致可能只是别人正在写的那一半，但「要不要现在动手」是处置问题，
  # 不是「要不要报警」的问题。有人把 `tree_dirty == 0` 写进与条件时，这一格就红了。
  - interval: 1m
    input_series:
      - series: 'cogneva_code_debt_rows{instance="host-a:9101"}'
        values: '1x45'
      - series: 'cogneva_code_debt_tree_dirty{instance="host-a:9101"}'
        values: '1x45'
    alert_rule_test:
      - eval_time: 31m
        alertname: CognevaCodeDebtRowDisagreesWithTree
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "变更管理"

  # 七、树是脏的那一格不进判据（反方向）：`tree_dirty` 为 1、`rows` 为 0 时不许响。
  # 单独一条 `tree_dirty` 是「有人正在提交」，那不是一笔欠账；把这条序列读进判据就会把
  # 一天到晚的正常提交报成事故。
  - interval: 1m
    input_series:
      - series: 'cogneva_code_debt_rows{instance="host-a:9101"}'
        values: '0x60'
      - series: 'cogneva_code_debt_tree_dirty{instance="host-a:9101"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: CognevaCodeDebtRowDisagreesWithTree
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/24-prometheusrule-debt-edge.test.yaml"#,
        contents: r#"# promtool 规则单测：依赖边钩子的两条判词**真的会 firing**，而且只在它该响的时候响。
#
# 为什么要有这一层：`sum (increase(...[6h])) > 0` 与 `max (...) > 0` 这种形状，结构门只判得出
# 「这条读了那序列」；形状对不代表会响，也不代表会停。四种改法在结构门眼里全都合法：
#   * `> 0` 写成 `>= 0`：序列一直在、值常是 0 ⇒ 永远响；
#   * 写死 `for:` 永不到期：永远不响；
#   * 把 `[6h]` 拉到无穷：响一次之后永不安静（这条判据只追加、不轮转，计数降不回去）；
#   * `kind="unmeasured"` 写成 `kind="judged"`：分母被当成判词，而那一路永远不为零。
# 所以下面每一格都配了反向证据，红的落点是「该响没响」与「该安静没安静」两种。
#
# `unmeasured` 用窗口而不是 `> 0`，是这份夹具最要紧的一格：第四组（清场）证明响过之后
# 会自己安静。`> 0` 的版本在那一格会红——它会一直亮到有人清账，而常亮的告警一天之内
# 就会被人关掉，那时真的失效来了也没人看得见。
#
# 跑法：bash deploy/scripts/test-acceptance-census-alert-rules.sh \
#         deploy/observability/manifests/24-prometheusrule-debt-edge.yaml \
#         deploy/observability/tests/24-prometheusrule-debt-edge.test.yaml
rule_files:
  - ../manifests/24-prometheusrule-debt-edge.yaml

evaluation_interval: 1m

tests:
  # 一、钩子判不了：`unmeasured` 从 0 长到 1。
  # 反向证据在前半格——刚长上去就响，等于把一次瞬时失败报成事故（`for: 30m` 就是这一档）。
  - interval: 1m
    input_series:
      - series: 'cogneva_debt_edge_verdicts{kind="unmeasured",instance="host-a:9101"}'
        values: '0x20 1x40'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaDependencyEdgeHookCannotJudge
        exp_alerts: []
      - eval_time: 55m
        alertname: CognevaDependencyEdgeHookCannotJudge
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "变更管理"

  # 二、干净的负对照：一次都没判不了，全程不许响。
  # 没有这一格，界写成 `>= 0`（或读 `kind="judged"`）也照样绿。
  - interval: 1m
    input_series:
      - series: 'cogneva_debt_edge_verdicts{kind="unmeasured",instance="host-a:9101"}'
        values: '0x400'
      - series: 'cogneva_debt_edge_verdicts{kind="judged",instance="host-a:9101"}'
        values: '5x400'
    alert_rule_test:
      - eval_time: 60m
        alertname: CognevaDependencyEdgeHookCannotJudge
        exp_alerts: []
      - eval_time: 399m
        alertname: CognevaDependencyEdgeHookCannotJudge
        exp_alerts: []

  # 三、另一台宿主判不了：`max`/`sum` 要盖住全部实例，别让干净的那台把嘴捂上。
  - interval: 1m
    input_series:
      - series: 'cogneva_debt_edge_verdicts{kind="unmeasured",instance="host-a:9101"}'
        values: '0x20 1x40'
      - series: 'cogneva_debt_edge_verdicts{kind="unmeasured",instance="host-b:9101"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 55m
        alertname: CognevaDependencyEdgeHookCannotJudge
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "变更管理"

  # 四、清场：响过之后、六小时窗口把那次增量滚出去 ⇒ **自己安静**。
  # 这一格就是「不能写成 `> 0`」的证据：计数只增不减，界写成 `> 0` 会在这格红。
  - interval: 1m
    input_series:
      - series: 'cogneva_debt_edge_verdicts{kind="unmeasured",instance="host-a:9101"}'
        values: '0x20 1x500'
    alert_rule_test:
      - eval_time: 100m
        alertname: CognevaDependencyEdgeHookCannotJudge
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "变更管理"
      - eval_time: 400m
        alertname: CognevaDependencyEdgeHookCannotJudge
        exp_alerts: []

  # 五、账上有读不出来的行：`malformed` 一直 2，`for: 30m` 之前空、之后 firing。
  - interval: 1m
    input_series:
      - series: 'cogneva_debt_edge_malformed{instance="host-a:9101"}'
        values: '2x60'
    alert_rule_test:
      - eval_time: 29m
        alertname: CognevaDependencyEdgeLedgerUnparsable
        exp_alerts: []
      - eval_time: 31m
        alertname: CognevaDependencyEdgeLedgerUnparsable
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "变更管理"

  # 六、干净的负对照：一行都没坏，全程不许响。
  - interval: 1m
    input_series:
      - series: 'cogneva_debt_edge_malformed{instance="host-a:9101"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 55m
        alertname: CognevaDependencyEdgeLedgerUnparsable
        exp_alerts: []

  # 七、这一条是持续状态、不是事件：坏行被清走之后必须立刻安静，不许赖着。
  # 反向证据在别处：它没有地平线（见清单头），所以「坏着」的那一段必须始终亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_debt_edge_malformed{instance="host-a:9101"}'
        values: '2x60 0x60'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaDependencyEdgeLedgerUnparsable
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "变更管理"
      - eval_time: 70m
        alertname: CognevaDependencyEdgeLedgerUnparsable
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/25-prometheusrule-project-control.test.yaml"#,
        contents: r#"# promtool 规则单测：项目面（任务管理）覆盖率量不出来时的判据**真的会 firing**，
# 而且只在它该响的时候响。
#
# 为什么要有这一层：这条的结构是 `sum(increase(...[6h])) > 0`。结构门只判得出
# 「这条读了那序列」，判不出它在什么时候出现。
#   * `> 0` 写成 `>= 0`：没有序列时它不响，但有序列且恒为 0 时**永远响**；
#   * 把 `{reading="no_baseline"}` 写成不带过滤的选择器：任意一格量不出来都点亮它；
#   * 把 `[6h]` 换成无穷或去掉 `increase()` 直接读计数器：响一次之后永不安静。
# 所以每一格都配了反向证据：红的落点是「该响没响」与「该安静没安静」两种。
#
# 这条回路原来还有两条规则（派发失败、成本读不到），随重规划回路一起去掉了：回路不再
# 往图里放活，token 账也不再是它读的东西。夹具只证明清单里存在的规则。
#
# 覆盖那几格（`coverable_rows` / `covered_rows` / `coverage_measured_unix`）在这份夹具里
# 一格都没有，因为清单里没有读它们的规则：它们的判据落在估算器那一侧，理由写在那份
# 清单的头注释里。
#
# 跑法：bash deploy/scripts/test-acceptance-census-alert-rules.sh \
#         deploy/observability/manifests/25-prometheusrule-project-control.yaml \
#         deploy/observability/tests/25-prometheusrule-project-control.test.yaml
rule_files:
  - ../manifests/25-prometheusrule-project-control.yaml

evaluation_interval: 1m

tests:
  # 一、一次读不出基线：在 30 分钟那一刻长出 1。
  # 前半格是反向证据——刚长上去就响，等于把一次瞬时抖动报成事故（`for: 10m` 就是这一档）。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_control_unmeasured_total{reading="no_baseline"}'
        values: '0x30 1x40'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaProjectCoverageUnmeasurable
        exp_alerts: []
      - eval_time: 35m
        alertname: CognevaProjectCoverageUnmeasurable
        exp_alerts: []
      - eval_time: 45m
        alertname: CognevaProjectCoverageUnmeasurable
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "任务管理"

  # 二、窗口滚过去之后自己安静：这才是「一直失败一直亮、失败过一阵子就灭掉」。
  # 没有这一格，`[6h]` 写成无穷（或直接读计数器）也照样绿，而那条红再没人能熄。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_control_unmeasured_total{reading="no_baseline"}'
        values: '0x30 1x400'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaProjectCoverageUnmeasurable
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "任务管理"
      - eval_time: 400m
        alertname: CognevaProjectCoverageUnmeasurable
        exp_alerts: []

  # 三、干净的负对照：回路每轮都在跑、量得着，全程不许响。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_control_unmeasured_total{reading="no_baseline"}'
        values: '0x420'
      - series: 'cogneva_project_control_coverable_rows{kind="task_baseline"}'
        values: '0x200 3917x220'
      - series: 'cogneva_project_control_covered_rows{kind="task_baseline"}'
        values: '0x200 2385x220'
    alert_rule_test:
      - eval_time: 60m
        alertname: CognevaProjectCoverageUnmeasurable
        exp_alerts: []
      - eval_time: 400m
        alertname: CognevaProjectCoverageUnmeasurable
        exp_alerts: []

  # 四、别的 `reading` 格不许把它点亮：这一条守的是 `reading=` 选择器。
  # 去掉选择器，任意一格量不出来都会让这条亮，而修的地方完全不同。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_control_unmeasured_total{reading="no_ledger"}'
        values: '0x420'
    alert_rule_test:
      - eval_time: 60m
        alertname: CognevaProjectCoverageUnmeasurable
        exp_alerts: []
      - eval_time: 400m
        alertname: CognevaProjectCoverageUnmeasurable
        exp_alerts: []

  # 五、任务图读不到：与基线那一格同形的判定（`for: 10m`、6 小时 `increase`）。
  # 前半格是反向证据：刚长上去就响等于把一次抖动报成事故。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_control_unmeasured_total{reading="no_tasks"}'
        values: '0x30 1x40'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaProjectCoverageTaskGraphUnreadable
        exp_alerts: []
      - eval_time: 35m
        alertname: CognevaProjectCoverageTaskGraphUnreadable
        exp_alerts: []
      - eval_time: 45m
        alertname: CognevaProjectCoverageTaskGraphUnreadable
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "任务管理"

  # 六、窗口滚过去之后自己安静。没有这一格，`[6h]` 写成无穷也照样绿。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_control_unmeasured_total{reading="no_tasks"}'
        values: '0x30 1x400'
    alert_rule_test:
      - eval_time: 45m
        alertname: CognevaProjectCoverageTaskGraphUnreadable
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "任务管理"
      - eval_time: 400m
        alertname: CognevaProjectCoverageTaskGraphUnreadable
        exp_alerts: []

  # 七、兄弟那一格在动、这一格停在 0：必须安静。这条守的是 `reading=` 选择器——
  # 抽掉它，两件修法不同的事会共用一条规则。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_control_unmeasured_total{reading="no_tasks"}'
        values: '0x420'
      - series: 'cogneva_project_control_unmeasured_total{reading="no_baseline"}'
        values: '0x30 1x390'
    alert_rule_test:
      - eval_time: 60m
        alertname: CognevaProjectCoverageTaskGraphUnreadable
        exp_alerts: []
      - eval_time: 400m
        alertname: CognevaProjectCoverageTaskGraphUnreadable
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/26-prometheusrule-dispatch-hold.test.yaml"#,
        contents: r#"# promtool 规则单测：派发器留住的行那一条**真的会 firing**，而且只在它该响的时候响。
#
# 为什么要有这一层：这条规则的结构是「一个求和 > 0，持续 2 小时」。结构门只判得出
# 「它读了那序列」，判不出它在什么时候出现。这一族最常见的三种坏法，每一种在这份夹具
# 里都有一格是它的反例：
#
#   * `> 0` 写成 `>= 0`：序列在、值为 0 时**永远响**，而干净图上正该是 0；
#   * `for: 2h` 写成 `0m`：部署后那次一次性回填的半个多小时会当场点亮它，那正是规则
#     头注释里说「读的人只会学会忽略它」的那一格；
#   * 规则写成按 `kind` 分的那些格子求和前不过滤：一格里有一天被清空、另一格又长出来，
#     求和照样非零——那是对的；但少了 `sum()`，身份会随 Pod 走（那是 subjects 门的事，
#     这里顺带钉住它真的抛开了标签）。
#
# 第四组是最要紧的一格：**读不到图**（序列整个消失）时它必须安静，而不是「没有告警就是
# 没问题」——那种情形该响的是抓不到指标本身。
#
# 跑法：bash deploy/scripts/test-acceptance-census-alert-rules.sh \
#         deploy/observability/manifests/26-prometheusrule-dispatch-hold.yaml \
#         deploy/observability/tests/26-prometheusrule-dispatch-hold.test.yaml
rule_files:
  - ../manifests/26-prometheusrule-dispatch-hold.yaml

evaluation_interval: 1m

tests:
  # 一、留住的行一直不清：2 小时那一刻响。
  # 前半格是反向证据：刚长上去就响，等于把部署后那次一次性回填报成事故。
  - interval: 1m
    input_series:
      - series: 'cogneva_tasks_readings{readout="held_unstated_rows"}'
        values: '40x200'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaDispatchHoldingUnclosableWork
        exp_alerts: []
      - eval_time: 90m
        alertname: CognevaDispatchHoldingUnclosableWork
        exp_alerts: []
      - eval_time: 130m
        alertname: CognevaDispatchHoldingUnclosableWork
        # 措辞不在这里断言：promtool 不展开 Go 模板，`{{ $value }}` 出来后是空串，
        # 断言它等于把「模板没被渲染」写进夹具。这一格钉的是身份与时刻。
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: "任务管理"

  # 二、回填把那批清空了：规则不许跟到底。这一格是 `for: 2h` 的反例——
  # 它写成「非零」时这一组会红在 150m。
  - interval: 1m
    input_series:
      - series: 'cogneva_tasks_readings{readout="held_unstated_rows"}'
        values: '40x45 0x200'
    alert_rule_test:
      - eval_time: 60m
        alertname: CognevaDispatchHoldingUnclosableWork
        exp_alerts: []
      - eval_time: 200m
        alertname: CognevaDispatchHoldingUnclosableWork
        exp_alerts: []

  # 三、干净图：这一格从头到尾都是 0，全程不许响。
  - interval: 1m
    input_series:
      - series: 'cogneva_tasks_readings{readout="held_unstated_rows"}'
        values: '0x200'
      # 同一时刻别的 readout 在动：规则读错 readout 时这一组会红。
      - series: 'cogneva_tasks_readings{readout="tasks_rows_read"}'
        values: '3800x200'
    alert_rule_test:
      - eval_time: 30m
        alertname: CognevaDispatchHoldingUnclosableWork
        exp_alerts: []
      - eval_time: 150m
        alertname: CognevaDispatchHoldingUnclosableWork
        exp_alerts: []

  # 四、读不到图：序列整个不在，规则安静。这里断言的正是「看不见 ≠ 没问题」——
  # 那种情形归抓指标的那条告警，不归这条后果。
  - interval: 1m
    input_series:
      - series: 'cogneva_tasks_readings{readout="tasks_rows_read"}'
        values: '3800x200'
    alert_rule_test:
      - eval_time: 150m
        alertname: CognevaDispatchHoldingUnclosableWork
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/28-prometheusrule-log-collector.test.yaml"#,
        contents: r#"# 节点日志采集器四条判词的 promtool 单测：每条都要有「会响」与「不响」两格。
#
# 为什么这四条非证明不可：采集器自己坏掉时，平台其余每一面都是绿的——Loki 健康、
# 面板出图、探针全过，只是第三方容器的日志不再进库。这四条是唯一会说话的地方，
# 而它们的坏法恰好都不改形状：
#   * `absent(...)` 少了 `and on() count(kube_pod_info{loki}) > 0`：`BACKENDS=0` 的
#     安装上永远亮，一条只能被关掉的告警；
#   * 就绪数与应调度数两侧的 `max by` 有一条漏掉：单侧无标签，比较配不上，规则永远静默；
#   * 跟踪文件数用 `>= 0` 判：0 也是「有数」，永远不响；
#   * 丢行用总量而不是窗口增量判：第一次丢包之后永久点亮。
#
# 输入取自 KSM 与采集器导出的真序列形状（2026-11-03 现网读数）；会不会响由 promtool
# 自己的规则引擎判，不看表达式里有没有某个词。
#
# 跑法：bash deploy/scripts/test-acceptance-census-alert-rules.sh \
#         deploy/observability/manifests/28-prometheusrule-log-collector.yaml \
#         deploy/observability/tests/28-prometheusrule-log-collector.test.yaml
rule_files:
  - ../manifests/28-prometheusrule-log-collector.yaml

evaluation_interval: 1m

tests:
  # 一、有节点没起来：1 就绪 / 3 应调度，超过 10 分钟必须响。
  - name: 就绪数少于应调度数会响
    interval: 1m
    input_series:
      - series: 'kube_daemonset_status_number_ready{namespace="monitoring",daemonset="log-collector",pod="ksm-0",instance="ksm:8080"}'
        values: '1x30'
      - series: 'kube_daemonset_status_desired_number_scheduled{namespace="monitoring",daemonset="log-collector",pod="ksm-0",instance="ksm:8080"}'
        values: '3x30'
    alert_rule_test:
      - eval_time: 5m
        alertname: CognevaLogCollectorDown
        exp_alerts: []
      - eval_time: 20m
        alertname: CognevaLogCollectorDown
        exp_alerts:
          - exp_labels:
              namespace: monitoring
              daemonset: log-collector
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 可观测与告警

  # 二、干净的负对照：就绪数等于应调度数，全程不许响。
  - name: 全部就绪时不会响
    interval: 1m
    input_series:
      - series: 'kube_daemonset_status_number_ready{namespace="monitoring",daemonset="log-collector",pod="ksm-0",instance="ksm:8080"}'
        values: '3x30'
      - series: 'kube_daemonset_status_desired_number_scheduled{namespace="monitoring",daemonset="log-collector",pod="ksm-0",instance="ksm:8080"}'
        values: '3x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaLogCollectorDown
        exp_alerts: []

  # 三、DaemonSet 整个不见了而 Loki 还在：`absent` 那一格必须响。
  - name: DaemonSet 缺失而 Loki 在时会响
    interval: 1m
    input_series:
      - series: 'kube_pod_info{namespace="monitoring",pod="loki-0",node="cogneva"}'
        values: '1x20'
    alert_rule_test:
      - eval_time: 2m
        alertname: CognevaLogCollectorAbsent
        exp_alerts: []
      - eval_time: 10m
        alertname: CognevaLogCollectorAbsent
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 可观测与告警

  # 四、DaemonSet 在的时候不是「缺席」；这也是 `BACKENDS=0` 那类安装的安静格。
  - name: DaemonSet 在时不会报缺席
    interval: 1m
    input_series:
      - series: 'kube_daemonset_status_desired_number_scheduled{namespace="monitoring",daemonset="log-collector",pod="ksm-0",instance="ksm:8080"}'
        values: '3x20'
      - series: 'kube_pod_info{namespace="monitoring",pod="loki-0",node="cogneva"}'
        values: '1x20'
    alert_rule_test:
      - eval_time: 10m
        alertname: CognevaLogCollectorAbsent
        exp_alerts: []

  # 五、没有 Loki 的安装（`BACKENDS=0`）里 DaemonSet 本来就不装：缺席是对的，
  # 不许响。这一格是 Absent 里 `and on() count(kube_pod_info{loki}) > 0` 存在的理由。
  - name: 没有 Loki 时采集器缺席不会响
    interval: 1m
    input_series:
      - series: 'kube_pod_info{namespace="cogneva",pod="cogneva-0",node="cogneva"}'
        values: '1x20'
    alert_rule_test:
      - eval_time: 10m
        alertname: CognevaLogCollectorAbsent
        exp_alerts: []

  # 六、采集器在跑却一个文件都没跟：跟踪文件数为 0，三十分钟后必须响。
  - name: 采集器在跑但没有跟踪任何文件会响
    interval: 1m
    input_series:
      - series: 'loki_source_file_files_active_total{component_id="loki.source.file.pods"}'
        values: '0x50'
      - series: 'kube_daemonset_status_number_ready{namespace="monitoring",daemonset="log-collector",pod="ksm-0",instance="ksm:8080"}'
        values: '2x50'
      - series: 'kube_pod_info{namespace="cogneva",pod="cogneva-0",node="cogneva"}'
        values: '1x50'
    alert_rule_test:
      - eval_time: 20m
        alertname: CognevaLogCollectorBlind
        exp_alerts: []
      - eval_time: 40m
        alertname: CognevaLogCollectorBlind
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 可观测与告警

  # 七、负对照：采集器跟着一批文件，不许响。
  - name: 采集器有跟踪文件时不会响
    interval: 1m
    input_series:
      - series: 'loki_source_file_files_active_total{component_id="loki.source.file.pods"}'
        values: '42x50'
      - series: 'kube_daemonset_status_number_ready{namespace="monitoring",daemonset="log-collector",pod="ksm-0",instance="ksm:8080"}'
        values: '2x50'
      - series: 'kube_pod_info{namespace="cogneva",pod="cogneva-0",node="cogneva"}'
        values: '1x50'
    alert_rule_test:
      - eval_time: 40m
        alertname: CognevaLogCollectorBlind
        exp_alerts: []

  # 八、往 Loki 写时丢行：30 分钟窗口内的增量大于 0 必须响。
  - name: 窗口内有丢行会响
    interval: 1m
    input_series:
      # 跳变放在窗口内部（25 分钟处）：`[30m]` 是左开的，压在 `eval-30m`
      # 那个采样上的跳变根本不进范围，表达式读到一条平序列、算出来的增量是 0，
      # 而「规则永远不响」与「这一格写对了」在 promtool 眼里同形。
      - series: 'loki_write_dropped_entries_total{component_id="loki.write.default",reason="rate_limited"}'
        values: '0x25 7x15'
    alert_rule_test:
      - eval_time: 2m
        alertname: CognevaLogCollectorDroppingEntries
        exp_alerts: []
      - eval_time: 40m
        alertname: CognevaLogCollectorDroppingEntries
        exp_alerts:
          - exp_labels:
              severity: warning
              cogneva_io_managed: "true"
              cogneva_io_face: 可观测与告警

  # 九、负对照：计数器平着走，没有增量，不许响。
  - name: 没有丢行时不会响
    interval: 1m
    input_series:
      - series: 'loki_write_dropped_entries_total{component_id="loki.write.default",reason="rate_limited"}'
        values: '0x40'
    alert_rule_test:
      - eval_time: 40m
        alertname: CognevaLogCollectorDroppingEntries
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-acceptance-census.test.yaml"#,
        contents: r#"# 验收普查那五条（进程内那一库）的单测夹具。它们说的是「规格普查这件事本身还在不在」：
# 一台节点从来没有完成过、读数停了、快照一小时没刷新、stale 项持续不走、以及一台节点
# 覆盖了零条规格。
#
# 这一族最容易写错的地方是「零」：`== 0` 与「序列缺席」在告警规则里是两件不同的事——
# 缺席时表达式返回空集、不响，而这五条里有两条恰恰是「零才响」。所以每一格都要有序列，
# 让它读到零；读数缺席由 `acceptance_reading_stopped` 单独问，不问两次。
#
# 每条静格的理由：
#   - `never_completed` / `covered_no_specs`：零才是事件，一是健康。
#   - `reading_stopped`：在写就静；停满十五分钟才响。窗口是这一条的判据本身。
#   - `snapshot_not_refreshed`：界是一小时。五十分钟前的快照静，两小时前的响。
#   - `items_stale_persisting`：只有「半小时前就有、这半小时一直在」才算持续；
#     刚出现十分钟的 stale 项归另一条规则问（`CognevaAcceptanceSpecStale` 在 CRD 那一库）。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-acceptance-census.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: acceptance_census_never_completed
# rule: acceptance_reading_stopped
# rule: acceptance_snapshot_not_refreshed
# rule: acceptance_items_stale_persisting
# rule: acceptance_census_covered_no_specs

evaluation_interval: 1m

tests:
  # 一台健康的节点：完成过（present=1）、覆盖了八十条规格、stale 是零、快照五分钟前刷过。
  # 五条全静。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_present{node="n1"}'
        values: '1x70'
      - series: 'cogneva_acceptance_specs{node="n1"}'
        values: '80x70'
      - series: 'cogneva_acceptance_items{node="n1",verdict="stale"}'
        values: '0x70'
      - series: 'cogneva_acceptance_observed_timestamp_seconds{node="n1"}'
        values: '3600x70'
    alert_rule_test:
      - eval_time: 70m
        alertname: acceptance_census_never_completed
        exp_alerts: []
      - eval_time: 70m
        alertname: acceptance_reading_stopped
        exp_alerts: []
      - eval_time: 70m
        alertname: acceptance_snapshot_not_refreshed
        exp_alerts: []
      - eval_time: 70m
        alertname: acceptance_items_stale_persisting
        exp_alerts: []
      - eval_time: 70m
        alertname: acceptance_census_covered_no_specs
        exp_alerts: []

  # 一台从没完成过的节点、覆盖零条规格、快照停在一小时多以前（时间走到 70 分钟，
  # 而快照停在 0 秒）。三条亮；「读数停了」与「stale 持续」静——序列一直都有人在写，
  # 只是写的内容是零。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_present{node="n2"}'
        values: '0x70'
      - series: 'cogneva_acceptance_specs{node="n2"}'
        values: '0x70'
      - series: 'cogneva_acceptance_items{node="n2",verdict="stale"}'
        values: '0x70'
      - series: 'cogneva_acceptance_observed_timestamp_seconds{node="n2"}'
        values: '0x70'
    alert_rule_test:
      - eval_time: 70m
        alertname: acceptance_census_never_completed
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n2
      - eval_time: 70m
        alertname: acceptance_census_covered_no_specs
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n2
      - eval_time: 70m
        alertname: acceptance_snapshot_not_refreshed
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n2
      - eval_time: 70m
        alertname: acceptance_reading_stopped
        exp_alerts: []
      - eval_time: 70m
        alertname: acceptance_items_stale_persisting
        exp_alerts: []

  # stale 项从第五十分钟才开始出现（前十条采样都是零）：刚出现的 stale 项不是「持续」。
  # 这一格守着两个窗口的差——删掉 `count_over_time[1h] > count_over_time[30m]` 那一腿，
  # 它会和「持续了一小时」一样亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_items{node="n1",verdict="stale"}'
        values: '0x50 2x20'
    alert_rule_test:
      - eval_time: 70m
        alertname: acceptance_items_stale_persisting
        exp_alerts: []

  # 同样的两格值，但从头就在：半小时前就有（值 2）、这半小时里每分钟都在，最小也是 2 ⇒
  # 「持续」成立。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_items{node="n1",verdict="stale"}'
        values: '2x70'
    alert_rule_test:
      - eval_time: 70m
        alertname: acceptance_items_stale_persisting
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1

  # 普查停了：最后一次发布在第十分钟，之后一小时没有新值。这一格守着 15 分钟的窗口：
  # 写成 `[0m]`（或去掉）停摆会被读成静，而 `acceptance_reading_stopped` 存在的理由
  # 正是「停摆」与「没有 stale」在别处长得一样。
  - interval: 1m
    input_series:
      - series: 'cogneva_acceptance_present{node="n1"}'
        values: '1x10'
    alert_rule_test:
      - eval_time: 65m
        alertname: acceptance_reading_stopped
        exp_alerts:
          - exp_labels:
              severity: warning
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-agent-inbox.test.yaml"#,
        contents: r#"# agent inbox 那五条读数的单测夹具。它们守的是「发给某个 agent 的命令有没有落到地上」：
# 卡住未投递、写坏进死信、问了没人答、孤儿流上还压着命令、以及孤儿盘点这一小时没人写。
#
# 各自的静格就是那条腿存在的理由：
#   - 三条 `increase(...[1h])`：**计数器不动就不响**。写成 `>= 0` 或去掉窗口，一个健康的
#     平台会每拍都亮，而亮的次数一多，读的人只会学会忽略它。
#   - `agent_inbox_asks_unanswered` 只数 `outcome="timeout"`：同一窗口里被回答的提问再多
#     也不归它问——这一格守着选择器，删掉它所有提问都会变成超时。
#   - `agent_inbox_orphans_hold_commands` 是 `max` 不是 `sum`：每个进程都发布全量，
#     求和会把同一个数乘上读者个数。零必须是零。
#   - `agent_inbox_orphan_reading_missing`：**在**发布就静，一小时没有才响——孤儿盘点每十分钟
#     走一次，这条守的是「走没走」，不是「有没有孤儿」。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-agent-inbox.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: agent_inbox_commands_stuck
# rule: agent_inbox_payloads_poisoned
# rule: agent_inbox_asks_unanswered
# rule: agent_inbox_orphans_hold_commands
# rule: agent_inbox_orphan_reading_missing

evaluation_interval: 1m

tests:
  # 一小时里：两条命令卡住未投递、一个负载写坏进死信、三次提问超时（被回答的那些不算）、
  # 两个孤儿流上还压着命令、孤儿盘点在写。前四条同时亮，第五条必须静。
  - interval: 1m
    input_series:
      - series: 'agent_inbox_undelivered_total{kind="prompt"}'
        values: '0x5 2x55'
      - series: 'agent_inbox_poisoned_total'
        values: '0x5 1x55'
      - series: 'agent_inbox_ask_total{outcome="timeout"}'
        values: '0x5 3x55'
      - series: 'agent_inbox_ask_total{outcome="answered"}'
        values: '0x5 9x55'
      - series: 'agent_inbox_orphaned_entries'
        values: '2x60'
      - series: 'agent_inbox_orphaned_streams{state="holding"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: agent_inbox_commands_stuck
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: agent_inbox_payloads_poisoned
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: agent_inbox_asks_unanswered
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: agent_inbox_orphans_hold_commands
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: agent_inbox_orphan_reading_missing
        exp_alerts: []

  # 健康的一小时：三条计数器都在涨，但涨的是**被回答**的提问、**投递成功**的命令、
  # 解析成功的负载；孤儿是零；盘点在写。五条全静。
  - interval: 1m
    input_series:
      - series: 'agent_inbox_undelivered_total{kind="prompt"}'
        values: '0x60'
      - series: 'agent_inbox_delivered_total{kind="prompt"}'
        values: '0x5 40x55'
      - series: 'agent_inbox_poisoned_total'
        values: '0x60'
      - series: 'agent_inbox_ask_total{outcome="timeout"}'
        values: '0x60'
      - series: 'agent_inbox_ask_total{outcome="answered"}'
        values: '0x5 12x55'
      - series: 'agent_inbox_orphaned_entries'
        values: '0x60'
      - series: 'agent_inbox_orphaned_streams{state="consumed"}'
        values: '3x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: agent_inbox_commands_stuck
        exp_alerts: []
      - eval_time: 60m
        alertname: agent_inbox_payloads_poisoned
        exp_alerts: []
      - eval_time: 60m
        alertname: agent_inbox_asks_unanswered
        exp_alerts: []
      - eval_time: 60m
        alertname: agent_inbox_orphans_hold_commands
        exp_alerts: []
      - eval_time: 60m
        alertname: agent_inbox_orphan_reading_missing
        exp_alerts: []

  # 孤儿盘点停了：最后一次发布在两分钟处，之后一小时没有新值。第六十三分钟问它，
  # 过去一小时里一个样本都没有 ⇒ 响。这一格守着 `absent_over_time` 的窗口：把 `[1h]`
  # 写成 `[0m]` 或去掉，停摆会被读成静。
  - interval: 1m
    input_series:
      - series: 'agent_inbox_orphaned_streams{state="holding"}'
        values: '1x2'
    alert_rule_test:
      - eval_time: 63m
        alertname: agent_inbox_orphan_reading_missing
        exp_alerts:
          - exp_labels:
              severity: warning
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-alert-pipeline.test.yaml"#,
        contents: r#"# 告警管自己那几条规则的单测夹具：谁看住看门的人。
#
# 这几条规则的主题不是业务，而是**告警链本身**——规则库与配置对不对得上、算出来的告警有没有
# 出口、通知发不发得出去、签不了名的通知有没有人知道、内存带宽离界还有多远。它们坏掉的
# 症状是「一切安静」：链子断在任何一段，读者看到的都是没有新告警。所以这一族最需要
# 「会不会响」的证明，而不是再一条结构门。
#
# 规则在部署配置的进程内 watcher 那一库，不在 PrometheusRule 清单里，所以这里点名规则名，
# 由跑者从 `deploy/assets/files/cogneva.json` 按名字取正文（连同它自己的 `condition`）：
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-alert-pipeline.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: alert_rule_count_reading_stopped
# rule: alert_rule_set_disagrees_with_configmap
# rule: alert_batch_reached_no_outlet
# rule: notification_delivery_failing
# rule: notification_sign_refused
# rule: alert_bound_band_reaches_bound
# rule: alert_channel_declared_without_recipients

evaluation_interval: 1m

tests:
  # 链子健康：规则数与配置一致、没有通知落空、通知都发出去也签了名、带宽没贴界。
  # 五条都必须安静——这是「不会白红」的那一半。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_rule_count{state="agrees",pod="cogneva-0"}'
        values: '1x20'
      - series: 'cogneva_alert_notifications_total{outcome="no_channel"}'
        values: '0x20'
      - series: 'cogneva_signal_watcher_running'
        values: '1x20'
      - series: 'cogneva_notification_delivery_total{outlet="webui",result="ok"}'
        values: '4x20'
      - series: 'cogneva_notification_sign_total{outlet="webui",outcome="signed"}'
        values: '4x20'
      - series: 'cogneva_alert_bound_band_birth_max_bytes{namespace="cogneva"}'
        values: '5000x20'
      - series: 'cogneva_alert_bound_band_move_max_bytes{namespace="cogneva"}'
        values: '200x20'
      - series: 'cogneva_alert_bound_band_limit_bytes{namespace="cogneva"}'
        values: '8192x20'
      # 每一拍每个注册的频道都在三种结果上各写一格，命中的那格加一、其余写 0。
      # 这一格是「写了 0」而不是「没写」：缺席是发布者停了，0 是这次解析就是这个结果。
      - series: 'cogneva_alert_channel_resolution_total{channel="email",result="no_recipients"}'
        values: '0x20'
      - series: 'cogneva_alert_channel_resolution_total{channel="email",result="ok"}'
        values: '20x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: alert_channel_declared_without_recipients
        exp_alerts: []
      - eval_time: 20m
        alertname: alert_rule_count_reading_stopped
        exp_alerts: []
      - eval_time: 20m
        alertname: alert_rule_set_disagrees_with_configmap
        exp_alerts: []
      - eval_time: 20m
        alertname: alert_batch_reached_no_outlet
        exp_alerts: []
      - eval_time: 20m
        alertname: notification_delivery_failing
        exp_alerts: []
      - eval_time: 20m
        alertname: notification_sign_refused
        exp_alerts: []
      - eval_time: 20m
        alertname: alert_bound_band_reaches_bound
        exp_alerts: []

  # 每一段都断了：
  #   - 规则数与配置对不上（agrees 掉到 0）⇒ 判不一致的那条响；
  #   - 有告警算出来了却没有任何出口，而 watcher 自己又没在跑（没人替它兜底）⇒ 响；
  #   - 通知投递失败、签名被拒 ⇒ 两条各自响；
  #   - 出生占用 + 代内移动已经吃掉 limit 的 84%（界 0.81）⇒ 响。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_rule_count{state="agrees",pod="cogneva-0"}'
        values: '1x5 0x15'
      - series: 'cogneva_alert_notifications_total{outcome="no_channel"}'
        values: '0x5 1x15'
      - series: 'cogneva_signal_watcher_running'
        values: '0x20'
      - series: 'cogneva_notification_delivery_total{outlet="webui",result="error"}'
        values: '0x5 1x15'
      - series: 'cogneva_notification_sign_total{outlet="webui",outcome="refused"}'
        values: '0x5 1x15'
      - series: 'cogneva_alert_bound_band_birth_max_bytes{namespace="cogneva"}'
        values: '6000x20'
      - series: 'cogneva_alert_bound_band_move_max_bytes{namespace="cogneva"}'
        values: '1000x20'
      - series: 'cogneva_alert_bound_band_limit_bytes{namespace="cogneva"}'
        values: '8192x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: alert_rule_set_disagrees_with_configmap
        exp_alerts:
          - exp_labels:
              severity: warning
              state: agrees
      - eval_time: 20m
        alertname: alert_batch_reached_no_outlet
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 20m
        alertname: notification_delivery_failing
        exp_alerts:
          - exp_labels:
              severity: warning
              outlet: webui
              result: error
      - eval_time: 20m
        alertname: notification_sign_refused
        exp_alerts:
          - exp_labels:
              severity: warning
              outlet: webui
              outcome: refused
      - eval_time: 20m
        alertname: alert_bound_band_reaches_bound
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva

  # watcher 自己在跑的时候，「没有出口」不算故障：它就是那个出口的兜底，
  # 落空的通知会被它自己记账。这一格守的是 `unless on()` 那条腿——删掉它，
  # 上面那格照样绿，而这条规则会变成每次自我记账都报一次。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_notifications_total{outcome="no_channel"}'
        values: '0x5 5x15'
      - series: 'cogneva_signal_watcher_running'
        values: '1x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: alert_batch_reached_no_outlet
        exp_alerts: []

  # 「规则数的读数没了」：整条序列缺席，不是权重 0。缺席与 0 是两件事——0 说「一条规则都
  # 没装上」（那由判不一致的那条接住），缺席说「没人报数」，而后者会让这一族其余几条
  # 一起静默地看着。
  - interval: 1m
    input_series:
      - series: 'up{job="prometheus"}'
        values: '1x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: alert_rule_count_reading_stopped
        exp_alerts:
          # `absent_over_time` 会把选择器里的等值匹配子留成标签：缺席的那条序列是什么样，
          # 这条告警就带着它的名字与 `state`。写成「只有 severity」会红在形状上。
          - exp_labels:
              severity: warning
              state: agrees

  # 一个频道被声明了、却没人能收到：`no_recipients` 这一格随时间增长（每拍解析一遍就
  # 加一），而兄弟格 `ok` 平着不动——这就是「永远投不出去」的形状，因为它走不到投递，
  # 投递侧的序列一条也不会动。
  #
  # 这一格同时守三件事：一是方向（增长为正就响，比较写反它先红）；二是读**增长**而不是
  # 电平（`ok` 那格的累计值本来就是个正整数，读电平会让每个正常部署每拍都响）；三是
  # 选择器（上面那格里涨的是 `ok`，去掉 `result` 过滤这里照样绿、那里就红）。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_channel_resolution_total{channel="email",result="no_recipients"}'
        values: '0x5 1x15'
      - series: 'cogneva_alert_channel_resolution_total{channel="email",result="ok"}'
        values: '0x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: alert_channel_declared_without_recipients
        exp_alerts:
          - exp_labels:
              severity: warning

  # 带宽贴着界但没过（6635 / 8192 = 0.8099）：规则写的是严格大于，差一点就是不许亮。
  # 这一格守的是那个比较方向——写成 `>=` 时它会先红，而不是等现网哪天刚好落在 0.8100。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_bound_band_birth_max_bytes{namespace="cogneva"}'
        values: '5635x20'
      - series: 'cogneva_alert_bound_band_move_max_bytes{namespace="cogneva"}'
        values: '1000x20'
      - series: 'cogneva_alert_bound_band_limit_bytes{namespace="cogneva"}'
        values: '8192x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: alert_bound_band_reaches_bound
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-alert-verdict-write.test.yaml"#,
        contents: r#"# 「告警落了库、判词没落」这条规则的夹具：证明它会响，也证明它不会白响。
#
# 一个告警是两次写：`alerts` 那一行（读者按状态选出来的），和 `alert_assertions` 那一行
# （哪个写者、在什么时候、断言它是什么状态）。第二次写失败时 `set_alert` 仍然返回 `Ok`，
# 投递照常，所以从外面看什么都没有发生——除了判词面停住。这条读数把两种结局都写出来
# （`outcome="written"` 与 `outcome="failed"`），因为它们分开才读得出「没人断言过」与
# 「每个人都同意」的差别：只有失败那一格时，两者都是没有序列。
#
# 规则在部署配置的进程内 watcher 那一库，不在 PrometheusRule 清单里，所以这里点名规则名，
# 由跑者从 `deploy/assets/files/cogneva.json` 按名字取正文（连同它自己的 `condition`）：
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-alert-verdict-write.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: alert_verdict_not_recorded

evaluation_interval: 1m

tests:
  # 失败那一格在长，成功那一格平着：窗口里的 `increase` 大于 0 ⇒ 响。
  #
  # 这一格守两件事：方向（增长为正就响，比较写反它先红），以及读**增长**而不是读电平
  # ——累计值本身是只增不减的正整数，读电平会让每个写过一次失败的进程常年亮灯。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_assertion_write_total{outcome="failed"}'
        values: '0x6 1x14'
      - series: 'cogneva_alert_assertion_write_total{outcome="written"}'
        values: '5x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: alert_verdict_not_recorded
        exp_alerts:
          - exp_labels:
              severity: warning

  # 只有成功那一格在长：一次都没失败过。这一格守选择器——把 `{outcome="failed"}` 去掉，
  # 上面那格照样绿，而这里会红，因为成功的写入被算成了「判词丢了」。
  - interval: 1m
    input_series:
      - series: 'cogneva_alert_assertion_write_total{outcome="failed"}'
        values: '0x20'
      - series: 'cogneva_alert_assertion_write_total{outcome="written"}'
        values: '5x5 20x15'
    alert_rule_test:
      - eval_time: 20m
        alertname: alert_verdict_not_recorded
        exp_alerts: []

  # 两格都没有（这个部署从来没写过判词）：不响。缺席不是失败，它自己那件事由旁的东西看。
  - interval: 1m
    input_series:
      - series: 'up{job="prometheus"}'
        values: '1x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: alert_verdict_not_recorded
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-aof-repair.test.yaml"#,
        contents: r#"# AOF 修复那六条读数的单测夹具。它们守的是「消息队列启动时丢没丢东西」，六条全都
# 只有界、没有形状——把 `> 0` 写成 `>= 0`、或者把读数缺席写成零，没有任何结构门会红。
#
# 各自的静格就是那条腿存在的理由：
#   - `aof_repair_gave_up_bytes`：丢过字节才响；一次干净的启动必须是零，不是缺席。
#   - `aof_repair_untouched_torn_tail`：尾部脏数据留在别人拥有的文件里——**什么都还没坏**，
#     它响的是「下次可能起不来」，所以零必须是零。
#   - `aof_repair_suspected_interior_holes` / `aof_repair_unhandled_layout`：同理，只有
#     正数才是发现。
#   - `aof_repair_verdict_absent`：判词没发布才响；发布过（值 1）必须静。**序列缺席不会让它响**
#     （`max` 对空集返回空），这是这一族里唯一「缺席＝静」的地方，另一条规则专门补它。
#   - `aof_repair_reading_absent`：两边**数**出来的差，不是假设：跑着 aof-repair 初始化容器
#     却没有任何修复读数 ⇒ 响；redis 缩到零副本 ⇒ 两边都是零 ⇒ 静（缩容不是故障）。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-aof-repair.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: aof_repair_gave_up_bytes
# rule: aof_repair_untouched_torn_tail
# rule: aof_repair_suspected_interior_holes
# rule: aof_repair_unhandled_layout
# rule: aof_repair_verdict_absent
# rule: aof_repair_reading_absent

evaluation_interval: 1m

tests:
  # 一次坏的启动：丢了 4096 字节、别人文件上有 512 字节没写、一个内部空洞、一个不认识的布局、
  # 判词没发布、而 Pod 就在跑。六条同时亮——这就是「这次启动到底发生了什么」的全集。
  - interval: 1m
    input_series:
      - series: 'cogneva_aof_repair_dropped_bytes'
        values: '4096x10'
      - series: 'cogneva_aof_repair_untouched_torn_tail_bytes'
        values: '512x10'
      - series: 'cogneva_aof_repair_suspected_interior_holes'
        values: '1x10'
      - series: 'cogneva_aof_repair_unhandled_layout'
        values: '1x10'
      - series: 'cogneva_aof_repair_verdict_published'
        values: '0x10'
      - series: 'kube_pod_init_container_info{namespace="cogneva",pod="redis-0",container="aof-repair"}'
        values: '1x10'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="redis-0",phase="Running"}'
        values: '1x10'
    alert_rule_test:
      - eval_time: 5m
        alertname: aof_repair_gave_up_bytes
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 5m
        alertname: aof_repair_untouched_torn_tail
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 5m
        alertname: aof_repair_suspected_interior_holes
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 5m
        alertname: aof_repair_unhandled_layout
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 5m
        alertname: aof_repair_verdict_absent
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 5m
        alertname: aof_repair_reading_absent
        exp_alerts:
          - exp_labels:
              severity: warning

  # 一次干净的启动：六个数都是零、判词发布了、读数到了。六条全静——把任何一条的界写成
  # `>= 0`，这一格会先红。
  - interval: 1m
    input_series:
      - series: 'cogneva_aof_repair_dropped_bytes'
        values: '0x10'
      - series: 'cogneva_aof_repair_untouched_torn_tail_bytes'
        values: '0x10'
      - series: 'cogneva_aof_repair_suspected_interior_holes'
        values: '0x10'
      - series: 'cogneva_aof_repair_unhandled_layout'
        values: '0x10'
      - series: 'cogneva_aof_repair_verdict_published'
        values: '1x10'
      - series: 'cogneva_aof_repair_pass_timestamp_seconds'
        values: '1000x10'
      - series: 'kube_pod_init_container_info{namespace="cogneva",pod="redis-0",container="aof-repair"}'
        values: '1x10'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="redis-0",phase="Running"}'
        values: '1x10'
    alert_rule_test:
      - eval_time: 5m
        alertname: aof_repair_gave_up_bytes
        exp_alerts: []
      - eval_time: 5m
        alertname: aof_repair_untouched_torn_tail
        exp_alerts: []
      - eval_time: 5m
        alertname: aof_repair_suspected_interior_holes
        exp_alerts: []
      - eval_time: 5m
        alertname: aof_repair_unhandled_layout
        exp_alerts: []
      - eval_time: 5m
        alertname: aof_repair_verdict_absent
        exp_alerts: []
      - eval_time: 5m
        alertname: aof_repair_reading_absent
        exp_alerts: []

  # redis 缩到零副本：没有任何 Pod 在跑 aof-repair，也没有任何修复读数。两边都是零，
  # 差是零。这一格守着 `reading_absent` 的「缩容不是故障」——把 Pod 那一侧省掉、
  # 直接写 `count(读数) == 0`，缩容时它会永远亮着。
  - interval: 1m
    input_series:
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="redis-gone",phase="Running"}'
        values: '0x10'
    alert_rule_test:
      - eval_time: 5m
        alertname: aof_repair_reading_absent
        exp_alerts: []

  # redis 是起来的（Pod 在跑），但这一次**什么都没发布**：判词缺席、读数也缺席。
  # 只这一格不含 `verdict_published`（它缺席时 `max` 取空集，不响），所以亮的是
  # `reading_absent` 一条——它补的正是「缺席不等于干净」这个洞。
  - interval: 1m
    input_series:
      - series: 'kube_pod_init_container_info{namespace="cogneva",pod="redis-0",container="aof-repair"}'
        values: '1x10'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="redis-0",phase="Running"}'
        values: '1x10'
    alert_rule_test:
      - eval_time: 5m
        alertname: aof_repair_reading_absent
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 5m
        alertname: aof_repair_verdict_absent
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-background-loops.test.yaml"#,
        contents: r#"# 后台 loop 那七条读数的单测夹具：停了、死了、重启了、角色没人持有、角色被两个进程同时
# 持有、角色探测在失败、角色账不平衡。
#
# 这一族守的是「循环还在不在转、它的角色归谁」——都是只有界、没有形状的判据。写错界的
# 症状是安静（该亮的没亮）或者恒亮（不该亮的永远亮），没有任何结构门会红。
#
# 每条静格的理由：
#   - `background_loop_stalled`：界不是常数，是 6 倍周期加工作预算；而且**周期为零的 loop
#     不归它问**——没有周期就没有「本该怎么久转一次」。
#   - `background_loop_role_unowned`：最近 15 分钟里有人持有过就不算没人。持有者刚退出、
#     还没等到下一拍换届，不是丢角色。
#   - `background_loop_role_split`：两条序列各为 1 才相加成 2；`unowned` 在那一格里必须静——
#     有人持有（两个人持有也是持有），而它的抑制腿只看「最大值是不是 1」。
#   - 两条计数器（死亡、重启）不走窗口就不响；`role_books_unbalanced` 只有在
#     取得、失去、持有三者对不上时才响。
#   - `background_loop_role_probe_failing` 两条腿：计数是记忆（近一小时有过失败的询问），
#     当下状态是判词（声明还在、却没有任何进程在发持有读数），再压五分钟的保持。只有计数
#     那一腿时，十秒的池超时会把这个行挂满一小时，而循环早就回去问了——一行说着「停了」
#     而循环在转，读的人迟早学会跳过它。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-background-loops.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: background_loop_stalled
# rule: background_loop_died
# rule: background_loop_restarted
# rule: background_loop_role_unowned
# rule: background_loop_role_split
# rule: background_loop_role_probe_failing
# rule: background_loop_role_books_unbalanced

evaluation_interval: 1m

tests:
  # 一个健康了一整小时的 loop：周期六十秒、最后一次心跳三十秒前、没有死亡、没有重启、
  # 没有探测失败、账平衡、角色有人且只有一个人。七条全静。
  - interval: 1m
    input_series:
      - series: 'cogneva_loop_tick_age_seconds{loop="healthy"}'
        values: '30x60'
      - series: 'cogneva_loop_period_seconds{loop="healthy"}'
        values: '60x60'
      - series: 'cogneva_loop_work_budget_seconds{loop="healthy"}'
        values: '30x60'
      - series: 'cogneva_loop_deaths_total{loop="healthy"}'
        values: '0x60'
      - series: 'cogneva_loop_restarts_total{loop="healthy"}'
        values: '0x60'
      - series: 'cogneva_loop_owner_probe_failures_total{loop="healthy"}'
        values: '0x60'
      - series: 'cogneva_loop_owner_acquisitions_total{loop="healthy"}'
        values: '4x60'
      - series: 'cogneva_loop_owner_losses_total{loop="healthy"}'
        values: '3x60'
      - series: 'cogneva_loop_owner_held{loop="healthy",pod="p-1"}'
        values: '1x60'
      - series: 'cogneva_loop_role_declared{loop="healthy"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: background_loop_stalled
        exp_alerts: []
      - eval_time: 60m
        alertname: background_loop_died
        exp_alerts: []
      - eval_time: 60m
        alertname: background_loop_restarted
        exp_alerts: []
      - eval_time: 60m
        alertname: background_loop_role_unowned
        exp_alerts: []
      - eval_time: 60m
        alertname: background_loop_role_split
        exp_alerts: []
      - eval_time: 60m
        alertname: background_loop_role_probe_failing
        exp_alerts: []
      - eval_time: 60m
        alertname: background_loop_role_books_unbalanced
        exp_alerts: []

  # 一个坏掉的 loop：心跳停在 400 秒（界是 6×60+30=390，刚过去十秒）、死了一次、重启过一次、
  # 探测失败两次、账上取得 5、失去 2、持有 1（对不上二）。四条亮；角色有关的另外三条静：
  # 声明了、也正有人持有——探测失败过两次，可那个进程本来就不该动手，它拿不到答案一分钱
  # 也不亏，所以 `probe_failing` 也必须静。
  - interval: 1m
    input_series:
      - series: 'cogneva_loop_tick_age_seconds{loop="bad"}'
        values: '400x60'
      - series: 'cogneva_loop_period_seconds{loop="bad"}'
        values: '60x60'
      - series: 'cogneva_loop_work_budget_seconds{loop="bad"}'
        values: '30x60'
      - series: 'cogneva_loop_deaths_total{loop="bad"}'
        values: '0x5 1x55'
      - series: 'cogneva_loop_restarts_total{loop="bad"}'
        values: '0x5 1x55'
      - series: 'cogneva_loop_owner_probe_failures_total{loop="bad"}'
        values: '0x5 2x55'
      - series: 'cogneva_loop_owner_acquisitions_total{loop="bad"}'
        values: '5x60'
      - series: 'cogneva_loop_owner_losses_total{loop="bad"}'
        values: '2x60'
      - series: 'cogneva_loop_owner_held{loop="bad",pod="p-1"}'
        values: '1x60'
      - series: 'cogneva_loop_role_declared{loop="bad"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: background_loop_stalled
        exp_alerts:
          - exp_labels:
              severity: warning
              loop: bad
      - eval_time: 60m
        alertname: background_loop_died
        exp_alerts:
          - exp_labels:
              severity: critical
              loop: bad
      - eval_time: 60m
        alertname: background_loop_restarted
        exp_alerts:
          - exp_labels:
              severity: warning
              loop: bad
      - eval_time: 60m
        alertname: background_loop_role_probe_failing
        exp_alerts: []
      - eval_time: 60m
        alertname: background_loop_role_books_unbalanced
        exp_alerts:
          - exp_labels:
              severity: warning
              loop: bad
      - eval_time: 60m
        alertname: background_loop_role_unowned
        exp_alerts: []
      - eval_time: 60m
        alertname: background_loop_role_split
        exp_alerts: []

  # 问不出角色的那一格：声明还在、探测一直失败、而**没有任何进程在发持有读数**——这正是
  # 询问拿不到答案留下的形状（那时持有序列是故意缺的，不是 0）。`probe_failing` 亮；同一
  # 格里 `unowned` 也亮，这是设计好的配对：一个说没人持有，一个说为什么没人说得出。
  - interval: 1m
    input_series:
      - series: 'cogneva_loop_tick_age_seconds{loop="unanswered"}'
        values: '30x60'
      - series: 'cogneva_loop_period_seconds{loop="unanswered"}'
        values: '60x60'
      - series: 'cogneva_loop_work_budget_seconds{loop="unanswered"}'
        values: '30x60'
      - series: 'cogneva_loop_owner_probe_failures_total{loop="unanswered"}'
        values: '0x5 2x55'
      - series: 'cogneva_loop_role_declared{loop="unanswered"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: background_loop_role_probe_failing
        exp_alerts:
          - exp_labels:
              severity: warning
              loop: unanswered
      - eval_time: 60m
        alertname: background_loop_role_unowned
        exp_alerts:
          - exp_labels:
              severity: critical
              loop: unanswered

  # 刚问不出来的那一格：计数从第一分钟就有了，状态也一直是「说不清」，可到第三分钟为止
  # 只持续了两分钟。这一格守着那五分钟的保持——去掉 `for_seconds`，同一个夹具在 3m 上就
  # 会亮，而那正是「十几秒的池超时挂满一小时」的来源：状态会自己清掉，行却留了下来。
  - interval: 1m
    input_series:
      - series: 'cogneva_loop_tick_age_seconds{loop="blip"}'
        values: '30x60'
      - series: 'cogneva_loop_period_seconds{loop="blip"}'
        values: '60x60'
      - series: 'cogneva_loop_work_budget_seconds{loop="blip"}'
        values: '30x60'
      - series: 'cogneva_loop_owner_probe_failures_total{loop="blip"}'
        values: '0x1 2x59'
      - series: 'cogneva_loop_role_declared{loop="blip"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 3m
        alertname: background_loop_role_probe_failing
        exp_alerts: []
      - eval_time: 60m
        alertname: background_loop_role_probe_failing
        exp_alerts:
          - exp_labels:
              severity: warning
              loop: blip

  # 没声明周期的 loop：心跳再老也不归 `stalled` 问。这一格守着表达式末尾那条 `period > 0`——
  # 删掉它，界会退化成 `6×0 + 预算`，任何一条只报心跳年龄、不报周期的序列都会在健康态上
  # 恒亮，而恒亮的判据与没有判据同价。
  - interval: 1m
    input_series:
      - series: 'cogneva_loop_tick_age_seconds{loop="timeless"}'
        values: '99999x60'
      - series: 'cogneva_loop_period_seconds{loop="timeless"}'
        values: '0x60'
      - series: 'cogneva_loop_work_budget_seconds{loop="timeless"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: background_loop_stalled
        exp_alerts: []

  # 角色被两个进程同时持有：两条序列各为 1，和是 2 ⇒ `split` 亮（critical）。
  # 同一格里 `unowned` 必须静——有人持有，哪怕两个人持有也是「有人」。
  - interval: 1m
    input_series:
      - series: 'cogneva_loop_owner_held{loop="split",pod="p-1"}'
        values: '1x60'
      - series: 'cogneva_loop_owner_held{loop="split",pod="p-2"}'
        values: '1x60'
      - series: 'cogneva_loop_role_declared{loop="split"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: background_loop_role_split
        exp_alerts:
          - exp_labels:
              severity: critical
              loop: split
      - eval_time: 60m
        alertname: background_loop_role_unowned
        exp_alerts: []

  # 角色声明了，但过去十五分钟里没有任何人持有过：`unowned` 亮（critical）。
  - interval: 1m
    input_series:
      - series: 'cogneva_loop_role_declared{loop="ownerless"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: background_loop_role_unowned
        exp_alerts:
          - exp_labels:
              severity: critical
              loop: ownerless

  # 持有者二十多分钟前就退出了：十五分钟的窗口里一个样本都没有。这一格守着窗口本身——
  # 把 `[15m]` 写成 `[1h]`，这一格会红（那时它还被算作「有人持有」）。
  - interval: 1m
    input_series:
      - series: 'cogneva_loop_owner_held{loop="lapsed",pod="p-1"}'
        values: '1x20'
      - series: 'cogneva_loop_role_declared{loop="lapsed"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: background_loop_role_unowned
        exp_alerts:
          - exp_labels:
              severity: critical
              loop: lapsed
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-backup.test.yaml"#,
        contents: r#"# 备份那二十八条读数的单测夹具。它们守的是「持久化还能不能恢复」：最近一次成功多久了、
# 从来没成功过、CronJob 停了或被挂起、演练跑没跑/多久没跑/跑失败/开了工没有下文、保留策略
# 漏留、离站副本写没写/是不是最新/缺没缺包/密钥老不老、跑得超过自己的期限、跑被放弃、
# 成功没记账、包缩水。
#
# 这一族的规则几乎每条都带**新鲜度腿**（`(time() - …_observed_timestamp_seconds) < 1800`）：
# 读数停在半小时前时值再大也不算，那是写者不在，不是当前坏。第二格专门把所有观测时间戳
# 停在起点、值全部越过界——十八条读数规则必须全静。删掉任何一条新鲜度腿，这一格会先红。
#
# 另有五条是「反事实」形状——**该有的那一半没发生**才响：
#   - `backup_never_succeeded`：有失败、窗口里没有成功。
#   - `backup_nothing_ever_recorded`：CronJob 建了很久、四种读数都在写且都是 0。
#   - `backup_restore_drill_never_ran` / `backup_offsite_copy_never_written` /
#     `backup_offsite_repository_is_never_observed`：CronJob 建了很久、那条读数**从来没出现过**。
#   - `backup_success_not_recorded`：CronJob 说自己成功过、读数里 26 小时没有一次成功。
# 每条都配了「两半都在」的静格（第一格），或在与它同形的升格格里断言静。
#
# 26 小时的界都在 `interval: 1h` 的格子里问，求值点取 30h——promtool 的 `time()` 从
# 测试起点（零）算起，所以 CronJob 的创建/调度时间取 0 就是「三十小时前」。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-backup.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: backup_no_recent_success
# rule: backup_never_succeeded
# rule: backup_never_succeeded_by_the_cronjob
# rule: backup_nothing_ever_recorded
# rule: backup_cronjob_suspended
# rule: backup_cronjob_stopped_scheduling
# rule: backup_restore_drill_cronjob_suspended
# rule: backup_restore_drill_cronjob_stopped_scheduling
# rule: backup_restore_drill_never_ran
# rule: backup_restore_drill_is_stale
# rule: backup_restore_drill_failed
# rule: backup_restore_drill_window_has_unproven_packages
# rule: backup_restore_drill_attempt_never_finished
# rule: backup_volume_package_count_disagrees_with_the_last_run
# rule: backup_offsite_copy_never_written
# rule: backup_offsite_copy_is_stale
# rule: backup_offsite_copy_is_not_the_latest_package
# rule: backup_offsite_copy_missing_from_window
# rule: backup_offsite_remote_copy_is_stale
# rule: backup_offsite_repository_key_is_old
# rule: backup_offsite_repository_has_no_snapshot
# rule: backup_offsite_repository_is_never_observed
# rule: backup_run_over_its_own_deadline
# rule: backup_run_abandoned
# rule: backup_success_not_recorded
# rule: backup_retention_left_more_than_its_target
# rule: backup_oldest_package_past_its_retention
# rule: backup_newest_package_shrank_below_its_own_recent_shape

evaluation_interval: 1m

tests:
  # 一套健康的备份：一小时前成功过、失败 0 / 成功 5 / 在跑 0 / 放弃 0、没有超期、
  # 包数与保留目标一致（14/14）、最老的包还没到保留线、演练一小时前跑过且成功、
  # 离站副本存在且就是最新那个包、没有缺包、密钥一天前轮过、仓库十四分钟前刚看过、
  # CronJob 没挂起也确实在调度。二十八条全静。
  - interval: 1m
    input_series:
      - series: 'cogneva_backup_run_readings{readout="latest_success_age_seconds"}'
        values: '3600x60'
      - series: 'cogneva_backup_run_readings{readout="runs_failed"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings{readout="runs_ok"}'
        values: '0x5 5x55'
      - series: 'cogneva_backup_run_readings{readout="runs_running"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings{readout="runs_abandoned"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings{readout="oldest_running_age_seconds"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings{readout="oldest_running_deadline_seconds"}'
        values: '7200x60'
      - series: 'cogneva_backup_run_readings{readout="newest_package_bytes"}'
        values: '1000x60'
      - series: 'cogneva_backup_run_readings{readout="volume_packages"}'
        values: '14x60'
      - series: 'cogneva_backup_run_readings{readout="kept"}'
        values: '14x60'
      - series: 'cogneva_backup_run_readings{readout="keep_target"}'
        values: '14x60'
      - series: 'cogneva_backup_run_readings{readout="oldest_kept_age_seconds"}'
        values: '1200000x60'
      - series: 'cogneva_backup_run_readings{readout="drill_latest_age_seconds"}'
        values: '3600x60'
      - series: 'cogneva_backup_run_readings{readout="drill_latest_ok"}'
        values: '1x60'
      - series: 'cogneva_backup_run_readings{readout="drill_window_unproven_packages"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings{readout="drill_attempts_never_seen"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_newest_age_seconds"}'
        values: '3600x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_matches_volume"}'
        values: '1x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_missing_packages"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_remote_newest_age_seconds"}'
        values: '3600x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_repository_key_age_seconds"}'
        values: '86400x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_observation_age_seconds"}'
        values: '300x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="latest_success_age_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_failed"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_ok"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_running"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_abandoned"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="oldest_running_age_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="oldest_running_deadline_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="newest_package_bytes"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="volume_packages"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="kept"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="keep_target"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="oldest_kept_age_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="drill_latest_age_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="drill_latest_ok"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="drill_window_unproven_packages"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="drill_attempts_never_seen"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_newest_age_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_matches_volume"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_missing_packages"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_remote_newest_age_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_repository_key_age_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_observation_age_seconds"}'
        values: '3500x60'
      - series: 'kube_cronjob_status_last_successful_time{cronjob="cogneva-backup"}'
        values: '3000x60'
      - series: 'kube_cronjob_status_last_schedule_time{cronjob="cogneva-backup"}'
        values: '3000x60'
      - series: 'kube_cronjob_created{cronjob="cogneva-backup"}'
        values: '0x60'
      - series: 'kube_cronjob_spec_suspend{cronjob="cogneva-backup"}'
        values: '0x60'
      - series: 'kube_cronjob_created{cronjob="cogneva-backup-drill"}'
        values: '0x60'
      - series: 'kube_cronjob_status_last_schedule_time{cronjob="cogneva-backup-drill"}'
        values: '3000x60'
      - series: 'kube_cronjob_spec_suspend{cronjob="cogneva-backup-drill"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: backup_no_recent_success
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_never_succeeded
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_never_succeeded_by_the_cronjob
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_nothing_ever_recorded
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_cronjob_suspended
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_cronjob_stopped_scheduling
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_restore_drill_cronjob_suspended
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_restore_drill_cronjob_stopped_scheduling
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_restore_drill_never_ran
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_restore_drill_is_stale
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_restore_drill_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_restore_drill_window_has_unproven_packages
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_restore_drill_attempt_never_finished
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_volume_package_count_disagrees_with_the_last_run
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_offsite_copy_never_written
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_offsite_copy_is_stale
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_offsite_copy_is_not_the_latest_package
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_offsite_copy_missing_from_window
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_offsite_remote_copy_is_stale
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_offsite_repository_key_is_old
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_offsite_repository_has_no_snapshot
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_offsite_repository_is_never_observed
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_run_over_its_own_deadline
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_run_abandoned
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_success_not_recorded
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_retention_left_more_than_its_target
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_oldest_package_past_its_retention
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_newest_package_shrank_below_its_own_recent_shape
        exp_alerts: []

  # 同一天里那套读数**停止更新**了：值全部越过各自的界（最近成功 27 小时前、演练 27 小时前、
  # 离站副本 27 小时前、密钥 92 天、包少了三个、缺一个包、跑超期、放弃在涨、保留多留了六个），
  # 但每条观测时间戳都停在起点——写者半小时前就不在了。十八条读数规则必须全静。
  # 这一格是新鲜度腿的唯一证据：删掉任意一条，对应的那条会在这里亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_backup_run_readings{readout="latest_success_age_seconds"}'
        values: '100000x60'
      - series: 'cogneva_backup_run_readings{readout="runs_failed"}'
        values: '3x60'
      - series: 'cogneva_backup_run_readings{readout="runs_ok"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings{readout="runs_running"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings{readout="runs_abandoned"}'
        values: '0x40 1x20'
      - series: 'cogneva_backup_run_readings{readout="oldest_running_age_seconds"}'
        values: '10000x60'
      - series: 'cogneva_backup_run_readings{readout="oldest_running_deadline_seconds"}'
        values: '100x60'
      - series: 'cogneva_backup_run_readings{readout="newest_package_bytes"}'
        values: '300x60'
      - series: 'cogneva_backup_run_readings{readout="volume_packages"}'
        values: '14x60'
      - series: 'cogneva_backup_run_readings{readout="kept"}'
        values: '20x60'
      - series: 'cogneva_backup_run_readings{readout="keep_target"}'
        values: '14x60'
      - series: 'cogneva_backup_run_readings{readout="oldest_kept_age_seconds"}'
        values: '1500000x60'
      - series: 'cogneva_backup_run_readings{readout="drill_latest_age_seconds"}'
        values: '100000x60'
      - series: 'cogneva_backup_run_readings{readout="drill_latest_ok"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings{readout="drill_window_unproven_packages"}'
        values: '3x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_newest_age_seconds"}'
        values: '100000x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_matches_volume"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_missing_packages"}'
        values: '1x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_remote_newest_age_seconds"}'
        values: '100000x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_repository_key_age_seconds"}'
        values: '8000000x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_observation_age_seconds"}'
        values: '300x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="latest_success_age_seconds"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_failed"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_ok"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_running"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_abandoned"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="oldest_running_age_seconds"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="oldest_running_deadline_seconds"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="newest_package_bytes"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="volume_packages"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="kept"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="keep_target"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="oldest_kept_age_seconds"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="drill_latest_age_seconds"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="drill_latest_ok"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="drill_window_unproven_packages"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_newest_age_seconds"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_matches_volume"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_missing_packages"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_remote_newest_age_seconds"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_repository_key_age_seconds"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_observation_age_seconds"}'
        values: '0x60'
      # CronJob 那一半是新鲜的（十分钟前成功过），失败的正是读数这一半——这一行让
      # `success_not_recorded` 的静必须由第三条腿（观测时间戳）来解释，而不是由「CronJob
      # 读数缺席 → 整个乘积为空」遮住。
      - series: 'kube_cronjob_status_last_successful_time{cronjob="cogneva-backup"}'
        values: '3000x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: backup_no_recent_success
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_never_succeeded
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_nothing_ever_recorded
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_restore_drill_is_stale
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_restore_drill_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_restore_drill_window_has_unproven_packages
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_volume_package_count_disagrees_with_the_last_run
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_offsite_copy_is_stale
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_offsite_copy_is_not_the_latest_package
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_offsite_copy_missing_from_window
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_offsite_remote_copy_is_stale
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_offsite_repository_key_is_old
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_offsite_repository_has_no_snapshot
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_run_over_its_own_deadline
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_run_abandoned
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_success_not_recorded
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_retention_left_more_than_its_target
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_oldest_package_past_its_retention
        exp_alerts: []
      - eval_time: 60m
        alertname: backup_newest_package_shrank_below_its_own_recent_shape
        exp_alerts: []

  # 读数在写、而且都在说坏消息：最近成功 27 小时前、演练 27 小时前且失败、演练窗口里有
  # 三个包没验过、包数 14 与账上 20 对不上、离站副本 27 小时前且不是最新、缺一个包、
  # 远端 27 小时前、密钥 92 天、本次跑超期、放弃在涨、演练开工了却没有下文、保留多留六个、
  # 最老的包过了保留线。十五条亮。同一格里 `has_no_snapshot` 静（仓库观测缺席时它不问，
  # 那是下一条的活）。
  - interval: 1m
    input_series:
      - series: 'cogneva_backup_run_readings{readout="latest_success_age_seconds"}'
        values: '100000x60'
      - series: 'cogneva_backup_run_readings{readout="oldest_running_age_seconds"}'
        values: '10000x60'
      - series: 'cogneva_backup_run_readings{readout="oldest_running_deadline_seconds"}'
        values: '100x60'
      - series: 'cogneva_backup_run_readings{readout="runs_abandoned"}'
        values: '0x40 1x20'
      - series: 'cogneva_backup_run_readings{readout="volume_packages"}'
        values: '14x60'
      - series: 'cogneva_backup_run_readings{readout="kept"}'
        values: '20x60'
      - series: 'cogneva_backup_run_readings{readout="keep_target"}'
        values: '14x60'
      - series: 'cogneva_backup_run_readings{readout="oldest_kept_age_seconds"}'
        values: '1500000x60'
      - series: 'cogneva_backup_run_readings{readout="drill_latest_age_seconds"}'
        values: '100000x60'
      - series: 'cogneva_backup_run_readings{readout="drill_latest_ok"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings{readout="drill_window_unproven_packages"}'
        values: '3x60'
      - series: 'cogneva_backup_run_readings{readout="drill_attempts_never_seen"}'
        values: '0x40 1x20'
      - series: 'cogneva_backup_run_readings{readout="offsite_newest_age_seconds"}'
        values: '100000x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_matches_volume"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_missing_packages"}'
        values: '1x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_remote_newest_age_seconds"}'
        values: '100000x60'
      - series: 'cogneva_backup_run_readings{readout="offsite_repository_key_age_seconds"}'
        values: '8000000x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="latest_success_age_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="oldest_running_age_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="oldest_running_deadline_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_abandoned"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="volume_packages"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="kept"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="keep_target"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="oldest_kept_age_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="drill_latest_age_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="drill_latest_ok"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="drill_window_unproven_packages"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="drill_attempts_never_seen"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_newest_age_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_matches_volume"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_missing_packages"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_remote_newest_age_seconds"}'
        values: '3500x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_repository_key_age_seconds"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: backup_no_recent_success
        exp_alerts:
          - exp_labels:
              severity: critical
      - eval_time: 60m
        alertname: backup_restore_drill_is_stale
        exp_alerts:
          - exp_labels:
              severity: critical
      - eval_time: 60m
        alertname: backup_restore_drill_failed
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: backup_restore_drill_window_has_unproven_packages
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: backup_restore_drill_attempt_never_finished
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: backup_volume_package_count_disagrees_with_the_last_run
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: backup_offsite_copy_is_stale
        exp_alerts:
          - exp_labels:
              severity: critical
      - eval_time: 60m
        alertname: backup_offsite_copy_is_not_the_latest_package
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: backup_offsite_copy_missing_from_window
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: backup_offsite_remote_copy_is_stale
        exp_alerts:
          - exp_labels:
              severity: critical
      - eval_time: 60m
        alertname: backup_offsite_repository_key_is_old
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: backup_run_over_its_own_deadline
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: backup_run_abandoned
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: backup_retention_left_more_than_its_target
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: backup_oldest_package_past_its_retention
        exp_alerts:
          - exp_labels:
              severity: warning
      # 仓库观测这条读数根本没出现：`has_no_snapshot` 的第一腿就不成立，静。
      - eval_time: 60m
        alertname: backup_offsite_repository_has_no_snapshot
        exp_alerts: []

  # 有三次失败、一次成功都没有：`never_succeeded` 亮。同一格里
  # `nothing_ever_recorded` 静——它在跑、在失败，不是「什么都没记」。CronJob 创建时间
  # 与四种读数全在场、且都新鲜：只有这样它的静才归「失败数不为零」解释。缺任何一条时，
  # 乘积为空也会静——实测：第一版这一格没给创建时间，删掉失败那一腿照样绿。
  - interval: 1h
    input_series:
      - series: 'kube_cronjob_created{cronjob="cogneva-backup"}'
        values: '0x30'
      - series: 'cogneva_backup_run_readings{readout="runs_failed"}'
        values: '3x30'
      - series: 'cogneva_backup_run_readings{readout="runs_ok"}'
        values: '0x30'
      - series: 'cogneva_backup_run_readings{readout="runs_running"}'
        values: '0x30'
      - series: 'cogneva_backup_run_readings{readout="runs_abandoned"}'
        values: '0x30'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_failed"}'
        values: '107000x30'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_ok"}'
        values: '107000x30'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_running"}'
        values: '107000x30'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_abandoned"}'
        values: '107000x30'
    alert_rule_test:
      - eval_time: 30h
        alertname: backup_never_succeeded
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 30h
        alertname: backup_nothing_ever_recorded
        exp_alerts: []

  # CronJob 被挂起、而且上一次调度是三十小时前：四条 CronJob 规则全亮。同一格里
  # `stopped_scheduling` 与 `suspended` 分开证：挂起的那条只看 0/1，停调度的那条看时间差。
  - interval: 1h
    input_series:
      - series: 'kube_cronjob_spec_suspend{cronjob="cogneva-backup"}'
        values: '1x30'
      - series: 'kube_cronjob_status_last_schedule_time{cronjob="cogneva-backup"}'
        values: '0x30'
      - series: 'kube_cronjob_created{cronjob="cogneva-backup"}'
        values: '0x30'
      - series: 'kube_cronjob_spec_suspend{cronjob="cogneva-backup-drill"}'
        values: '1x30'
      - series: 'kube_cronjob_status_last_schedule_time{cronjob="cogneva-backup-drill"}'
        values: '0x30'
      - series: 'kube_cronjob_created{cronjob="cogneva-backup-drill"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 30h
        alertname: backup_cronjob_suspended
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 30h
        alertname: backup_cronjob_stopped_scheduling
        exp_alerts:
          - exp_labels:
              severity: critical
      - eval_time: 30h
        alertname: backup_restore_drill_cronjob_suspended
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 30h
        alertname: backup_restore_drill_cronjob_stopped_scheduling
        exp_alerts:
          - exp_labels:
              severity: critical

  # CronJob 建了三十小时，四种读数都在写、而且全是 0：什么都没记过。`nothing_ever_recorded`
  # 亮。同一格里 `never_succeeded` 与 `run_abandoned` 静：失败数是 0（不是「有失败」），
  # 放弃的增量也是 0（不是「有放弃」）。
  - interval: 1h
    input_series:
      - series: 'kube_cronjob_created{cronjob="cogneva-backup"}'
        values: '0x30'
      - series: 'cogneva_backup_run_readings{readout="runs_ok"}'
        values: '0x30'
      - series: 'cogneva_backup_run_readings{readout="runs_failed"}'
        values: '0x30'
      - series: 'cogneva_backup_run_readings{readout="runs_running"}'
        values: '0x30'
      - series: 'cogneva_backup_run_readings{readout="runs_abandoned"}'
        values: '0x30'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_ok"}'
        values: '107000x30'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_failed"}'
        values: '107000x30'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_running"}'
        values: '107000x30'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_abandoned"}'
        values: '107000x30'
    alert_rule_test:
      - eval_time: 30h
        alertname: backup_nothing_ever_recorded
        exp_alerts:
          - exp_labels:
              severity: critical
      - eval_time: 30h
        alertname: backup_never_succeeded
        exp_alerts: []
      - eval_time: 30h
        alertname: backup_run_abandoned
        exp_alerts: []

  # 两个 CronJob 都建了三十小时，而演练与离站副本的三条「从来不出现」的读数**一条都没有**：
  # 三条「从来没跑过 / 从来没写过 / 仓库从来没看过」亮。同一格里 `has_no_snapshot` 静——
  # 它要求观测时间戳这一半存在，缺席是上一条的活，两条不重复喊。
  - interval: 1h
    input_series:
      - series: 'kube_cronjob_created{cronjob="cogneva-backup"}'
        values: '0x30'
      - series: 'kube_cronjob_created{cronjob="cogneva-backup-drill"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 30h
        alertname: backup_restore_drill_never_ran
        exp_alerts:
          - exp_labels:
              severity: critical
      - eval_time: 30h
        alertname: backup_offsite_copy_never_written
        exp_alerts:
          - exp_labels:
              severity: critical
      - eval_time: 30h
        alertname: backup_offsite_repository_is_never_observed
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 30h
        alertname: backup_offsite_repository_has_no_snapshot
        exp_alerts: []
      - eval_time: 30h
        alertname: backup_restore_drill_is_stale
        exp_alerts: []

  # CronJob 说自己十九小时前成功过，可读数里的成功计数二十六小时没有涨过：成功没记账。
  # 这一格守的是「CronJob 与账本对不上」——两半都在、只是在互相矛盾。
  - interval: 1h
    input_series:
      - series: 'kube_cronjob_status_last_successful_time{cronjob="cogneva-backup"}'
        values: '100000x30'
      - series: 'cogneva_backup_run_readings{readout="runs_ok"}'
        values: '0x30'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="runs_ok"}'
        values: '107000x30'
    alert_rule_test:
      - eval_time: 30h
        alertname: backup_success_not_recorded
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 30h
        alertname: backup_never_succeeded_by_the_cronjob
        exp_alerts: []

  # 最新那个包只有一周前形状的三成：缩水。`newest_package_bytes` 在前一小时是 1000、
  # 后一小时是 300，子查询 `[7d:1h]` 的一小时步长在 60m 处仍然看得到 1000。
  - interval: 1m
    input_series:
      - series: 'cogneva_backup_run_readings{readout="newest_package_bytes"}'
        values: '1000x60 300x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="newest_package_bytes"}'
        values: '7100x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: backup_newest_package_shrank_below_its_own_recent_shape
        exp_alerts:
          - exp_labels:
              severity: warning

  # 同一个包大小一直没变：比例 1.0，静。这一格守的是「缩水」与「稳定」的差——把除数
  # 写反（当前值除以当前值、或去掉子查询）时，它会是唯一一颗挡在前面的钉子。
  - interval: 1m
    input_series:
      - series: 'cogneva_backup_run_readings{readout="newest_package_bytes"}'
        values: '1000x120'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="newest_package_bytes"}'
        values: '7100x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: backup_newest_package_shrank_below_its_own_recent_shape
        exp_alerts: []

  # 仓库十四分钟前刚看过，但远端根本没有快照这条读数：没有快照。这一格守的是第二腿——
  # 观测在写不等于仓库里有东西。
  - interval: 1m
    input_series:
      - series: 'cogneva_backup_run_readings{readout="offsite_observation_age_seconds"}'
        values: '300x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_observation_age_seconds"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: backup_offsite_repository_has_no_snapshot
        exp_alerts:
          - exp_labels:
              severity: warning

  # 调度停在三十小时前，而且一次都没成功过（`last_successful_time` 这条读数根本不存在）：
  # `never_succeeded_by_the_cronjob` 亮。下一格把那条读数补上，它立刻静——它是靠
  # `absent(last_successful)` 这一半判的，不是靠「调度旧」。
  - interval: 1h
    input_series:
      - series: 'kube_cronjob_status_last_schedule_time{cronjob="cogneva-backup"}'
        values: '0x30'
      - series: 'kube_cronjob_created{cronjob="cogneva-backup"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 30h
        alertname: backup_never_succeeded_by_the_cronjob
        exp_alerts:
          - exp_labels:
              severity: critical

  # 同样的三十小时前调度，但成功过（`last_successful_time` 存在）：`never_succeeded_by_the_cronjob`
  # 静，而 `cronjob_stopped_scheduling` 照样亮。这一格守的是两条规则的差：停调度是「不再排」，
  # 没成功是「排了但没成」。
  - interval: 1h
    input_series:
      - series: 'kube_cronjob_status_last_schedule_time{cronjob="cogneva-backup"}'
        values: '0x30'
      - series: 'kube_cronjob_status_last_successful_time{cronjob="cogneva-backup"}'
        values: '3000x30'
      - series: 'kube_cronjob_created{cronjob="cogneva-backup"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 30h
        alertname: backup_never_succeeded_by_the_cronjob
        exp_alerts: []
      - eval_time: 30h
        alertname: backup_cronjob_stopped_scheduling
        exp_alerts:
          - exp_labels:
              severity: critical

  # 演练开工行在涨，而账本已经停写：这一条的新鲜度腿先把它按住。
  #
  # 这一条读的是**增量**（`increase(…[26h])`），所以守着它的那一格必须让窗口里真的有
  # 样本：一小时一个点喂三十个小时，求值点上窗口里还有东西——能把它压空的只剩观测
  # 时间戳那一半。删掉那条腿，这条规则就会在「写者早就不在了」的数据上照常响，而它
  # 报的是一件两小时前可能已经自己收尾了的事。
  - interval: 1h
    input_series:
      - series: 'cogneva_backup_run_readings{readout="drill_attempts_never_seen"}'
        values: '0x10 1x20'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="drill_attempts_never_seen"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 30h
        alertname: backup_restore_drill_attempt_never_finished
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-boot-phase-footprint.test.yaml"#,
        contents: r#"# 出生占用那条告警的单测夹具：让 Prometheus 自己的规则引擎跑一遍，断言它真的会从
# 「空」走到 firing，且在四种该安静的形状下真的安静。
#
# 这条规则读的序列由应用发布（`cogneva_boot_rss_bytes`，每个启动阶段一条），它的规则
# 不在 PrometheusRule 清单里，而在部署配置的进程内 watcher 那一库——所以这里点名规则名，
# 由跑者从 `deploy/assets/files/cogneva.json` 按名字取正文：
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-boot-phase-footprint.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
#
# `rule_files` 这一行由跑的人重写：promtool 只认裸的 `groups:` 文件，不认部署配置。
# 跑者按下面的 `# rule:` 行从 `cogneva.json` 把这几条规则抽到临时文件再改指过去——
# 规则只有一份，测试读的就是发出去的那份。
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: boot_phase_footprint_grew

evaluation_interval: 5m

tests:
  # 一代新生阶段的占用比最近三天的最低值高 10%：响。默认的 1.05 界、默认的 1 GiB 地板、
  # 六天的采样铺满三天——三腿都要成立，这条才该响。
  - interval: 5m
    input_series:
      - series: 'cogneva_boot_rss_bytes{phase="reranker",pod="a"}'
        values: '2000000000x1728'
      - series: 'cogneva_boot_rss_bytes{phase="reranker",pod="b"}'
        values: '_x1440 2200000000x288'
    alert_rule_test:
      - eval_time: 143h55m
        alertname: boot_phase_footprint_grew
        exp_alerts:
          - exp_labels:
              severity: warning
              phase: reranker

  # 同样的两代、同样的大小：比值 1.0，安静。
  - interval: 5m
    input_series:
      - series: 'cogneva_boot_rss_bytes{phase="reranker",pod="a"}'
        values: '2000000000x1728'
      - series: 'cogneva_boot_rss_bytes{phase="reranker",pod="b"}'
        values: '_x1440 2000000000x288'
    alert_rule_test:
      - eval_time: 143h55m
        alertname: boot_phase_footprint_grew
        exp_alerts: []

  # 序列比窗口年轻：比值 1.2 也不许响——三天那句话没有被六天的采样铺满，
  # 这正是「一个刚起的 Pod 凭一条采样证明自己已经持续了三天」那个形状。
  - interval: 5m
    input_series:
      - series: 'cogneva_boot_rss_bytes{phase="reranker",pod="a"}'
        values: '2000000000x576'
      - series: 'cogneva_boot_rss_bytes{phase="reranker",pod="b"}'
        values: '_x288 2400000000x288'
    alert_rule_test:
      - eval_time: 47h55m
        alertname: boot_phase_footprint_grew
        exp_alerts: []

  # 不到默认地板（1 GiB）的阶段：例如 300 MiB 涨到 400 MiB 是 1.33 倍，仍然不归这条规则问。
  - interval: 5m
    input_series:
      - series: 'cogneva_boot_rss_bytes{phase="process-start",pod="a"}'
        values: '314572800x1728'
      - series: 'cogneva_boot_rss_bytes{phase="process-start",pod="b"}'
        values: '_x1440 419430400x288'
    alert_rule_test:
      - eval_time: 143h55m
        alertname: boot_phase_footprint_grew
        exp_alerts: []

  # 两个工作负载发布同一个序列名、同一批阶段名：进程内那条进化 Pod 也会打
  # `plugins-initialized` 与 `serving`，它的 RSS 比应用小两个数量级——夹具里例如取
  # 97 MiB / 254 MiB 对 4.5 GiB。这里应用自己前后两代一样大（例如 4814 MB 对 4814 MB，
  # 比值 1.0），中间那四天只有进化 Pod 在打点。若按下标只按 `phase` 折叠，三天窗口里的
  # 最小值就落到进化 Pod 那一格（例如 102 MB）上，
  # 规则会报「应用涨了 47 倍」——它报的是两个不同进程，不是同一进程的两代。
  # 按 `(phase, job)` 折叠之后，应用只与自己比，安静。
  - interval: 5m
    input_series:
      - series: 'cogneva_boot_rss_bytes{phase="plugins-initialized",pod="evo",job="cogneva-evolution"}'
        values: '102400000x1728'
      - series: 'cogneva_boot_rss_bytes{phase="plugins-initialized",pod="app1",job="cogneva"}'
        values: '4814000000x864'
      - series: 'cogneva_boot_rss_bytes{phase="plugins-initialized",pod="app2",job="cogneva"}'
        values: '_x1440 4814000000x288'
    alert_rule_test:
      - eval_time: 143h55m
        alertname: boot_phase_footprint_grew
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-build-evolution.test.yaml"#,
        contents: r#"# 构建闸（build gate）、构建缓存与进化队列那十五条读数的单测夹具。
#
# build 一族守的是「构建这件事的闸与盘」：宿主读数没发布、闸拒绝得太多、闸没生效、
# 槽被持有太久、预留过期/续约断档、缓存超了上限却没人回收、回收明明在跑。
# 两处形状最容易写错：
#   - `build_gate_not_in_force` 有两腿：最近五分钟里槽数掉到 0，**且**这条读数存在超过
#     五分钟。第三格专门造「刚出现的 0」——删掉第二腿，一个刚启动、还没生效的闸会被判成
#     「掉了」。
#   - `build_gate_host_readings_unpublished` 的四条宿主读数要**同时**在场才算发布：缺一条
#     就说明那一族没在写。第一格四条都在 → 静；第二格一条不给 → 响。
#
# evolution 一族守的是「队列还有没有人在推」：构建失败、学习复现从不爬升、队列没有执行者、
# 执行者不止一个、队列不排空、常驻索引活得比变更还久、变更在飞超预算。
# 其中三条是「A 成立、而 B 没发生」的反事实形状，每条都配了「两半都在」的静格。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-build-evolution.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: build_gate_host_readings_unpublished
# rule: build_gate_refused
# rule: build_gate_not_in_force
# rule: build_gate_slot_held_too_long
# rule: build_gate_reservation_lapsed
# rule: build_gate_reservation_renew_gap
# rule: build_cache_cap_unmet
# rule: build_cache_reclaim_stalled
# rule: build_cache_reclaim_ran
# rule: evolution_build_failed
# rule: evolution_learning_recurrence_never_climbs
# rule: evolution_queue_has_no_executor
# rule: evolution_queue_has_more_than_one_executor
# rule: evolution_queue_not_draining
# rule: evolution_resident_index_outlives_its_changes

evaluation_interval: 1m

tests:
  # 一套健康的构建与进化面：闸开着（两条槽）、四条宿主读数都在发布、拒绝五次（界 12）、
  # 槽只持有十秒（预算六十秒）、没有预留过期、续约断档一分钟、缓存没超、回收没停、
  # 进化没有失败、学习复现只在前两档、队列正好一个执行者、没有积压、常驻索引比变更少、
  # 在飞中。十五条全静。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_gate_ceiling{dir="/work",role="builder",dimension="cpu"}'
        values: '3x60'
      - series: 'cogneva_host_cpu_cores{dir="/work",role="builder"}'
        values: '24x60'
      - series: 'cogneva_host_memory_available_bytes{dir="/work",role="builder"}'
        values: '32000000000x60'
      - series: 'cogneva_host_pressure_avg60{dir="/work",role="builder",resource="cpu"}'
        values: '5x60'
      - series: 'cogneva_host_disk_free_bytes{dir="/work",role="builder"}'
        values: '100000000000x60'
      - series: 'cogneva_build_gate_refused_total{dir="/work",role="builder",reason="busy",asker="main"}'
        values: '0x40 5x20'
      - series: 'cogneva_build_gate_slots{dir="/work",role="builder"}'
        values: '2x60'
      - series: 'cogneva_build_gate_holder_seconds{dir="/work",role="builder",slot="0",what="build"}'
        values: '10x60'
      - series: 'cogneva_build_gate_wait_budget_ms{dir="/work",role="builder"}'
        values: '30000x60'
      - series: 'cogneva_build_gate_reservation_lapsed_total{dir="/work",role="builder",asker="main"}'
        values: '0x60'
      - series: 'cogneva_build_gate_reservation_renew_gap_seconds{dir="/work",role="builder",asker="main"}'
        values: '60x60'
      - series: 'cogneva_build_target_unmet_bytes{dir="/work"}'
        values: '0x60'
      - series: 'cogneva_build_target_over_cap_seconds{dir="/work"}'
        values: '0x60'
      - series: 'cogneva_build_target_scan_interval_seconds{dir="/work"}'
        values: '60x60'
      - series: 'cogneva_build_target_over_cap_total{dir="/work",outcome="reclaimed"}'
        values: '0x60'
      - series: 'cogneva_evolution_build_outcomes_total{intent="fix",outcome="ok"}'
        values: '0x40 1x20'
      - series: 'cogneva_evolution_learning_recurrence_at_threshold_total{gate="hook",recurrence="1"}'
        values: '0x40 5x20'
      - series: 'cogneva_evolution_learning_recurrence_at_threshold_total{gate="hook",recurrence="2"}'
        values: '0x40 5x20'
      - series: 'cogneva_evolution_learning_recurrence_at_threshold_total{gate="hook",recurrence="3"}'
        values: '0x60'
      - series: 'cogneva_evolution_learning_recurrence_at_threshold_total{gate="hook",recurrence="4+"}'
        values: '0x60'
      - series: 'cogneva_evolution_change_queue_owner{dir="/work"}'
        values: '1x60'
      - series: 'cogneva_evolution_change_queue_oldest_seconds{dir="/work"}'
        values: '10x60'
      - series: 'cogneva_evolution_change_queue_poll_interval_seconds{dir="/work"}'
        values: '60x60'
      - series: 'cogneva_evolution_change_queue_pending{dir="/work"}'
        values: '0x60'
      - series: 'cogneva_evolution_resident_results{dir="/work"}'
        values: '5x60'
      - series: 'cogneva_evolution_change_queue_files{dir="/work"}'
        values: '10x60'
      - series: 'cogneva_evolution_change_flight_seconds{dir="/work"}'
        values: '100x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: build_gate_host_readings_unpublished
        exp_alerts: []
      - eval_time: 60m
        alertname: build_gate_refused
        exp_alerts: []
      - eval_time: 60m
        alertname: build_gate_not_in_force
        exp_alerts: []
      - eval_time: 60m
        alertname: build_gate_slot_held_too_long
        exp_alerts: []
      - eval_time: 60m
        alertname: build_gate_reservation_lapsed
        exp_alerts: []
      - eval_time: 60m
        alertname: build_gate_reservation_renew_gap
        exp_alerts: []
      - eval_time: 60m
        alertname: build_cache_cap_unmet
        exp_alerts: []
      - eval_time: 60m
        alertname: build_cache_reclaim_stalled
        exp_alerts: []
      - eval_time: 60m
        alertname: build_cache_reclaim_ran
        exp_alerts: []
      - eval_time: 60m
        alertname: evolution_build_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: evolution_learning_recurrence_never_climbs
        exp_alerts: []
      - eval_time: 60m
        alertname: evolution_queue_has_no_executor
        exp_alerts: []
      - eval_time: 60m
        alertname: evolution_queue_has_more_than_one_executor
        exp_alerts: []
      - eval_time: 60m
        alertname: evolution_queue_not_draining
        exp_alerts: []
      - eval_time: 60m
        alertname: evolution_resident_index_outlives_its_changes
        exp_alerts: []

  # 闸在，但宿主读数一条都没发布：`host_readings_unpublished` 亮。拒绝一小时涨了十三次、
  # 槽在前半小时就掉到 0、槽被持有了一百秒（预算六十）、预留过期、续约断档十六分钟：五条亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_gate_ceiling{dir="/work",role="builder",dimension="cpu"}'
        values: '3x60'
      - series: 'cogneva_build_gate_refused_total{dir="/work",role="builder",reason="busy",asker="main"}'
        values: '0x50 13x10'
      - series: 'cogneva_build_gate_slots{dir="/work",role="builder"}'
        values: '1x30 0x30'
      - series: 'cogneva_build_gate_holder_seconds{dir="/work",role="builder",slot="0",what="build"}'
        values: '100x60'
      - series: 'cogneva_build_gate_wait_budget_ms{dir="/work",role="builder"}'
        values: '30000x60'
      - series: 'cogneva_build_gate_reservation_lapsed_total{dir="/work",role="builder",asker="main"}'
        values: '0x40 1x20'
      - series: 'cogneva_build_gate_reservation_renew_gap_seconds{dir="/work",role="builder",asker="main"}'
        values: '1000x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: build_gate_host_readings_unpublished
        exp_alerts:
          - exp_labels:
              severity: warning
              dir: /work
              role: builder
              dimension: cpu
      - eval_time: 60m
        alertname: build_gate_refused
        exp_alerts:
          - exp_labels:
              severity: warning
              dir: /work
              role: builder
              reason: busy
              asker: main
      - eval_time: 60m
        alertname: build_gate_not_in_force
        exp_alerts:
          - exp_labels:
              severity: warning
              dir: /work
              role: builder
      - eval_time: 60m
        alertname: build_gate_slot_held_too_long
        exp_alerts:
          - exp_labels:
              severity: warning
              dir: /work
              role: builder
              slot: "0"
              what: build
      - eval_time: 60m
        alertname: build_gate_reservation_lapsed
        exp_alerts:
          - exp_labels:
              severity: warning
              dir: /work
              role: builder
              asker: main
      - eval_time: 60m
        alertname: build_gate_reservation_renew_gap
        exp_alerts:
          - exp_labels:
              severity: warning
              dir: /work
              role: builder
              asker: main

  # 槽数是 0，但这条读数只有十分钟历史：它可能是刚启动、还没生效，不是「掉出了生效」。
  # 删掉「读数存在超过五分钟」那一条腿，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_gate_slots{dir="/work",role="builder"}'
        values: '0x5'
    alert_rule_test:
      - eval_time: 4m
        alertname: build_gate_not_in_force
        exp_alerts: []

  # 缓存超了上限十个字节、超上限状态持续了七百秒（扫描间隔六十秒，界三百六十秒）、
  # 而且这一小时里回收跑过一次：三条亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_target_unmet_bytes{dir="/work"}'
        values: '10x60'
      - series: 'cogneva_build_target_over_cap_seconds{dir="/work"}'
        values: '700x60'
      - series: 'cogneva_build_target_scan_interval_seconds{dir="/work"}'
        values: '60x60'
      - series: 'cogneva_build_target_over_cap_total{dir="/work",outcome="reclaimed"}'
        values: '0x40 1x20'
    alert_rule_test:
      - eval_time: 60m
        alertname: build_cache_cap_unmet
        exp_alerts:
          - exp_labels:
              severity: warning
              dir: /work
      - eval_time: 60m
        alertname: build_cache_reclaim_stalled
        exp_alerts:
          - exp_labels:
              severity: warning
              dir: /work
      - eval_time: 60m
        alertname: build_cache_reclaim_ran
        exp_alerts:
          - exp_labels:
              severity: warning
              dir: /work

  # 进化面在说坏消息：一次构建失败、复现只在第一档爬（三档和四档一次都没有）、
  # 队列没有执行者、最老的变更等了七百秒（轮询六十秒）且还剩三个、常驻索引十条而变更只有
  # 五条、在飞九百秒超了六百秒的预算。六条亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_evolution_build_outcomes_total{intent="fix",outcome="failed"}'
        values: '0x400 2x20'
      - series: 'cogneva_evolution_learning_recurrence_at_threshold_total{gate="hook",recurrence="1"}'
        values: '0x400 30x20'
      - series: 'cogneva_evolution_learning_recurrence_at_threshold_total{gate="hook",recurrence="2"}'
        values: '0x400 10x20'
      - series: 'cogneva_evolution_learning_recurrence_at_threshold_total{gate="hook",recurrence="3"}'
        values: '0x420'
      - series: 'cogneva_evolution_learning_recurrence_at_threshold_total{gate="hook",recurrence="4+"}'
        values: '0x420'
      - series: 'cogneva_evolution_change_queue_owner{dir="/work"}'
        values: '1x20 0x400'
      - series: 'cogneva_evolution_change_queue_oldest_seconds{dir="/work"}'
        values: '700x420'
      - series: 'cogneva_evolution_change_queue_poll_interval_seconds{dir="/work"}'
        values: '60x420'
      - series: 'cogneva_evolution_change_queue_pending{dir="/work"}'
        values: '3x420'
      - series: 'cogneva_evolution_resident_results{dir="/work"}'
        values: '10x420'
      - series: 'cogneva_evolution_change_queue_files{dir="/work"}'
        values: '5x420'
      - series: 'cogneva_evolution_change_flight_seconds{dir="/work"}'
        values: '900x420'
    alert_rule_test:
      - eval_time: 420m
        alertname: evolution_build_failed
        exp_alerts:
          - exp_labels:
              severity: warning
              intent: fix
      - eval_time: 420m
        alertname: evolution_learning_recurrence_never_climbs
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 420m
        alertname: evolution_queue_has_no_executor
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 420m
        alertname: evolution_queue_not_draining
        exp_alerts:
          - exp_labels:
              severity: warning
              dir: /work
      - eval_time: 420m
        alertname: evolution_resident_index_outlives_its_changes
        exp_alerts:
          - exp_labels:
              severity: warning
              dir: /work

  # 复现爬到了第三档：不是「从不爬升」。删掉「三档与四档为 0」那一条腿，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_evolution_learning_recurrence_at_threshold_total{gate="hook",recurrence="1"}'
        values: '0x40 30x20'
      - series: 'cogneva_evolution_learning_recurrence_at_threshold_total{gate="hook",recurrence="3"}'
        values: '0x40 5x20'
    alert_rule_test:
      - eval_time: 60m
        alertname: evolution_learning_recurrence_never_climbs
        exp_alerts: []

  # 队列上有两个执行者：`has_more_than_one_executor` 亮（critical），
  # `has_no_executor` 静。这一格守的是两条的形状相同、判词相反。
  - interval: 1m
    input_series:
      - series: 'cogneva_evolution_change_queue_owner{dir="/work"}'
        values: '2x40'
    alert_rule_test:
      - eval_time: 40m
        alertname: evolution_queue_has_more_than_one_executor
        exp_alerts:
          - exp_labels:
              severity: critical
      - eval_time: 40m
        alertname: evolution_queue_has_no_executor
        exp_alerts: []

  # 执行者刚消失十分钟：这条读数只有十分钟历史，还不够判「没人管」。
  # 删掉「读数存在超过十五分钟」那一条腿，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_evolution_change_queue_owner{dir="/work"}'
        values: '0x10'
    alert_rule_test:
      - eval_time: 10m
        alertname: evolution_queue_has_no_executor
        exp_alerts: []

  # 最老的变更等了七百秒，但队列里一个待处理的都没有：不归「不排空」问。
  # 删掉 `pending > 0` 那一条腿，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_evolution_change_queue_oldest_seconds{dir="/work"}'
        values: '700x60'
      - series: 'cogneva_evolution_change_queue_poll_interval_seconds{dir="/work"}'
        values: '60x60'
      - series: 'cogneva_evolution_change_queue_pending{dir="/work"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: evolution_queue_not_draining
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-build-gate-bound.test.yaml"#,
        contents: r#"# 「构建闸门的界在一天里被挪了太多次」那条读数的夹具。
#
# 界是一台机器同时跑几条构建，本来只应该在机器容量变了的时候动——一次构建要几十分钟，
# 容量不会按分钟变。这一条判的是**界被改写的次数**，不是界的大小：界偏紧由紧随其后的
# `build_gate_refused` 与等待读数回答，界在摇摆只有这一条看得见。
#
# 24 次是阀，不是目标：24 小时里一小时一次，比 2026-10-30 前十天的 231-409 次低一个数量级，
# 也高于一台跟着容量走的机器一天该有的几次。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-build-gate-bound.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: build_gate_bound_not_converging

evaluation_interval: 1m

tests:
  # 一小时里界一直是 4：changes 是 0。静。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_gate_slots{dir="host",role="builder"}'
        values: '4x120'
    alert_rule_test:
      - eval_time: 1h
        alertname: build_gate_bound_not_converging
        exp_alerts: []

  # 同一小时里界来回换了 59 次（每分钟一次）：方波，就是 2026-10-30 前十天的现场——
  # 每条在飞的构建都把自己占掉的位置从余量里扣掉，界下来接住它刚给出的那个槽。
  # 59 > 24，亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_gate_slots{dir="host",role="builder"}'
        values: '3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4 3 4'
    alert_rule_test:
      - eval_time: 1h
        alertname: build_gate_bound_not_converging
        exp_alerts:
          - exp_labels:
              severity: warning
              dir: host
              role: builder

  # 界动过，但只有七次（每十分钟一次，跟着一台慢变容量的机器走）：阀之下不判。这一格
  # 保证这条规则不会在「界确实该动」的机器上连响。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_gate_slots{dir="host",role="builder"}'
        values: '4x9 3x10 4x10 3x10 4x10 3x10 4x10 3x10 4x10 3x9'
    alert_rule_test:
      - eval_time: 2h
        alertname: build_gate_bound_not_converging
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-build-gate-io-outside.test.yaml"#,
        contents: r#"# 「盘堵着、而宿主上一台构建都没有」这条读数的夹具。
#
# 这条规则要判的是闸门**什么都没放行**的那段时间：界被 io 钉住、构建全被挡在门外，
# 而把盘压住的是闸门看不见的那些构建。闸门其余每一条读数说的都是它对槽位做了什么
# ——放行了几条、拒了几次、等了多久——没有一条能说出这个情形，因为这里的答案是「没有」，
# 而机器照样在坏。
#
# 五小时（300 秒）是一小时里的阀，不是目标：一次门外构建能把盘压住几十分钟，按第一分钟
# 就亮的话这条规则会变成一盏常亮的灯。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-build-gate-io-outside.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: build_gate_io_stalled_outside

evaluation_interval: 1m

tests:
  # 一小时里累加了 420 秒：盘堵着、没有构建，而且堵了七分钟以上。亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_gate_io_outside_seconds_total{dir="host",role="builder"}'
        values: '0+7x60'
    alert_rule_test:
      - eval_time: 1h
        alertname: build_gate_io_stalled_outside
        exp_alerts:
          - exp_labels:
              severity: warning
              dir: host
              role: builder

  # 同一小时只累加了 180 秒：短暂的一阵，阀之下。不亮——这一格保证这条规则不会在
  # 「偶尔堵一下」的机器上常亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_gate_io_outside_seconds_total{dir="host",role="builder"}'
        values: '0+3x60'
    alert_rule_test:
      - eval_time: 1h
        alertname: build_gate_io_stalled_outside
        exp_alerts: []

  # 计数器停在一千秒上一小时没动：那是**已经过去**的堵，不是这一小时里的。读的是增量，
  # 不是水位——把它读成水位，这条规则会在一次堵之后一直亮着。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_gate_io_outside_seconds_total{dir="host",role="builder"}'
        values: '1000x61'
    alert_rule_test:
      - eval_time: 1h
        alertname: build_gate_io_stalled_outside
        exp_alerts: []

  # 同一份增量长在控制平面的那一条上：它不放行构建，这个数对它没有意义。选择器按
  # role="builder" 取，这一格钉住那个选择器——去掉它，这条规则会在每条控制平面上
  # 读到同一份横轴。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_gate_io_outside_seconds_total{dir="host",role="control-plane"}'
        values: '0+7x60'
    alert_rule_test:
      - eval_time: 1h
        alertname: build_gate_io_stalled_outside
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-capability-verdict.test.yaml"#,
        contents: r#"# 「这条承诺现在成不成立」那一族的单测夹具：红、判不出来、从没判过、一条都没声明。
#
# 这一族读的序列由应用发布（`cogneva_capability_*`，每个能力一条），它的规则不在
# PrometheusRule 清单里，而在部署配置的进程内 watcher 那一库——所以这里点名规则名，
# 由跑者从 `deploy/assets/files/cogneva.json` 按名字取正文：
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-capability-verdict.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
#
# 每条规则要证明的不只是「会响」，还有它该安静的那几格：
#   - `capability_verdict_red` 只认判词 1；判词 0（成立）与 3（判不出来）都不归它问，
#     3 有自己那条规则，因为两边第一步处置不同。
#   - `capability_cannot_be_judged` 叠两小时：新装的部署在第一格窗口定案前本来就没有
#     可判的东西；一小时时它必须还只是 pending。
#   - `capability_never_judged` 只认 `measured=0`：判过一轮就是 1，判词是什么都不影响它。
#   - `capability_none_declared` 认的是账本恒发的那一格为 0。它是这一族唯一在「什么都
#     没有」时还存在的那条序列——其余序列连声明都不存在时一起消失，而消失读起来与安静
#     一模一样。
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: capability_verdict_red
# rule: capability_cannot_be_judged
# rule: capability_never_judged
# rule: capability_none_declared
# rule: capability_judgement_overdue

evaluation_interval: 1m

tests:
  # 判过、结论是红：红档立刻响（不叠保持时长），其余三条静。
  - interval: 1m
    input_series:
      - series: 'cogneva_capability_declared'
        values: '1x30'
      - series: 'cogneva_capability_measured{capability="spend_verdict_current"}'
        values: '1x30'
      - series: 'cogneva_capability_verdict{capability="spend_verdict_current"}'
        values: '1x30'
    alert_rule_test:
      - eval_time: 5m
        alertname: capability_verdict_red
        exp_alerts:
          - exp_labels:
              severity: warning
              capability: spend_verdict_current
      - eval_time: 5m
        alertname: capability_cannot_be_judged
        exp_alerts: []
      - eval_time: 5m
        alertname: capability_never_judged
        exp_alerts: []
      - eval_time: 5m
        alertname: capability_none_declared
        exp_alerts: []

  # 判过、结论是成立：四条全静。一个健康的面不该有任何一条规则亮着。
  - interval: 1m
    input_series:
      - series: 'cogneva_capability_declared'
        values: '1x30'
      - series: 'cogneva_capability_measured{capability="spend_verdict_current"}'
        values: '1x30'
      - series: 'cogneva_capability_verdict{capability="spend_verdict_current"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 5m
        alertname: capability_verdict_red
        exp_alerts: []
      - eval_time: 5m
        alertname: capability_cannot_be_judged
        exp_alerts: []
      - eval_time: 5m
        alertname: capability_never_judged
        exp_alerts: []
      - eval_time: 5m
        alertname: capability_none_declared
        exp_alerts: []

  # 判不出来（3）：一小时时还只是 pending（新部署的同一种形状先被这一段时间放过），
  # 两小时零一分才响；红档在这两格都不许亮——「读不到」不是「不成立」。
  - interval: 1m
    input_series:
      - series: 'cogneva_capability_declared'
        values: '1x200'
      - series: 'cogneva_capability_measured{capability="spend_verdict_current"}'
        values: '1x200'
      - series: 'cogneva_capability_verdict{capability="spend_verdict_current"}'
        values: '3x200'
    alert_rule_test:
      - eval_time: 60m
        alertname: capability_cannot_be_judged
        exp_alerts: []
      - eval_time: 60m
        alertname: capability_verdict_red
        exp_alerts: []
      - eval_time: 130m
        alertname: capability_cannot_be_judged
        exp_alerts:
          - exp_labels:
              severity: warning
              capability: spend_verdict_current
      - eval_time: 130m
        alertname: capability_verdict_red
        exp_alerts: []

  # 声明了、从没判过：`measured` 停在 0。十五分钟之内不响（判定循环启动后立刻跑第一轮），
  # 二十分钟时响——说的不是「结果是 0」，是「没有人看过」。
  - interval: 1m
    input_series:
      - series: 'cogneva_capability_declared'
        values: '1x30'
      - series: 'cogneva_capability_measured{capability="spend_verdict_current"}'
        values: '0x30'
    alert_rule_test:
      - eval_time: 10m
        alertname: capability_never_judged
        exp_alerts: []
      - eval_time: 20m
        alertname: capability_never_judged
        exp_alerts:
          - exp_labels:
              severity: warning
              capability: spend_verdict_current
      - eval_time: 20m
        alertname: capability_verdict_red
        exp_alerts: []

  # 判词比自己的节拍旧了两倍：循环活着、判词不动。界是两条读数算出来的——年龄减两倍
  # 节拍——所以这里同时给 cadence 那一格。一小时节拍下两倍的界是 120 分钟：73 分钟时
  # 静（还没到），125 分钟时响（过界并且已经压过十分钟的保持时长）。
  - interval: 1m
    input_series:
      - series: 'cogneva_capability_declared'
        values: '1x200'
      - series: 'cogneva_capability_measured{capability="spend_verdict_current"}'
        values: '1x200'
      - series: 'cogneva_capability_verdict{capability="spend_verdict_current"}'
        values: '0x200'
      - series: 'cogneva_capability_verdict_age_seconds{capability="spend_verdict_current"}'
        values: '4380x60 7500x140'
      - series: 'cogneva_capability_cadence_seconds{capability="spend_verdict_current"}'
        values: '3600x200'
    alert_rule_test:
      # 73 分钟的年龄对两小时（7200 秒）的界：静。
      - eval_time: 30m
        alertname: capability_judgement_overdue
        exp_alerts: []
      # 125 分钟的年龄：过了界十分钟以上，响。
      - eval_time: 130m
        alertname: capability_judgement_overdue
        exp_alerts:
          - exp_labels:
              severity: warning
              capability: spend_verdict_current
      # 判词本身是 0（成立）：别的三条在这两格里都不许亮。
      - eval_time: 130m
        alertname: capability_verdict_red
        exp_alerts: []
      - eval_time: 130m
        alertname: capability_never_judged
        exp_alerts: []

  # 更旧的那个形状：连 `cogneva_capability_declared` 都不发布了（账本没接上，或者
  # 进程还是旧镜像）。`or absent(...)` 让它与「声明为零」报同一句，而不是一起消失。
  - interval: 1m
    input_series:
      - series: 'cogneva_capability_measured{capability="spend_verdict_current"}'
        values: '1x30'
    alert_rule_test:
      - eval_time: 20m
        alertname: capability_none_declared
        exp_alerts:
          - exp_labels:
              severity: warning

  # 账本在、一条声明都没有：其余序列一起消失，只有这一格还说得出来。十分钟不响，
  # 二十分钟响。
  - interval: 1m
    input_series:
      - series: 'cogneva_capability_declared'
        values: '0x30'
    alert_rule_test:
      - eval_time: 10m
        alertname: capability_none_declared
        exp_alerts: []
      - eval_time: 20m
        alertname: capability_none_declared
        exp_alerts:
          - exp_labels:
              severity: warning
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-change-ledger-in-effect.test.yaml"#,
        contents: r#"# 变更账的「落地≠生效」两格：已落行还等多久没跑，以及这一读能不能取到。
#
# 形状与各自的腿：
#   - `change_landed_but_not_running` 是「账说还在等」（state=waiting 为 1）and「最老的
#     等待已经越过一个钟头」：两条腿各有一格静格——第一格把等待清零（shipped），第二格把
#     年龄压回 0。删掉任何一条腿，那一格就会响。
#   - `change_ledger_in_effect_unmeasured` 只判「这一读没取到」这一格为 1。它的静格是
#     shipped 与 waiting 各一格：两者都没有「读不到」，而读不到被写成 0 的规则会在这里静默。
#
#   第三格是这两条规则分开写的理由：一次取不到的 pass 年龄是 0，所以它不会响第一条。
#   把两件事并成一条规则时，取不到与「都跑上了」在读数上就分不开了。
#
#   第四条腿是写者：两个族都由共享表服务，写者停了它不会缺席，只会把最后一笔值永久送出
#   去。所以每条规则都要求 `_observed_timestamp_seconds` 还在动，最后一格把那条钟停住，
#   让「等了一小时」与「这一读取不到」都不再响——一条靠冻结样本点亮的规则没有任何修法能
#   熄灭它。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-change-ledger-in-effect.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: change_landed_but_not_running
# rule: change_ledger_in_effect_unmeasured

evaluation_interval: 1m

tests:
  # 一切正常：跑的镜像里有全部已落行（shipped=1），最老的等待是 0。两条都静。
  - interval: 1m
    input_series:
      - series: 'cogneva_change_ledger_in_effect{state="waiting"}'
        values: '0x60'
      - series: 'cogneva_change_ledger_in_effect{state="shipped"}'
        values: '1x60'
      - series: 'cogneva_change_ledger_in_effect{state="unmeasured"}'
        values: '0x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="waiting"}'
        values: '1200x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="shipped"}'
        values: '1200x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="unmeasured"}'
        values: '1200x60'
      - series: 'cogneva_change_ledger_out_of_effect_oldest_seconds'
        values: '0x60'
      - series: 'cogneva_change_ledger_out_of_effect_oldest_seconds_observed_timestamp_seconds'
        values: '1200x60'
    alert_rule_test:
      - eval_time: 20m
        alertname: change_landed_but_not_running
        exp_alerts: []
      - eval_time: 20m
        alertname: change_ledger_in_effect_unmeasured
        exp_alerts: []

  # 落地了但没跑：最老的一条等了一个多小时（4000 秒），账说它还在等。第一条响，
  # 第二条不响——这一读是取到了的。
  - interval: 1m
    input_series:
      - series: 'cogneva_change_ledger_in_effect{state="waiting"}'
        values: '1x60'
      - series: 'cogneva_change_ledger_in_effect{state="shipped"}'
        values: '0x60'
      - series: 'cogneva_change_ledger_in_effect{state="unmeasured"}'
        values: '0x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="waiting"}'
        values: '1200x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="shipped"}'
        values: '1200x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="unmeasured"}'
        values: '1200x60'
      - series: 'cogneva_change_ledger_out_of_effect_oldest_seconds'
        values: '4000x60'
      - series: 'cogneva_change_ledger_out_of_effect_oldest_seconds_observed_timestamp_seconds'
        values: '1200x60'
    alert_rule_test:
      - eval_time: 20m
        alertname: change_landed_but_not_running
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 20m
        alertname: change_ledger_in_effect_unmeasured
        exp_alerts: []

  # 取不到：线上 rev 读不出来，年龄是 0。第二条响，第一条不响——一个看不见的 rollout
  # 不许被读成「等得不耐烦」，也不许被读成「跑上了」。
  - interval: 1m
    input_series:
      - series: 'cogneva_change_ledger_in_effect{state="waiting"}'
        values: '0x60'
      - series: 'cogneva_change_ledger_in_effect{state="shipped"}'
        values: '0x60'
      - series: 'cogneva_change_ledger_in_effect{state="unmeasured"}'
        values: '1x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="waiting"}'
        values: '1200x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="shipped"}'
        values: '1200x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="unmeasured"}'
        values: '1200x60'
      - series: 'cogneva_change_ledger_out_of_effect_oldest_seconds'
        values: '0x60'
      - series: 'cogneva_change_ledger_out_of_effect_oldest_seconds_observed_timestamp_seconds'
        values: '1200x60'
    alert_rule_test:
      - eval_time: 20m
        alertname: change_landed_but_not_running
        exp_alerts: []
      - eval_time: 20m
        alertname: change_ledger_in_effect_unmeasured
        exp_alerts:
          - exp_labels:
              severity: warning
              state: unmeasured

  # 等待的年龄还在一小时以内：账说在等，但没越过界。第一条静——这是普通的一轮 CI 加
  # 一次滚动更新，不是停住的 rollout。
  - interval: 1m
    input_series:
      - series: 'cogneva_change_ledger_in_effect{state="waiting"}'
        values: '1x60'
      - series: 'cogneva_change_ledger_in_effect{state="shipped"}'
        values: '0x60'
      - series: 'cogneva_change_ledger_in_effect{state="unmeasured"}'
        values: '0x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="waiting"}'
        values: '1200x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="shipped"}'
        values: '1200x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="unmeasured"}'
        values: '1200x60'
      - series: 'cogneva_change_ledger_out_of_effect_oldest_seconds'
        values: '900x60'
      - series: 'cogneva_change_ledger_out_of_effect_oldest_seconds_observed_timestamp_seconds'
        values: '1200x60'
    alert_rule_test:
      - eval_time: 20m
        alertname: change_landed_but_not_running
        exp_alerts: []
      - eval_time: 20m
        alertname: change_ledger_in_effect_unmeasured
        exp_alerts: []

  # 写者停了：读数还是「等了一小时」与「取不到」，但两条伴生钟都不再动。两条规则都静——
  # 共享表会永远把最后一笔值送出去，靠一个冻结的样本点亮的规则没有修法能熄灭它。那一格
  # 该响的是写者本身（`background_loop_stalled` 与 `cogneva_loop_tick_age_seconds`）。
  - interval: 1m
    input_series:
      - series: 'cogneva_change_ledger_in_effect{state="waiting"}'
        values: '1x60'
      - series: 'cogneva_change_ledger_in_effect{state="shipped"}'
        values: '0x60'
      - series: 'cogneva_change_ledger_in_effect{state="unmeasured"}'
        values: '0x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="waiting"}'
        values: '0x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="shipped"}'
        values: '0x60'
      - series: 'cogneva_change_ledger_in_effect_observed_timestamp_seconds{state="unmeasured"}'
        values: '0x60'
      - series: 'cogneva_change_ledger_out_of_effect_oldest_seconds'
        values: '4000x60'
      - series: 'cogneva_change_ledger_out_of_effect_oldest_seconds_observed_timestamp_seconds'
        values: '0x60'
    alert_rule_test:
      - eval_time: 40m
        alertname: change_landed_but_not_running
        exp_alerts: []
      - eval_time: 40m
        alertname: change_ledger_in_effect_unmeasured
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-change-ledger-measure.test.yaml"#,
        contents: r#"# 变更账「量不下去」那一格的规则夹具：一整个批量的行新进入不可测集就响，零星的进入不响。
#
# 计数的是**进入**而不是占用：一个 pass 会把已知不可测的行按重试窗口再问一遍，所以
# `{reason}` 的累计量涨的是「这一轮有多少行变成量不下去」，与「现在有多少行量不下去」
# 是两件事。界 200 来自 `MEASUREMENTS_PER_PASS`——一个 pass 最多判 200 行，一窗里新进入
# 一整批说明「看这棵树」这件事本身坏了，而不是某几行的路径这一版没有。
#
# 两格：
#   - 第一格：30 分钟内同一种 reason 的累计从 0 跳到 200（一整批），响。
#   - 第二格：同一个形状，但半小时里只进了 1 行，静——树在动的时候几行问不到是常态。
#
#   第三格不在这份夹具里，但同样要看得见：写者停住时 `increase()` 归零，这条规则是静的
#   不是常亮的。写者的死活由读时间戳的那一族规则管（`change_landed_but_not_running`），
#   两种语义不并进一条——一条靠冻结样本点亮的规则没有修法能熄灭它。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-change-ledger-measure.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: change_ledger_measure_blind

evaluation_interval: 1m

tests:
  # 一整批进入：五分钟后累计跳 200，此后持平。30 分钟窗口里的 increase 是一整批，响。
  - interval: 1m
    input_series:
      - series: 'cogneva_change_ledger_measure_unsettled_total{reason="git_failed",half="outstanding"}'
        values: '0x5 200x55'
      - series: 'cogneva_change_ledger_measure_unsettled_total{reason="scope_absent_in_revision",half="outstanding"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 20m
        alertname: change_ledger_measure_blind
        exp_alerts:
          - exp_labels:
              severity: warning
              reason: git_failed

  # 零星进入：半小时里只有一行变成量不下去。静——这是树在动，不是看的能力坏了。
  - interval: 1m
    input_series:
      - series: 'cogneva_change_ledger_measure_unsettled_total{reason="scope_absent_in_revision",half="outstanding"}'
        values: '0x5 1x55'
    alert_rule_test:
      - eval_time: 20m
        alertname: change_ledger_measure_blind
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-change-ledger-remeasure.test.yaml"#,
        contents: r#"# 重测收件台卡没卡：最老的一条请求等了多久，以及这一读能不能取到。
#
# 形状与四格：
#   - 队列空（年龄 0）：静。这是常态——写者每拍折整个队列，折完就是 0。
#   - 越过半钟头（年龄 4000、伴生钟还在动）：响。一拍折不完是慢，六拍折不完是没折。
#   - 界内（年龄 1200）：静。5 分钟一拍，请求排队等下一拍是正常的。
#   - 写者停了（年龄 4000，但 `_observed_timestamp_seconds` 不再动）：静。共享表会把
#     最后一笔值永远送出去，靠冻结样本点亮的规则没有修法能熄灭它；该响的是写者本身
#     （`cogneva_loop_tick_age_seconds` 那条）。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-change-ledger-remeasure.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: change_ledger_remeasure_stuck

evaluation_interval: 1m

tests:
  # 队列空了：年龄写回 0。静。
  - interval: 1m
    input_series:
      - series: 'cogneva_change_ledger_remeasure_oldest_seconds'
        values: '0x60'
      - series: 'cogneva_change_ledger_remeasure_oldest_seconds_observed_timestamp_seconds'
        values: '1200x60'
    alert_rule_test:
      - eval_time: 20m
        alertname: change_ledger_remeasure_stuck
        exp_alerts: []

  # 最老的一条等了四千秒，写者还在打点：写者活着、请求却没人折。响。
  - interval: 1m
    input_series:
      - series: 'cogneva_change_ledger_remeasure_oldest_seconds'
        values: '4000x60'
      - series: 'cogneva_change_ledger_remeasure_oldest_seconds_observed_timestamp_seconds'
        values: '1200x60'
    alert_rule_test:
      - eval_time: 20m
        alertname: change_ledger_remeasure_stuck
        exp_alerts:
          - exp_labels:
              severity: warning

  # 等了二十分钟，还在几拍之内：静。排到下一拍是这一格的常态。
  - interval: 1m
    input_series:
      - series: 'cogneva_change_ledger_remeasure_oldest_seconds'
        values: '1200x60'
      - series: 'cogneva_change_ledger_remeasure_oldest_seconds_observed_timestamp_seconds'
        values: '1200x60'
    alert_rule_test:
      - eval_time: 20m
        alertname: change_ledger_remeasure_stuck
        exp_alerts: []

  # 写者停了：年龄还停在四千秒，但伴生钟不再动。静——这一格不该由一条冻结的样本点亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_change_ledger_remeasure_oldest_seconds'
        values: '4000x60'
      - series: 'cogneva_change_ledger_remeasure_oldest_seconds_observed_timestamp_seconds'
        values: '0x60'
    alert_rule_test:
      - eval_time: 40m
        alertname: change_ledger_remeasure_stuck
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-checkpoint-cap.test.yaml"#,
        contents: r#"# 续跑点存储（`cog_snapshots`）容量那三条规则的单测夹具。
#
# 三条各证一次「会响」，也各证一次「只在它该响的时候响」：
#
#   * `checkpoint_store_over_capacity` 读的是「任务板指针与读窗口把预算顶住了」这个
#     判决，不是比值。第二格让它响；第一格给同样的行数但地板没顶住——清理跟得上。
#   * `checkpoint_store_unpruned` 读的是「半小时里最低也没回到预算附近」。第四格让行数
#     只在 30 分钟内超出、之前没有历史，证明「一小时里的点必须比半小时里多」那条腿会
#     拦住一个比窗口还年轻的过程；第五格把行数放在预算上方但不到 5%，证明阈值那条腿
#     不是「超了就响」；第三格把三条读数的时间戳全部钉在 0，证明三条的新鲜度腿各自都在
#     起作用——删掉那半，这一格会响三条。
#   * `checkpoint_store_sweep_failed` 与另两条日志的同名规则同形：写的是「这一趟没跑完」，
#     读数冻结时另外两条读到的是旧值。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-checkpoint-cap.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: checkpoint_store_over_capacity
# rule: checkpoint_store_unpruned
# rule: checkpoint_store_sweep_failed

evaluation_interval: 1m

tests:
  # 一切正常：表在预算内、地板没顶住、每一趟都跑完了。三条全静。
  - interval: 1m
    input_series:
      - series: 'cogneva_checkpoints_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '20000x60'
      - series: 'cogneva_checkpoints_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_checkpoints_budget_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '40000x60'
      - series: 'cogneva_checkpoints_over_capacity{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_checkpoints_over_capacity_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_checkpoint_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_checkpoint_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: checkpoint_store_over_capacity
        exp_alerts: []
      - eval_time: 60m
        alertname: checkpoint_store_unpruned
        exp_alerts: []
      - eval_time: 60m
        alertname: checkpoint_store_sweep_failed
        exp_alerts: []

  # 坏消息：表 5 万行而预算 4 万、任务板指针顶住了预算、某一趟没跑完。三条全响。
  - interval: 1m
    input_series:
      - series: 'cogneva_checkpoints_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '50000x60'
      - series: 'cogneva_checkpoints_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_checkpoints_budget_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '40000x60'
      - series: 'cogneva_checkpoints_over_capacity{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1x60'
      - series: 'cogneva_checkpoints_over_capacity_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_checkpoint_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1x60'
      - series: 'cogneva_checkpoint_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      # `deployment` 留在告警标签上：三条都用 `without (pod, container, instance)`
      # 把进程维度的标签收掉，只有部署维度是「这是哪一本账」的身份。
      - eval_time: 60m
        alertname: checkpoint_store_over_capacity
        exp_alerts:
          - exp_labels:
              deployment: cogneva
              severity: warning
      - eval_time: 60m
        alertname: checkpoint_store_unpruned
        exp_alerts:
          - exp_labels:
              deployment: cogneva
              severity: warning
      - eval_time: 60m
        alertname: checkpoint_store_sweep_failed
        exp_alerts:
          - exp_labels:
              deployment: cogneva
              severity: warning

  # 同样的坏消息，但三条读数的时间戳都停在 0：现在是涨是跌不知道。
  # 删掉任何一条的新鲜度腿，这一格会响那一条。
  - interval: 1m
    input_series:
      - series: 'cogneva_checkpoints_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '50000x60'
      - series: 'cogneva_checkpoints_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_checkpoints_budget_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '40000x60'
      - series: 'cogneva_checkpoints_over_capacity{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1x60'
      - series: 'cogneva_checkpoints_over_capacity_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_checkpoint_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1x60'
      - series: 'cogneva_checkpoint_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: checkpoint_store_over_capacity
        exp_alerts: []
      - eval_time: 60m
        alertname: checkpoint_store_unpruned
        exp_alerts: []
      - eval_time: 60m
        alertname: checkpoint_store_sweep_failed
        exp_alerts: []

  # 表超出预算，但这条读数二十分钟前才开始报：比窗口还年轻的过程不能拿第一格
  # 凑出「半小时」的结论。删掉「一小时里的点比半小时里的多」那条腿，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_checkpoints_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '_x40 50000x20'
      - series: 'cogneva_checkpoints_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_checkpoints_budget_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '40000x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: checkpoint_store_unpruned
        exp_alerts: []

  # 41000 行是超出预算，但阈值是预算上方 5%：42000 才响。
  # 删掉阈值那条腿、只判「超过预算」，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_checkpoints_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '41000x60'
      - series: 'cogneva_checkpoints_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_checkpoints_budget_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '40000x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: checkpoint_store_unpruned
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-claim-memory.test.yaml"#,
        contents: r#"# 数据卷（claim）与记忆面那十五条读数的单测夹具。
#
# claim 一族守的是「卷上的数据与账上对得上」：填充率过九成但没满、有目录没卷认领、
# 卷已释放却还被引用、扫描停了/没扫全、有节点从不汇报。两处形状最容易写错：
#   - `claim_fill_level_high` 带一条**上界腿**（比例必须 < 1.0）：满了归另一条规则，
#     这一条只管「快满但还没满」。第三格把比例正好做成 1.0——删掉上界腿它就会响。
#   - `claim_directory_without_a_claim` 的判据是「非空即响」：三个 `unless` 各自挡掉
#     一种「其实有人认领」的情形。第五格用「PV 的 claimRef 指向它」把第二腿证一遍。
#
# memory 一族守的是「收进来的东西有没有被处理掉」：衰减全失败、原始积压老化而重驱不动、
# 抽取扫描失败、写进死信、schema 修复全失败、schema 孤儿修不了、总线认领全失败、
# 某个后端操作从没成功过。八条里有五条是「A 在涨、B 没涨」的**反事实**形状，
# 每条都配了「两半都在」的静格：把 `unless` 删掉，那一格会亮。
#
# `memory_backend_operation_never_succeeds` 还带一条**覆盖腿**：包络读法（窗口内领先值的
# 高低差）只在窗口真的被观测过时才说明问题，历史比窗口短时差也是 0，规则会把这个洞读成
# 「没有增长」。所以它的两格分开：一格 13 小时、覆盖腿成立（响），一格 60 分钟、覆盖腿
# 不成立（静）——后者正是这条腿的反例，删掉覆盖腿它就会亮。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-claim-memory.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: claim_fill_level_high
# rule: claim_usage_unmeasured
# rule: claim_directory_without_a_claim
# rule: claim_held_by_a_released_volume
# rule: claim_scan_stale
# rule: claim_scan_incomplete
# rule: claim_store_node_unreported
# rule: memory_decay_passes_all_failed
# rule: memory_raw_backlog_aged_out
# rule: memory_unextracted_scan_failed
# rule: memory_discarded_to_dead_letter
# rule: memory_schema_repair_passes_all_failed
# rule: memory_schema_orphans_unrepairable
# rule: memory_bus_claim_rounds_all_failed
# rule: memory_backend_operation_never_succeeds

evaluation_interval: 1m

tests:
  # 一套健康的卷与记忆面：卷用了 50%、有对应的 PVC 对象、PV 认领的是同一个 claim 且状态
  # 正常、扫描一分钟前刚跑过且十个目录全读到、节点只有一个且汇报了；衰减有成功、
  # 没有积压老化、扫描没失败、没写死信、schema 修复有成功、没有孤儿、总线认领有成功、
  # 后端操作的错误率低于总操作数。十五条全静。
  - interval: 1m
    input_series:
      - series: 'cogneva_data_volume_used_bytes{namespace="cogneva",persistentvolumeclaim="data"}'
        values: '50x60'
      - series: 'kube_persistentvolumeclaim_resource_requests_storage_bytes{namespace="cogneva",persistentvolumeclaim="data"}'
        values: '100x60'
      - series: 'kube_persistentvolumeclaim_info{namespace="cogneva",persistentvolumeclaim="data",storageclass="local-path"}'
        values: '1x60'
      - series: 'kube_persistentvolumeclaim_status_phase{namespace="cogneva",persistentvolumeclaim="data",phase="Bound"}'
        values: '1x60'
      - series: 'kube_persistentvolume_claim_ref{persistentvolume="pv1",name="data",claim_namespace="cogneva"}'
        values: '1x60'
      - series: 'kube_persistentvolume_status_phase{persistentvolume="pv1",phase="Bound"}'
        values: '1x60'
      - series: 'cogneva_claim_scan_age_seconds{node="n1"}'
        values: '60x60'
      - series: 'cogneva_claim_scan_dirs{node="n1"}'
        values: '10x60'
      - series: 'cogneva_claim_scan_readable{node="n1"}'
        values: '10x60'
      - series: 'kube_node_info{node="n1"}'
        values: '1x60'
      - series: 'cogneva_memory_decay_total{outcome="failed"}'
        values: '0x40 1x20'
      - series: 'cogneva_memory_decay_total{outcome="ok"}'
        values: '0x40 1x20'
      - series: 'memory_unextracted_raw_aged_out'
        values: '0x60'
      - series: 'memory_unextracted_raw_aged_out_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'memory_unextracted_scan_failed'
        values: '0x60'
      - series: 'memory_unextracted_scan_failed_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'memory_operations_total{operation="dlq_written"}'
        values: '0x60'
      - series: 'cogneva_memory_schema_repair_total{outcome="failed"}'
        values: '0x40 1x20'
      - series: 'cogneva_memory_schema_repair_total{outcome="ok"}'
        values: '0x40 1x20'
      - series: 'cogneva_memory_schema_repair_total{outcome="unrepairable"}'
        values: '0x60'
      - series: 'memory_operations_total{operation="bus_claim_failed"}'
        values: '0x60'
      - series: 'memory_operations_total{operation="bus_claim"}'
        values: '0x55 1x5'
      - series: 'memory_operation_errors_total{operation="fetch"}'
        values: '0x40 1x20'
      - series: 'memory_operations_total{operation="fetch"}'
        values: '0x40 2x20'
    alert_rule_test:
      - eval_time: 60m
        alertname: claim_fill_level_high
        exp_alerts: []
      - eval_time: 60m
        alertname: claim_usage_unmeasured
        exp_alerts: []
      - eval_time: 60m
        alertname: claim_directory_without_a_claim
        exp_alerts: []
      - eval_time: 60m
        alertname: claim_held_by_a_released_volume
        exp_alerts: []
      - eval_time: 60m
        alertname: claim_scan_stale
        exp_alerts: []
      - eval_time: 60m
        alertname: claim_scan_incomplete
        exp_alerts: []
      - eval_time: 60m
        alertname: claim_store_node_unreported
        exp_alerts: []
      - eval_time: 60m
        alertname: memory_decay_passes_all_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: memory_raw_backlog_aged_out
        exp_alerts: []
      - eval_time: 60m
        alertname: memory_unextracted_scan_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: memory_discarded_to_dead_letter
        exp_alerts: []
      - eval_time: 60m
        alertname: memory_schema_repair_passes_all_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: memory_schema_orphans_unrepairable
        exp_alerts: []
      - eval_time: 60m
        alertname: memory_bus_claim_rounds_all_failed
        exp_alerts: []

  # 卷用了 95%、申请 100：过九成但还没满，`fill_level_high` 亮，标签带着卷的身份。
  - interval: 1m
    input_series:
      - series: 'cogneva_data_volume_used_bytes{namespace="cogneva",persistentvolumeclaim="data"}'
        values: '95x60'
      - series: 'kube_persistentvolumeclaim_resource_requests_storage_bytes{namespace="cogneva",persistentvolumeclaim="data"}'
        values: '100x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: claim_fill_level_high
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
              persistentvolumeclaim: data

  # 同样的 100/100：比例正好 1.0，满了不归这条规则问——它在等另一条（扩容或清理）。
  # 删掉 `< 1.0` 那条上界腿，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_data_volume_used_bytes{namespace="cogneva",persistentvolumeclaim="data"}'
        values: '100x60'
      - series: 'kube_persistentvolumeclaim_resource_requests_storage_bytes{namespace="cogneva",persistentvolumeclaim="data"}'
        values: '100x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: claim_fill_level_high
        exp_alerts: []

  # 一个 Bound 的 local-path 卷没有用量读数（`usage_unmeasured` 亮），同时有一个目录有
  # 用量、却没有任何 PVC 对象认领它（`directory_without_a_claim` 亮）。两条的方向相反：
  # 一条是「账上有卷、读数里没有」，一条是「读数里有目录、账上没有」。
  - interval: 1m
    input_series:
      - series: 'kube_persistentvolumeclaim_info{namespace="cogneva",persistentvolumeclaim="data",storageclass="local-path"}'
        values: '1x60'
      - series: 'kube_persistentvolumeclaim_status_phase{namespace="cogneva",persistentvolumeclaim="data",phase="Bound"}'
        values: '1x60'
      - series: 'cogneva_data_volume_used_bytes{namespace="cogneva",persistentvolumeclaim="orphan"}'
        values: '10x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: claim_usage_unmeasured
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: claim_directory_without_a_claim
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
              persistentvolumeclaim: orphan

  # 一个没有 PVC 对象的目录，被一块已释放的 PV 认领着：`held_by_a_released_volume` 亮，
  # 标签带 PV 与它的相位。同一格里 `directory_without_a_claim` 静——第二腿（PV 的
  # claimRef 指向它）把它挡掉了。删掉那条腿，这一格会响第二条。
  - interval: 1m
    input_series:
      - series: 'cogneva_data_volume_used_bytes{namespace="cogneva",persistentvolumeclaim="data"}'
        values: '10x60'
      - series: 'kube_persistentvolume_claim_ref{persistentvolume="pv1",name="data",claim_namespace="cogneva"}'
        values: '1x60'
      - series: 'kube_persistentvolume_status_phase{persistentvolume="pv1",phase="Released"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: claim_held_by_a_released_volume
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
              persistentvolumeclaim: data
              persistentvolume: pv1
              phase: Released
      - eval_time: 60m
        alertname: claim_directory_without_a_claim
        exp_alerts: []

  # 扫描十六分钟没跑了、十个目录只读到八个、集群里有两个节点但只有 n1 汇报过：三条亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_claim_scan_age_seconds{node="n1"}'
        values: '1000x60'
      - series: 'cogneva_claim_scan_dirs{node="n1"}'
        values: '10x60'
      - series: 'cogneva_claim_scan_readable{node="n1"}'
        values: '8x60'
      - series: 'kube_node_info{node="n1"}'
        values: '1x60'
      - series: 'kube_node_info{node="n2"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: claim_scan_stale
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
      - eval_time: 60m
        alertname: claim_scan_incomplete
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
      - eval_time: 60m
        alertname: claim_store_node_unreported
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n2

  # 记忆面七条**全部**在说坏消息：衰减只有失败、原始积压老化而重驱一次没跑、抽取扫描失败、
  # 死信写了、schema 修复只有失败、孤儿修不了、总线认领只有失败。七条全亮。第八条
  # （`memory_backend_operation_never_succeeds`）要窗口长过它的 6h，单独两格。
  # 注意「重驱」「总线认领成功」这两条读数必须**存在且为 0**：反事实那一半是空的时，
  # 整个乘积也是空的——规则宁可不响，也不拿「没读数」当「没有成功」。
  - interval: 1m
    input_series:
      - series: 'cogneva_memory_decay_total{outcome="failed"}'
        values: '0x40 2x20'
      - series: 'memory_unextracted_raw_aged_out'
        values: '5x60'
      - series: 'memory_unextracted_raw_aged_out_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'memory_operations_total{operation="aged_out_redrive"}'
        values: '0x60'
      - series: 'memory_unextracted_scan_failed'
        values: '1x60'
      - series: 'memory_unextracted_scan_failed_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'memory_operations_total{operation="dlq_written"}'
        values: '0x40 1x20'
      - series: 'cogneva_memory_schema_repair_total{outcome="failed"}'
        values: '0x40 2x20'
      - series: 'cogneva_memory_schema_repair_total{outcome="unrepairable"}'
        values: '0x60'
      - series: 'memory_operations_total{operation="bus_claim_failed"}'
        values: '0x56 1x4'
    alert_rule_test:
      - eval_time: 60m
        alertname: memory_decay_passes_all_failed
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: failed
      - eval_time: 60m
        alertname: memory_raw_backlog_aged_out
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: memory_unextracted_scan_failed
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: memory_discarded_to_dead_letter
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: memory_schema_repair_passes_all_failed
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: failed
      - eval_time: 60m
        alertname: memory_bus_claim_rounds_all_failed
        exp_alerts:
          - exp_labels:
              severity: warning
              operation: bus_claim_failed

  # schema 修复里既有失败、也有「修不了」的孤儿：`orphans_unrepairable` 亮；而
  # `repair_passes_all_failed` 静——「修不了」算在「非失败」那一半里，所以这一轮不是全失败。
  # 这一格守的是 `outcome!="failed"` 那条腿：把它删掉，第二条会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_memory_schema_repair_total{outcome="failed"}'
        values: '0x40 2x20'
      - series: 'cogneva_memory_schema_repair_total{outcome="unrepairable"}'
        values: '0x40 1x20'
    alert_rule_test:
      - eval_time: 60m
        alertname: memory_schema_orphans_unrepairable
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: unrepairable
      - eval_time: 60m
        alertname: memory_schema_repair_passes_all_failed
        exp_alerts: []

  # 总线认领这一小时既有失败、也有成功：不是「全失败」。删掉 `unless` 那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'memory_operations_total{operation="bus_claim_failed"}'
        values: '0x55 1x5'
      - series: 'memory_operations_total{operation="bus_claim"}'
        values: '0x55 3x5'
    alert_rule_test:
      - eval_time: 60m
        alertname: memory_bus_claim_rounds_all_failed
        exp_alerts: []

  # 积压老化了，但重驱在跑：`raw_backlog_aged_out` 静。删掉「重驱没有增量」那一腿会响。
  - interval: 1m
    input_series:
      - series: 'memory_unextracted_raw_aged_out'
        values: '5x60'
      - series: 'memory_unextracted_raw_aged_out_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'memory_operations_total{operation="aged_out_redrive"}'
        values: '0x40 1x20'
    alert_rule_test:
      - eval_time: 60m
        alertname: memory_raw_backlog_aged_out
        exp_alerts: []

  # 积压老化、重驱也没跑，但拉取闸正持有（`pull_gate_shared` == 1）：这时不动是设计好的，
  # 不归这条规则问。删掉 `unless` 那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'memory_unextracted_raw_aged_out'
        values: '5x60'
      - series: 'memory_unextracted_raw_aged_out_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'memory_operations_total{operation="aged_out_redrive"}'
        values: '0x60'
      - series: 'cogneva_memory_pull_gate_holder{operation="pull_gate_shared"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: memory_raw_backlog_aged_out
        exp_alerts: []

  # 两条带新鲜度腿的读数停在半小时前：积压老化 5、扫描失败 1，值都在，但写者不在了。
  # 两条必须静——删掉任一条新鲜度腿，这一格会先响。
  - interval: 1m
    input_series:
      - series: 'memory_unextracted_raw_aged_out'
        values: '5x60'
      - series: 'memory_unextracted_raw_aged_out_observed_timestamp_seconds'
        values: '0x60'
      - series: 'memory_unextracted_scan_failed'
        values: '1x60'
      - series: 'memory_unextracted_scan_failed_observed_timestamp_seconds'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: memory_raw_backlog_aged_out
        exp_alerts: []
      - eval_time: 60m
        alertname: memory_unextracted_scan_failed
        exp_alerts: []

  # fetch 这个后端操作十二小时里只有失败、一次成功也没有，错误数与总操作数完全重合：
  # 「这个操作没在被服务」成立。它还要窗口**被观测过**——读数每小时的采样点铺满十三小时，
  # 所以 12h 的子查询计数（十三拍）大于 6h 的（七拍），覆盖腿成立，规则亮。
  # 两条读数必须一起给：只给错误数时 `unless` 那一半是空的，乘积也是空的。
  - interval: 1h
    input_series:
      - series: 'memory_operation_errors_total{operation="fetch"}'
        values: '0x8 1x5'
      - series: 'memory_operations_total{operation="fetch"}'
        values: '0x8 1x5'
    alert_rule_test:
      - eval_time: 720m
        alertname: memory_backend_operation_never_succeeds
        exp_alerts:
          - exp_labels:
              severity: warning
              operation: fetch

  # 同样的「只有失败」形状，但历史只有一小时：两个读数都在涨，`unless` 那半也对得上，
  # 单看形状它会亮。覆盖腿把它挡成静——6h 的问题只拿到 1h 的样本，窗口有没有被观测过
  # 答不上来，而「没观测到」与「这一小时真的没动」在包络里同形。删掉那条腿，这一格会亮。
  # 这就是包络读法自带的风险，也是它必须配覆盖腿的原因。
  - interval: 1m
    input_series:
      - series: 'memory_operation_errors_total{operation="fetch"}'
        values: '0x40 1x20'
      - series: 'memory_operations_total{operation="fetch"}'
        values: '0x40 1x20'
    alert_rule_test:
      - eval_time: 60m
        alertname: memory_backend_operation_never_succeeds
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-cluster-read.test.yaml"#,
        contents: r#"# `cluster_read_failed` 的单测夹具：集群读失败必须在十五分钟内变成一条告警。
#
# 这条规则判的是**探针**写的那条读数，不是面板自己的请求路径：拓扑面、工作负载面、
# 配额面都是按请求读的，没人打开页面就没有读、也就没有失败——2026-10-27 实测，
# 一条 ClusterRole 少授了两条集合读，那几面在屏上整块空白了几个小时，没有任何读数
# 说出这件事。探针每分钟按 `limit=1` 重放同一批读，把「这条读还通不通」变成一条与
# 观众无关的读数。
#
# 五格各证一件事：
#   1. 全都答了（failed 停在 0）：静。ok 那一格必须给出来——只写 failed 的话，
#      「探针根本没跑」与「跑了一直失败」在「increase = 0」上同形，这一格同时是
#      对照：同样的窗口、同样的写法，只有失败那一条会响。
#   2. pods 一连失败四十分钟：响，且标签里点得出 `resource="pods"`——告警要能直接
#      指向 ClusterRole 里缺的那条规则，只报「有一条读坏了」等于没说。
#   3. 四十分钟前失败过一阵、之后一直好：静。窗口真的在滚，不是把一次失败记成永久。
#   4. 探针停跑（序列整个缺席）：静——这条规则不管「探针还在不在」，那是
#      `background_loop_stalled` 按 `cogneva_loop_tick_age_seconds` 的判据。两件事
#      写进一条规则，会在网关重启时把两条告警一起点亮。
#   5. 两个进程，只有一个被拒：响一条，且标签里点得出 `deployment`。授权有两半——
#      ClusterRole 里的规则与绑定里的主体——而这两个进程是同一个二进制、两个服务
#      账号，可以一边通一边不通。把 `deployment` 抹掉，响的那条既说不出是谁，也会
#      把两边的失败并成一行；2026-10-28 的现场就是这样，读者只拿到「nodes 读不通」。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-cluster-read.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: cluster_read_failed

evaluation_interval: 1m

tests:
  # 1) 每一条读都答了。
  - interval: 1m
    input_series:
      - series: 'cogneva_cluster_read_total{resource="pods",outcome="ok",pod="gw-1",container="app",instance="i1",deployment="cogneva"}'
        values: '0+1x60'
      - series: 'cogneva_cluster_read_total{resource="pods",outcome="failed",pod="gw-1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_cluster_read_total{resource="persistentvolumeclaims",outcome="ok",pod="gw-1",container="app",instance="i1",deployment="cogneva"}'
        values: '0+1x60'
      - series: 'cogneva_cluster_read_total{resource="persistentvolumeclaims",outcome="failed",pod="gw-1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: cluster_read_failed
        exp_alerts: []

  # 2) pods 从第 20 分钟起每分钟都失败：四十分钟后在窗口里，响，且点名 resource。
  - interval: 1m
    input_series:
      - series: 'cogneva_cluster_read_total{resource="pods",outcome="ok",pod="gw-1",container="app",instance="i1",deployment="cogneva"}'
        values: '0+1x60'
      - series: 'cogneva_cluster_read_total{resource="pods",outcome="failed",pod="gw-1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x20 1+1x40'
      - series: 'cogneva_cluster_read_total{resource="events",outcome="ok",pod="gw-1",container="app",instance="i1",deployment="cogneva"}'
        values: '0+1x60'
      - series: 'cogneva_cluster_read_total{resource="events",outcome="failed",pod="gw-1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: cluster_read_failed
        exp_alerts:
          - exp_labels:
              severity: warning
              deployment: cogneva
              resource: pods

  # 3) 窗口滚动：失败集中在 0–20 分钟，之后一直好，60 分钟时已经出窗。
  - interval: 1m
    input_series:
      - series: 'cogneva_cluster_read_total{resource="pods",outcome="ok",pod="gw-1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x20 1x40'
      - series: 'cogneva_cluster_read_total{resource="pods",outcome="failed",pod="gw-1",container="app",instance="i1",deployment="cogneva"}'
        values: '0+1x20 20x40'
    alert_rule_test:
      - eval_time: 60m
        alertname: cluster_read_failed
        exp_alerts: []

  # 4) 探针停跑：序列整个缺席，这条规则静（停跑归停滞规则判）。
  - interval: 1m
    input_series:
      - series: 'cogneva_loop_tick_age_seconds{loop="cluster_read_probe",pod="gw-1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: cluster_read_failed
        exp_alerts: []

  # 5) 网关一直好、进化进程的 nodes 一直被拒：只响进化那一条，标签点名它的
  #    deployment。两个进程的失败若被并成一条，读者就分不出是哪一半授权坏了。
  - interval: 1m
    input_series:
      - series: 'cogneva_cluster_read_total{resource="nodes",outcome="ok",pod="gw-1",container="app",instance="i1",deployment="cogneva"}'
        values: '0+1x60'
      - series: 'cogneva_cluster_read_total{resource="nodes",outcome="failed",pod="gw-1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_cluster_read_total{resource="nodes",outcome="ok",pod="evo-1",container="app",instance="i2",deployment="cogneva-evolution"}'
        values: '0x60'
      - series: 'cogneva_cluster_read_total{resource="nodes",outcome="failed",pod="evo-1",container="app",instance="i2",deployment="cogneva-evolution"}'
        values: '0+1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: cluster_read_failed
        exp_alerts:
          - exp_labels:
              severity: warning
              deployment: cogneva-evolution
              resource: nodes
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-container-redrive.test.yaml"#,
        contents: r#"# 容器四件（内存上限被页缓存顶穿、CPU 被限流、日志逼近轮转上限、盘写入太快）与
# 重驱五件（原因耗尽、没证据也重驱、编排器拒收、读侧预算丢了、写侧扣费没落库）的单测夹具。
#
# container 一族的四处易错点：
#   - `memory_limit_sits_under_its_page_cache` 是「用量占上限 > 99%」**且**「缓存占用量 > 50%」
#     两条同时成立才算。第三格把用量顶满而缓存只占一成：静。去掉第二个条件它就该亮。
#     反过来说，只让缓存占比高、用量不高的情形在这条规则上**证不出来**——外层判据仍要求
#     结果 > 0.99，而 `and` 的值取自左半边（用量比），左半边不高时结果本来就不 > 0.99。
#   - `cpu_throttled` 与 `disk_write_rate_high` 都带 `time() - timestamp(...) < 300` 的新鲜腿。
#     cpu 那条的窗口是 30m，读数停在十分钟前时窗口里还剩十来个点、rate 仍有值，所以第四格
#     能真正单独证这条腿。disk 那条的窗口正好也是 5m，与新解度门槛等长：读数停到 5 分钟前
#     时窗口里只剩一个点，rate 先变成空——这条腿在这条规则上**无法单独证**，只作抓取抖动
#     下的兜底，不假装有判据。
#   - `cpu_throttled` 的判据是 `rate * 0.1`：CFS 每秒最多 100 个周期，*10 之后才是「被限流
#     周期的占比」，所以 > 0.5 就是「过半周期被限流」。夹具里为了让「停更」那一格在 extrapolation
#     截断后仍越界，用了 2000/分钟（远超物理上限）的增量——这一格证的是腿，不是现实值。
#   - `log_near_rotation_cap` 直接用 kubelet 报的字节数，判据是 kubelet 默认的 64 MiB。
#
# redrive 一族五条全是 `increase(counter[24h]) > 0`，各自只认一个标签值；所以第六格同时让
# `reason="other"` 在涨，四条按标签选值的仍静——标签选择器是判据的一部分。第五格是五条全静的
# 健康账。`redrive_could_not_be_submitted` 不带标签（只有一个写者、一种失败方式），它证的是
# 另一件事：拒绝那一格读的是「决定不生成」，这一格读的是「付过账的生成根本没开始」，两者
# 互不代替，所以第六格里 `reason="other"` 涨九次它也必须静。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-container-redrive.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: container_memory_limit_sits_under_its_page_cache
# rule: container_cpu_throttled
# rule: container_log_near_rotation_cap
# rule: container_disk_write_rate_high
# rule: redrive_cause_exhausted
# rule: redrive_refused_without_evidence
# rule: redrive_budget_forgotten
# rule: redrive_charge_not_persisted
# rule: redrive_could_not_be_submitted

evaluation_interval: 1m

tests:
  # 一个安分的容器（例如：内存用了一半、缓存占其中一成、没被限流过、日志才 1 KiB、盘写入为零）。
  # 四条全静。
  - interval: 1m
    input_series:
      - series: 'container_memory_usage_bytes{namespace="cogneva",pod="p1",container="app"}'
        values: '50x60'
      - series: 'kube_pod_container_resource_limits{namespace="cogneva",pod="p1",container="app",resource="memory"}'
        values: '100x60'
      - series: 'container_memory_cache{namespace="cogneva",pod="p1",container="app"}'
        values: '10x60'
      - series: 'container_cpu_cfs_throttled_periods_total{namespace="cogneva",pod="p1",container="app"}'
        values: '0x60'
      - series: 'kubelet_container_log_filesystem_used_bytes{exported_namespace="cogneva",pod="p1",container="app"}'
        values: '1024x60'
      - series: 'container_fs_writes_bytes_total{namespace="cogneva",pod="p1",container="app"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: container_memory_limit_sits_under_its_page_cache
        exp_alerts: []
      - eval_time: 60m
        alertname: container_cpu_throttled
        exp_alerts: []
      - eval_time: 60m
        alertname: container_log_near_rotation_cap
        exp_alerts: []
      - eval_time: 60m
        alertname: container_disk_write_rate_high
        exp_alerts: []

  # 一个难受的容器：内存顶到上限且一半以上是页缓存、过半 CPU 周期被限流、
  # 例如日志 100 MiB、盘写入 400 MiB/s。四条全亮。
  - interval: 1m
    input_series:
      - series: 'container_memory_usage_bytes{namespace="cogneva",pod="p1",container="app"}'
        values: '100x60'
      - series: 'kube_pod_container_resource_limits{namespace="cogneva",pod="p1",container="app",resource="memory"}'
        values: '100x60'
      - series: 'container_memory_cache{namespace="cogneva",pod="p1",container="app"}'
        values: '60x60'
      - series: 'container_cpu_cfs_throttled_periods_total{namespace="cogneva",pod="p1",container="app"}'
        values: '0+2000x59'
      - series: 'kubelet_container_log_filesystem_used_bytes{exported_namespace="cogneva",pod="p1",container="app"}'
        values: '104857600x60'
      - series: 'container_fs_writes_bytes_total{namespace="cogneva",pod="p1",container="app"}'
        values: '0+24000000000x59'
    alert_rule_test:
      - eval_time: 60m
        alertname: container_memory_limit_sits_under_its_page_cache
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
              pod: p1
              container: app
      - eval_time: 60m
        alertname: container_cpu_throttled
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
              pod: p1
              container: app
      - eval_time: 60m
        alertname: container_log_near_rotation_cap
        exp_alerts:
          - exp_labels:
              severity: warning
              exported_namespace: cogneva
              pod: p1
              container: app
      - eval_time: 60m
        alertname: container_disk_write_rate_high
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
              pod: p1
              container: app

  # 内存顶满上限，但页缓存只占一成：这是应用自己吃掉的，不是「上限压到了页缓存底下」。
  # 去掉「缓存占比 > 50%」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'container_memory_usage_bytes{namespace="cogneva",pod="p1",container="app"}'
        values: '100x60'
      - series: 'kube_pod_container_resource_limits{namespace="cogneva",pod="p1",container="app",resource="memory"}'
        values: '100x60'
      - series: 'container_memory_cache{namespace="cogneva",pod="p1",container="app"}'
        values: '10x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: container_memory_limit_sits_under_its_page_cache
        exp_alerts: []

  # 限流计数一路在涨，但这条读数二十分钟前就停了：现在涨不涨不知道。
  # 去掉「五分钟内报过」那条腿，这一格会响（30 分钟窗口里还剩十个点，rate 有值）。
  - interval: 1m
    input_series:
      - series: 'container_cpu_cfs_throttled_periods_total{namespace="cogneva",pod="p1",container="app"}'
        values: '0+2000x39'
    alert_rule_test:
      - eval_time: 60m
        alertname: container_cpu_throttled
        exp_alerts: []

  # 重驱账本一切归零：没有任何原因耗尽、没有无证据重驱、两侧预算都没丢。
  - interval: 1h
    input_series:
      - series: 'cogneva_redrive_refusals_total{reason="cause_exhausted"}'
        values: '0x26'
      - series: 'cogneva_redrive_refusals_total{reason="no_evidence"}'
        values: '0x26'
      - series: 'cogneva_redrive_budget_losses_total{side="read"}'
        values: '0x26'
      - series: 'cogneva_redrive_budget_losses_total{side="write"}'
        values: '0x26'
      - series: 'cogneva_redrive_dispatch_failures_total'
        values: '0x26'
    alert_rule_test:
      - eval_time: 26h
        alertname: redrive_cause_exhausted
        exp_alerts: []
      - eval_time: 26h
        alertname: redrive_refused_without_evidence
        exp_alerts: []
      - eval_time: 26h
        alertname: redrive_budget_forgotten
        exp_alerts: []
      - eval_time: 26h
        alertname: redrive_charge_not_persisted
        exp_alerts: []
      - eval_time: 26h
        alertname: redrive_could_not_be_submitted
        exp_alerts: []

  # 重驱账本在说坏消息：因「原因耗尽」拒了 3 次、因「没证据」拒了 2 次、读侧丢了 1 份预算、
  # 写侧扣费 4 次没落库。四条全亮。同一格里 `reason="other"` 涨了九次、`side="other"` 涨了
  # 九次，它们不在任何一条的选择器里，不许多出一条。
  - interval: 1h
    input_series:
      - series: 'cogneva_redrive_refusals_total{reason="cause_exhausted"}'
        values: '0x20 3x6'
      - series: 'cogneva_redrive_refusals_total{reason="no_evidence"}'
        values: '0x22 2x4'
      - series: 'cogneva_redrive_refusals_total{reason="other"}'
        values: '0x20 9x6'
      - series: 'cogneva_redrive_budget_losses_total{side="read"}'
        values: '0x24 1x2'
      - series: 'cogneva_redrive_budget_losses_total{side="write"}'
        values: '0x19 4x7'
      - series: 'cogneva_redrive_budget_losses_total{side="other"}'
        values: '0x20 9x6'
      # 同一个编排器不通的窗口里，重驱被拒收两次。
      - series: 'cogneva_redrive_dispatch_failures_total'
        values: '0x20 2x6'
    alert_rule_test:
      - eval_time: 26h
        alertname: redrive_cause_exhausted
        exp_alerts:
          - exp_labels:
              severity: warning
              reason: cause_exhausted
      - eval_time: 26h
        alertname: redrive_refused_without_evidence
        exp_alerts:
          - exp_labels:
              severity: warning
              reason: no_evidence
      - eval_time: 26h
        alertname: redrive_budget_forgotten
        exp_alerts:
          - exp_labels:
              severity: warning
              side: read
      - eval_time: 26h
        alertname: redrive_charge_not_persisted
        exp_alerts:
          - exp_labels:
              severity: warning
              side: write
      # 不带标签的读数：这条规则的告警上只有 severity，多出一条标签就说明
      # 它读的其实是上面按标签选值的那一族。
      - eval_time: 26h
        alertname: redrive_could_not_be_submitted
        exp_alerts:
          - exp_labels:
              severity: warning
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-dag-skill-restore-upgrade.test.yaml"#,
        contents: r#"# DAG 卡死回收、技能热重载、恢复核对、升级路径、活镜像那十二条读数的单测夹具。
#
# dag 两条是同一件事的两面：回收了（`stalled_after_ready`）与「明明还有积压也回收了」
# （`reclaimed_despite_backlog`）。后者更重，所以它自己一条。
#
# skill 两条：`passes_all_failed` 是「失败 unless 非失败」，第二格让一个非失败结局同时出现，
# 删掉 `unless` 那半这一格会响；`failing_every_scan` 只认 `reload_failed` 这一个结局。
#
# restore 两条都靠**两次启动之间**的两格读数相减：读进来的是不是包里那一版、读进来的决策证据
# 比包里少没少。两侧都带 1800 秒新鲜合取，第三格把「一边过期」时的静格单独证出来。
#
# upgrade 两条：`not_on_the_release` 判的是自报状态值 < 1（并排除 `state="no-release"`——
# 没装过 release 的部署不归它问）；`reading_stopped` 判的是**一条都没有**。
#
# live 两条：镜像提交的年龄超过六小时、以及布线读数消失。后者用空输入证。
#
# buildah 两条：`round_incomplete` 是「一小时里跑过」与「读数超过十二小时没更新」的合取
# （界比别的族宽得多——构建存储的读数本来就慢）；`live_refs_empty` 判的是唯一活镜像数掉到 1 以下。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-dag-skill-restore-upgrade.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: dag_task_stalled_after_ready
# rule: dag_task_reclaimed_despite_backlog
# rule: skill_hot_reload_passes_all_failed
# rule: skill_reload_failing_every_scan
# rule: restore_loaded_version_is_not_the_packages
# rule: restore_loaded_less_decision_evidence_than_the_package
# rule: upgrade_path_not_on_the_release
# rule: upgrade_path_reading_stopped
# rule: live_image_too_old
# rule: live_image_reading_stopped
# rule: buildah_store_round_incomplete
# rule: buildah_store_live_refs_empty

evaluation_interval: 1m

tests:
  # 一切正常：没有 DAG 任务被回收、热重载没失败、恢复读到的版本与决策证据与包里一致、
  # 升级后自报已对齐、活镜像一小时前合的、布线读数在。十二条全静。
  - interval: 1m
    input_series:
      - series: 'cogneva_dag_stalled_scheduled_reclaimed_total{namespace="cogneva"}'
        values: '0x60'
      - series: 'cogneva_dag_stalled_scheduled_reclaimed_with_backlog_total{namespace="cogneva"}'
        values: '0x60'
      - series: 'cogneva_skill_hot_reload_total{outcome="failed",job="skills"}'
        values: '0x60'
      - series: 'cogneva_skill_hot_reload_total{outcome="reloaded",job="skills"}'
        values: '0x50 2x10'
      - series: 'cogneva_skill_hot_reload_total{outcome="reload_failed",job="skills"}'
        values: '0x60'
      - series: 'cogneva_policy_store_readings{readout="restore_loaded_active_version",store="default",data_dir="/var/policy"}'
        values: '5x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="restore_loaded_active_version",store="default",data_dir="/var/policy"}'
        values: '3500x60'
      - series: 'cogneva_policy_store_readings{readout="restore_expected_active_version",store="default",data_dir="/var/policy"}'
        values: '5x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="restore_expected_active_version",store="default",data_dir="/var/policy"}'
        values: '3500x60'
      - series: 'cogneva_policy_store_readings{readout="restore_expected_decision_trials",data_dir="/var/policy"}'
        values: '40x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="restore_expected_decision_trials",data_dir="/var/policy"}'
        values: '3500x60'
      - series: 'cogneva_policy_store_readings{readout="restore_loaded_decision_trials",data_dir="/var/policy"}'
        values: '40x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="restore_loaded_decision_trials",data_dir="/var/policy"}'
        values: '3500x60'
      - series: 'helm_release_revision_vs_workload_rev{node="n1",state="on-release"}'
        values: '1x60'
      - series: 'image_wiring_live_commit_age_seconds{node="n1"}'
        values: '1000x60'
      - series: 'image_wiring_yes{node="n1"}'
        values: '1x60'
      - series: 'cogneva_buildah_store_live_images{job="buildah"}'
        values: '3x60'
      - series: 'cogneva_buildah_store_live_images_observed_timestamp_seconds{job="buildah"}'
        values: '3500x60'
      - series: 'cogneva_buildah_store_rounds_total{outcome="pruned",job="buildah"}'
        values: '0x60'
      - series: 'cogneva_buildah_store_reading_unix{job="buildah"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: dag_task_stalled_after_ready
        exp_alerts: []
      - eval_time: 60m
        alertname: dag_task_reclaimed_despite_backlog
        exp_alerts: []
      - eval_time: 60m
        alertname: skill_hot_reload_passes_all_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: skill_reload_failing_every_scan
        exp_alerts: []
      - eval_time: 60m
        alertname: restore_loaded_version_is_not_the_packages
        exp_alerts: []
      - eval_time: 60m
        alertname: restore_loaded_less_decision_evidence_than_the_package
        exp_alerts: []
      - eval_time: 60m
        alertname: upgrade_path_not_on_the_release
        exp_alerts: []
      - eval_time: 60m
        alertname: upgrade_path_reading_stopped
        exp_alerts: []
      - eval_time: 60m
        alertname: live_image_too_old
        exp_alerts: []
      - eval_time: 60m
        alertname: live_image_reading_stopped
        exp_alerts: []
      - eval_time: 60m
        alertname: buildah_store_round_incomplete
        exp_alerts: []
      - eval_time: 60m
        alertname: buildah_store_live_refs_empty
        exp_alerts: []

  # 都在说坏消息：DAG 回收了三个（其中两个是明知有积压还回收）、热重载全部失败且有两个
  # `reload_failed`、恢复读到的版本是 4 而包里是 5、决策证据读进来 30 条而包里 40 条、
  # 升级后自报值 0、活镜像七小时前合的（年龄 25200）、构建存储唯一活镜像数掉到 0。
  # 十一条全亮（`reading_stopped` 静——读数都在写）。
  - interval: 1m
    input_series:
      - series: 'cogneva_dag_stalled_scheduled_reclaimed_total{namespace="cogneva"}'
        values: '0x40 3x20'
      - series: 'cogneva_dag_stalled_scheduled_reclaimed_with_backlog_total{namespace="cogneva"}'
        values: '0x45 2x15'
      - series: 'cogneva_skill_hot_reload_total{outcome="failed",job="skills"}'
        values: '0x56 1x4'
      - series: 'cogneva_policy_store_readings{readout="restore_loaded_active_version",store="default",data_dir="/var/policy"}'
        values: '4x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="restore_loaded_active_version",store="default",data_dir="/var/policy"}'
        values: '3500x60'
      - series: 'cogneva_policy_store_readings{readout="restore_expected_active_version",store="default",data_dir="/var/policy"}'
        values: '5x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="restore_expected_active_version",store="default",data_dir="/var/policy"}'
        values: '3500x60'
      - series: 'cogneva_policy_store_readings{readout="restore_expected_decision_trials",data_dir="/var/policy"}'
        values: '40x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="restore_expected_decision_trials",data_dir="/var/policy"}'
        values: '3500x60'
      - series: 'cogneva_policy_store_readings{readout="restore_loaded_decision_trials",data_dir="/var/policy"}'
        values: '30x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="restore_loaded_decision_trials",data_dir="/var/policy"}'
        values: '3500x60'
      - series: 'helm_release_revision_vs_workload_rev{node="n1",state="drifted"}'
        values: '0x60'
      - series: 'image_wiring_live_commit_age_seconds{node="n1"}'
        values: '25200x60'
      - series: 'image_wiring_yes{node="n1"}'
        values: '1x60'
      - series: 'cogneva_buildah_store_live_images{job="buildah"}'
        values: '0x60'
      - series: 'cogneva_buildah_store_live_images_observed_timestamp_seconds{job="buildah"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: dag_task_stalled_after_ready
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
      - eval_time: 60m
        alertname: dag_task_reclaimed_despite_backlog
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
      - eval_time: 60m
        alertname: skill_hot_reload_passes_all_failed
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: failed
      - eval_time: 60m
        alertname: restore_loaded_version_is_not_the_packages
        exp_alerts:
          - exp_labels:
              severity: critical
              store: default
              data_dir: /var/policy
      - eval_time: 60m
        alertname: restore_loaded_less_decision_evidence_than_the_package
        exp_alerts:
          - exp_labels:
              severity: warning
              data_dir: /var/policy
      - eval_time: 60m
        alertname: upgrade_path_not_on_the_release
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
      - eval_time: 60m
        alertname: live_image_too_old
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
      - eval_time: 60m
        alertname: buildah_store_live_refs_empty
        exp_alerts:
          - exp_labels:
              severity: warning
              job: buildah
      - eval_time: 60m
        alertname: upgrade_path_reading_stopped
        exp_alerts: []
      - eval_time: 60m
        alertname: live_image_reading_stopped
        exp_alerts: []

  # `reload_failed` 是**另一个结局**：对 `passes_all_failed` 来说它满足 `outcome!="failed"`，
  # 所以会把那条规则压静——「每次扫描都重载失败」由 `failing_every_scan` 单独报，不靠这条。
  # 这一格同时证两件事：`failing_every_scan` 只认 `reload_failed`，而 `passes_all_failed` 静。
  - interval: 1m
    input_series:
      - series: 'cogneva_skill_hot_reload_total{outcome="reload_failed",job="skills"}'
        values: '0x56 2x4'
    alert_rule_test:
      - eval_time: 60m
        alertname: skill_reload_failing_every_scan
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: reload_failed
      - eval_time: 60m
        alertname: skill_hot_reload_passes_all_failed
        exp_alerts: []

  # 热重载有失败，但同一窗口里也有成功：不是「全失败」。删掉 `unless` 那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_skill_hot_reload_total{outcome="failed",job="skills"}'
        values: '0x56 1x4'
      - series: 'cogneva_skill_hot_reload_total{outcome="reloaded",job="skills"}'
        values: '0x57 1x3'
    alert_rule_test:
      - eval_time: 60m
        alertname: skill_hot_reload_passes_all_failed
        exp_alerts: []

  # 恢复读到的版本与包里一致，但「包里那一版」的读数已经过期：比的是旧值，不算数。
  # 删掉新鲜度那半，这一格会响（4 对 5 有差）。
  - interval: 1m
    input_series:
      - series: 'cogneva_policy_store_readings{readout="restore_loaded_active_version",store="default",data_dir="/var/policy"}'
        values: '4x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="restore_loaded_active_version",store="default",data_dir="/var/policy"}'
        values: '3500x60'
      - series: 'cogneva_policy_store_readings{readout="restore_expected_active_version",store="default",data_dir="/var/policy"}'
        values: '5x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="restore_expected_active_version",store="default",data_dir="/var/policy"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: restore_loaded_version_is_not_the_packages
        exp_alerts: []

  # 构建存储：一小时里确实跑过一轮，但这条读数十三小时没更新（界是十二小时）：跑的是哪一轮不知道。
  # 亮。删掉「读数超过十二小时没更新」那半，这一格会静。
  - interval: 5m
    input_series:
      - series: 'cogneva_buildah_store_rounds_total{outcome="pruned",job="buildah"}'
        values: '0x150 1x6'
      - series: 'cogneva_buildah_store_reading_unix{job="buildah"}'
        values: '1000x156'
    alert_rule_test:
      - eval_time: 13h
        alertname: buildah_store_round_incomplete
        exp_alerts:
          - exp_labels:
              severity: warning

  # 同样的跑动，但读数一刻钟前刚更新过：那一轮有结论。删掉「读数超过十二小时没更新」
  # 那半，这一格会响。
  - interval: 5m
    input_series:
      - series: 'cogneva_buildah_store_rounds_total{outcome="pruned",job="buildah"}'
        values: '0x150 1x6'
      - series: 'cogneva_buildah_store_reading_unix{job="buildah"}'
        values: '45900x156'
    alert_rule_test:
      - eval_time: 13h
        alertname: buildah_store_round_incomplete
        exp_alerts: []

  # 活镜像数与布线读数一条都没有：两条 `reading_stopped` 亮，其余静。
  - interval: 1m
    input_series: []
    alert_rule_test:
      - eval_time: 60m
        alertname: upgrade_path_reading_stopped
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: live_image_reading_stopped
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: upgrade_path_not_on_the_release
        exp_alerts: []
      - eval_time: 60m
        alertname: live_image_too_old
        exp_alerts: []
      - eval_time: 60m
        alertname: buildah_store_live_refs_empty
        exp_alerts: []

  # 构建存储的活镜像数是 0，但这条读数十三小时没更新（界是十二小时）：现在是不是 0 不知道。
  # 删掉新鲜度那半，这一格会响。
  - interval: 5m
    input_series:
      - series: 'cogneva_buildah_store_live_images{job="buildah"}'
        values: '0x156'
      - series: 'cogneva_buildah_store_live_images_observed_timestamp_seconds{job="buildah"}'
        values: '0x156'
    alert_rule_test:
      - eval_time: 13h
        alertname: buildah_store_live_refs_empty
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-db-pressure.test.yaml"#,
        contents: r#"# 库压力那两条规则的证明：库自己会掐什么、vacuum 落后多少。
#
# 两条都带「写者还在写」这条腿（`time() - *_observed_timestamp_seconds < …`）：
# 共享表的 gauge 在写者死掉之后不会缺席，只会把最后一笔值永远送出去；没有这条腿，
# 那条规则会永久点亮、谁也没法熄灭它。第三、六格把「值越界而时间戳陈旧」单独证一遍。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-db-pressure.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: db_vacuum_lag_past_trigger
# rule: db_idle_transaction_past_timeout

evaluation_interval: 1m

tests:
  # 死行数是阈值的 2.5 倍，写者新鲜：响。
  - interval: 1m
    input_series:
      - series: 'cogneva_db_dead_tuples{table="t"}'
        values: '50x40'
      - series: 'cogneva_db_dead_tuples_observed_timestamp_seconds{table="t"}'
        values: '1750x40'
      - series: 'cogneva_db_vacuum_threshold_tuples{table="t"}'
        values: '20x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: db_vacuum_lag_past_trigger
        exp_alerts:
          - exp_labels:
              severity: warning

  # 死行数在阈值之下：静。
  - interval: 1m
    input_series:
      - series: 'cogneva_db_dead_tuples{table="t"}'
        values: '10x40'
      - series: 'cogneva_db_dead_tuples_observed_timestamp_seconds{table="t"}'
        values: '1750x40'
      - series: 'cogneva_db_vacuum_threshold_tuples{table="t"}'
        values: '20x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: db_vacuum_lag_past_trigger
        exp_alerts: []

  # 比值照样越界，但写者 500 秒没更新：静——写者停了的最后一笔值不是观测。
  - interval: 1m
    input_series:
      - series: 'cogneva_db_dead_tuples{table="t"}'
        values: '50x40'
      - series: 'cogneva_db_dead_tuples_observed_timestamp_seconds{table="t"}'
        values: '1000x40'
      - series: 'cogneva_db_vacuum_threshold_tuples{table="t"}'
        values: '20x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: db_vacuum_lag_past_trigger
        exp_alerts: []

  # 空闲事务比库自己那条时限更老，两份读数都新鲜：响。
  - interval: 1m
    input_series:
      - series: 'cogneva_db_xact_age_seconds{state="idle in transaction"}'
        values: '600x40'
      - series: 'cogneva_db_xact_age_seconds_observed_timestamp_seconds{state="idle in transaction"}'
        values: '1750x40'
      - series: 'cogneva_db_setting_seconds{setting="idle_in_transaction_session_timeout"}'
        values: '300x40'
      - series: 'cogneva_db_setting_seconds_observed_timestamp_seconds{setting="idle_in_transaction_session_timeout"}'
        values: '1750x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: db_idle_transaction_past_timeout
        exp_alerts:
          - exp_labels:
              severity: warning

  # 时限是 0（关掉）：没有线可越，静。
  - interval: 1m
    input_series:
      - series: 'cogneva_db_xact_age_seconds{state="idle in transaction"}'
        values: '600x40'
      - series: 'cogneva_db_xact_age_seconds_observed_timestamp_seconds{state="idle in transaction"}'
        values: '1750x40'
      - series: 'cogneva_db_setting_seconds{setting="idle_in_transaction_session_timeout"}'
        values: '0x40'
      - series: 'cogneva_db_setting_seconds_observed_timestamp_seconds{setting="idle_in_transaction_session_timeout"}'
        values: '1750x40'
    alert_rule_test:
      - eval_time: 30m
        alertname: db_idle_transaction_past_timeout
        exp_alerts: []

  # 时限读数陈旧：线的位置没人知道，静——拿最后一笔旧时限下判就是替库结账。

# rule: declared_failure_class_unrecorded
# rule: goal_class_not_carried
# rule: generated_change_discarded_in_full
# rule: observability_stack_drift_not_repaired
# rule: orphans_unreaped
# rule: landing_mirror_behind
# rule: gateway_durable_writes_failing
# rule: tool_output_archive_failing

evaluation_interval: 1m

tests:
  # 一切正常：没有「宣告了失败类却没记上」、目标类没走成宿主类型、生成的与忠实的同步在涨、
  # 漂移为零、没有孤儿、镜像没被拒、持久写没失败且那份读数新鲜、
  # 没有归档失败。八条全静。

  # 都在说坏消息：`timeout` 这一类在宣告却一直是零、六小时里三次走成宿主类型、
  # 生成的文件与 hunk 都在涨而忠实的一个都没有、漂移两行持续两小时、三个孤儿一直没回收、
  # github 拒了两次推送、路由在决定而一条宣告都没有、网关持久写被拒两次且那份读数
  # 一小时四十分没刷新（心跳的两倍是 3600 秒）、工具输出归档失败。九条全亮。
  #
  # 这里的时间戳取 1000 而不是 0：门槛是严格大于 3600 秒，eval 在 7200 秒处，
  # 0 会算出 7200（亮），但这条用例想同时覆盖别的窗口，所以用一个肯定过线的旧值。

  # 生成的变更有不忠实的，但同一窗口里也有忠实的：不是「整份丢弃」。
  # 删掉 `unless` 那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'evolution_generated_change_files_total{job="evolution"}'
        values: '0+10x120'
      - series: 'evolution_generated_change_files_faithful{job="evolution"}'
        values: '0+2x120'
      - series: 'evolution_generated_change_hunks_total{job="evolution"}'
        values: '0+20x120'
      - series: 'evolution_generated_change_hunks_faithful{job="evolution"}'
        values: '0x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: generated_change_discarded_in_full
        exp_alerts: []


  # 漂移两行，但这份读数半小时前才开始报：还不知道它是不是一直没被修。
  # 删掉「读数的历史比半小时长」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_observability_drift_lines{manifest="m1"}'
        values: '_x91 2x29'
    alert_rule_test:
      - eval_time: 120m
        alertname: observability_stack_drift_not_repaired
        exp_alerts: []

  # 孤儿三个，但这条读数半小时前才开始报。删掉「读数的历史比半小时长」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_process_zombies'
        values: '_x91 3x29'
    alert_rule_test:
      - eval_time: 120m
        alertname: orphans_unreaped
        exp_alerts: []

  # 持久写失败过，但存储里那份池读数下一刻钟前刚刷新：写失败已经被下一次重写修好了。
  # 删掉「那份读数老过心跳两倍」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_gateway_durable_write_failures_total{reason="refused",job="gateway"}'
        values: '0x110 2x10'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '7100x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: gateway_durable_writes_failing
        exp_alerts: []

  # 存储里那份读数确实很旧，但网关这一侧根本没有失败：不是「写不进去」。
  # 删掉「写失败过」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_gateway_durable_write_failures_total{reason="refused",job="gateway"}'
        values: '0x120'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '1000x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: gateway_durable_writes_failing
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-exchange-archive.test.yaml"#,
        contents: r#"# 「上下文上限把人拒了」这条规则的证明：在真引擎上跑发货表达式。
#
# 2026-11-21：同文件里另一条 `llm_exchange_body_unarchived` 的用例随规则一起退役——
# 那条读数在 Rust 里已经没有发射点，规则永远不响。
#
# 两条都是「每秒计数在涨就响」的形状，所以每一条都配一格**不涨**的静格：恒响的规则
# 与恒静的在读数上一样糟，而恒响会让整条告警被静音——包括它本该报的那一次。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-exchange-archive.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: agent_context_limit_refused

evaluation_interval: 1m

tests:
  # 一、这一分钟里没有任何「正文没归档」的计数在涨：两条都静。
  - interval: 1m
    input_series:
      - series: 'cogneva_agent_context_limit_refusals_total{outcome="limit_named"}'
        values: '3x45'
    alert_rule_test:
      - eval_time: 30m
        alertname: agent_context_limit_refused
        exp_alerts: []

  # 三、上游按上下文上限拒了一次（且这次把上限读出来了）：涨了就该响，
  # 并在标签上分开 `limit_named` 与 `limit_unnamed`——后者说明那句话没被读懂。
  - interval: 1m
    input_series:
      - series: 'cogneva_agent_context_limit_refusals_total{outcome="limit_named"}'
        values: '0x61 1x4'
    alert_rule_test:
      - eval_time: 3m
        alertname: agent_context_limit_refused
        exp_alerts: []
      - eval_time: 65m
        alertname: agent_context_limit_refused
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: limit_named
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-evolution-routing.test.yaml"#,
        contents: r#"# 失败分类没记上、目标类没带上、生成的变更被整份丢弃、可观测栈漂移没修好、孤儿没回收、
# 镜像落后、网关持久写失败、工具输出归档失败那八条读数的夹具。
#
# 形状与各自的腿：
#   - `declared_failure_class_unrecorded` 只判值（> 0），标签 `class` 就是判据的一部分；
#     `without` 没点 `class`，所以它就留在告警上。
#   - `goal_class_not_carried` 是 6 小时里的增量，标签 `source` 落在告警上。
#   - `generated_change_discarded_in_full` 是「有不忠实的或无私的」unless「有任何忠实的」：
#     第二格让忠实那一支也在涨，删掉 `unless` 那半这一格会响。
#   - `observability_stack_drift_not_repaired` 与 `orphans_unreaped` 同形：半小时里一直有值，
#     且读数存在超过半小时。各有一格静格用 `_` 空采样把「读数刚出现」造出来。
#   - `gateway_durable_writes_failing` 是「写失败过」and「存储里那份读数已经老过心跳的两倍」：
#     两条腿各有一格静格（时间戳新鲜 / 根本没有失败）。
#   - `landing_mirror_behind` 与 `tool_output_archive_failing` 只判值，标签是对外的身份。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-evolution-routing.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: declared_failure_class_unrecorded
# rule: goal_class_not_carried
# rule: generated_change_discarded_in_full
# rule: observability_stack_drift_not_repaired
# rule: orphans_unreaped
# rule: landing_mirror_behind

evaluation_interval: 1m

tests:
  # 一切正常：没有「宣告了失败类却没记上」、目标类没走成宿主类型、生成的与忠实的同步在涨、
  # 漂移为零、没有孤儿、镜像没被拒、持久写没失败且那份读数新鲜、
  # 没有归档失败。八条全静。
  - interval: 1m
    input_series:
      - series: 'collab_classification_unreachable{class="timeout",pod="p1",container="app",instance="i1"}'
        values: '0x120'
      - series: 'collab_goal_class_source_total{source="host_type",job="planner"}'
        values: '0x120'
      - series: 'evolution_generated_change_files_total{job="evolution"}'
        values: '0+10x120'
      - series: 'evolution_generated_change_files_faithful{job="evolution"}'
        values: '0+10x120'
      - series: 'evolution_generated_change_hunks_total{job="evolution"}'
        values: '0+20x120'
      - series: 'evolution_generated_change_hunks_faithful{job="evolution"}'
        values: '0+20x120'
      - series: 'cogneva_observability_drift_lines{manifest="m1"}'
        values: '0x120'
      - series: 'cogneva_process_zombies'
        values: '0x120'
      - series: 'cogneva_mirror_push_failures_total{mirror="github"}'
        values: '0x120'
      - series: 'collab_route_decisions_total{job="router"}'
        values: '0+5x120'
      - series: 'collab_declared_scale_total{tier="shortcut",job="router"}'
        values: '0+5x120'
      - series: 'cogneva_gateway_durable_write_failures_total{reason="refused",job="gateway"}'
        values: '0x120'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '7000x120'
      - series: 'cogneva_tool_output_archive_failed_total{tool="read",cause="unreachable"}'
        values: '0x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: declared_failure_class_unrecorded
        exp_alerts: []
      - eval_time: 120m
        alertname: goal_class_not_carried
        exp_alerts: []
      - eval_time: 120m
        alertname: generated_change_discarded_in_full
        exp_alerts: []
      - eval_time: 120m
        alertname: observability_stack_drift_not_repaired
        exp_alerts: []
      - eval_time: 120m
        alertname: orphans_unreaped
        exp_alerts: []
      - eval_time: 120m
        alertname: landing_mirror_behind
        exp_alerts: []
      - eval_time: 120m
        alertname: gateway_durable_writes_failing
        exp_alerts: []
      - eval_time: 120m
        alertname: tool_output_archive_failing
        exp_alerts: []

  # 都在说坏消息：`timeout` 这一类在宣告却一直是零、六小时里三次走成宿主类型、
  # 生成的文件与 hunk 都在涨而忠实的一个都没有、漂移两行持续两小时、三个孤儿一直没回收、
  # github 拒了两次推送、路由在决定而一条宣告都没有、网关持久写被拒两次且那份读数
  # 一小时四十分没刷新（心跳的两倍是 3600 秒）、工具输出归档失败。九条全亮。
  #
  # 这里的时间戳取 1000 而不是 0：门槛是严格大于 3600 秒，eval 在 7200 秒处，
  # 0 会算出 7200（亮），但这条用例想同时覆盖别的窗口，所以用一个肯定过线的旧值。
  - interval: 1m
    input_series:
      - series: 'collab_classification_unreachable{class="timeout",pod="p1",container="app",instance="i1"}'
        values: '1x120'
      - series: 'collab_goal_class_source_total{source="host_type",job="planner"}'
        values: '0x110 3x10'
      - series: 'evolution_generated_change_files_total{job="evolution"}'
        values: '0+10x120'
      - series: 'evolution_generated_change_files_faithful{job="evolution"}'
        values: '0x120'
      - series: 'evolution_generated_change_hunks_total{job="evolution"}'
        values: '0+20x120'
      - series: 'evolution_generated_change_hunks_faithful{job="evolution"}'
        values: '0x120'
      - series: 'cogneva_observability_drift_lines{manifest="m1"}'
        values: '2x120'
      - series: 'cogneva_process_zombies'
        values: '3x120'
      - series: 'cogneva_mirror_push_failures_total{mirror="github"}'
        values: '0x110 2x10'
      - series: 'collab_route_decisions_total{job="router"}'
        values: '0+5x120'
      - series: 'cogneva_gateway_durable_write_failures_total{reason="refused",job="gateway"}'
        values: '0x110 2x10'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '1000x120'
      - series: 'cogneva_tool_output_archive_failed_total{tool="read",cause="unreachable"}'
        values: '0x110 1x10'
    alert_rule_test:
      - eval_time: 120m
        alertname: declared_failure_class_unrecorded
        exp_alerts:
          - exp_labels:
              severity: warning
              class: timeout
      - eval_time: 120m
        alertname: goal_class_not_carried
        exp_alerts:
          - exp_labels:
              severity: warning
              source: host_type
      - eval_time: 120m
        alertname: generated_change_discarded_in_full
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 120m
        alertname: observability_stack_drift_not_repaired
        exp_alerts:
          - exp_labels:
              severity: warning
              manifest: m1
      - eval_time: 120m
        alertname: orphans_unreaped
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 120m
        alertname: landing_mirror_behind
        exp_alerts:
          - exp_labels:
              severity: warning
              mirror: github
      - eval_time: 120m
        alertname: gateway_durable_writes_failing
        exp_alerts:
          - exp_labels:
              severity: warning
              reason: refused
      - eval_time: 120m
        alertname: tool_output_archive_failing
        exp_alerts:
          - exp_labels:
              severity: warning
              tool: read
              cause: unreachable

  # 生成的变更有不忠实的，但同一窗口里也有忠实的：不是「整份丢弃」。
  # 删掉 `unless` 那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'evolution_generated_change_files_total{job="evolution"}'
        values: '0+10x120'
      - series: 'evolution_generated_change_files_faithful{job="evolution"}'
        values: '0+2x120'
      - series: 'evolution_generated_change_hunks_total{job="evolution"}'
        values: '0+20x120'
      - series: 'evolution_generated_change_hunks_faithful{job="evolution"}'
        values: '0x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: generated_change_discarded_in_full
        exp_alerts: []

  # 漂移两行，但这份读数半小时前才开始报：还不知道它是不是一直没被修。
  # 删掉「读数的历史比半小时长」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_observability_drift_lines{manifest="m1"}'
        values: '_x91 2x29'
    alert_rule_test:
      - eval_time: 120m
        alertname: observability_stack_drift_not_repaired
        exp_alerts: []

  # 孤儿三个，但这条读数半小时前才开始报。删掉「读数的历史比半小时长」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_process_zombies'
        values: '_x91 3x29'
    alert_rule_test:
      - eval_time: 120m
        alertname: orphans_unreaped
        exp_alerts: []

  # 持久写失败过，但存储里那份池读数下一刻钟前刚刷新：写失败已经被下一次重写修好了。
  # 删掉「那份读数老过心跳两倍」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_gateway_durable_write_failures_total{reason="refused",job="gateway"}'
        values: '0x110 2x10'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '7100x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: gateway_durable_writes_failing
        exp_alerts: []

  # 存储里那份读数确实很旧，但网关这一侧根本没有失败：不是「写不进去」。
  # 删掉「写失败过」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_gateway_durable_write_failures_total{reason="refused",job="gateway"}'
        values: '0x120'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '1000x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: gateway_durable_writes_failing
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-face-remediation.test.yaml"#,
        contents: r#"# 面漂移里「修复目标交不出去」那条规则的夹具。
#
# 为什么需要：面红着的时候，漂移读数只印一个红。「修复已经进了队列、有人在做了」与
# 「连一个修的人都没被叫到」在这个红上完全同形——2026-10-31 读代码实测，派发那一支
# 只有一条 `warn!`，日志之外没有任何一格。漂移循环每 120 秒重试一次，交出去的那一次
# 不进计数，所以这条计数只在**拒收**时动。
#
# 格子：
#   一格「计数从未出现」：规划器一直收单子，懒计数器没被创建——规则必须静。这一格判的是
#     「缺席不等于出事」，与「拒收」分开；
#   一格「计数平着」：有这条序列但一直没涨，规则也静（判的是增量，不是存在）；
#   一格「一分钟一次、连续一小时」：规划器一直没收单子，规则响，且只带 severity 一个标签。
#
# 跑法：
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-face-remediation.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: face_remediation_could_not_be_submitted

evaluation_interval: 1m

tests:
  # 一、没人拒收过：序列根本不存在。规则必须静——「没被拒」与「没创建」在计数器上同形，
  # 把缺席读成红就是让每一次干净的部署都报一次警。
  - interval: 1m
    input_series:
      - series: 'cogneva_governance_face_state{face="任务管理",state="on_target",namespace="cogneva"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: face_remediation_could_not_be_submitted
        exp_alerts: []

  # 二、序列在、值是平的：有进程写了 0 或写着同一个值，增量是 0。规则静。
  - interval: 1m
    input_series:
      - series: 'cogneva_face_drift_dispatch_failures_total{namespace="cogneva",pod="cogneva-1"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: face_remediation_could_not_be_submitted
        exp_alerts: []

  # 三、每分钟被拒一次，连续一小时：一刻钟那条界早就越过了。规则响。
  - interval: 1m
    input_series:
      - series: 'cogneva_face_drift_dispatch_failures_total{namespace="cogneva",pod="cogneva-1"}'
        values: '0+1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: face_remediation_could_not_be_submitted
        exp_alerts:
          - exp_labels:
              severity: warning
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-flush-verification.test.yaml"#,
        contents: r#"# 刷新批、验证停摆、持有序列、基准载荷、审计请求、知识检索与凭据面那十条读数的单测夹具。
#
# 这一族里有三对「A 失败 unless B 成功」的形状（分析刷新、loki 刷新、知识检索），
# 它们的静格各自单独一格：让成功那一支同时出现，删掉 `unless` 那半那一格会响。
# 注意 `outcome!="failed"` 是字符串不等——`reload_failed` 那种名字**会**算作「非失败」，
# 所以真正的「全失败」要看结局名本身，不要望文生义。
#
# 另有三条只有新鲜度腿（凭据面）或根本没有腿（持有序列、基准载荷、审计请求），
# 夹具只给响格与静格，不假装有可消融的腿。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-flush-verification.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: verification_stopped_moving
# rule: deployment_stopped_moving
# rule: series_held_without_producer
# rule: held_series_check_unreadable
# rule: benchmark_payload_refused_by_canary
# rule: audited_request_refused
# rule: analytics_flush_batches_all_failed
# rule: loki_flush_batches_all_failed
# rule: knowledge_retrieval_backend_errored
# rule: credential_surface_has_open_permissions

evaluation_interval: 1m

tests:
  # 一切正常：没有停下的运行、没有被持有却没人产出的序列、持有检查读得出来、基准载荷没被拒、
  # 审计请求全是 released、两处刷新都有成功、检索有命中、凭据面读数为 0 且新鲜。十条全静。
  - interval: 1m
    input_series:
      - series: 'cogneva_verification_stopped_total{kind="test"}'
        values: '0x60'
      - series: 'cogneva_verification_stopped_total{kind="build"}'
        values: '0x60'
      - series: 'cogneva_metric_held_without_producer'
        values: '0x60'
      - series: 'cogneva_metric_held_unreadable'
        values: '0x60'
      - series: 'memory_operations_total{operation="benchmark_canary_refused"}'
        values: '0x60'
      - series: 'audited_llm_requests_total{outcome="released"}'
        values: '0x40 20x20'
      - series: 'cogneva_analytics_flush_total{outcome="failed",job="analytics"}'
        values: '0x60'
      - series: 'cogneva_analytics_flush_total{outcome="flushed",job="analytics"}'
        values: '0x50 4x10'
      - series: 'cogneva_loki_flush_total{outcome="failed",job="loki"}'
        values: '0x60'
      - series: 'cogneva_loki_flush_total{outcome="flushed",job="loki"}'
        values: '0x50 4x10'
      - series: 'cogneva_knowledge_retrieval_total{outcome="error",layer="vector"}'
        values: '0x60'
      - series: 'cogneva_knowledge_retrieval_total{outcome="hit",layer="vector"}'
        values: '0x50 3x10'
      - series: 'cogneva_backup_run_readings{readout="credential_surface_live"}'
        values: '0x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="credential_surface_live"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: verification_stopped_moving
        exp_alerts: []
      - eval_time: 60m
        alertname: deployment_stopped_moving
        exp_alerts: []
      - eval_time: 60m
        alertname: series_held_without_producer
        exp_alerts: []
      - eval_time: 60m
        alertname: held_series_check_unreadable
        exp_alerts: []
      - eval_time: 60m
        alertname: benchmark_payload_refused_by_canary
        exp_alerts: []
      - eval_time: 60m
        alertname: audited_request_refused
        exp_alerts: []
      - eval_time: 60m
        alertname: analytics_flush_batches_all_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: loki_flush_batches_all_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: knowledge_retrieval_backend_errored
        exp_alerts: []
      - eval_time: 60m
        alertname: credential_surface_has_open_permissions
        exp_alerts: []

  # 都在说坏消息：测试与构建各停下不动一次、两条持有序列读数都在报、基准载荷被拒一次、
  # 审计请求有一次没放行、两处刷新全失败、检索报错、凭据面有一个开放权限。十条全亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_verification_stopped_total{kind="test"}'
        values: '0x50 1x10'
      - series: 'cogneva_verification_stopped_total{kind="build"}'
        values: '0x45 1x15'
      - series: 'cogneva_metric_held_without_producer'
        values: '1x60'
      - series: 'cogneva_metric_held_unreadable'
        values: '1x60'
      - series: 'memory_operations_total{operation="benchmark_canary_refused"}'
        values: '0x50 1x10'
      - series: 'audited_llm_requests_total{outcome="refused"}'
        values: '0x50 2x10'
      - series: 'cogneva_analytics_flush_total{outcome="failed",job="analytics"}'
        values: '0x57 3x3'
      # loki 那条的窗口是 5 分钟（分析是 30 分钟）：窗口左端是开区间，跳变要落在 (55, 60] 里面，
      # 而且窗口里得留一个跳变前的样本——正好压在起点上（t=55）时，窗口里第一个样本已经是新值，
      # increase 读出来仍是 0，这一格就不会响。
      - series: 'cogneva_loki_flush_total{outcome="failed",job="loki"}'
        values: '0x57 2x3'
      - series: 'cogneva_knowledge_retrieval_total{outcome="error",layer="vector"}'
        values: '0x50 4x10'
      - series: 'cogneva_backup_run_readings{readout="credential_surface_live"}'
        values: '1x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="credential_surface_live"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: verification_stopped_moving
        exp_alerts:
          - exp_labels:
              severity: warning
              kind: test
      - eval_time: 60m
        alertname: deployment_stopped_moving
        exp_alerts:
          - exp_labels:
              severity: warning
              kind: build
      - eval_time: 60m
        alertname: series_held_without_producer
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: held_series_check_unreadable
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: benchmark_payload_refused_by_canary
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: audited_request_refused
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: refused
      - eval_time: 60m
        alertname: analytics_flush_batches_all_failed
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: failed
      - eval_time: 60m
        alertname: loki_flush_batches_all_failed
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: failed
      - eval_time: 60m
        alertname: knowledge_retrieval_backend_errored
        exp_alerts:
          - exp_labels:
              severity: warning
              layer: vector
      - eval_time: 60m
        alertname: credential_surface_has_open_permissions
        exp_alerts:
          - exp_labels:
              severity: critical

  # 两处刷新都有失败，但同一窗口里也都有成功的批次：不是「全失败」。
  # 删掉任一条 `unless` 那半，这一格会响对应那条。
  - interval: 1m
    input_series:
      - series: 'cogneva_analytics_flush_total{outcome="failed",job="analytics"}'
        values: '0x57 3x3'
      - series: 'cogneva_analytics_flush_total{outcome="flushed",job="analytics"}'
        values: '0x56 1x4'
      - series: 'cogneva_loki_flush_total{outcome="failed",job="loki"}'
        values: '0x57 2x3'
      - series: 'cogneva_loki_flush_total{outcome="flushed",job="loki"}'
        values: '0x57 1x3'
    alert_rule_test:
      - eval_time: 60m
        alertname: analytics_flush_batches_all_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: loki_flush_batches_all_failed
        exp_alerts: []

  # 检索这一层有报错，但也有命中：不是「后端坏了」。删掉 `unless` 那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_knowledge_retrieval_total{outcome="error",layer="vector"}'
        values: '0x50 4x10'
      - series: 'cogneva_knowledge_retrieval_total{outcome="empty",layer="vector"}'
        values: '0x40 2x20'
    alert_rule_test:
      - eval_time: 60m
        alertname: knowledge_retrieval_backend_errored
        exp_alerts: []

  # 凭据面说有一个开放权限，但这份读数一小时前就停了：现在还有没有不知道。
  # 删掉新鲜度那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_backup_run_readings{readout="credential_surface_live"}'
        values: '1x60'
      - series: 'cogneva_backup_run_readings_observed_timestamp_seconds{readout="credential_surface_live"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: credential_surface_has_open_permissions
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-gitee-token.test.yaml"#,
        contents: r#"# 「贡献令牌该换没换」这一条规则的单测夹具：健康、换不动、以及这一格根本没有。
#
# 这条规则守的是一个**循环还活着、但它的活干不成**的状态：每次交换都失败的那条循环
# 照样按拍打卡，所以它的心跳年龄一直是年轻的、死亡计数一直是 0，一路安静到 24 小时后
# 令牌过期、出口开始 401。写错它的症状是安静——而这正是它要抓的那种安静——所以这里
# 逐格把几种状态钉住：
#
#   - 新鲜：离到期还有一整天，阈值四小时，差是正的，静；
#   - 该换了没换：剩余已经掉到阈值以下并且两小时没回来，响；
#   - 只有一半：两侧那条界缺席时，减法没有样本，静——那不是「换成功了」；
#   - 写者停了：剩余还停在阈值以下，但库里那一行是两小时前的，静。共享表会把一条序列
#     的最后一笔值永远发下去，不要求写者还在写的话，一个死在点火那侧的写者会让这条
#     规则永久点亮、谁也没法熄灭它。写者停了是 background_loop_stalled 的判词。
#
# 界不写常数：两边都是循环自己报的数（剩余多少、阈值多久），所以夹具里改阈值就该改判。
#
# 伴生钟（`_observed_timestamp_seconds`）在每个用例里都要给：它是判「写者还在写」的
# 那一项，缺了它规则整条不响，用例会以「本该响」红掉，而不是以「伴生钟没被读」红掉。
# 新鲜的那份用 `0+60x…`（每分钟涨 60，等于 `time()`），停了的那份用常数。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-gitee-token.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: gitee_token_not_rotated

evaluation_interval: 1m

tests:
  # 刚换过：剩余 86000 秒，阈值 14400，差是 71600，三小时都静。
  # 序列带 pod/container/instance——那是抓取细节，规则把它们聚合掉，不然一次滚动
  # 就会把一次真实的失败拆成两条告警。
  - interval: 1m
    input_series:
      - series: 'cogneva_gitee_token_seconds_to_expiry{pod="sg-1",container="gateway",instance="10.42.0.9:9090"}'
        values: '86000x180'
      - series: 'cogneva_gitee_token_refresh_threshold_seconds{pod="sg-1",container="gateway",instance="10.42.0.9:9090"}'
        values: '14400x180'
      - series: 'cogneva_gitee_token_seconds_to_expiry_observed_timestamp_seconds{pod="sg-1",container="gateway",instance="10.42.0.9:9090"}'
        values: '0+60x180'
    alert_rule_test:
      - eval_time: 180m
        alertname: gitee_token_not_rotated
        exp_alerts: []

  # 换不动：剩余掉到 9000（低于四小时的阈值），一直没回来。半小时那一格还在等
  # （`for_seconds` 是两小时），两个半小时那一格必须已经响了。
  - interval: 1m
    input_series:
      - series: 'cogneva_gitee_token_seconds_to_expiry{pod="sg-1",container="gateway",instance="10.42.0.9:9090"}'
        values: '9000x180'
      - series: 'cogneva_gitee_token_refresh_threshold_seconds{pod="sg-1",container="gateway",instance="10.42.0.9:9090"}'
        values: '14400x180'
      - series: 'cogneva_gitee_token_seconds_to_expiry_observed_timestamp_seconds{pod="sg-1",container="gateway",instance="10.42.0.9:9090"}'
        values: '0+60x180'
    alert_rule_test:
      - eval_time: 30m
        alertname: gitee_token_not_rotated
        exp_alerts: []
      - eval_time: 150m
        alertname: gitee_token_not_rotated
        exp_alerts:
          - exp_labels:
              severity: warning

  # 阈值那一侧缺席（配置没读到、或者这个进程还没起循环）：减法没有样本，静。
  # 「不知道界在哪」不能读成「已经越界」。
  - interval: 1m
    input_series:
      - series: 'cogneva_gitee_token_seconds_to_expiry{pod="sg-1",container="gateway",instance="10.42.0.9:9090"}'
        values: '300x180'
      - series: 'cogneva_gitee_token_seconds_to_expiry_observed_timestamp_seconds{pod="sg-1",container="gateway",instance="10.42.0.9:9090"}'
        values: '0+60x180'
    alert_rule_test:
      - eval_time: 150m
        alertname: gitee_token_not_rotated
        exp_alerts: []

  # 两侧都在，但界是循环自己报的：把阈值抬到比剩余还高就该响——判据跟着配置走，
  # 不跟着规则里写死的数走。
  - interval: 1m
    input_series:
      - series: 'cogneva_gitee_token_seconds_to_expiry{pod="sg-1",container="gateway",instance="10.42.0.9:9090"}'
        values: '9000x180'
      - series: 'cogneva_gitee_token_refresh_threshold_seconds{pod="sg-1",container="gateway",instance="10.42.0.9:9090"}'
        values: '12000x180'
      - series: 'cogneva_gitee_token_seconds_to_expiry_observed_timestamp_seconds{pod="sg-1",container="gateway",instance="10.42.0.9:9090"}'
        values: '0+60x180'
    alert_rule_test:
      - eval_time: 150m
        alertname: gitee_token_not_rotated
        exp_alerts:
          - exp_labels:
              severity: warning

  # 写者停了：剩余与阈值还是上面那副「该换了没换」的样子，但伴生钟停在 0，两个半小时
  # 那一格它已经 9000 秒没有新行了——比规则允许的两小时旧。静。
  # 这一格与上一格只差伴生钟一条：去掉写者判据，它就会红。
  - interval: 1m
    input_series:
      - series: 'cogneva_gitee_token_seconds_to_expiry{pod="sg-1",container="gateway",instance="10.42.0.9:9090"}'
        values: '9000x180'
      - series: 'cogneva_gitee_token_refresh_threshold_seconds{pod="sg-1",container="gateway",instance="10.42.0.9:9090"}'
        values: '14400x180'
      - series: 'cogneva_gitee_token_seconds_to_expiry_observed_timestamp_seconds{pod="sg-1",container="gateway",instance="10.42.0.9:9090"}'
        values: '0x180'
    alert_rule_test:
      - eval_time: 150m
        alertname: gitee_token_not_rotated
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-host-readings.test.yaml"#,
        contents: r#"# 宿主那十条读数的单测夹具：磁盘趋势、构建盘余量、三种压力、内存余量、CPU 占用份额、
# slice 匿名内存地板、台账里的节点与 slice 可见性。
#
# 这一族守的是「这台机器还有多少余量」，坏掉的症状全是安静或恒亮：界写反（`<` 与 `>`）、
# 把单位写错（字节当 GiB）、或者把「读数刚出现」当成「持续了半小时」。
#
# 每条静格的理由：
#   - 七条阈值：数值离界远一点必须是静的。界写反的规则在这里会亮。
#   - `host_slice_anon_floor_unmeasured` / `host_ledger_slices_invisible`：两条腿——
#     值越界**且**「半小时前就已经存在」。刚出现的越界不归它们问，那是另一条规则的事。
#     静格用「只有最近十分钟才出现」构造。
#   - 前者的地板是节点 MemTotal 的 13%，所以每一格（包括静格与那条只有十分钟的格）都要给
#     `node_memory_MemTotal_bytes`。分母缺席时这一条比不出来，静格会**因为分母没了才静**，
#     于是静格照样绿而它没在判任何东西——只有「快满」那格会露馅（它要这条真的响起来）。
#   - `host_ledger_node_unreported`：台账里点了名的节点不报；只报台账从没见过的。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-host-readings.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: host_disk_trend_approaching_full
# rule: host_build_volume_free_low
# rule: host_pressure_cpu_high
# rule: host_pressure_io_high
# rule: host_memory_available_low
# rule: host_cpu_busy_share_high
# rule: host_pressure_memory_high
# rule: host_slice_anon_floor_unmeasured
# rule: host_ledger_node_unreported
# rule: host_ledger_slices_invisible

evaluation_interval: 1m

tests:
  # 例如一台宽裕的机器：磁盘趋势还有十二天、构建盘 64 GiB、三种压力都低、内存 40 GiB、
  # CPU 用了 0.4 核、user.slice 匿名内存 4 GiB（例如节点 64 GiB，13% 是 8.9 GiB）、
  # 台账认得这台节点且三个 slice 都读得到。十条全静。
  - interval: 1m
    input_series:
      - series: 'disk_trend_days_to_full_recent_margin'
        values: '12x60'
      - series: 'cogneva_host_disk_free_bytes'
        values: '68719476736x60'
      - series: 'cogneva_host_pressure_avg60{resource="cpu"}'
        values: '12x60'
      - series: 'cogneva_host_pressure_avg60{resource="io"}'
        values: '20x60'
      - series: 'cogneva_host_pressure_avg60{resource="memory"}'
        values: '3x60'
      - series: 'cogneva_host_memory_available_bytes'
        values: '42949672960x60'
      - series: 'cogneva_host_cpu_busy_cores'
        values: '8x60'
      - series: 'cogneva_host_cpu_cores'
        values: '20x60'
      - series: 'cogneva_host_slice_anon_bytes{node="n1",slice="user.slice"}'
        values: '4294967296x60'
      # 例如这台节点自己的 MemTotal（64 GiB）。地板 = 它的 13% = 8.9 GiB。
      - series: 'node_memory_MemTotal_bytes{node="n1"}'
        values: '68719476736x60'
      - series: 'kube_node_info{node="n1"}'
        values: '1x60'
      - series: 'cogneva_host_ledger_node_info{node="n1"}'
        values: '1x60'
      - series: 'cogneva_host_ledger_slices_readable{node="n1"}'
        values: '4x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: host_disk_trend_approaching_full
        exp_alerts: []
      - eval_time: 60m
        alertname: host_build_volume_free_low
        exp_alerts: []
      - eval_time: 60m
        alertname: host_pressure_cpu_high
        exp_alerts: []
      - eval_time: 60m
        alertname: host_pressure_io_high
        exp_alerts: []
      - eval_time: 60m
        alertname: host_memory_available_low
        exp_alerts: []
      - eval_time: 60m
        alertname: host_cpu_busy_share_high
        exp_alerts: []
      - eval_time: 60m
        alertname: host_pressure_memory_high
        exp_alerts: []
      - eval_time: 60m
        alertname: host_slice_anon_floor_unmeasured
        exp_alerts: []
      - eval_time: 60m
        alertname: host_ledger_node_unreported
        exp_alerts: []
      - eval_time: 60m
        alertname: host_ledger_slices_invisible
        exp_alerts: []

  # 例如一台快满的机器：磁盘趋势负三天（已经过了推算的满日）、构建盘 10 GiB、三种压力都高、
  # 例如内存 8 GiB、CPU 用了 19/20 = 0.95 核、user.slice 匿名内存 10 GiB 且持续了半小时、
  # 台账里有 n1 却没有 n2（集群里有这台节点）、n1 的 slice 只读到两个。十条全亮。
  - interval: 1m
    input_series:
      - series: 'disk_trend_days_to_full_recent_margin'
        values: '-3x60'
      - series: 'cogneva_host_disk_free_bytes'
        values: '10737418240x60'
      - series: 'cogneva_host_pressure_avg60{resource="cpu"}'
        values: '45x60'
      - series: 'cogneva_host_pressure_avg60{resource="io"}'
        values: '95x60'
      - series: 'cogneva_host_pressure_avg60{resource="memory"}'
        values: '25x60'
      - series: 'cogneva_host_memory_available_bytes'
        values: '8589934592x60'
      - series: 'cogneva_host_cpu_busy_cores'
        values: '19x60'
      - series: 'cogneva_host_cpu_cores'
        values: '20x60'
      - series: 'cogneva_host_slice_anon_bytes{node="n1",slice="user.slice"}'
        values: '10737418240x60'
      # 同一个分母：例如 64 GiB 的 13% 是 8.9 GiB，10 GiB 越过去了。
      - series: 'node_memory_MemTotal_bytes{node="n1"}'
        values: '68719476736x60'
      - series: 'kube_node_info{node="n1"}'
        values: '1x60'
      - series: 'kube_node_info{node="n2"}'
        values: '1x60'
      - series: 'cogneva_host_ledger_node_info{node="n1"}'
        values: '1x60'
      - series: 'cogneva_host_ledger_slices_readable{node="n1"}'
        values: '2x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: host_disk_trend_approaching_full
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: host_build_volume_free_low
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: host_pressure_cpu_high
        exp_alerts:
          - exp_labels:
              severity: warning
              resource: cpu
      - eval_time: 60m
        alertname: host_pressure_io_high
        exp_alerts:
          - exp_labels:
              severity: warning
              resource: io
      - eval_time: 60m
        alertname: host_memory_available_low
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: host_cpu_busy_share_high
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: host_pressure_memory_high
        exp_alerts:
          - exp_labels:
              severity: warning
              resource: memory
      - eval_time: 60m
        alertname: host_slice_anon_floor_unmeasured
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
      - eval_time: 60m
        alertname: host_ledger_node_unreported
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n2
      - eval_time: 60m
        alertname: host_ledger_slices_invisible
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1

  # user.slice 的匿名内存越过了地板，但这条读数才出现了十分钟：半小时那一腿不成立 ⇒ 静。
  # 这一格守的是「越界」与「越界了半小时」的差——删掉第二腿，一个刚起来的读数会被读成
  # 「地板被穿透了半小时」。（输入是一条 10 GiB 的常量序列——例如最近十五分钟一直是 10 GiB，所以第一腿成立。）
  - interval: 1m
    input_series:
      - series: 'cogneva_host_slice_anon_bytes{node="n1",slice="user.slice"}'
        values: '10737418240x10'
      # 这条格要证明的是第二腿（覆盖条件），第一腿必须真成立：越界了，只是才十分钟。
      # 少了这个分母，第一腿无从比较，删掉第二腿它也照样静——那是橡皮图章。
      - series: 'node_memory_MemTotal_bytes{node="n1"}'
        values: '68719476736x10'
    alert_rule_test:
      - eval_time: 10m
        alertname: host_slice_anon_floor_unmeasured
        exp_alerts: []

  # 同一个形状用在 slice 可见性上：只读到两个 slice，但这条读数才出现了十分钟 ⇒ 静。
  - interval: 1m
    input_series:
      - series: 'cogneva_host_ledger_slices_readable{node="n1"}'
        values: '2x10'
    alert_rule_test:
      - eval_time: 10m
        alertname: host_ledger_slices_invisible
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-image-governance-change.test.yaml"#,
        contents: r#"# 镜像存储、治理面与变更流那十五条读数的单测夹具。
#
# image 一族守的是「节点上的镜像盘」：占用超过两成、扫描停了、读不全、kubelet 已经动手
# 回收、盘过 85% 而 kubelet 一小时没回收。第五条带 `unless`：盘满但 kubelet 刚回收过
# 就不是「没人管」，那两格（第二格与第三格）只在回收发生在不在最近一小时上分开。
#
# governance 一族守的是「面主在不在岗、读数在不在写」：
#   - `face_not_on_target` 有两条排除：`state!="on_target"` 与一个状态白名单
#     （owner_idle / witness_is_owner / deputy_overlap / unread）。第四格同时喂进
#     on_target、unread 与 drifted，只有 drifted 该亮——删掉任一条排除都会多亮一条。
#   - `ceiling_not_enforced` 是「漂移字段大于零**且**这条读数存在超过半小时」：
#     第六格只用二十分钟历史，静。
#   - `reading_stopped` 判的是**一条都没有**：第五格把整个读数撤掉。
#
# change 一族守的是「变更有没有走到落地」：diff 只从非树来源来、漏斗只有退役没有落地、
# 漏斗里有归属不明的、落地失败的理由（五种算，别的不算）、分档路由从没走过真闸。
# 五条里有三条是「A 在涨、B 没涨」的形状，第七格是它们的「两半都在」静格。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-image-governance-change.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: image_store_bytes_high
# rule: image_store_scan_stale
# rule: image_store_incomplete
# rule: image_store_reclaimed_by_kubelet
# rule: image_store_over_the_watermark_without_a_gc
# rule: governance_ceiling_not_enforced
# rule: governance_comparison_unreadable
# rule: governance_face_not_on_target
# rule: governance_face_unread
# rule: governance_face_reading_stopped
# rule: change_diff_never_harvested
# rule: change_funnel_never_lands
# rule: change_funnel_unattributed
# rule: change_landing_failures
# rule: change_tier_routing_inert

evaluation_interval: 1m

tests:
  # 一切正常：镜像盘占一成、扫描十分钟前、十个分片全读到、kubelet 没回收过、根盘半满；
  # 治理漂移字段为零、没有比较失败、面在岗、读数在写；变更 diff 从树来、漏斗有落地、
  # 没有归属不明的、落地失败为零、真闸在走。十五条全静。
  - interval: 1m
    input_series:
      - series: 'cogneva_image_store_bytes{node="n1"}'
        values: '100x60'
      - series: 'kube_node_status_capacity{node="n1",resource="ephemeral_storage",unit="byte"}'
        values: '1000x60'
      - series: 'cogneva_image_store_age_seconds{node="n1"}'
        values: '600x60'
      - series: 'cogneva_image_store_parts{node="n1"}'
        values: '10x60'
      - series: 'cogneva_image_store_readable{node="n1"}'
        values: '10x60'
      - series: 'kubelet_image_garbage_collected_total{node="n1",reason="space"}'
        values: '0x60'
      - series: 'node_filesystem_avail_bytes{node="n1",mountpoint="/",fstype="ext4"}'
        values: '500x60'
      - series: 'node_filesystem_size_bytes{node="n1",mountpoint="/",fstype="ext4"}'
        values: '1000x60'
      - series: 'cogneva_governance_drift_fields'
        values: '0x60'
      - series: 'cogneva_governance_check_failures_total{namespace="cogneva",reason="api"}'
        values: '0x60'
      - series: 'cogneva_governance_face_state{face="resource",state="on_target"}'
        values: '1x60'
      - series: 'collab_change_diff_source_total{source="tree"}'
        values: '0x50 1x10'
      - series: 'cogneva_change_fate_total{intent="fix",fate="retired"}'
        values: '0x60'
      - series: 'cogneva_change_fate_total{intent="fix",fate="landed"}'
        values: '0x60'
      - series: 'cogneva_change_funnel{intent="unattributed",stage="parse"}'
        values: '0x60'
      - series: 'cogneva_change_funnel_observed_timestamp_seconds{intent="unattributed",stage="parse"}'
        values: '3500x60'
      - series: 'cogneva_landing_failures_total{category="rejected"}'
        values: '0x60'
      - series: 'cogneva_change_tier_total{tier="real_gate"}'
        values: '0x50 1x10'
    alert_rule_test:
      - eval_time: 60m
        alertname: image_store_bytes_high
        exp_alerts: []
      - eval_time: 60m
        alertname: image_store_scan_stale
        exp_alerts: []
      - eval_time: 60m
        alertname: image_store_incomplete
        exp_alerts: []
      - eval_time: 60m
        alertname: image_store_reclaimed_by_kubelet
        exp_alerts: []
      - eval_time: 60m
        alertname: image_store_over_the_watermark_without_a_gc
        exp_alerts: []
      - eval_time: 60m
        alertname: governance_ceiling_not_enforced
        exp_alerts: []
      - eval_time: 60m
        alertname: governance_comparison_unreadable
        exp_alerts: []
      - eval_time: 60m
        alertname: governance_face_not_on_target
        exp_alerts: []
      - eval_time: 60m
        alertname: governance_face_unread
        exp_alerts: []
      - eval_time: 60m
        alertname: governance_face_reading_stopped
        exp_alerts: []
      - eval_time: 60m
        alertname: change_diff_never_harvested
        exp_alerts: []
      - eval_time: 60m
        alertname: change_funnel_never_lands
        exp_alerts: []
      - eval_time: 60m
        alertname: change_funnel_unattributed
        exp_alerts: []
      - eval_time: 60m
        alertname: change_landing_failures
        exp_alerts: []
      - eval_time: 60m
        alertname: change_tier_routing_inert
        exp_alerts: []

  # 镜像盘占三成、扫描五十分钟没跑、十个分片只读到八个、kubelet 两小时前因为空间回收过；
  # 根盘用了九成，而最近一小时没有再回收。五条全亮。
  - interval: 5m
    input_series:
      - series: 'cogneva_image_store_bytes{node="n1"}'
        values: '300x36'
      - series: 'kube_node_status_capacity{node="n1",resource="ephemeral_storage",unit="byte"}'
        values: '1000x36'
      - series: 'cogneva_image_store_age_seconds{node="n1"}'
        values: '3000x36'
      - series: 'cogneva_image_store_parts{node="n1"}'
        values: '10x36'
      - series: 'cogneva_image_store_readable{node="n1"}'
        values: '8x36'
      - series: 'kubelet_image_garbage_collected_total{node="n1",reason="space"}'
        values: '0x12 1x24'
      - series: 'node_filesystem_avail_bytes{node="n1",mountpoint="/",fstype="ext4"}'
        values: '100x36'
      - series: 'node_filesystem_size_bytes{node="n1",mountpoint="/",fstype="ext4"}'
        values: '1000x36'
    alert_rule_test:
      - eval_time: 3h
        alertname: image_store_bytes_high
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
      - eval_time: 3h
        alertname: image_store_scan_stale
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
      - eval_time: 3h
        alertname: image_store_incomplete
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
      - eval_time: 3h
        alertname: image_store_reclaimed_by_kubelet
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
      - eval_time: 3h
        alertname: image_store_over_the_watermark_without_a_gc
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1

  # 同样是用了九成的根盘，但 kubelet 五分钟前刚回收过：这是「有人管」，静。
  # 删掉 `unless` 那半，这一格会响。
  - interval: 5m
    input_series:
      - series: 'kubelet_image_garbage_collected_total{node="n1",reason="space"}'
        values: '0x34 1x2'
      - series: 'node_filesystem_avail_bytes{node="n1",mountpoint="/",fstype="ext4"}'
        values: '100x36'
      - series: 'node_filesystem_size_bytes{node="n1",mountpoint="/",fstype="ext4"}'
        values: '1000x36'
    alert_rule_test:
      - eval_time: 3h
        alertname: image_store_over_the_watermark_without_a_gc
        exp_alerts: []

  # 治理面：漂移字段两小时一直是 3、比较失败涨了七次、安全面在 drifted、资源面读不出来。
  # 四条亮；同一格里 `reading_stopped` 静（读数在写，只是写的是坏消息）。
  - interval: 1m
    input_series:
      - series: 'cogneva_governance_drift_fields'
        values: '3x120'
      - series: 'cogneva_governance_check_failures_total{namespace="cogneva",reason="api"}'
        values: '0x110 7x10'
      - series: 'cogneva_governance_face_state{face="security",state="drifted"}'
        values: '1x120'
      - series: 'cogneva_governance_face_state{face="resource",state="unread"}'
        values: '1x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: governance_ceiling_not_enforced
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 120m
        alertname: governance_comparison_unreadable
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
              reason: api
      - eval_time: 120m
        alertname: governance_face_not_on_target
        exp_alerts:
          - exp_labels:
              severity: warning
              face: security
              state: drifted
      - eval_time: 120m
        alertname: governance_face_unread
        exp_alerts:
          - exp_labels:
              severity: warning
              face: resource
      - eval_time: 120m
        alertname: governance_face_reading_stopped
        exp_alerts: []

  # 治理面的读数一条都没有：`reading_stopped` 亮，而 `face_unread` / `face_not_on_target`
  # 静——「没写」与「写的是 unread」是两件事。
  - interval: 1m
    input_series: []
    alert_rule_test:
      - eval_time: 60m
        alertname: governance_face_reading_stopped
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: governance_face_unread
        exp_alerts: []
      - eval_time: 60m
        alertname: governance_face_not_on_target
        exp_alerts: []

  # 漂移字段是 3，但这条读数只有二十分钟历史：还不够判「半小时里一直有漂移」。
  # 删掉「读数存在超过半小时」那条腿，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_governance_drift_fields'
        values: '3x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: governance_ceiling_not_enforced
        exp_alerts: []

  # 变更流在说坏消息：diff 只从 api 来（树上一份没有）、fix 这个意图只退役没落地、
  # 漏斗里有两个归属不明的、落地失败里有两次 rejected、分档只走 fast 没走真闸。五条亮。
  - interval: 1h
    input_series:
      - series: 'collab_change_diff_source_total{source="api"}'
        values: '0x20 5x6'
      - series: 'cogneva_change_fate_total{intent="fix",fate="retired"}'
        values: '0x20 2x6'
      - series: 'cogneva_change_fate_total{intent="fix",fate="landed"}'
        values: '0x26'
      - series: 'cogneva_change_funnel{intent="unattributed",stage="parse"}'
        values: '2x26'
      - series: 'cogneva_change_funnel_observed_timestamp_seconds{intent="unattributed",stage="parse"}'
        values: '91800x26'
      # 窗口是 6 小时、左端开区间：跳变落在 t=22h，窗口 (20h, 26h] 里先留一个 0 的样本，
      # 压在 20h 上 increase 读出来是 0，这一格就不会响。
      - series: 'cogneva_landing_failures_total{category="rejected"}'
        values: '0x22 2x4'
      - series: 'cogneva_landing_failures_total{category="other"}'
        values: '0x20 9x6'
      - series: 'cogneva_change_tier_total{tier="fast"}'
        values: '0x20 3x6'
    alert_rule_test:
      - eval_time: 26h
        alertname: change_diff_never_harvested
        exp_alerts:
          - exp_labels:
              severity: warning
              source: api
      - eval_time: 26h
        alertname: change_funnel_never_lands
        exp_alerts:
          - exp_labels:
              severity: warning
              intent: fix
      - eval_time: 26h
        alertname: change_funnel_unattributed
        exp_alerts:
          - exp_labels:
              severity: warning
      # `other` 涨了九次，但它不在那五类里：结果只该有 rejected 一条。
      - eval_time: 26h
        alertname: change_landing_failures
        exp_alerts:
          - exp_labels:
              severity: warning
              category: rejected
      - eval_time: 26h
        alertname: change_tier_routing_inert
        exp_alerts:
          - exp_labels:
              severity: warning

  # 同样的形状，但「另一半」也在涨：树上的 diff 在来、fix 也有落地、真闸也在走……
  # 四条全静。删掉任一条 `unless` / 落地那一腿，这一格会先响。
  - interval: 1h
    input_series:
      - series: 'collab_change_diff_source_total{source="api"}'
        values: '0x20 5x6'
      - series: 'collab_change_diff_source_total{source="tree"}'
        values: '0x20 4x6'
      - series: 'cogneva_change_fate_total{intent="fix",fate="retired"}'
        values: '0x20 2x6'
      - series: 'cogneva_change_fate_total{intent="fix",fate="landed"}'
        values: '0x20 1x6'
      - series: 'cogneva_change_funnel{intent="unattributed",stage="parse"}'
        values: '2x26'
      - series: 'cogneva_change_funnel_observed_timestamp_seconds{intent="unattributed",stage="parse"}'
        values: '0x26'
      - series: 'cogneva_change_tier_total{tier="fast"}'
        values: '0x20 3x6'
      - series: 'cogneva_change_tier_total{tier="real_gate"}'
        values: '0x20 1x6'
    alert_rule_test:
      - eval_time: 26h
        alertname: change_diff_never_harvested
        exp_alerts: []
      - eval_time: 26h
        alertname: change_funnel_never_lands
        exp_alerts: []
      - eval_time: 26h
        alertname: change_tier_routing_inert
        exp_alerts: []
      # 漏斗里有归属不明的，但那条读数是二十六小时前的：不再归它问。
      - eval_time: 26h
        alertname: change_funnel_unattributed
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-infra-floors.test.yaml"#,
        contents: r#"# 命名空间配额、数据卷超声明、沙盒 OOM、ralph 终止数、分区维护欠账、
# GitOps 拉取失败、PG 连接池上限没量出来、工作负载没有可用副本那十条读数的夹具。
#
# 形状上有三种：
#   1. 比值型（配额、数据卷）：左边按 (namespace, resource|pvc) 聚合，右边靠 `on(...)` 对齐。
#      比值本身没有新鲜度腿——两边的读数一起停住时它仍然有值，这是这一族的缺口，夹具不补。
#   2. 计数增量型（OOM、ralph、分区）：窗口里的跳变。跳变必须落在窗口**内部**，压在
#      窗口起点上 increase 读出来是 0——本文件所有跳变都放在 t=50，窗口是 30m/1h。
#   3. 新鲜度合取型（PG 上限、GitOps 拉取）：值本身加上「观测时间戳在一刻钟/半小时内」。
#      这两条的静格各自把时间戳钉死，删掉新鲜度那半那一格会响。
#
# `cogneva_workload_metrics_unscraped` 是五条链的 `and`/`unless`：
#   容器信息 and 相位 Running == 1 and 启动超过一刻钟 unless 归 Job 管 unless 一刻钟里抓过
#   unless Pod 声明了读数靠推（`cogneva.io/readings-delivery=push`）。
#   它的静格各自证后半截的两条：「一刻钟里抓过」一格、「声明了靠推」一格——后者是
#   进程采集器那种**没有 /metrics** 的工作负载，不排除它，那条告警就永远亮着一条谁也
#   动不了的警告。`and on(pod)` 只看 pod，不看 namespace——夹具序列都带 namespace
#   才不会互相错配。
#
# `workload_no_available_replica` 有三条腿：可用副本最大值 < 1、声明副本 > 0、
#   且这条读数存在超过半小时（`count_over_time[1h] > count_over_time[30m]`）。
#   后两条各有一格静格。
#
# `baseline_port_tick_failing_every_round` 要求「两小时里每一分钟都在失败」且「读数存在超过两小时」，
#   所以它要跑满四小时；用 `_` 空采样把「读数刚出现」造出来，证第二条腿。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-infra-floors.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: namespace_quota_near_ceiling
# rule: sandbox_command_oom_killed
# rule: ralph_loop_terminations_high
# rule: cogneva_workload_metrics_unscraped
# rule: data_volume_over_declared_size
# rule: pg_pool_ceiling_unmeasured
# rule: pg_pool_connections_saturated
# rule: workload_no_available_replica
# rule: gitops_pull_failed
# rule: baseline_port_tick_failing_every_round
# rule: partition_maintenance_round_came_up_short

evaluation_interval: 1m

tests:
  # 一切正常：配额用了一半、没有 OOM、没有终止、Pod 在跑且被抓着、数据卷用了一半、
  # PG 上限量得出来且在、副本都在、拉取没失败、分区维护没欠账。九条全静
  # （`baseline_port_tick_failing_every_round` 的静格在最后，它要跑四小时）。
  - interval: 1m
    input_series:
      - series: 'kube_resourcequota{namespace="cogneva",resource="requests.cpu",type="used"}'
        values: '50x60'
      - series: 'kube_resourcequota{namespace="cogneva",resource="requests.cpu",type="hard"}'
        values: '100x60'
      - series: 'sandbox_oom_kills_total{namespace="cogneva"}'
        values: '0x60'
      - series: 'ralph_terminations_total'
        values: '0x60'
      - series: 'kube_pod_container_info{namespace="cogneva",pod="p1",image="cogneva/app:1"}'
        values: '1x60'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="p1",phase="Running"}'
        values: '1x60'
      - series: 'kube_pod_start_time{namespace="cogneva",pod="p1"}'
        values: '3500x60'
      - series: 'up{namespace="cogneva",pod="p1"}'
        values: '1x60'
      - series: 'cogneva_data_volume_used_bytes{namespace="cogneva",persistentvolumeclaim="data"}'
        values: '50x60'
      - series: 'kube_persistentvolumeclaim_resource_requests_storage_bytes{namespace="cogneva",persistentvolumeclaim="data"}'
        values: '100x60'
      - series: 'cogneva_pg_pool_max_connections{pool="pg",source="server_unreadable"}'
        values: '0x60'
      - series: 'cogneva_pg_pool_max_connections_observed_timestamp_seconds{pool="pg",source="server_unreadable"}'
        values: '3500x60'
      - series: 'kube_deployment_status_replicas_available{namespace="cogneva",deployment="app"}'
        values: '2x60'
      - series: 'kube_deployment_spec_replicas{namespace="cogneva",deployment="app"}'
        values: '2x60'
      - series: 'gitops_pull_failed'
        values: '0x60'
      - series: 'gitops_pull_failed_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'cogneva_partition_maintenance_failures_total'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: namespace_quota_near_ceiling
        exp_alerts: []
      - eval_time: 60m
        alertname: sandbox_command_oom_killed
        exp_alerts: []
      - eval_time: 60m
        alertname: ralph_loop_terminations_high
        exp_alerts: []
      - eval_time: 60m
        alertname: cogneva_workload_metrics_unscraped
        exp_alerts: []
      - eval_time: 60m
        alertname: data_volume_over_declared_size
        exp_alerts: []
      - eval_time: 60m
        alertname: pg_pool_ceiling_unmeasured
        exp_alerts: []
      - eval_time: 60m
        alertname: workload_no_available_replica
        exp_alerts: []
      - eval_time: 60m
        alertname: gitops_pull_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: partition_maintenance_round_came_up_short
        exp_alerts: []

  # 都在说坏消息：配额到了 95%、半小时里 OOM 两次、ralph 被终止 25 次、
  # 一个跑了一小时的 cogneva Pod 没有任何抓取样本、数据卷用了 150% 的声明大小、
  # PG 上限读不出来且这条读数在、部署一个可用副本都没有、GitOps 拉取失败、分区维护失败一次。
  # 九条全亮。
  - interval: 1m
    input_series:
      - series: 'kube_resourcequota{namespace="cogneva",resource="requests.cpu",type="used"}'
        values: '95x60'
      - series: 'kube_resourcequota{namespace="cogneva",resource="requests.cpu",type="hard"}'
        values: '100x60'
      - series: 'sandbox_oom_kills_total{namespace="cogneva"}'
        values: '0x50 2x10'
      - series: 'ralph_terminations_total'
        values: '0x50 25x10'
      - series: 'kube_pod_container_info{namespace="cogneva",pod="p2",image="cogneva/app:1"}'
        values: '1x60'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="p2",phase="Running"}'
        values: '1x60'
      - series: 'kube_pod_start_time{namespace="cogneva",pod="p2"}'
        values: '0x60'
      - series: 'cogneva_data_volume_used_bytes{namespace="cogneva",persistentvolumeclaim="data"}'
        values: '150x60'
      - series: 'kube_persistentvolumeclaim_resource_requests_storage_bytes{namespace="cogneva",persistentvolumeclaim="data"}'
        values: '100x60'
      - series: 'cogneva_pg_pool_max_connections{pool="pg",source="server_unreadable"}'
        values: '1x60'
      - series: 'cogneva_pg_pool_max_connections_observed_timestamp_seconds{pool="pg",source="server_unreadable"}'
        values: '3500x60'
      - series: 'kube_deployment_status_replicas_available{namespace="cogneva",deployment="app"}'
        values: '0x60'
      - series: 'kube_deployment_spec_replicas{namespace="cogneva",deployment="app"}'
        values: '1x60'
      - series: 'gitops_pull_failed'
        values: '1x60'
      - series: 'gitops_pull_failed_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'cogneva_partition_maintenance_failures_total'
        values: '0x50 1x10'
    alert_rule_test:
      - eval_time: 60m
        alertname: namespace_quota_near_ceiling
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
              resource: requests.cpu
      - eval_time: 60m
        alertname: sandbox_command_oom_killed
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
      - eval_time: 60m
        alertname: ralph_loop_terminations_high
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: cogneva_workload_metrics_unscraped
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: data_volume_over_declared_size
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
              persistentvolumeclaim: data
      - eval_time: 60m
        alertname: pg_pool_ceiling_unmeasured
        exp_alerts:
          - exp_labels:
              severity: warning
              pool: pg
              source: server_unreadable
      - eval_time: 60m
        alertname: workload_no_available_replica
        exp_alerts:
          - exp_labels:
              severity: critical
              namespace: cogneva
              deployment: app
      - eval_time: 60m
        alertname: gitops_pull_failed
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: partition_maintenance_round_came_up_short
        exp_alerts:
          - exp_labels:
              severity: warning

  # 两条界各差一口气：配额 50%、ralph 只被终止 15 次（界是超过 20）。都静。
  - interval: 1m
    input_series:
      - series: 'kube_resourcequota{namespace="cogneva",resource="requests.cpu",type="used"}'
        values: '50x60'
      - series: 'kube_resourcequota{namespace="cogneva",resource="requests.cpu",type="hard"}'
        values: '100x60'
      - series: 'ralph_terminations_total'
        values: '0x50 15x10'
    alert_rule_test:
      - eval_time: 60m
        alertname: namespace_quota_near_ceiling
        exp_alerts: []
      - eval_time: 60m
        alertname: ralph_loop_terminations_high
        exp_alerts: []

  # 同上那个跑了一小时的 Pod，但一刻钟里抓过它：不是「没被抓」。删掉
  # `unless on(pod) present_over_time(...)` 那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'kube_pod_container_info{namespace="cogneva",pod="p2",image="cogneva/app:1"}'
        values: '1x60'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="p2",phase="Running"}'
        values: '1x60'
      - series: 'kube_pod_start_time{namespace="cogneva",pod="p2"}'
        values: '0x60'
      - series: 'up{namespace="cogneva",pod="p2"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: cogneva_workload_metrics_unscraped
        exp_alerts: []

  # 同样是 cogneva 的 Pod，但它归一个 Job 管：Job 的生命周期短，抓不抓得到不归这条问。
  # 删掉 `unless on(pod) kube_pod_owner{...}` 那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'kube_pod_container_info{namespace="cogneva",pod="p3",image="cogneva/app:1"}'
        values: '1x60'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="p3",phase="Running"}'
        values: '1x60'
      - series: 'kube_pod_start_time{namespace="cogneva",pod="p3"}'
        values: '0x60'
      - series: 'kube_pod_owner{namespace="cogneva",pod="p3",owner_kind="Job",owner_name="j1"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: cogneva_workload_metrics_unscraped
        exp_alerts: []

  # PG 上限说读不出来，但这条读数一小时前就停了：现在是什么状态不知道。
  # 删掉新鲜度那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_pg_pool_max_connections{pool="pg",source="server_unreadable"}'
        values: '1x60'
      - series: 'cogneva_pg_pool_max_connections_observed_timestamp_seconds{pool="pg",source="server_unreadable"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: pg_pool_ceiling_unmeasured
        exp_alerts: []

  # 拉取失败过，但这条读数一小时前就停了。删掉新鲜度那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'gitops_pull_failed'
        values: '1x60'
      - series: 'gitops_pull_failed_observed_timestamp_seconds'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: gitops_pull_failed
        exp_alerts: []

  # 一个可用副本都没有，但部署本来就不该有副本（声明为 0）：不归这条问。
  # 删掉「声明副本 > 0」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'kube_deployment_status_replicas_available{namespace="cogneva",deployment="app"}'
        values: '0x60'
      - series: 'kube_deployment_spec_replicas{namespace="cogneva",deployment="app"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: workload_no_available_replica
        exp_alerts: []

  # 同样的零可用副本，但这条读数只有 25 分钟的历史：还不知道它是不是一直这样。
  # 删掉「读数的历史比半小时长」那半，这一格会响。
  # 起点不能正好压在 t=30 上：30m 子查询左端开区间，那一格样本只落进 1h 那边，
  # count 差 1 就被读成「比半小时老」，读的是分辨率而不是历史。
  - interval: 1m
    input_series:
      - series: 'kube_deployment_status_replicas_available{namespace="cogneva",deployment="app"}'
        values: '_x35 0x25'
      - series: 'kube_deployment_spec_replicas{namespace="cogneva",deployment="app"}'
        values: '_x35 1x25'
    alert_rule_test:
      - eval_time: 60m
        alertname: workload_no_available_replica
        exp_alerts: []

  # 端口基线那一轮两小时里每一分钟都在失败，读数也够老（四小时前就有）：亮。
  - interval: 1m
    input_series:
      - series: 'baseline_port_tick_failed'
        values: '1x240'
      - series: 'baseline_port_tick_failed_observed_timestamp_seconds'
        values: '10000x240'
    alert_rule_test:
      - eval_time: 240m
        alertname: baseline_port_tick_failing_every_round
        exp_alerts:
          - exp_labels:
              severity: warning

  # 同样的失败，但读数半小时前才出现：两小时窗口里它占不满，四小时窗口的计数
  # 并不比两小时窗口多。删掉「读数的历史比两小时长」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'baseline_port_tick_failed'
        values: '_x210 1x30'
      - series: 'baseline_port_tick_failed_observed_timestamp_seconds'
        values: '10000x240'
    alert_rule_test:
      - eval_time: 240m
        alertname: baseline_port_tick_failing_every_round
        exp_alerts: []

  # 一格跑了一小时、没有抓取样本的 cogneva Pod，但它在 Pod 上声明了
  # cogneva.io/readings-delivery=push：读数由进程自己 POST 给网关，这个镜像里
  # 根本没有 /metrics。这一格**不该亮**——判据是 `unless on(pod) kube_pod_labels{…}`
  # 那半在不在：删掉它，这一格会以 1 报出来，而断言要的是空。
  - interval: 1m
    input_series:
      - series: 'kube_pod_container_info{namespace="cogneva",pod="census1",image="cogneva/app:1"}'
        values: '1x60'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="census1",phase="Running"}'
        values: '1x60'
      - series: 'kube_pod_start_time{namespace="cogneva",pod="census1"}'
        values: '0x60'
      - series: 'kube_pod_labels{namespace="cogneva",pod="census1",label_cogneva_io_readings_delivery="push"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: cogneva_workload_metrics_unscraped
        exp_alerts: []

  # 池子的份额全被占满：`explain` 满格、`users` 有余量。比值型，两边都来自同一条
  # 渲染序列（`state="in_use"` 除以 `state="max"`），所以分母那一格必须一起给——
  # 只写 in_use 时右边缺席，整个表达式为空，规则静得像个健康的池。
  - interval: 1m
    input_series:
      - series: 'cogneva_pg_pool_connections{pool="explain",state="in_use"}'
        values: '4x30'
      - series: 'cogneva_pg_pool_connections{pool="explain",state="max"}'
        values: '4x30'
      - series: 'cogneva_pg_pool_connections{pool="users",state="in_use"}'
        values: '1x30'
      - series: 'cogneva_pg_pool_connections{pool="users",state="max"}'
        values: '4x30'
    alert_rule_test:
      # `for_seconds: 300` 还没走完：满格两分钟是争用，不是饿死。
      - eval_time: 2m
        alertname: pg_pool_connections_saturated
        exp_alerts: []
      # 只有 `explain` 这一格：`users` 用了一格、还剩三格，`exp_alerts` 里没有它
      # 就是断言它没响——同一个绝对数（1 与 4）在两边含义不同，比值才是判据。
      - eval_time: 10m
        alertname: pg_pool_connections_saturated
        exp_alerts:
          - exp_labels:
              severity: warning
              pool: explain

  # 满格十五分钟后腾出一格：同一个窗口里先响后静。这一格守的是「会解」——
  # 只比比值、不要求继续成立的写法在池子腾空后仍会亮，而亮着一条没人能灭的
  # 警告，与没有这条规则在读数上是一样的。
  - interval: 1m
    input_series:
      - series: 'cogneva_pg_pool_connections{pool="config",state="in_use"}'
        values: '4x15 1x45'
      - series: 'cogneva_pg_pool_connections{pool="config",state="max"}'
        values: '4x60'
    alert_rule_test:
      - eval_time: 10m
        alertname: pg_pool_connections_saturated
        exp_alerts:
          - exp_labels:
              severity: warning
              pool: config
      - eval_time: 30m
        alertname: pg_pool_connections_saturated
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-llm-burn.test.yaml"#,
        contents: r#"# `llm_pool_window_will_be_gone_before_it_resets` 的单测夹具，单独一份。
#
# 它不和 `cogneva-json-llm-pool.test.yaml` 放一起，理由与那条要七天分位样本的规则相同：
# 这一条是**预测**，它的三个算子（窗口长度、窗口起点、额度斜坡）在一段健康窗口里都是常量，
# 每个用例都要铺满一小时才喂得出一条斜率；塞进那一份就是把它的每个用例都拖长一倍。
#
# 判的是「会不会响」，而且**只在会响的地方响**：
#   - 用例一：按窗均速烧（每分钟 99 个 token，恰是容量除以窗口），一小时后的外推落在容量
#     之内 ⇒ 静。这一格是这条规则的**误报面**：把 1.1 的余量删掉、或者把容量除错，它就会亮。
#   - 用例二：同样的窗口，烧速是窗均速的三倍多 ⇒ 响。这一格是它的**漏报面**：把外推换成
#     现值比较（`spent > allowance`）也许还亮，但把 `predict_linear` 删掉改成直读，它同样亮；
#     真正只有这一格能抓住的是「比较对象用错」——比如拿 allowance 当容量。
#   - 用例三：与用例二同形，只有池子已经读成不可用 ⇒ 静。那已经是烧穿之后的状态，由
#     `llm_pool_down_on_a_quota_cycle` 一族负责，这条不在别人的现场重复喊一遍。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-llm-burn.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: llm_pool_window_will_be_gone_before_it_resets

evaluation_interval: 1m

# 三个用例共用的一张窗口：七天（604800 秒），起点是 t=0，求值点是 t=60m，所以已过
# 3600 秒、离复位还有 601200 秒。额度给 5952 —— 它是容量 999936 按 3600/604800 摊出来的
# 那一格，于是表达式里「额度 × 长度 ÷ 已过秒数」正好还原出 999936，1.1 倍是 1099929.6。
#
#   窗均速   = 999936 / 604800 = 1.653 个 token/秒 = 99.2 个/分钟
#   用例一   每分钟 +99 ⇒ 外推 5841 + 1.65 × 601200 ≈ 997821 < 1099930 ⇒ 静
#   用例二   每分钟 +333 ⇒ 外推 19647 + 5.55 × 601200 ≈ 3357000 > 1099930 ⇒ 响
tests:
  - interval: 1m
    input_series:
      - series: 'llm_pool_window_secs'
        values: '604800x61'
      - series: 'llm_pool_window_secs_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_window_start_unix'
        values: '0x61'
      - series: 'llm_pool_window_start_unix_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_allowance_tokens'
        values: '5952x61'
      - series: 'llm_pool_allowance_tokens_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_paced_upstreams'
        values: '1x61'
      - series: 'llm_pool_paced_upstreams_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_available'
        values: '1x61'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_spent_tokens'
        values: '0+99x60'
      - series: 'llm_pool_spent_tokens_observed_timestamp_seconds'
        values: '3500x61'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_window_will_be_gone_before_it_resets
        exp_alerts: []

  - interval: 1m
    input_series:
      - series: 'llm_pool_window_secs'
        values: '604800x61'
      - series: 'llm_pool_window_secs_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_window_start_unix'
        values: '0x61'
      - series: 'llm_pool_window_start_unix_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_allowance_tokens'
        values: '5952x61'
      - series: 'llm_pool_allowance_tokens_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_paced_upstreams'
        values: '1x61'
      - series: 'llm_pool_paced_upstreams_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_available'
        values: '1x61'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_spent_tokens'
        values: '0+333x60'
      - series: 'llm_pool_spent_tokens_observed_timestamp_seconds'
        values: '3500x61'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_window_will_be_gone_before_it_resets
        exp_alerts:
          - exp_labels:
              severity: warning

  - interval: 1m
    input_series:
      - series: 'llm_pool_window_secs'
        values: '604800x61'
      - series: 'llm_pool_window_secs_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_window_start_unix'
        values: '0x61'
      - series: 'llm_pool_window_start_unix_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_allowance_tokens'
        values: '5952x61'
      - series: 'llm_pool_allowance_tokens_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_paced_upstreams'
        values: '1x61'
      - series: 'llm_pool_paced_upstreams_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_available'
        values: '0x61'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x61'
      - series: 'llm_pool_spent_tokens'
        values: '0+333x60'
      - series: 'llm_pool_spent_tokens_observed_timestamp_seconds'
        values: '3500x61'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_window_will_be_gone_before_it_resets
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-llm-cache-hit.test.yaml"#,
        contents: r#"# 「一个角色这一小时里靠上游缓存省下的输入占比掉到地上了」那条读数的夹具。
#
# 这条的界是常数 0.15，但比值只在一个角色真的搬了 200,000 个输入 token 以上的
# 那一小时里判：几个 token 上的比值没有意义，所以表达式右半边是量阈，不是第二个界。
#
# 为什么比值是 cached/(input+cached) 而不是 cached/input：两种协议面把同一笔
# 缓存的 token 记在不同位置。互斥的面（Anthropic）里 input 不含 cached，这个比值
# 就是命中份额；包含的面（OpenAI 兼容）里 input 已经含了 cached，同一份流量算出来
# 会偏小。所以 0.15 是「缓存基本没在工作」这条线，不是健康水位——这一格不判
# 正常面能到多高，只判它有没有掉下来。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-llm-cache-hit.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: llm_cache_hit_share_collapsed

evaluation_interval: 15m

tests:
  # 每 15 分钟 cached 涨 30000、input 涨 70000：一小时里比值 120000/400000 = 0.30，
  # 量 400000 也过了闸。静。
  - interval: 15m
    input_series:
      - series: 'llm_tokens_total{kind="cached",actor="a1"}'
        values: '0+30000x16'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="cached",actor="a1"}'
        values: '0+900x16'
      - series: 'llm_tokens_total{kind="input",actor="a1"}'
        values: '0+70000x16'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="input",actor="a1"}'
        values: '0+900x16'
    alert_rule_test:
      - eval_time: 4h
        alertname: llm_cache_hit_share_collapsed
        exp_alerts: []

  # 同一份量，缓存命中一条不再涨（上游从来没报过命中）：比值 0，量仍在闸上。亮。
  # 这一格就是 2026-10-24 起那段现场：请求里一次 cache_control 都没带，命中读数归零，
  # 而没有任何一条规则看着这个数。
  - interval: 15m
    input_series:
      - series: 'llm_tokens_total{kind="cached",actor="a1"}'
        values: '0+0x16'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="cached",actor="a1"}'
        values: '0+900x16'
      - series: 'llm_tokens_total{kind="input",actor="a1"}'
        values: '0+70000x16'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="input",actor="a1"}'
        values: '0+900x16'
    alert_rule_test:
      - eval_time: 4h
        alertname: llm_cache_hit_share_collapsed
        exp_alerts:
          - exp_labels:
              severity: warning
              actor: a1

  # 命中同样归零，但这个角色一小时只搬了 40000 个 token（每 15 分钟 10000）：量阈
  # 之下不判。只判有量的那些，这条规则才不会在静默的池子上连响。
  - interval: 15m
    input_series:
      - series: 'llm_tokens_total{kind="cached",actor="a2"}'
        values: '0+0x16'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="cached",actor="a2"}'
        values: '0+900x16'
      - series: 'llm_tokens_total{kind="input",actor="a2"}'
        values: '0+10000x16'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="input",actor="a2"}'
        values: '0+900x16'
    alert_rule_test:
      - eval_time: 4h
        alertname: llm_cache_hit_share_collapsed
        exp_alerts: []

  # 一个角色，两个准入面，同一小时：openai 面 240,000 token 里 200,000 来自缓存
  # （0.83，健康），anthropic 面 280,000 token 一个都没命中（0，掉到地上）。两面各自
  # 都过了量阈。
  #
  # 这一格钉的是「面要分开判」。把两面加起来读：520,000 里 200,000 = 0.38，健康得像
  # 什么都没发生——而 anthropic 面此刻正为每一个 token 付全价。2026-11-02 在账本上量到
  # 的就是这个形状（同一家厂商的地址上两条条目：38.6% 对 6.2%，角色都同），所以判据
  # 必须落在面上，报告里也要点名是哪一个面。
  - interval: 15m
    input_series:
      - series: 'llm_tokens_total{kind="cached",actor="a3",api_style="openai"}'
        values: '0+50000x16'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="cached",actor="a3",api_style="openai"}'
        values: '0+900x16'
      - series: 'llm_tokens_total{kind="input",actor="a3",api_style="openai"}'
        values: '0+10000x16'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="input",actor="a3",api_style="openai"}'
        values: '0+900x16'
      - series: 'llm_tokens_total{kind="cached",actor="a3",api_style="anthropic"}'
        values: '0+0x16'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="cached",actor="a3",api_style="anthropic"}'
        values: '0+900x16'
      - series: 'llm_tokens_total{kind="input",actor="a3",api_style="anthropic"}'
        values: '0+70000x16'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="input",actor="a3",api_style="anthropic"}'
        values: '0+900x16'
    alert_rule_test:
      - eval_time: 4h
        alertname: llm_cache_hit_share_collapsed
        exp_alerts:
          - exp_labels:
              severity: warning
              actor: a3
              api_style: anthropic
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-llm-context.test.yaml"#,
        contents: r#"# 「一个智能体每次调用带的上下文超过它自己这一周的常态」那条读数的夹具。
#
# 这条的界不是常数，是同一个 actor 过去七天每小时 `tokens/calls` 的 99 分位——
# 所以夹具必须真的攒够七天：采样间隔 15 分钟、终点 168 小时，计数器每步都在涨。
#
# 为什么是 15 分钟而不是 1 小时：子查询的步长是 1 小时，每个点算一次 `increase(...[1h])`；
# 若采样间隔也是 1 小时，窗口左端开区间把唯一的另一个点排除掉，`increase` 只剩一个采样，
# 算出来是 0，整条表达式从头到尾为空。
#
# 为什么「跳变只占最后那一小时」：99 分位是插值出来的。若高值占了七天的 1% 以上
# （169 个点里的两个以上），分位本身就跟着抬上去，比值反而掉回界内——那样这一格
# 证明的就不是「比值越界」，而是「分位被自己的尖峰抬高」。所以尖峰只压在一个点上。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-llm-context.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: llm_context_per_call_above_its_own_week

evaluation_interval: 15m

tests:
  # 一整周都是每步 1 次调用、400 个输入 token：每次 400，恰好等于自己这一周的 99 分位。
  # 判据是严格大于 1.0，所以静。
  - interval: 15m
    input_series:
      - series: 'llm_calls_total{result="ok",actor="a1"}'
        values: '0+1x672'
      - series: 'llm_tokens_total{kind="input",actor="a1"}'
        values: '0+400x672'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="input",actor="a1"}'
        values: '0+900x672'
    alert_rule_test:
      - eval_time: 168h
        alertname: llm_context_per_call_above_its_own_week
        exp_alerts: []

  # 前六天多都是每步 400，最后一小时抬到每步 2000：最后这一个小时的点是七天里的少数，
  # 99 分位量出来的仍是常态那一档，比值越界。亮。
  - interval: 15m
    input_series:
      - series: 'llm_calls_total{result="ok",actor="a1"}'
        values: '0+1x672'
      - series: 'llm_tokens_total{kind="input",actor="a1"}'
        values: '0+400x668 269200 271200 273200 275200'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="input",actor="a1"}'
        values: '0+900x672'
    alert_rule_test:
      - eval_time: 168h
        alertname: llm_context_per_call_above_its_own_week
        exp_alerts:
          - exp_labels:
              severity: warning
              actor: a1

  # 一个人的 token 分成两格到账（两个上游，或一条上游的两个协议面）。整周只有第一格在动，
  # 每次调用 300；最后一小时第二格开始花钱、每步 200，两格合起来每步 500。这个人这一周
  # 的常态是 300/次，最后这一小时是 500/次，比值越界，所以该亮。
  #
  # 若读者按「每格取最大」把这条序列折回一个人（`max by (actor, ...)`，改名前的写法），
  # 最后这一小时看到的是 max(300, 200) = 300，与常态一模一样，这一格就静了——它量的是
  # 最贵的那一格，不是这个人花掉的 token。两格一起抬同样是抓不到的：常态与尖峰按同一
  # 比例缩放，比值不变。要抓住「漏掉了另一格」，尖峰必须是**新出现的那一格**带来的。
  - interval: 15m
    input_series:
      - series: 'llm_calls_total{result="ok",actor="a1"}'
        values: '0+1x672'
      - series: 'llm_tokens_total{kind="input",actor="a1",upstream="u1",api_style="openai"}'
        values: '0+300x672'
      - series: 'llm_tokens_total{kind="input",actor="a1",upstream="u2",api_style="openai"}'
        values: '0+0x668 200 400 600 800'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="input",actor="a1",upstream="u1",api_style="openai"}'
        values: '0+900x672'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="input",actor="a1",upstream="u2",api_style="openai"}'
        values: '0+900x672'
    alert_rule_test:
      - eval_time: 168h
        alertname: llm_context_per_call_above_its_own_week
        exp_alerts:
          - exp_labels:
              severity: warning
              actor: a1

  # 同一个尖峰，旁边还有一个整整一周都这么贵的 actor：界是**各人自己的**，所以只有 a1 亮。
  # 若把界写成全局分位（比如按所有 actor 合起来算），a2 的常态会把界抬上去，a1 这一格就静了
  # ——这一格就是那条「界按 actor 分开算」的判据。
  - interval: 15m
    input_series:
      - series: 'llm_calls_total{result="ok",actor="a1"}'
        values: '0+1x672'
      - series: 'llm_tokens_total{kind="input",actor="a1"}'
        values: '0+400x668 269200 271200 273200 275200'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="input",actor="a1"}'
        values: '0+900x672'
      - series: 'llm_calls_total{result="ok",actor="a2"}'
        values: '0+1x672'
      - series: 'llm_tokens_total{kind="input",actor="a2"}'
        values: '0+2000x672'
      - series: 'llm_tokens_total_observed_timestamp_seconds{kind="input",actor="a2"}'
        values: '0+900x672'
    alert_rule_test:
      - eval_time: 168h
        alertname: llm_context_per_call_above_its_own_week
        exp_alerts:
          - exp_labels:
              severity: warning
              actor: a1
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-llm-exchange-retention.test.yaml"#,
        contents: r#"# 提示词留底（`gateway_llm_exchange`）保留期那两条规则的单测夹具。
#
# 两条各证一次「会响」，也各证一次「只在它该响的时候响」：
#
#   * `llm_exchange_retention_behind` 读的是「最老的一行比这个进程自己声明的
#     保留期还老一倍以上」。第二格用 61 天的留底对 30 天的保留期让它响；第四格把
#     保留期收到 8 天、留底不动，证明这个界是读数推出来的而不是写死在规则里的——
#     同一个 20 天的表在第三格（保留 30 天）是静，在第四格是响。第五格把两条读数的
#     时间戳钉在 0，证明新鲜度腿真的在起作用：删掉那半，这一格会响。
#   * `llm_exchange_retention_pass_failed` 与另三张表的同名规则同形：写的是「这一趟
#     没跑完」。第一格给健康的 0，第六格给半小时间窗里的一次 1，证明它只在那一趟
#     失败时响；那一次刻意放在 20 分钟处，落在 30 分钟窗之外，证明它有窗口而不是
#     一见 1 就永远亮。
#
# 告警标签只留 `deployment` 和 `severity`：两条都用 `without (pod, container,
# instance)` 把进程维度的标签收掉，部署维度是「这是哪一本账」的身份。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-llm-exchange-retention.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: llm_exchange_retention_behind
# rule: llm_exchange_retention_pass_failed

evaluation_interval: 1m

tests:
  # 一切正常：留底 20 天、保留期 30 天、每一趟都跑完。两条全静。
  - interval: 1m
    input_series:
      - series: 'gateway_llm_exchange_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1728000x60'
      - series: 'gateway_llm_exchange_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'gateway_llm_exchange_keep_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '2592000x60'
      - series: 'gateway_llm_exchange_keep_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'gateway_llm_exchange_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'gateway_llm_exchange_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_exchange_retention_behind
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_exchange_retention_pass_failed
        exp_alerts: []

  # 坏消息：留底最老一行 61 天，而保留期 30 天 —— 保留已经一个月没生效。
  - interval: 1m
    input_series:
      - series: 'gateway_llm_exchange_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '5270400x60'
      - series: 'gateway_llm_exchange_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'gateway_llm_exchange_keep_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '2592000x60'
      - series: 'gateway_llm_exchange_keep_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'gateway_llm_exchange_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'gateway_llm_exchange_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_exchange_retention_behind
        exp_alerts:
          - exp_labels:
              deployment: cogneva
              severity: warning
      - eval_time: 60m
        alertname: llm_exchange_retention_pass_failed
        exp_alerts: []

  # 同一个 20 天的留底，保留期没变：仍然静。这是第四格的反面。
  - interval: 1m
    input_series:
      - series: 'gateway_llm_exchange_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1728000x60'
      - series: 'gateway_llm_exchange_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'gateway_llm_exchange_keep_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '2592000x60'
      - series: 'gateway_llm_exchange_keep_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'gateway_llm_exchange_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'gateway_llm_exchange_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_exchange_retention_behind
        exp_alerts: []

  # 同一张 20 天的表，但这个部署把保留期改成 8 天：界跟着声明走，于是响。
  # 删掉「界由读数推出来」这半条，这一格就是错的（30 天的常量不会对 20 天响）。
  - interval: 1m
    input_series:
      - series: 'gateway_llm_exchange_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1728000x60'
      - series: 'gateway_llm_exchange_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'gateway_llm_exchange_keep_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '691200x60'
      - series: 'gateway_llm_exchange_keep_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'gateway_llm_exchange_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'gateway_llm_exchange_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_exchange_retention_behind
        exp_alerts:
          - exp_labels:
              deployment: cogneva
              severity: warning

  # 两条读数都冻结（时间戳钉在 0）：留底明明 61 天，但新鲜度腿把两条都关掉。
  # 删掉那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'gateway_llm_exchange_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '5270400x60'
      - series: 'gateway_llm_exchange_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'gateway_llm_exchange_keep_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '2592000x60'
      - series: 'gateway_llm_exchange_keep_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'gateway_llm_exchange_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'gateway_llm_exchange_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_exchange_retention_behind
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_exchange_retention_pass_failed
        exp_alerts: []

  # 半小时间窗里有一趟删除没跑完：pass_failed 响，保留期那条仍按自己的读数判
  # （这里健康，静）。那一次放在 20 分钟处，到 60 分钟时已经出了 30 分钟窗，
  # 所以同一份输入在 40 分钟处响、在 60 分钟处静 —— 窗口真的在滚。
  - interval: 1m
    input_series:
      - series: 'gateway_llm_exchange_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1728000x60'
      - series: 'gateway_llm_exchange_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'gateway_llm_exchange_keep_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '2592000x60'
      - series: 'gateway_llm_exchange_keep_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'gateway_llm_exchange_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '_x20 1x1 0x39'
      - series: 'gateway_llm_exchange_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 40m
        alertname: llm_exchange_retention_pass_failed
        exp_alerts:
          - exp_labels:
              deployment: cogneva
              severity: warning
      - eval_time: 60m
        alertname: llm_exchange_retention_pass_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_exchange_retention_behind
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-llm-pool.test.yaml"#,
        contents: r#"# LLM 池那十二条读数的单测夹具（`llm_context_per_call_above_its_own_week` 要七天的
# 分位样本，单独一份）：它们说的是「上游池还看不看得见、账还平不平、判词还在不在判」。
#
# 这一族一半的规则是**合取**——两条腿都成立才响，而缺一条腿在纯表达式检查下看不出来：
#   - 三条 `*_verdict_unmeasured`：只有**池说它健康**时，「判词没量过」才是个洞；上游
#     本来就不健康时不归它们问。
#   - `llm_upstream_rejecting_while_pool_reads_available`：池说可用时被拒才是矛盾。
#   - `llm_calls_all_failing`：有失败、而窗口里**没有任何一次用量读数**才算全灭；读数
#     还在写（哪怕 outcome=absent）就不归它。
#   - `llm_pool_open_but_idle`：四条腿缺一不可（额度还够、限速在做、准入读数新鲜、
#     用量计数器一小时没动过）。
# 另外三条（盲账、拒绝、池掉线）各带一条**新鲜度腿**：观测时间戳旧了就不是当前状态。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-llm-pool.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: llm_usage_verdict_unmeasured
# rule: llm_tool_calls_verdict_unmeasured
# rule: llm_temperature_verdict_unmeasured
# rule: llm_upstream_rejecting_while_pool_reads_available
# rule: llm_pool_capacity_degraded
# rule: llm_pool_open_but_idle
# rule: llm_spend_reading_is_blind
# rule: llm_upstream_refusal_that_waiting_cannot_repair
# rule: llm_pool_down_on_a_quota_cycle
# rule: llm_pool_face_without_a_serving_member
# rule: llm_upstream_declared_face_missing
# rule: llm_calls_all_failing
# rule: llm_pool_signal_undelivered
# rule: llm_usage_upstream_silent
# rule: llm_usage_ledger_incomplete
# rule: llm_call_without_declared_actor
# rule: llm_upstream_reading_outlives_its_pool_entry
# rule: llm_pool_paced_on_a_subset_of_its_members

evaluation_interval: 1m

tests:
  # 健康的池：一家上游、三个判词都量过、没有被拒、额度够、账测得新鲜、没有资格类拒绝、
  # 没有失败、信号连着、用量读数在写、账平、调用都带 actor。
  # 十二条全静。
  - interval: 1m
    input_series:
      - series: 'llm_usage_verdict_measured{upstream="u1"}'
        values: '1x60'
      - series: 'llm_usage_verdict_measured_observed_timestamp_seconds{upstream="u1"}'
        values: '3500x60'
      - series: 'llm_tool_calls_verdict_measured{upstream="u1"}'
        values: '1x60'
      - series: 'llm_tool_calls_verdict_measured_observed_timestamp_seconds{upstream="u1"}'
        values: '3500x60'
      - series: 'llm_temperature_verdict_measured{upstream="u1"}'
        values: '1x60'
      - series: 'llm_temperature_verdict_measured_observed_timestamp_seconds{upstream="u1"}'
        values: '3500x60'
      - series: 'llm_upstream_healthy{upstream="u1"}'
        values: '1x60'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="u1"}'
        values: '3500x60'
      - series: 'llm_upstream_client_errors_total{upstream="u1"}'
        values: '0x60'
      - series: 'llm_pool_available'
        values: '1x60'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_allowance_tokens'
        values: '100x60'
      - series: 'llm_pool_allowance_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_spent_tokens'
        values: '10x60'
      - series: 'llm_pool_spent_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_reserve_tokens'
        values: '10x60'
      - series: 'llm_pool_reserve_tokens_observed_timestamp_seconds'
        values: '3500x60'
      # 限速关着：`open_but_idle` 的第二条腿不成立，所以这一格里它是静的。
      - series: 'llm_pool_paced_upstreams'
        values: '0x60'
      - series: 'llm_pool_paced_upstreams_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_budget_spent_tokens'
        values: '100x60'
      - series: 'llm_budget_measured_at_unix'
        values: '3500x60'
      - series: 'llm_upstream_refusal_kind{upstream="u1",kind="entitlement"}'
        values: '0x60'
      - series: 'llm_upstream_refusal_kind_observed_timestamp_seconds{upstream="u1",kind="entitlement"}'
        values: '3500x60'
      - series: 'llm_upstream_failures_total{upstream="u1",source="caller"}'
        values: '0x60'
      - series: 'llm_pool_signal_connected'
        values: '1x60'
      - series: 'llm_usage_readings_total{outcome="absent",upstream="u1"}'
        values: '0x60'
      - series: 'llm_calls_total{result="ok",upstream="u1"}'
        values: '5x60'
      - series: 'llm_usage_readings_total{upstream="u1"}'
        values: '5x60'
      - series: 'llm_calls_total{actor="unknown"}'
        values: '0x60'
      - series: 'llm_tokens_total{kind="cached",upstream="u1"}'
        values: '0x60'
      - series: 'llm_tokens_total{kind="input",upstream="u1"}'
        values: '100x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_usage_verdict_unmeasured
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_tool_calls_verdict_unmeasured
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_temperature_verdict_unmeasured
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_upstream_rejecting_while_pool_reads_available
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_pool_capacity_degraded
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_pool_open_but_idle
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_spend_reading_is_blind
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_upstream_refusal_that_waiting_cannot_repair
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_calls_all_failing
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_pool_signal_undelivered
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_usage_upstream_silent
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_usage_ledger_incomplete
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_call_without_declared_actor
        exp_alerts: []

  # 上游健康、三个判词却全是 0：三条一起亮。同一格里再放一家**不健康**的上游（u2，
  # 判词也没量过）——它不归这三条问，所以结果里只该有 u1 三份。
  - interval: 1m
    input_series:
      - series: 'llm_usage_verdict_measured{upstream="u1"}'
        values: '0x60'
      - series: 'llm_usage_verdict_measured_observed_timestamp_seconds{upstream="u1"}'
        values: '3500x60'
      - series: 'llm_tool_calls_verdict_measured{upstream="u1"}'
        values: '0x60'
      - series: 'llm_tool_calls_verdict_measured_observed_timestamp_seconds{upstream="u1"}'
        values: '3500x60'
      - series: 'llm_temperature_verdict_measured{upstream="u1"}'
        values: '0x60'
      - series: 'llm_temperature_verdict_measured_observed_timestamp_seconds{upstream="u1"}'
        values: '3500x60'
      - series: 'llm_upstream_healthy{upstream="u1"}'
        values: '1x60'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="u1"}'
        values: '3500x60'
      - series: 'llm_usage_verdict_measured{upstream="u2"}'
        values: '0x60'
      - series: 'llm_usage_verdict_measured_observed_timestamp_seconds{upstream="u2"}'
        values: '3500x60'
      - series: 'llm_tool_calls_verdict_measured{upstream="u2"}'
        values: '0x60'
      - series: 'llm_tool_calls_verdict_measured_observed_timestamp_seconds{upstream="u2"}'
        values: '3500x60'
      - series: 'llm_temperature_verdict_measured{upstream="u2"}'
        values: '0x60'
      - series: 'llm_temperature_verdict_measured_observed_timestamp_seconds{upstream="u2"}'
        values: '3500x60'
      - series: 'llm_upstream_healthy{upstream="u2"}'
        values: '0x60'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="u2"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_usage_verdict_unmeasured
        exp_alerts:
          - exp_labels:
              severity: warning
              upstream: u1
      - eval_time: 60m
        alertname: llm_tool_calls_verdict_unmeasured
        exp_alerts:
          - exp_labels:
              severity: warning
              upstream: u1
      - eval_time: 60m
        alertname: llm_temperature_verdict_unmeasured
        exp_alerts:
          - exp_labels:
              severity: warning
              upstream: u1

  # 池说可用（`llm_pool_available=1`）而上游在拒：矛盾，亮。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_client_errors_total{upstream="u1"}'
        values: '0x5 2x55'
      - series: 'llm_pool_available'
        values: '1x60'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_upstream_rejecting_while_pool_reads_available
        exp_alerts:
          - exp_labels:
              severity: warning
              upstream: u1

  # 同样的拒绝，但池已经说不可用了：不归这条问。这一格守着 `and on ()` 那半条腿——
  # 删掉它，池掉线期间的每一次拒绝都会被读成「池说可用却在拒」。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_client_errors_total{upstream="u1"}'
        values: '0x5 2x55'
      - series: 'llm_pool_available'
        values: '0x60'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_upstream_rejecting_while_pool_reads_available
        exp_alerts: []

  # 两家上游、一家不健康：池是降级，不是全灭。亮。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_healthy{upstream="u1"}'
        values: '1x60'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="u1"}'
        values: '3500x60'
      - series: 'llm_upstream_healthy{upstream="u2"}'
        values: '0x60'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="u2"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_capacity_degraded
        exp_alerts:
          - exp_labels:
              severity: warning

  # 池那一行是**冻住的**：伴生钟八小时没动，而拒绝还在动。少了新鲜度腿这一格会亮，
  # 判词说「池说可用」——可那个 1 是八小时前写下的，写它的进程已经不在了。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_client_errors_total{upstream="u1"}'
        values: '0x5 2x475'
      - series: 'llm_pool_available'
        values: '1x480'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x480'
    alert_rule_test:
      - eval_time: 480m
        alertname: llm_upstream_rejecting_while_pool_reads_available
        exp_alerts: []

  # 一家健康、另一家的判词是八小时前写的：那不是「一家不健康」，是「没有这一家此刻的
  # 测量」。只数被量过的成员，所以这一格静——旧的算法会把 u2 同时数进分母与减数，
  # 于是池永远「在变薄」，变薄的那一次测量已经过去八小时了。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_healthy{upstream="u1"}'
        values: '1x480'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="u1"}'
        values: '27500x480'
      - series: 'llm_upstream_healthy{upstream="u2"}'
        values: '0x480'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="u2"}'
        values: '3500x480'
    alert_rule_test:
      - eval_time: 480m
        alertname: llm_pool_capacity_degraded
        exp_alerts: []

  # 池开着却一小时没人用：额度够（100-10-10=80）、限速做着（1）、准入读数新鲜、
  # 用量计数器一小时没动。四条腿都成立 ⇒ 亮。
  - interval: 1m
    input_series:
      - series: 'llm_pool_allowance_tokens'
        values: '100x60'
      - series: 'llm_pool_allowance_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_spent_tokens'
        values: '10x60'
      - series: 'llm_pool_spent_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_reserve_tokens'
        values: '10x60'
      - series: 'llm_pool_reserve_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_paced_upstreams'
        values: '1x60'
      - series: 'llm_pool_paced_upstreams_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'cogneva_ready_admission_readings{kind="ready"}'
        values: '1x60'
      - series: 'cogneva_ready_admission_readings_observed_timestamp_seconds{kind="ready"}'
        values: '3500x60'
      - series: 'llm_usage_readings_total{outcome="read"}'
        values: '7x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_open_but_idle
        exp_alerts:
          - exp_labels:
              severity: critical

  # 许可面四条腿全成立，而用量计数器一小时里**在动**（半小时前开始有读完的调用）：静。
  # 这一格守的是产出腿——许可绿只证明门开了，不证明活干成了；少了它，一个正在出活
  # 的池会落进「开着却没人用」那一格，规则就只剩许可面，说不出一句话。
  - interval: 1m
    input_series:
      - series: 'llm_pool_allowance_tokens'
        values: '100x60'
      - series: 'llm_pool_allowance_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_spent_tokens'
        values: '10x60'
      - series: 'llm_pool_spent_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_reserve_tokens'
        values: '10x60'
      - series: 'llm_pool_reserve_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_paced_upstreams'
        values: '1x60'
      - series: 'llm_pool_paced_upstreams_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'cogneva_ready_admission_readings{kind="ready"}'
        values: '1x60'
      - series: 'cogneva_ready_admission_readings_observed_timestamp_seconds{kind="ready"}'
        values: '3500x60'
      - series: 'llm_usage_readings_total{outcome="read"}'
        values: '0x30 5x30'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_open_but_idle
        exp_alerts: []

  # 额度已经不够（10-10-10 = -10）：不开着却闲，是没额度。静。
  - interval: 1m
    input_series:
      - series: 'llm_pool_allowance_tokens'
        values: '10x60'
      - series: 'llm_pool_allowance_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_spent_tokens'
        values: '10x60'
      - series: 'llm_pool_spent_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_reserve_tokens'
        values: '10x60'
      - series: 'llm_pool_reserve_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_paced_upstreams'
        values: '1x60'
      - series: 'llm_pool_paced_upstreams_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'cogneva_ready_admission_readings{kind="ready"}'
        values: '1x60'
      - series: 'cogneva_ready_admission_readings_observed_timestamp_seconds{kind="ready"}'
        values: '3500x60'
      - series: 'llm_usage_readings_total{outcome="read"}'
        values: '7x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_open_but_idle
        exp_alerts: []

  # 账停在 3500 秒前测的那一次：读数是盲的（界三十分钟）。亮。
  - interval: 1m
    input_series:
      - series: 'llm_budget_spent_tokens'
        values: '100x60'
      - series: 'llm_budget_measured_at_unix'
        values: '100x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_spend_reading_is_blind
        exp_alerts:
          - exp_labels:
              severity: warning

  # 资格类拒绝（等不会好）：亮。同一格里放一条**别种**拒绝的参照——选择器只认
  # kind=entitlement，另一种拒绝不归它问。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_refusal_kind{upstream="u1",kind="entitlement"}'
        values: '1x60'
      - series: 'llm_upstream_refusal_kind_observed_timestamp_seconds{upstream="u1",kind="entitlement"}'
        values: '3500x60'
      - series: 'llm_upstream_refusal_kind{upstream="u2",kind="quota"}'
        values: '1x60'
      - series: 'llm_upstream_refusal_kind_observed_timestamp_seconds{upstream="u2",kind="quota"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_upstream_refusal_that_waiting_cannot_repair
        exp_alerts:
          - exp_labels:
              severity: critical
              upstream: u1

  # 资格拒绝的观测时间戳停在很久以前：不再是当前状态，静。这一格守着新鲜度腿。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_refusal_kind{upstream="u1",kind="entitlement"}'
        values: '1x480'
      - series: 'llm_upstream_refusal_kind_observed_timestamp_seconds{upstream="u1",kind="entitlement"}'
        values: '0x480'
    alert_rule_test:
      - eval_time: 480m
        alertname: llm_upstream_refusal_that_waiting_cannot_repair
        exp_alerts: []

  # 六小时里失败计数器动过、而**没有任何一次用量读数**：全灭。亮。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_failures_total{upstream="u1",source="caller"}'
        values: '0x5 3x55'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_calls_all_failing
        exp_alerts:
          - exp_labels:
              severity: critical
              upstream: u1

  # 同样有失败，但窗口里用量读数在写（哪怕是 absent）：不是全灭。这一格守着 `unless` 腿。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_failures_total{upstream="u1",source="caller"}'
        values: '0x5 3x55'
      - series: 'llm_usage_readings_total{upstream="u1",outcome="absent"}'
        values: '0x5 2x55'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_calls_all_failing
        exp_alerts: []

  # 信号线一直没连上：池的判断没人送达。亮。
  - interval: 1m
    input_series:
      - series: 'llm_pool_signal_connected'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_signal_undelivered
        exp_alerts:
          - exp_labels:
              severity: warning

  # 上游的用量读数是 `absent`：有调用但没有用量。亮。
  - interval: 1m
    input_series:
      - series: 'llm_usage_readings_total{upstream="u1",outcome="absent"}'
        values: '0x5 2x55'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_usage_upstream_silent
        exp_alerts:
          - exp_labels:
              severity: warning
              upstream: u1

  # 十五分钟前那条腿算出来的成功调用，比一小时一刻钟里的用量读数多：账漏了。亮。
  - interval: 1m
    input_series:
      - series: 'llm_calls_total{result="ok",upstream="u1"}'
        values: '0x5 3x55'
      - series: 'llm_usage_readings_total{upstream="u1"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_usage_ledger_incomplete
        exp_alerts:
          - exp_labels:
              severity: warning
              upstream: u1

  # 调用没有带已声明的 actor：花的钱没有归属。亮。
  - interval: 1m
    input_series:
      - series: 'llm_calls_total{actor="unknown"}'
        values: '0x5 4x55'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_call_without_declared_actor
        exp_alerts:
          - exp_labels:
              severity: warning

  # 缓存剂量高过输入：这在 2026-11-01 之后是**健康**的形状，不是故障。
  # 记账面把两个协议面归一成同一条不变式（input 只装没被缓存服务的那部分，
  # 整个 prompt = input + cached），于是命中率过半时 cached 必然大过 input。
  # 一条在这种格里会亮的规则等于把「缓存干得好」报成事故，所以这一类没有规则：
  # 命中率本身由 `llm_cache_hit_share_collapsed` 从下界看，上界不需要人管。
  # 这一格留着，是让下一个想写「cached > input 即异常」的人先看见这个反例；
  # 同时它是一格真断言：命中率 0.9、prompt 过 20 万，下界那条规则必须静。
  - interval: 1m
    input_series:
      - series: 'llm_tokens_total{kind="cached",upstream="u1",actor="a1"}'
        values: '0x5 900000x55'
      - series: 'llm_tokens_total{kind="input",upstream="u1",actor="a1"}'
        values: '0x5 100000x55'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_cache_hit_share_collapsed
        exp_alerts: []

  # 池掉线，而一家上游自己说是**额度周期**用完了（kind=quota_cycle，观测新鲜）：
  # `llm_pool_down_on_a_quota_cycle` 亮，`llm_pool_open_but_idle` **静**。
  #
  # 这一格是 2026-10-24 现场的形状：四条 idle 腿全部成立（额度还够、限速在做、准入
  # 读数新鲜、用量计数器一小时没动），而同池两条上游用 429 明说「本周额度已用完」。
  # 同一个小时里，`llm_pool_open_but_idle` 真的响了，它的摘要说「非负意味着门不是为
  # 预算拒的」——而门恰恰是为预算拒的。两条规则必须在同一格里一响一静：
  #   静的这条说「不是预算」，响的那条说「是预算、等哪个时刻」。
  - interval: 1m
    input_series:
      - series: 'llm_pool_allowance_tokens'
        values: '100x60'
      - series: 'llm_pool_allowance_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_spent_tokens'
        values: '10x60'
      - series: 'llm_pool_spent_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_reserve_tokens'
        values: '10x60'
      - series: 'llm_pool_reserve_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_paced_upstreams'
        values: '1x60'
      - series: 'llm_pool_paced_upstreams_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'cogneva_ready_admission_readings{kind="ready"}'
        values: '1x60'
      - series: 'cogneva_ready_admission_readings_observed_timestamp_seconds{kind="ready"}'
        values: '3500x60'
      - series: 'llm_usage_readings_total{outcome="read"}'
        values: '7x60'
      - series: 'llm_upstream_refusal_kind{upstream="u1",kind="quota_cycle"}'
        values: '1x60'
      - series: 'llm_upstream_refusal_kind_observed_timestamp_seconds{upstream="u1",kind="quota_cycle"}'
        values: '3500x60'
      - series: 'llm_pool_available'
        values: '0x60'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_down_on_a_quota_cycle
        exp_alerts:
          - exp_labels:
              severity: critical
              upstream: u1
      - eval_time: 60m
        alertname: llm_pool_open_but_idle
        exp_alerts: []

  # 写者**恰好晚一个周期**（30 分钟），而池真的不可用、一家上游在额度周期里：亮。
  # 这一格守的是新鲜界的**下限**——界若取成心跳本身（1800s），健康写者在两次发布之间
  # 正好是这个年龄，会被读成「写者停了」，一条真故障在这里被静音。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_refusal_kind{upstream="u1",kind="quota_cycle"}'
        values: '1x60'
      - series: 'llm_upstream_refusal_kind_observed_timestamp_seconds{upstream="u1",kind="quota_cycle"}'
        values: '3500x60'
      - series: 'llm_pool_available'
        values: '0x60'
      # 60m 那一拍上 age = 3600 - 1800 = 1800：正好一个发布周期。
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '1800x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_down_on_a_quota_cycle
        exp_alerts:
          - exp_labels:
              severity: critical
              upstream: u1

  # 同一个形状，但池级读数的写者已经停满两个周期（60 分钟）：静。
  # 过期的读数不再算证据；「写者停了」是 `gateway_durable_writes_failing` 的题目，
  # 两条规则各答各的，不在这条里互相冒充。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_refusal_kind{upstream="u1",kind="quota_cycle"}'
        values: '1x60'
      - series: 'llm_upstream_refusal_kind_observed_timestamp_seconds{upstream="u1",kind="quota_cycle"}'
        values: '3500x60'
      - series: 'llm_pool_available'
        values: '0x60'
      # 60m 那一拍上 age = 3600 - 0 = 3600，不小于界。
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_down_on_a_quota_cycle
        exp_alerts: []

  # 同一家上游同样在额度周期里，但**池是活的**（其余成员还在供）：新的那条静——
  # 有活干的时候不该有人被告知池掉了；而 idle 那条照旧亮，因为「开着却一小时没人
  # 用」在池能接活时仍然是个真问题。这一格守的是新规则的第二条腿（池不可用），
  # 少了它，一条上游的额度周期会把「池可用但通道坏了」这个诊断整体吞掉。
  - interval: 1m
    input_series:
      - series: 'llm_pool_allowance_tokens'
        values: '100x60'
      - series: 'llm_pool_allowance_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_spent_tokens'
        values: '10x60'
      - series: 'llm_pool_spent_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_reserve_tokens'
        values: '10x60'
      - series: 'llm_pool_reserve_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_paced_upstreams'
        values: '1x60'
      - series: 'llm_pool_paced_upstreams_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'cogneva_ready_admission_readings{kind="ready"}'
        values: '1x60'
      - series: 'cogneva_ready_admission_readings_observed_timestamp_seconds{kind="ready"}'
        values: '3500x60'
      - series: 'llm_usage_readings_total{outcome="read"}'
        values: '7x60'
      - series: 'llm_upstream_refusal_kind{upstream="u1",kind="quota_cycle"}'
        values: '1x60'
      - series: 'llm_upstream_refusal_kind_observed_timestamp_seconds{upstream="u1",kind="quota_cycle"}'
        values: '3500x60'
      - series: 'llm_pool_available'
        values: '1x60'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_down_on_a_quota_cycle
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_pool_open_but_idle
        exp_alerts:
          - exp_labels:
              severity: critical

  # 上游说过额度周期，但那一格是八小时前写的：写者早停了，最后那一行被存储永远服务。
  # 不是当前状态，静——这一格守着新鲜度腿。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_refusal_kind{upstream="u1",kind="quota_cycle"}'
        values: '1x480'
      - series: 'llm_upstream_refusal_kind_observed_timestamp_seconds{upstream="u1",kind="quota_cycle"}'
        values: '0x480'
      - series: 'llm_pool_available'
        values: '0x480'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '27500x480'
    alert_rule_test:
      - eval_time: 480m
        alertname: llm_pool_down_on_a_quota_cycle
        exp_alerts: []

  # 一面配着一家、那一家在拒绝窗里，而池级读数说可用（另一面还有健康成员）：亮。
  # 这是 2026-10-24 的形状——池级 `available` 读 1，这一面的每一次请求都在熔断处
  # 回 503，续跑循环按池级读数判「窗口开了」，一轮轮起跑、一轮轮零产出。
  - interval: 1m
    input_series:
      - series: 'llm_pool_face_upstreams{face="openai"}'
        values: '1x60'
      - series: 'llm_pool_face_upstreams_observed_timestamp_seconds{face="openai"}'
        values: '3500x60'
      - series: 'llm_pool_face_serving{face="openai"}'
        values: '0x60'
      - series: 'llm_pool_face_serving_observed_timestamp_seconds{face="openai"}'
        values: '3500x60'
      # 另一面还活着：池级那一格正因为这一面才读 1。
      - series: 'llm_pool_face_upstreams{face="anthropic"}'
        values: '1x60'
      - series: 'llm_pool_face_upstreams_observed_timestamp_seconds{face="anthropic"}'
        values: '3500x60'
      - series: 'llm_pool_face_serving{face="anthropic"}'
        values: '1x60'
      - series: 'llm_pool_face_serving_observed_timestamp_seconds{face="anthropic"}'
        values: '3500x60'
      - series: 'llm_pool_available'
        values: '1x60'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_face_without_a_serving_member
        exp_alerts:
          - exp_labels:
              severity: critical
              face: openai

  # 同一个仓库里还有一个**没配过**的面：两个数都是 0。不归这条问——它守的是
  # 分母那半条腿，删掉 `> 0`，每一个没用到的协议面都会常年亮着。
  - interval: 1m
    input_series:
      - series: 'llm_pool_face_upstreams{face="openai"}'
        values: '1x60'
      - series: 'llm_pool_face_upstreams_observed_timestamp_seconds{face="openai"}'
        values: '3500x60'
      - series: 'llm_pool_face_serving{face="openai"}'
        values: '1x60'
      - series: 'llm_pool_face_serving_observed_timestamp_seconds{face="openai"}'
        values: '3500x60'
      - series: 'llm_pool_face_upstreams{face="openai-responses"}'
        values: '0x60'
      - series: 'llm_pool_face_upstreams_observed_timestamp_seconds{face="openai-responses"}'
        values: '3500x60'
      - series: 'llm_pool_face_serving{face="openai-responses"}'
        values: '0x60'
      - series: 'llm_pool_face_serving_observed_timestamp_seconds{face="openai-responses"}'
        values: '3500x60'
      - series: 'llm_pool_available'
        values: '1x60'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_face_without_a_serving_member
        exp_alerts: []

  # 同样一面全灭，但池自己已经说不可用了：那是池掉线，归别的规则问。这一格守着
  # 「池可用」那条腿，少了它，一次池级故障会被两条规则各答一遍。
  - interval: 1m
    input_series:
      - series: 'llm_pool_face_upstreams{face="openai"}'
        values: '1x60'
      - series: 'llm_pool_face_upstreams_observed_timestamp_seconds{face="openai"}'
        values: '3500x60'
      - series: 'llm_pool_face_serving{face="openai"}'
        values: '0x60'
      - series: 'llm_pool_face_serving_observed_timestamp_seconds{face="openai"}'
        values: '3500x60'
      - series: 'llm_pool_available'
        values: '0x60'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_face_without_a_serving_member
        exp_alerts: []

  # 面那一格是八小时前写的：写者早停了，存储永远服务最后一行。不是当前状态，静
  # ——这一格守着两条新鲜度腿。
  - interval: 1m
    input_series:
      - series: 'llm_pool_face_upstreams{face="openai"}'
        values: '1x480'
      - series: 'llm_pool_face_upstreams_observed_timestamp_seconds{face="openai"}'
        values: '0x480'
      - series: 'llm_pool_face_serving{face="openai"}'
        values: '0x480'
      - series: 'llm_pool_face_serving_observed_timestamp_seconds{face="openai"}'
        values: '0x480'
      - series: 'llm_pool_available'
        values: '1x480'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '27500x480'
    alert_rule_test:
      - eval_time: 480m
        alertname: llm_pool_face_without_a_serving_member
        exp_alerts: []

  # 分母那一格是新鲜的、能接那一格停在很久以前：两条腿各有自己的新鲜度界，因为它们是
  # 两次独立写。少了能接那一格自己的界，一个停止刷新的 `serving` 会被读成「这一面从此
  # 一家都接不了」，而它只是没人写。
  - interval: 1m
    input_series:
      - series: 'llm_pool_face_upstreams{face="openai"}'
        values: '1x60'
      - series: 'llm_pool_face_upstreams_observed_timestamp_seconds{face="openai"}'
        values: '3500x60'
      - series: 'llm_pool_face_serving{face="openai"}'
        values: '0x60'
      - series: 'llm_pool_face_serving_observed_timestamp_seconds{face="openai"}'
        values: '0x60'
      - series: 'llm_pool_available'
        values: '1x60'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_pool_face_without_a_serving_member
        exp_alerts: []

  # 声明的那一面在自己家门口不存在：每一次路由到这一面的请求都会 404，而健康面与池
  # 判词都还是绿的（这条读的是测量，不是健康判词），所以只有这条规则能说出来。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_face_answers{upstream="k3",face="anthropic",declared="1"}'
        values: '0x60'
      - series: 'llm_upstream_face_answers_observed_timestamp_seconds{upstream="k3",face="anthropic",declared="1"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_upstream_declared_face_missing
        exp_alerts:
          - exp_labels:
              severity: critical
              upstream: k3
              face: anthropic

  # 同一家在自己的面上答得上来：静。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_face_answers{upstream="k3",face="anthropic",declared="1"}'
        values: '1x60'
      - series: 'llm_upstream_face_answers_observed_timestamp_seconds{upstream="k3",face="anthropic",declared="1"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_upstream_declared_face_missing
        exp_alerts: []

  # 没声明的那一面是 0：这是正常的（单面厂商的其余两面都是 0），删掉 `declared="1"`
  # 这一条腿，每一家都会常年亮着两条假警。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_face_answers{upstream="k3",face="openai",declared="0"}'
        values: '0x60'
      - series: 'llm_upstream_face_answers_observed_timestamp_seconds{upstream="k3",face="openai",declared="0"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_upstream_declared_face_missing
        exp_alerts: []

  # 那一格是八小时前写的：存储永远服务最后一行，停了写者的 0 不是当前状态。少了新鲜
  # 度这条腿，一个已经下线的网关会把它最后一句「这一面不存在」永远说下去。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_face_answers{upstream="k3",face="anthropic",declared="1"}'
        values: '0x480'
      - series: 'llm_upstream_face_answers_observed_timestamp_seconds{upstream="k3",face="anthropic",declared="1"}'
        values: '0x480'
    alert_rule_test:
      - eval_time: 480m
        alertname: llm_upstream_declared_face_missing
        exp_alerts: []

  # 一户走了、池级的计数还在写：这条序列一小时多没有写者，而池自己每一拍都在
  # 出声，所以不是写者停了，是配置里没有这一家了。亮，并点名是哪一家。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_healthy{upstream="gone"}'
        values: '0x120'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="gone"}'
        values: '3500x120'
      - series: 'llm_upstream_healthy{upstream="live"}'
        values: '1x120'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="live"}'
        values: '7100x120'
      - series: 'llm_pool_face_upstreams_observed_timestamp_seconds{face="anthropic"}'
        values: '7100x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: llm_upstream_reading_outlives_its_pool_entry
        exp_alerts:
          - exp_labels:
              severity: info
              upstream: gone

  # 两家都在写：没有走的人，静。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_healthy{upstream="u1"}'
        values: '1x120'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="u1"}'
        values: '7100x120'
      - series: 'llm_pool_face_upstreams_observed_timestamp_seconds{face="anthropic"}'
        values: '7100x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: llm_upstream_reading_outlives_its_pool_entry
        exp_alerts: []

  # 写者整个停了：逐上游与池级一起冻住。那种静是另一条规则的事（池那一族自己会说），
  # 在这里说「它离池了」指错修法 —— 所以这条合取腿就是为此存在的，静。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_healthy{upstream="u1"}'
        values: '1x120'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="u1"}'
        values: '3500x120'
      - series: 'llm_pool_face_upstreams_observed_timestamp_seconds{face="anthropic"}'
        values: '3500x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: llm_upstream_reading_outlives_its_pool_entry
        exp_alerts: []

  # 池级的计数根本不在这份抓取里：判不了，不是「都还在」。空集不许读成 0 —— 新生
  # 进程还没发过池级那一格时就是这一形状，那时把逐上游判成离池等于凭空造一次离开。
  - interval: 1m
    input_series:
      - series: 'llm_upstream_healthy{upstream="u1"}'
        values: '1x120'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="u1"}'
        values: '3500x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: llm_upstream_reading_outlives_its_pool_entry
        exp_alerts: []

  # 池里有一个成员没有尺子，而**一个都没量过**：`paced_upstreams == 0`，请求路的
  # `blocked()` 于是恒假，工作不限速地往外走 —— 这是「两天烧完两天的额度、然后停到
  # 窗口重置」的形状。没有池掉线（available=1），所以不掉进「池下线」那一族。响一格，
  # 理由由逐成员的读数带来。
  - interval: 1m
    input_series:
      - series: 'llm_pool_upstream_with_ruler{upstream="u1",reason="no_window_reported"}'
        values: '0x60'
      - series: 'llm_pool_upstream_with_ruler_observed_timestamp_seconds{upstream="u1",reason="no_window_reported"}'
        values: '3500x60'
      - series: 'llm_pool_upstreams_without_ruler'
        values: '1x60'
      - series: 'llm_pool_upstreams_without_ruler_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'cogneva_ready_admission_readings{kind="ready"}'
        values: '2x60'
      - series: 'cogneva_ready_admission_readings_observed_timestamp_seconds{kind="ready"}'
        values: '3500x60'
      - series: 'llm_pool_paced_upstreams'
        values: '0x60'
      - series: 'llm_pool_paced_upstreams_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_available'
        values: '1x60'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 45m
        alertname: llm_pool_paced_on_a_subset_of_its_members
        exp_alerts:
          - exp_labels:
              severity: warning
              reason: no_window_reported

  # 一半量过、一半没有：求和只走了量过的那一半，而那一半的窗口已经烧到底
  # （90 + 20 > 100）。请求路据此判整池被挡，可没量过的那家也许还有额度 ——
  # 这次拒绝是缺尺子的产物，不是预算的。响一格，点名的是没量过的那家的理由；
  # `measured` 那一格值 0，不响。
  - interval: 1m
    input_series:
      - series: 'llm_pool_upstream_with_ruler{upstream="u1",reason="measured"}'
        values: '1x60'
      - series: 'llm_pool_upstream_with_ruler_observed_timestamp_seconds{upstream="u1",reason="measured"}'
        values: '3500x60'
      - series: 'llm_pool_upstream_with_ruler{upstream="u2",reason="spend_unreadable"}'
        values: '0x60'
      - series: 'llm_pool_upstream_with_ruler_observed_timestamp_seconds{upstream="u2",reason="spend_unreadable"}'
        values: '3500x60'
      - series: 'llm_pool_upstreams_without_ruler'
        values: '1x60'
      - series: 'llm_pool_upstreams_without_ruler_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'cogneva_ready_admission_readings{kind="ready"}'
        values: '3x60'
      - series: 'cogneva_ready_admission_readings_observed_timestamp_seconds{kind="ready"}'
        values: '3500x60'
      - series: 'llm_pool_paced_upstreams'
        values: '1x60'
      - series: 'llm_pool_paced_upstreams_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_allowance_tokens'
        values: '100x60'
      - series: 'llm_pool_allowance_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_spent_tokens'
        values: '90x60'
      - series: 'llm_pool_spent_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_reserve_tokens'
        values: '20x60'
      - series: 'llm_pool_reserve_tokens_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_available'
        values: '1x60'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 45m
        alertname: llm_pool_paced_on_a_subset_of_its_members
        exp_alerts:
          - exp_labels:
              severity: warning
              reason: spend_unreadable

  # 池自己下线：缺尺子不是这一句要修的东西，池那一族有自己的规则说它。静。
  - interval: 1m
    input_series:
      - series: 'llm_pool_upstream_with_ruler{upstream="u1",reason="no_window_reported"}'
        values: '0x60'
      - series: 'llm_pool_upstream_with_ruler_observed_timestamp_seconds{upstream="u1",reason="no_window_reported"}'
        values: '3500x60'
      - series: 'llm_pool_upstreams_without_ruler'
        values: '1x60'
      - series: 'llm_pool_upstreams_without_ruler_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'cogneva_ready_admission_readings{kind="ready"}'
        values: '3x60'
      - series: 'cogneva_ready_admission_readings_observed_timestamp_seconds{kind="ready"}'
        values: '3500x60'
      - series: 'llm_pool_paced_upstreams'
        values: '0x60'
      - series: 'llm_pool_paced_upstreams_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'llm_pool_available'
        values: '0x60'
      - series: 'llm_pool_available_observed_timestamp_seconds'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 45m
        alertname: llm_pool_paced_on_a_subset_of_its_members
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-llm-usage-retention.test.yaml"#,
        contents: r#"# token 账（`gateway_llm_usage`）保留期那三条规则的单测夹具。
#
# 三条各证一次「会响」，也各证一次「只在它该响的时候响」：
#
#   * `llm_usage_retention_behind` 读的是「最老的一行比这个进程自己声明的保留期
#     还老一倍以上」。第二格用 61 天的账对 30 天的保留期让它响；第三格把两条读数
#     的时间戳钉在 0，证明新鲜度腿真的在起作用。第四格的账是 40 天，在 30 天保留
#     期的两倍以内，所以同一条规则在那一格必须静——它判的是帐龄这一个界，而那条界
#     在 40 天上还没被越过。
#   * `llm_usage_fold_behind` 是这张表独有的那条：折叠面是这个账的派生，没被任何
#     窗口汇总过的行删不得——删掉就是把那份花费的唯一副本抹掉。它读的是**一对**
#     读数：有行删不动（`uncovered_rows > 0`）**且**那些行已经比保留期还老
#     （`uncovered_oldest_age > keep`）。第四格两半都成立，于是响；第五格只有前半
#     成立（折叠面的回填正在追，删不动的行才 2 天，比 30 天的保留期新得多），于是
#     静——这一格就是「计数单独不足以判」的证据，删掉年龄那半它会误报。
#   * `llm_usage_retention_pass_failed` 与另几张表的同名规则同形：写的是「这一趟
#     没跑完」。第六格把那次 1 放在 20 分钟处，40 分钟时在 30 分钟窗里、60 分钟时
#     已经出去——窗口真的在滚，不是写死的一次性判据。
#
# 告警标签只留 `deployment` 和 `severity`：三条都用 `without (pod, container,
# instance)` 把进程维度的标签收掉，部署维度是「这是哪一本账」的身份。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-llm-usage-retention.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: llm_usage_retention_behind
# rule: llm_usage_fold_behind
# rule: llm_usage_retention_pass_failed

evaluation_interval: 1m

tests:
  # 一切正常：最老一行 20 天、保留期 30 天、没有删不动的行、每一趟都跑完。
  - interval: 1m
    input_series:
      - series: 'cogneva_llm_usage_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1728000x60'
      - series: 'cogneva_llm_usage_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_keep_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '2592000x60'
      - series: 'cogneva_llm_usage_keep_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_uncovered_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_uncovered_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_uncovered_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_uncovered_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_usage_retention_behind
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_usage_fold_behind
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_usage_retention_pass_failed
        exp_alerts: []

  # 坏消息：最老一行 61 天，而保留期 30 天 —— 退役已经两个月没生效。
  - interval: 1m
    input_series:
      - series: 'cogneva_llm_usage_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '5270400x60'
      - series: 'cogneva_llm_usage_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_keep_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '2592000x60'
      - series: 'cogneva_llm_usage_keep_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_uncovered_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_uncovered_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_uncovered_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_uncovered_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_usage_retention_behind
        exp_alerts:
          - exp_labels:
              deployment: cogneva
              severity: warning
      - eval_time: 60m
        alertname: llm_usage_retention_pass_failed
        exp_alerts: []

  # 同样是 61 天，但两条读数都冻结（时间戳钉在 0）：新鲜度腿把保留期那条关掉。
  # 删掉那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_llm_usage_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '5270400x60'
      - series: 'cogneva_llm_usage_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_keep_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '2592000x60'
      - series: 'cogneva_llm_usage_keep_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_uncovered_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_uncovered_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_uncovered_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_uncovered_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_usage_retention_behind
        exp_alerts: []

  # 折叠面追不上账：有五万行删不动，且其中最老的一行已经 40 天，比 30 天的保留期
  # 还老 —— 这张表已经不被任何东西封顶了。
  - interval: 1m
    input_series:
      - series: 'cogneva_llm_usage_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3456000x60'
      - series: 'cogneva_llm_usage_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_keep_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '2592000x60'
      - series: 'cogneva_llm_usage_keep_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_uncovered_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '50000x60'
      - series: 'cogneva_llm_usage_uncovered_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_uncovered_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3456000x60'
      - series: 'cogneva_llm_usage_uncovered_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_usage_fold_behind
        exp_alerts:
          - exp_labels:
              deployment: cogneva
              severity: warning
      - eval_time: 60m
        alertname: llm_usage_retention_behind
        exp_alerts: []

  # 回填正在追：有行删不动，但最老的那行才 2 天，离 30 天的保留期还远。这是健康的
  # 追赶过程，不是「表不再被封顶」。删掉年龄那半，这一格会误报。
  - interval: 1m
    input_series:
      - series: 'cogneva_llm_usage_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '172800x60'
      - series: 'cogneva_llm_usage_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_keep_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '2592000x60'
      - series: 'cogneva_llm_usage_keep_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_uncovered_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '12000x60'
      - series: 'cogneva_llm_usage_uncovered_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_uncovered_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '172800x60'
      - series: 'cogneva_llm_usage_uncovered_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: llm_usage_fold_behind
        exp_alerts: []

  # 半小时间窗里有一趟删除没跑完：pass_failed 响，另外两条按各自的读数判（这里
  # 健康，静）。那一次放在 20 分钟处，到 60 分钟时已经出了 30 分钟窗。
  - interval: 1m
    input_series:
      - series: 'cogneva_llm_usage_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1728000x60'
      - series: 'cogneva_llm_usage_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_keep_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '2592000x60'
      - series: 'cogneva_llm_usage_keep_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_uncovered_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_uncovered_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_uncovered_oldest_age_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_llm_usage_uncovered_oldest_age_seconds_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_llm_usage_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '_x20 1x1 0x39'
      - series: 'cogneva_llm_usage_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 40m
        alertname: llm_usage_retention_pass_failed
        exp_alerts:
          - exp_labels:
              deployment: cogneva
              severity: warning
      - eval_time: 60m
        alertname: llm_usage_retention_pass_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: llm_usage_fold_behind
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-mainline.test.yaml"#,
        contents: r#"# 主干（自进化部署器）那十五条读数的单测夹具。它们说的是「部署这件事还在不在往前走」：
# CI 判词失败或读不出来、换代问句停了、预检与 kubectl 被拒、发布被拒、发布从不落地、
# 构建变慢、CI 持有太久、CI 持有无人接手、推进被饿死、定位判词停在「不前进」、判词
# 沉默、轮询全失败。
#
# 这一族里有一半是「反事实」形状——**该有的那一半没发生**才响：
#   - `mainline_rollout_never_lands`：有尝试（一个轮询周期之前结束的那半小时里）、
#     窗口里没有完成。
#   - `mainline_poll_cycles_all_failed`：有失败、窗口里没有成功。
#   - `mainline_supersession_question_stopped`：有尝试、没有换代问句。
#   - `mainline_progress_verdict_mute`：四小时里判过、最近两小时没有一次正判词。
# 每一条都配了「两半都在」的静格；没有那一格，把 `unless` 删掉照样绿——而它删掉之后
# 这条规则就变成恒亮。
#
# 另有三条（构建慢、CI 持有太久、推进被饿死）各带一条**新鲜度腿**：读数停在几小时前时
# 值再大也不算，那是写者不在，不是当前慢。最后一格专门把所有观测时间戳停在起点、
# 在八小时后问它们——三条都必须静。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-mainline.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: mainline_ci_verdict_failed
# rule: mainline_ci_verdict_unreadable
# rule: mainline_supersession_question_stopped
# rule: mainline_delivery_preflight_refused
# rule: mainline_kubectl_refused
# rule: mainline_rollout_refused
# rule: mainline_admission_held
# rule: mainline_rollout_never_lands
# rule: mainline_build_slow
# rule: mainline_ci_hold_too_long
# rule: mainline_ci_hold_unowned
# rule: mainline_advance_starved
# rule: mainline_not_progressing
# rule: mainline_progress_verdict_mute
# rule: mainline_poll_cycles_all_failed

evaluation_interval: 1m

tests:
  # 健康的一小时：CI 判词是 pass、没有「读不出判词」、每次尝试都问过换代、没有被拒、
  # 尝试与完成一起长、构建 900 秒且读数新鲜、CI 持有 100 秒且新鲜、没有在等槽（起点
  # 写的是 0）、定位判词不在「不前进」、判词一直在判、轮询有成功。十三条全静。
  - interval: 1m
    input_series:
      - series: 'cogneva_mainline_ci_verdict_total{verdict="pass"}'
        values: '0x5 3x55'
      - series: 'cogneva_mainline_ci_no_verdict_reason_total{reason="pending"}'
        values: '0x60'
      - series: 'cogneva_mainline_rollout_attempts_total'
        values: '0x5 2x55'
      - series: 'cogneva_mainline_supersession_checks_total'
        values: '0x5 2x55'
      - series: 'cogneva_mainline_rollout_completed_total'
        values: '0x5 2x55'
      - series: 'cogneva_mainline_preflight_refused_total{verb="apply",resource="deployments"}'
        values: '0x60'
      - series: 'cogneva_mainline_kubectl_refused_total{verb="apply",resource="deployments"}'
        values: '0x60'
      - series: 'cogneva_mainline_rollout_refused_total{reason="not_ready"}'
        values: '0x60'
      - series: 'cogneva_mainline_admission_held_total{resource="cpu"}'
        values: '0x60'
      - series: 'cogneva_mainline_build_seconds{outcome="ok"}'
        values: '900x60'
      - series: 'cogneva_mainline_build_seconds_observed_timestamp_seconds{outcome="ok"}'
        values: '100x60'
      - series: 'cogneva_mainline_ci_hold_seconds'
        values: '100x60'
      - series: 'cogneva_mainline_ci_hold_seconds_observed_timestamp_seconds'
        values: '100x60'
      - series: 'cogneva_mainline_ci_hold_unowned'
        values: '0x60'
      - series: 'cogneva_mainline_ci_hold_unowned_observed_timestamp_seconds'
        values: '100x60'
      - series: 'cogneva_mainline_advance_wait_since_unix'
        values: '0x60'
      - series: 'cogneva_mainline_advance_wait_since_unix_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'cogneva_mainline_behind_verdict_stalled'
        values: '0x60'
      - series: 'cogneva_mainline_behind_verdict_judged'
        values: '1x60'
      - series: 'cogneva_mainline_poll_cycles_total{outcome="ok"}'
        values: '0x5 5x55'
    alert_rule_test:
      - eval_time: 60m
        alertname: mainline_ci_verdict_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_ci_verdict_unreadable
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_supersession_question_stopped
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_delivery_preflight_refused
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_kubectl_refused
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_rollout_refused
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_admission_held
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_rollout_never_lands
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_build_slow
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_ci_hold_too_long
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_ci_hold_unowned
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_advance_starved
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_not_progressing
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_progress_verdict_mute
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_poll_cycles_all_failed
        exp_alerts: []

  # 一轮还在飞：部署器空了八十分钟，第五十三分钟决定要滚，第五十八分钟才落地。求值那
  # 一刻（54 分）窗口里有尝试、没有完成——这正是 2026-11-08 22:54 的现场：22:53:51 记下
  # 尝试，十六秒后这条规则响，22:59 镜像才换。健康的轮次被报成停摆五分钟。
  #
  # 判的是「一轮在飞」与「一轮被拒」分得开：尝试那一半的窗口挪到「一个轮询周期之前结束」
  # 之后这一格静；改回两边都问最近一小时，这一格立刻红。
  - interval: 1m
    input_series:
      - series: 'cogneva_mainline_rollout_attempts_total'
        values: '0x53 1x7'
      - series: 'cogneva_mainline_rollout_completed_total'
        values: '0x58 1x2'
    alert_rule_test:
      - eval_time: 54m
        alertname: mainline_rollout_never_lands
        exp_alerts: []

  # 被拒的轮次仍然要响，只是晚一个轮询周期：第一轮在第五分钟决定、第十分钟落地；第二轮
  # 在第五十分钟决定，之后一直没有落地。第八十五分钟（决定后三十五分钟）这一条必须亮。
  # 这一格是上一格的另一半——把窗口挪回去如果挪过了头（连被拒的轮次也不响了），红的是这里。
  #
  # 第二轮的决定刻意不落在窗口边界上（第五十五分钟正好是求值时刻减一个周期）：边界上
  # 那个采样算不算进窗口取决于取值区间开闭与时间戳舍入，判据不该建在那上面。
  - interval: 1m
    input_series:
      - series: 'cogneva_mainline_rollout_attempts_total'
        values: '0x5 1x45 2x35'
      - series: 'cogneva_mainline_rollout_completed_total'
        values: '0x10 1x75'
    alert_rule_test:
      - eval_time: 85m
        alertname: mainline_rollout_never_lands
        exp_alerts:
          - exp_labels:
              severity: warning

  # 一次卡住的主干：CI 判 fail、有六小时里读不出的判词（`pending` 按设计不算）、
  # 尝试在长而换代问句没长、预检与 kubectl 被拒、发布因 not_ready 被拒、尝试长了而
  # 完成没长、轮询有失败没有成功。八条亮。
  # 同一格里三条「慢」的规则静——它们的读数不够慢；换代问句那条只看差，不看总数。
  - interval: 1m
    input_series:
      - series: 'cogneva_mainline_ci_verdict_total{verdict="fail"}'
        values: '0x5 2x55'
      - series: 'cogneva_mainline_ci_verdict_total{verdict="pass"}'
        values: '0x60'
      - series: 'cogneva_mainline_ci_no_verdict_reason_total{reason="unreadable"}'
        values: '0x5 1x55'
      - series: 'cogneva_mainline_ci_no_verdict_reason_total{reason="pending"}'
        values: '0x5 4x55'
      - series: 'cogneva_mainline_rollout_attempts_total'
        values: '0x5 3x55'
      - series: 'cogneva_mainline_supersession_checks_total'
        values: '0x60'
      - series: 'cogneva_mainline_rollout_completed_total'
        values: '0x60'
      - series: 'cogneva_mainline_preflight_refused_total{verb="apply",resource="deployments"}'
        values: '0x5 1x55'
      - series: 'cogneva_mainline_kubectl_refused_total{verb="get",resource="pods"}'
        values: '0x5 2x55'
      - series: 'cogneva_mainline_rollout_refused_total{reason="not_ready"}'
        values: '0x5 1x55'
      - series: 'cogneva_mainline_build_seconds{outcome="ok"}'
        values: '900x60'
      - series: 'cogneva_mainline_build_seconds_observed_timestamp_seconds{outcome="ok"}'
        values: '100x60'
      - series: 'cogneva_mainline_ci_hold_seconds'
        values: '100x60'
      - series: 'cogneva_mainline_ci_hold_seconds_observed_timestamp_seconds'
        values: '100x60'
      - series: 'cogneva_mainline_advance_wait_since_unix'
        values: '2400x60'
      - series: 'cogneva_mainline_advance_wait_since_unix_observed_timestamp_seconds'
        values: '3500x60'
      - series: 'cogneva_mainline_behind_verdict_stalled'
        values: '1x60'
      - series: 'cogneva_mainline_behind_verdict_judged'
        values: '0x60'
      - series: 'cogneva_mainline_poll_cycles_total{outcome="failed"}'
        values: '0x5 2x55'
      - series: 'cogneva_mainline_poll_cycles_total{outcome="ok"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: mainline_ci_verdict_failed
        exp_alerts:
          - exp_labels:
              severity: warning
              verdict: fail
      - eval_time: 60m
        alertname: mainline_ci_verdict_unreadable
        exp_alerts:
          - exp_labels:
              severity: warning
              reason: unreadable
      - eval_time: 60m
        alertname: mainline_supersession_question_stopped
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: mainline_delivery_preflight_refused
        exp_alerts:
          - exp_labels:
              severity: warning
              verb: apply
              resource: deployments
      - eval_time: 60m
        alertname: mainline_kubectl_refused
        exp_alerts:
          - exp_labels:
              severity: warning
              verb: get
              resource: pods
      - eval_time: 60m
        alertname: mainline_rollout_refused
        exp_alerts:
          - exp_labels:
              severity: warning
              reason: not_ready
      - eval_time: 60m
        alertname: mainline_rollout_never_lands
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: mainline_not_progressing
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: mainline_poll_cycles_all_failed
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: failed
      # 三条「慢/饿死」的读数在这里都不够界，必须静：这一格证明它们判的是值，不是「有数据」。
      - eval_time: 60m
        alertname: mainline_build_slow
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_ci_hold_too_long
        exp_alerts: []
      - eval_time: 60m
        alertname: mainline_advance_starved
        exp_alerts: []

  # 慢、久、饿死：构建 2000 秒（界 1200）、CI 持有 20000 秒（界 14400）、等槽从 1000 秒
  # 起一直等到求值（求值时 2600 秒，界 1800），三条读数都新鲜。三条亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_mainline_build_seconds{outcome="ok"}'
        values: '2000x60'
      - series: 'cogneva_mainline_build_seconds_observed_timestamp_seconds{outcome="ok"}'
        values: '100x60'
      - series: 'cogneva_mainline_ci_hold_seconds'
        values: '20000x60'
      - series: 'cogneva_mainline_ci_hold_seconds_observed_timestamp_seconds'
        values: '100x60'
      - series: 'cogneva_mainline_advance_wait_since_unix'
        values: '1000x60'
      - series: 'cogneva_mainline_advance_wait_since_unix_observed_timestamp_seconds'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: mainline_build_slow
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: mainline_ci_hold_too_long
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: mainline_advance_starved
        exp_alerts:
          - exp_labels:
              severity: warning

  # 同样的三个值，但观测时间戳一直停在起点：八小时后问它们时，三条读数都已经是
  # 陈旧的了。三条必须静——那是写者不在，不是当前慢。删掉任何一条的新鲜度腿，
  # 这一格会先红。
  - interval: 1m
    input_series:
      - series: 'cogneva_mainline_build_seconds{outcome="ok"}'
        values: '2000x480'
      - series: 'cogneva_mainline_build_seconds_observed_timestamp_seconds'
        values: '0x480'
      - series: 'cogneva_mainline_ci_hold_seconds'
        values: '20000x480'
      - series: 'cogneva_mainline_ci_hold_seconds_observed_timestamp_seconds'
        values: '0x480'
      - series: 'cogneva_mainline_advance_wait_since_unix'
        values: '1000x480'
      - series: 'cogneva_mainline_advance_wait_since_unix_observed_timestamp_seconds'
        values: '0x480'
    alert_rule_test:
      - eval_time: 480m
        alertname: mainline_build_slow
        exp_alerts: []
      - eval_time: 480m
        alertname: mainline_ci_hold_too_long
        exp_alerts: []
      - eval_time: 480m
        alertname: mainline_advance_starved
        exp_alerts: []

  # 判词沉默：判词在一百分前有过正的一次，之后**连续两小时以上全是 0**。最近两小时里
  # 最大值为 0、而四小时的采样数多过两小时 ⇒ 亮。这一格守的是「沉默」与「还在判」的差：
  # 正判词必须落在两小时窗口**之外**，落在里面就是健康（下一格）。
  - interval: 1m
    input_series:
      - series: 'cogneva_mainline_behind_verdict_judged'
        values: '1x100 0x140'
    alert_rule_test:
      - eval_time: 240m
        alertname: mainline_progress_verdict_mute
        exp_alerts:
          - exp_labels:
              severity: info

  # 最近两小时里判出过一次正的：不沉默。删掉 `max_over_time[2h] < 1` 那一腿，这一格会红——
  # 而那正是「判词说前进」与「判词沉默」必须分开的地方。
  - interval: 1m
    input_series:
      - series: 'cogneva_mainline_behind_verdict_judged'
        values: '0x100 1x140'
    alert_rule_test:
      - eval_time: 240m
        alertname: mainline_progress_verdict_mute
        exp_alerts: []

  # 部署器自己把一轮滚回扣住了一小时，差的是内存：这一格里集群谁也没拒绝，
  # `cogneva_mainline_rollout_refused_total` 一条都没长，只有部署器的预检说装不下。
  # 规则必须亮，且标签说出「差在哪一维」——标签读不成维度，修法就落到别的天花板
  # 上去。删掉这条规则、或把它并进 `mainline_rollout_refused`，这一格都会红。
  - interval: 1m
    input_series:
      - series: 'cogneva_mainline_admission_held_total{resource="memory"}'
        values: '0x5 2x55'
      - series: 'cogneva_mainline_rollout_refused_total{reason="not_ready"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: mainline_admission_held
        exp_alerts:
          - exp_labels:
              severity: warning
              resource: memory
      - eval_time: 60m
        alertname: mainline_rollout_refused
        exp_alerts: []

  # 扣住没人接手：CI 判红、部署器按住（门的本职），可每一轮把这次扣住交给规划器时
  # 都被拒——2026-10-31 的现场是每个上游 503，回 `face_has_no_serving_member`。这一格
  # 里读数从第 25 分钟起一直是 1，写者还在写（观测时间戳跟着求值走），求值时窗口内
  # 三十分钟全是 1。必须亮：删掉这条规则，或者把 `min_over_time` 换成瞬时值以外再把
  # 界抬到别的数，这一格都是红的唯一读法。
  - interval: 1m
    input_series:
      - series: 'cogneva_mainline_ci_hold_unowned'
        values: '0x25 1x35'
      - series: 'cogneva_mainline_ci_hold_unowned_observed_timestamp_seconds'
        values: '3000x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: mainline_ci_hold_unowned
        exp_alerts:
          - exp_labels:
              severity: warning

  # 交不出去只有五分钟，规划器下一轮就恢复了：不亮。这一格是那条界的另一半——
  # 一次被拒不是故障，循环下一轮还会再问一次；去掉 `min_over_time` 换成「出现 1 就亮」，
  # 这一格立刻红。
  - interval: 1m
    input_series:
      - series: 'cogneva_mainline_ci_hold_unowned'
        values: '0x55 1x5'
      - series: 'cogneva_mainline_ci_hold_unowned_observed_timestamp_seconds'
        values: '3000x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: mainline_ci_hold_unowned
        exp_alerts: []

  # 值一直是 1，但写者停在起点（观测时间戳还是 100 秒，求值时已经差三千多秒）：
  # 不亮。这是写者不在，不是交接一直失败；去掉新鲜度那一腿，这一格会亮穿——
  # 而一个死在扣住途中的部署器留下的正是这个形状。
  - interval: 1m
    input_series:
      - series: 'cogneva_mainline_ci_hold_unowned'
        values: '0x25 1x35'
      - series: 'cogneva_mainline_ci_hold_unowned_observed_timestamp_seconds'
        values: '100x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: mainline_ci_hold_unowned
        exp_alerts: []

  # 序列比窗口年轻：一分钟的交不出去也没有。这一格里的读数前三十五分钟根本不存在，
  # 之后一直是 1；`min_over_time[1800s]` 此时看到的全是 1，会当作「连续半小时都
  # 没人接手」——而部署器刚从重启里回来，那只是它写下的第一个采样。铺满那一腿
  # （`count_over_time[1h] > count_over_time[30m]`）是这一格唯一能把它拦下来的东西。
  # 起点不能正好压在 t=30 上：30m 子查询左端开区间，那一格样本只落进 1h 那边，
  # count 差 1 就被读成「比半小时老」，读的是分辨率而不是序列年龄。
  - interval: 1m
    input_series:
      - series: 'cogneva_mainline_ci_hold_unowned'
        values: '_x35 1x25'
      - series: 'cogneva_mainline_ci_hold_unowned_observed_timestamp_seconds'
        values: '3000x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: mainline_ci_hold_unowned
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-metrics-clippy.test.yaml"#,
        contents: r#"# 样本日志/退休表的五个读数（容量已经顶到地板、扫描失败、日志没在剪、退休的行还在来、
# 退休释放失败）与 clippy 判据面的四个读数（判据没产出、待判的迟迟不结、判据账本坏了、
# 读数停了）的单测夹具。
#
# metrics 一族的五条都带同一条**新鲜度腿**（`time() - *_observed_timestamp_seconds < …`），
# 第三格把它们各自单独证一遍：值越界而时间戳陈旧时，五条都必须静——删掉新鲜度那半，那一格会响。
# 另外两条是「A 在涨而 B 没涨」的形状（日志的样本行数没剪、退休的行还在来），各带一条
# 「读数得存在够久」的腿；第四、五、七格用 `_` 空采样把「读数刚出现」造出来，让那条腿单独可证。
#
# 反过来说，`metrics_sample_log_unpruned` 的「超预算」那半与新鲜度腿共用了同一个空乘积：
# 预算那条序列缺席时整个乘积为空、静的是空而不是判据。所以预算序列在每一格里都显式给全。
#
# clippy 一族的第四条判的是「一条都没有」（`absent_over_time`），第五格用空输入证它；
# 而第一条是 `1 - present`，present 缺席时结果也是空(不是 1)——所以第六格特意给出
# present=0 的「在写、写的是坏消息」情形，只有这一格能让第一条亮。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-metrics-clippy.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: metrics_log_at_floor_capacity
# rule: metrics_sample_sweep_failed
# rule: metrics_sample_log_unpruned
# rule: metrics_retired_rows_still_arriving
# rule: metrics_retirement_release_failed
# rule: clippy_verdict_not_produced
# rule: clippy_verdict_pending_never_settles
# rule: clippy_verdict_ledger_damaged
# rule: clippy_verdict_readings_stopped

evaluation_interval: 1m

tests:
  # 一切正常：没撞容量地板、扫描没失败、样本行数在预算内、没有退休行在来、释放没失败；
  # clippy 判据在产出、没有积压、账本没坏行。九条全静。
  - interval: 1m
    input_series:
      - series: 'metrics_samples_over_capacity{pod="p1",container="app",instance="i1"}'
        values: '0x60'
      - series: 'metrics_samples_over_capacity_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '3500x60'
      - series: 'metrics_sample_sweep_failed{pod="p1",container="app",instance="i1"}'
        values: '0x60'
      - series: 'metrics_sample_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '3500x60'
      - series: 'metrics_samples_rows{pod="p1",container="app",instance="i1"}'
        values: '80x60'
      - series: 'metrics_samples_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '3500x60'
      - series: 'metrics_samples_budget_rows{pod="p1",container="app",instance="i1"}'
        values: '100x60'
      - series: 'metrics_retired_rows_removed{table="events"}'
        values: '0x60'
      - series: 'metrics_retired_rows_removed_observed_timestamp_seconds{table="events"}'
        values: '3500x60'
      - series: 'metrics_retirement_release_failed{pod="p1",container="app",instance="i1",job="metrics"}'
        values: '0x60'
      - series: 'metrics_retirement_release_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",job="metrics"}'
        values: '3500x60'
      - series: 'cogneva_clippy_verdict_present{node="n1"}'
        values: '1x60'
      - series: 'cogneva_clippy_pending_revs{node="n1"}'
        values: '0x60'
      - series: 'cogneva_clippy_verdict_unparsable_lines{node="n1"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: metrics_log_at_floor_capacity
        exp_alerts: []
      - eval_time: 60m
        alertname: metrics_sample_sweep_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: metrics_sample_log_unpruned
        exp_alerts: []
      - eval_time: 60m
        alertname: metrics_retired_rows_still_arriving
        exp_alerts: []
      - eval_time: 60m
        alertname: metrics_retirement_release_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: clippy_verdict_not_produced
        exp_alerts: []
      - eval_time: 60m
        alertname: clippy_verdict_pending_never_settles
        exp_alerts: []
      - eval_time: 60m
        alertname: clippy_verdict_ledger_damaged
        exp_alerts: []
      - eval_time: 60m
        alertname: clippy_verdict_readings_stopped
        exp_alerts: []

  # 坏消息：撞了容量地板、扫描失败了一次、样本行数 200 而预算 100、释放失败过一次。
  # 四条亮（退休行那条要两小时历史，另开一格）。
  - interval: 1m
    input_series:
      - series: 'metrics_samples_over_capacity{pod="p1",container="app",instance="i1"}'
        values: '1x60'
      - series: 'metrics_samples_over_capacity_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '3500x60'
      - series: 'metrics_sample_sweep_failed{pod="p1",container="app",instance="i1"}'
        values: '1x60'
      - series: 'metrics_sample_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '3500x60'
      - series: 'metrics_samples_rows{pod="p1",container="app",instance="i1"}'
        values: '200x60'
      - series: 'metrics_samples_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '3500x60'
      - series: 'metrics_samples_budget_rows{pod="p1",container="app",instance="i1"}'
        values: '100x60'
      - series: 'metrics_retirement_release_failed{pod="p1",container="app",instance="i1",job="metrics"}'
        values: '1x60'
      - series: 'metrics_retirement_release_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",job="metrics"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: metrics_log_at_floor_capacity
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: metrics_sample_sweep_failed
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: metrics_sample_log_unpruned
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: metrics_retirement_release_failed
        exp_alerts:
          - exp_labels:
              severity: warning

  # 同样的坏消息，但四条读数的时间戳停在很久以前：现在是涨是跌不知道。
  # 删掉新鲜度那半，这一格会响四条。
  # `sample_log_unpruned` 的新鲜度腿长在 `[30m:1m]` 子查询里，子查询每个点各问一次
  # `time() - ts`：时间戳停在 1 分 40 秒的话，子查询最左那个点（time()=1800）仍算新鲜，
  # 整条照样响。所以这一格把时间戳钉在 0 —— 连窗口起点都够不着，才真正是「过期」。
  - interval: 1m
    input_series:
      - series: 'metrics_samples_over_capacity{pod="p1",container="app",instance="i1"}'
        values: '1x60'
      - series: 'metrics_samples_over_capacity_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '100x60'
      - series: 'metrics_sample_sweep_failed{pod="p1",container="app",instance="i1"}'
        values: '1x60'
      - series: 'metrics_sample_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '100x60'
      - series: 'metrics_samples_rows{pod="p1",container="app",instance="i1"}'
        values: '200x60'
      - series: 'metrics_samples_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '0x60'
      - series: 'metrics_samples_budget_rows{pod="p1",container="app",instance="i1"}'
        values: '100x60'
      - series: 'metrics_retirement_release_failed{pod="p1",container="app",instance="i1",job="metrics"}'
        values: '1x60'
      - series: 'metrics_retirement_release_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",job="metrics"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: metrics_log_at_floor_capacity
        exp_alerts: []
      - eval_time: 60m
        alertname: metrics_sample_sweep_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: metrics_sample_log_unpruned
        exp_alerts: []
      - eval_time: 60m
        alertname: metrics_retirement_release_failed
        exp_alerts: []

  # 样本行数 200、预算 100，但这条读数一小时前才开始报：先攒够观察窗口再判。
  # 删掉「一小时里的点比半小时里的多」那条腿，这一格会响。
  - interval: 1m
    input_series:
      - series: 'metrics_samples_rows{pod="p1",container="app",instance="i1"}'
        values: '_x40 200x20'
      - series: 'metrics_samples_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '3500x60'
      - series: 'metrics_samples_budget_rows{pod="p1",container="app",instance="i1"}'
        values: '100x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: metrics_sample_log_unpruned
        exp_alerts: []

  # 样本行数 200 但预算也是 200：没超一成就不是「没剪」。删掉「超预算」那条腿，这一格会响。
  - interval: 1m
    input_series:
      - series: 'metrics_samples_rows{pod="p1",container="app",instance="i1"}'
        values: '200x60'
      - series: 'metrics_samples_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '3500x60'
      - series: 'metrics_samples_budget_rows{pod="p1",container="app",instance="i1"}'
        values: '200x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: metrics_sample_log_unpruned
        exp_alerts: []

  # clippy 面：判据在写、写的却是「没产出」；待判的 4 个 rev 六小时没动过；账本里有一行坏的。
  # 三条亮。同一格里 `readings_stopped` 静——读数在写，只是写的是坏消息。
  # 这条要六小时历史：判据是「六小时里的点比三小时里的多」，读数总共才一小时时两半相等、
  # 那条腿永远不成立——所以这一格必须跑到 360 分钟。
  - interval: 1m
    input_series:
      - series: 'cogneva_clippy_verdict_present{node="n1"}'
        values: '0x360'
      - series: 'cogneva_clippy_pending_revs{node="n1"}'
        values: '4x360'
      - series: 'cogneva_clippy_verdict_unparsable_lines{node="n1"}'
        values: '1x360'
    alert_rule_test:
      - eval_time: 360m
        alertname: clippy_verdict_not_produced
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
      - eval_time: 360m
        alertname: clippy_verdict_pending_never_settles
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
      - eval_time: 360m
        alertname: clippy_verdict_ledger_damaged
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
      - eval_time: 360m
        alertname: clippy_verdict_readings_stopped
        exp_alerts: []

  # 一条 clippy 读数都没有：只有 `readings_stopped` 亮，其余三条静——「没写」不是「写了坏消息」。
  - interval: 1m
    input_series: []
    alert_rule_test:
      - eval_time: 60m
        alertname: clippy_verdict_readings_stopped
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: clippy_verdict_not_produced
        exp_alerts: []
      - eval_time: 60m
        alertname: clippy_verdict_pending_never_settles
        exp_alerts: []
      - eval_time: 60m
        alertname: clippy_verdict_ledger_damaged
        exp_alerts: []

  # 待判的 4 个 rev 已经积压，但这条读数才报了 40 分钟：还不到判「三小时没结」的时候。
  # 删掉「六小时里的点比三小时里的多」那条腿，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_clippy_pending_revs{node="n1"}'
        values: '_x200 4x40'
    alert_rule_test:
      - eval_time: 240m
        alertname: clippy_verdict_pending_never_settles
        exp_alerts: []

  # 退休表：`events` 这张表还在删退休的行（每小时删 5 行），读数两小时前就有、时间戳很新。
  # 亮。
  - interval: 1m
    input_series:
      - series: 'metrics_retired_rows_removed{table="events"}'
        values: '5x120'
      - series: 'metrics_retired_rows_removed_observed_timestamp_seconds{table="events"}'
        values: '7000x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: metrics_retired_rows_still_arriving
        exp_alerts:
          - exp_labels:
              severity: warning
              table: events

  # 同样的行数，但 `removed` 是 0：没有行在被删，「还在来」不成立。
  # 这一格记的是行为，不是判据：规则里的 `> 0` 与外层阈值的 `> 0` 是同一个界，
  # 把内层那半删掉，结果值仍是 0，外层照样静——**这条腿无法单独证**，别拿这一格当证明。
  - interval: 1m
    input_series:
      - series: 'metrics_retired_rows_removed{table="events"}'
        values: '0x120'
      - series: 'metrics_retired_rows_removed_observed_timestamp_seconds{table="events"}'
        values: '7000x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: metrics_retired_rows_still_arriving
        exp_alerts: []

  # 表还在删，但这条读数只有五十五分钟的历史：先攒够两小时窗口。
  # 删掉「两小时里的点比一小时里的多」那条腿，这一格会响。
  # 起点不能正好压在 t=60 上：1h 子查询左端开区间，那一格样本只落进 2h 那边，
  # count 差 1 就被读成「比一小时老」，读的是分辨率而不是历史。
  - interval: 1m
    input_series:
      - series: 'metrics_retired_rows_removed{table="events"}'
        values: '_x65 5x55'
      - series: 'metrics_retired_rows_removed_observed_timestamp_seconds{table="events"}'
        values: '7000x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: metrics_retired_rows_still_arriving
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-node.test.yaml"#,
        contents: r#"# 节点那十条读数的单测夹具：根盘用了多少、磁盘/内存压力、inode 用了多少、调度请求占比、
# 超卖比、可分配容量变过、内存有没有留出保留量、脏页要多久才写得完。
#
# 这一族的三处易错点：
#   - 两条盘用量规则只是界不同（75 / 85）：一格 50% 全静、一格 90% 两条都亮。
#   - `capacity_overcommitted` 与 `capacity_changed` 各带一条**时间腿**：
#     前者只算启了十五分钟以上的 Pod（刚起来的调度不算超卖），后者只算五分钟内报过的
#     可分配容量（读数停了就不是「刚变过」）。第三格把这两条腿各自单独证一遍——删掉任一条，
#     那一格会响。
#   - 脏页那条是**一个比值**，分母是设备此刻的写速，于是它有两个各自能坏的半边：写速
#     正常时比值要跟着脏页走（一格安静、一格该响），而设备完全不写时比值会**只靠除**
#     变大——那是分母下限那一格在守的东西，把它去掉这一格就响。三格各证一半。
#   - `scheduling_requests` 只数还占着位的 Pod：结束的 Pod 仍带着 nodeName 与申请量，
#     算进去这一族容器每次发布留下的 Job Pod 都在加分，读数随发布次数单调上涨。
#     另有一格专证这一腿（死的 Pod 加起来越过界、活的远没到，结果必须静）。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-node.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: node_disk_usage_high
# rule: node_disk_usage_critical
# rule: node_disk_pressure
# rule: node_inodes_high
# rule: node_memory_pressure
# rule: node_dirty_bytes_outrun_device_writeback
# rule: node_scheduling_requests_high
# rule: node_capacity_overcommitted
# rule: node_capacity_changed
# rule: node_without_memory_reserve

evaluation_interval: 1m

tests:
  # 一台宽裕的节点：根盘半满、没有磁盘/内存压力、inode 半满、CPU 请求占四成、
  # 一个跑了很久的 Pod 只申请了十分之一、可分配容量六小时没变、内存留了一成保留。
  # 九条全静。
  - interval: 1m
    input_series:
      - series: 'node_filesystem_avail_bytes{node="n1",mountpoint="/",fstype="ext4"}'
        values: '500x60'
      - series: 'node_filesystem_size_bytes{node="n1",mountpoint="/",fstype="ext4"}'
        values: '1000x60'
      - series: 'node_filesystem_files_free{node="n1",mountpoint="/",fstype="ext4"}'
        values: '500x60'
      - series: 'node_filesystem_files{node="n1",mountpoint="/",fstype="ext4"}'
        values: '1000x60'
      - series: 'kube_node_status_condition{node="n1",condition="DiskPressure",status="true"}'
        values: '0x60'
      - series: 'kube_node_status_condition{node="n1",condition="MemoryPressure",status="true"}'
        values: '0x60'
      - series: 'kube_pod_container_resource_requests{namespace="cogneva",pod="p1",container="app",node="n1",resource="cpu"}'
        values: '4x60'
      - series: 'kube_node_status_allocatable{node="n1",resource="cpu"}'
        values: '10x60'
      - series: 'kube_pod_container_resource_limits{namespace="cogneva",pod="p1",node="n1",resource="cpu"}'
        values: '1x60'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="p1",phase="Running"}'
        values: '1x60'
      - series: 'kube_pod_start_time{namespace="cogneva",pod="p1"}'
        values: '0x60'
      - series: 'kube_node_status_capacity{node="n1",resource="memory"}'
        values: '1000x60'
      - series: 'kube_node_status_allocatable{node="n1",resource="memory"}'
        values: '900x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: node_disk_usage_high
        exp_alerts: []
      - eval_time: 60m
        alertname: node_disk_usage_critical
        exp_alerts: []
      - eval_time: 60m
        alertname: node_disk_pressure
        exp_alerts: []
      - eval_time: 60m
        alertname: node_inodes_high
        exp_alerts: []
      - eval_time: 60m
        alertname: node_memory_pressure
        exp_alerts: []
      - eval_time: 60m
        alertname: node_scheduling_requests_high
        exp_alerts: []
      - eval_time: 60m
        alertname: node_capacity_overcommitted
        exp_alerts: []
      - eval_time: 60m
        alertname: node_capacity_changed
        exp_alerts: []
      - eval_time: 60m
        alertname: node_without_memory_reserve
        exp_alerts: []

  # 一台快撑爆的节点：根盘九成、两种压力都在报、inode 九成、CPU 请求占九成、
  # 一个老 Pod 申请了四倍的可分配 CPU、可分配 CPU 这一小时从 4 变成 8、内存没有保留量。
  # 九条全亮（盘用量那两条同一格同时亮）。
  - interval: 1m
    input_series:
      - series: 'node_filesystem_avail_bytes{node="n1",mountpoint="/",fstype="ext4"}'
        values: '100x60'
      - series: 'node_filesystem_size_bytes{node="n1",mountpoint="/",fstype="ext4"}'
        values: '1000x60'
      - series: 'node_filesystem_files_free{node="n1",mountpoint="/",fstype="ext4"}'
        values: '100x60'
      - series: 'node_filesystem_files{node="n1",mountpoint="/",fstype="ext4"}'
        values: '1000x60'
      - series: 'kube_node_status_condition{node="n1",condition="DiskPressure",status="true"}'
        values: '1x60'
      - series: 'kube_node_status_condition{node="n1",condition="MemoryPressure",status="true"}'
        values: '1x60'
      - series: 'kube_pod_container_resource_requests{namespace="cogneva",pod="p1",container="app",node="n1",resource="cpu"}'
        values: '9x60'
      - series: 'kube_node_status_allocatable{node="n1",resource="cpu"}'
        values: '4x40 8x20'
      - series: 'kube_pod_container_resource_limits{namespace="cogneva",pod="p1",node="n1",resource="cpu"}'
        values: '40x60'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="p1",phase="Running"}'
        values: '1x60'
      - series: 'kube_pod_start_time{namespace="cogneva",pod="p1"}'
        values: '0x60'
      - series: 'kube_node_status_capacity{node="n1",resource="memory"}'
        values: '1000x60'
      - series: 'kube_node_status_allocatable{node="n1",resource="memory"}'
        values: '1000x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: node_disk_usage_high
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
              mountpoint: /
              fstype: ext4
      - eval_time: 60m
        alertname: node_disk_usage_critical
        exp_alerts:
          - exp_labels:
              severity: critical
              node: n1
              mountpoint: /
              fstype: ext4
      - eval_time: 60m
        alertname: node_disk_pressure
        exp_alerts:
          - exp_labels:
              severity: critical
              node: n1
              condition: DiskPressure
              status: "true"
      - eval_time: 60m
        alertname: node_inodes_high
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
              mountpoint: /
              fstype: ext4
      - eval_time: 60m
        alertname: node_memory_pressure
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
              condition: MemoryPressure
              status: "true"
      - eval_time: 60m
        alertname: node_scheduling_requests_high
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
              resource: cpu
      - eval_time: 60m
        alertname: node_capacity_overcommitted
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
              resource: cpu
      - eval_time: 60m
        alertname: node_capacity_changed
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1
              resource: cpu
      - eval_time: 60m
        alertname: node_without_memory_reserve
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1

  # 一台节点上躺着一堆已经结束的 Job Pod：一个活着的 Pod 只申请了十分之一，两个
  # Succeeded/Failed 的 Pod 各申请四成。把它们算进去比值是 0.9，越过界；只算还占着
  # 位的，是 0.1。静——这一格证明的是「只数还占着位的 Pod」那条腿：删掉
  # `kube_pod_status_phase{phase=~"Pending|Running"}` 这个联接，它会响。
  #
  # 为什么这条腿承重：`kube_pod_container_resource_requests` 对 API 里还在的**每个**
  # Pod 都出样本，结束的 Pod 也带着原来的 nodeName 与申请量，于是这一族容器每次发布
  # 留下的 Job Pod 都在给这个比值加分——实测 2026-10-27 有 36 个结束的
  # cogneva-mainline-* Pod 占着 11.2 核里的 6.9 核（同一刻比值 0.470，只数还占着位的
  # 是 0.181），而截至那天的七天里这些死 Pod 单独给 cpu 加了 0.115 到 0.321。
  - interval: 1m
    input_series:
      - series: 'kube_pod_container_resource_requests{namespace="cogneva",pod="live",container="app",node="n1",resource="cpu"}'
        values: '1x60'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="live",phase="Running"}'
        values: '1x60'
      - series: 'kube_pod_container_resource_requests{namespace="cogneva",pod="job-done",container="app",node="n1",resource="cpu"}'
        values: '4x60'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="job-done",phase="Succeeded"}'
        values: '1x60'
      - series: 'kube_pod_container_resource_requests{namespace="cogneva",pod="job-failed",container="app",node="n1",resource="cpu"}'
        values: '4x60'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="job-failed",phase="Failed"}'
        values: '1x60'
      - series: 'kube_node_status_allocatable{node="n1",resource="cpu"}'
        values: '10x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: node_scheduling_requests_high
        exp_alerts: []

  # 一个十五分钟前才起来的 Pod 申请了四倍的可分配 CPU：它还在启动期，调度器自己会把它
  # 挪走，不归「超卖」问。删掉 `time() - start > 900` 那条腿，这一格会响。
  - interval: 1m
    input_series:
      - series: 'kube_pod_container_resource_limits{namespace="cogneva",pod="p1",node="n1",resource="cpu"}'
        values: '40x60'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="p1",phase="Running"}'
        values: '1x60'
      - series: 'kube_pod_start_time{namespace="cogneva",pod="p1"}'
        values: '3000x60'
      - series: 'kube_node_status_allocatable{node="n1",resource="cpu"}'
        values: '10x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: node_capacity_overcommitted
        exp_alerts: []

  # 可分配容量在四十分钟前变过一次（4 → 8），但那条读数四十分钟前就停了：不是「刚变过」。
  # 删掉「五分钟内报过」那条腿，这一格会响。
  - interval: 1m
    input_series:
      - series: 'kube_node_status_allocatable{node="n1",resource="cpu"}'
        values: '4x20 8x20'
    alert_rule_test:
      - eval_time: 60m
        alertname: node_capacity_changed
        exp_alerts: []

  # 一台写得很顺的节点：设备稳态写远大于脏页堆着的那一小撮，比值是个零头。静。
  # 它同时是分母那一侧的正向证据——把 `rate` 换成别的（比如拿脏页比内存总量），
  # 这一格的数会跟着变。
  - interval: 1m
    input_series:
      - series: 'node_memory_Dirty_bytes{node="n1",instance="i1"}'
        values: '5242880x60'
      - series: 'node_disk_written_bytes_total{node="n1",instance="i1",device="nvme0n1"}'
        values: '0+629145600x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: node_dirty_bytes_outrun_device_writeback
        exp_alerts: []

  # 一台写不动的节点：脏页堆着不动，设备每分钟只写进去一点点，于是这些脏页要几百秒
  # 才写得完。响。把界抬上去、或者把分母换成「设备名义带宽」，这一格会静。
  - interval: 1m
    input_series:
      - series: 'node_memory_Dirty_bytes{node="n1",instance="i1"}'
        values: '1073741824x60'
      - series: 'node_disk_written_bytes_total{node="n1",instance="i1",device="nvme0n1"}'
        values: '0+62914560x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: node_dirty_bytes_outrun_device_writeback
        exp_alerts:
          - exp_labels:
              severity: warning
              node: n1

  # 一台根本没在写的节点：分母是 0。没有下限那一项时，任何一点脏页除以 0 都会把这条
  # 规则点亮，而「设备此刻没写」既可能是空闲、也可能是写回卡住——它自己分不开，所以
  # 判的是**堆着多少**：这里脏页很少，静。把 `clamp_min(..., 1048576)` 去掉，这一格响。
  - interval: 1m
    input_series:
      - series: 'node_memory_Dirty_bytes{node="n1",instance="i1"}'
        values: '5242880x60'
      - series: 'node_disk_written_bytes_total{node="n1",instance="i1",device="nvme0n1"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: node_dirty_bytes_outrun_device_writeback
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-object-store-migration.test.yaml"#,
        contents: r#"# 换对象后端之后，本地那棵树里还剩多少东西：两条读数、四种情形。
#
# 这两条走的是进程自己的抓取面而不是共享表，所以夹具里没有 `_observed_timestamp`
# 那一类腿：序列随进程走，不存在「写者停了、最后一笔值还被当成观测」的读法。
# 它们要分开的两个答案在值本身——数到 N 是多少个、读不出来是另一条名字上的 1。
# 并成一条（读不出写 0，或者加个 `outcome` 标签共用一条名字），「没挂上」就会被
# 读成「已经搬完了」，而这两种情形要做的动作正相反。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-object-store-migration.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: object_store_legacy_objects_left_behind
# rule: object_store_legacy_tree_unreadable

evaluation_interval: 1m

tests:
  # 后端还是 local-fs：没有「看不见的旧对象」这个问题，两条都不许响。
  - interval: 1m
    input_series: []
    alert_rule_test:
      - eval_time: 60m
        alertname: object_store_legacy_objects_left_behind
        exp_alerts: []
      - eval_time: 60m
        alertname: object_store_legacy_tree_unreadable
        exp_alerts: []

  # 已经切到远端后端，盘上数到 0：搬完了，安静。
  - interval: 1m
    input_series:
      - series: 'cogneva_object_store_legacy_objects{provider="seaweedfs",path="/var/lib/cogneva-data/storage"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: object_store_legacy_objects_left_behind
        exp_alerts: []
      - eval_time: 60m
        alertname: object_store_legacy_tree_unreadable
        exp_alerts: []

  # 切过去了，盘上还有 12 个：新后端看不见它们，读回来就是空库。告警要点名
  # 哪个后端、哪棵树——去搬的人要的就是这两样。
  - interval: 1m
    input_series:
      - series: 'cogneva_object_store_legacy_objects{provider="seaweedfs",path="/var/lib/cogneva-data/storage"}'
        values: '12x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: object_store_legacy_objects_left_behind
        exp_alerts:
          - exp_labels:
              severity: warning
              provider: seaweedfs
              path: /var/lib/cogneva-data/storage
      - eval_time: 60m
        alertname: object_store_legacy_tree_unreadable
        exp_alerts: []

  # 切过去了，但数不出来：不是「没有遗留」，是「不知道有没有」。这一条响，
  # 而「还剩多少」那一条必须静——读不出来时不许报一个数。
  - interval: 1m
    input_series:
      - series: 'cogneva_object_store_legacy_scan_unreadable{provider="seaweedfs",path="/var/lib/cogneva-data/storage"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: object_store_legacy_tree_unreadable
        exp_alerts:
          - exp_labels:
              severity: warning
              provider: seaweedfs
              path: /var/lib/cogneva-data/storage
      - eval_time: 60m
        alertname: object_store_legacy_objects_left_behind
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-observability-event-cap.test.yaml"#,
        contents: r#"# 可观测事件日志（`cog_observability_events`）容量那三条规则的单测夹具。
#
# 三条各证一次「会响」，也各证一次「只在它该响的时候响」：
#
#   * `observability_event_log_over_capacity` 读的是「窗口把预算顶住了」这个判决，
#     不是比值。第二格让它响；第一格给同样的行数但窗口没顶住——剪枝跟得上，静。
#   * `observability_event_log_unpruned` 读的是「半小时里最低也没回到预算附近」。
#     第四格让行数只在 30 分钟内超出、之前没有历史，证明「一小时里的点必须比半小时里多」
#     那条腿会拦住一个比窗口还年轻的过程；第五格把行数放在预算上方一成立就不到 5%，
#     证明阈值那条腿不是「超了就响」。第三格把三条读数的时间戳全部钉在 0，证明三条的
#     新鲜度腿各自都在起作用——删掉那半，这一格会响三条。
#   * `observability_event_sweep_failed` 与样本日志的同名规则同形：写的是「这一趟没跑完」，
#     读数冻结时另外两条读到的是旧值。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-observability-event-cap.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: observability_event_log_over_capacity
# rule: observability_event_log_unpruned
# rule: observability_event_sweep_failed

evaluation_interval: 1m

tests:
  # 一切正常：表在预算内、窗口没顶住、每一趟都跑完了。三条全静。
  - interval: 1m
    input_series:
      - series: 'cogneva_observability_events_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '100000x60'
      - series: 'cogneva_observability_events_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_observability_events_budget_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1000000x60'
      - series: 'cogneva_observability_events_over_capacity{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_observability_events_over_capacity_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_observability_event_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_observability_event_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: observability_event_log_over_capacity
        exp_alerts: []
      - eval_time: 60m
        alertname: observability_event_log_unpruned
        exp_alerts: []
      - eval_time: 60m
        alertname: observability_event_sweep_failed
        exp_alerts: []

  # 坏消息：表 120 万行而预算 100 万、窗口顶住了预算、某一趟没跑完。三条全响。
  - interval: 1m
    input_series:
      - series: 'cogneva_observability_events_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1200000x60'
      - series: 'cogneva_observability_events_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_observability_events_budget_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1000000x60'
      - series: 'cogneva_observability_events_over_capacity{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1x60'
      - series: 'cogneva_observability_events_over_capacity_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_observability_event_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1x60'
      - series: 'cogneva_observability_event_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      # `deployment` 留在告警标签上：三条都用 `without (pod, container, instance)`
      # 把进程维度的标签收掉，只有部署维度是「这是哪一本账」的身份，不能被聚合吃掉。
      - eval_time: 60m
        alertname: observability_event_log_over_capacity
        exp_alerts:
          - exp_labels:
              deployment: cogneva
              severity: warning
      - eval_time: 60m
        alertname: observability_event_log_unpruned
        exp_alerts:
          - exp_labels:
              deployment: cogneva
              severity: warning
      - eval_time: 60m
        alertname: observability_event_sweep_failed
        exp_alerts:
          - exp_labels:
              deployment: cogneva
              severity: warning

  # 同样的坏消息，但三条读数的时间戳都停在 0：现在是涨是跌不知道。
  # 删掉任何一条的新鲜度腿，这一格会响那一条。
  - interval: 1m
    input_series:
      - series: 'cogneva_observability_events_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1200000x60'
      - series: 'cogneva_observability_events_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_observability_events_budget_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1000000x60'
      - series: 'cogneva_observability_events_over_capacity{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1x60'
      - series: 'cogneva_observability_events_over_capacity_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_observability_event_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1x60'
      - series: 'cogneva_observability_event_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: observability_event_log_over_capacity
        exp_alerts: []
      - eval_time: 60m
        alertname: observability_event_log_unpruned
        exp_alerts: []
      - eval_time: 60m
        alertname: observability_event_sweep_failed
        exp_alerts: []

  # 表超出预算，但这条读数二十分钟前才开始报：比窗口还年轻的过程不能拿第一格
  # 凑出「半小时」的结论。删掉「一小时里的点比半小时里的多」那条腿，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_observability_events_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '_x40 1200000x20'
      - series: 'cogneva_observability_events_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_observability_events_budget_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1000000x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: observability_event_log_unpruned
        exp_alerts: []

  # 120 万行是超出预算，但阈值是预算上方 5%：104 万不响。
  # 删掉阈值那条腿、只判「超过预算」，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_observability_events_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1040000x60'
      - series: 'cogneva_observability_events_rows_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
      - series: 'cogneva_observability_events_budget_rows{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1000000x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: observability_event_log_unpruned
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-owner-budget-refusals.test.yaml"#,
        contents: r#"# 额度拒绝那一条的夹具：它判的是「同一个主体在窗口里被拒了不止一次」，不是「被拒过」。
#
# 这条规则量的是按人/按租户的当日额度在拒绝调用时的计数。拒绝的调用一个上游都没碰过，
# 所以 `llm_calls_total` 上没有它们的一格；在它出现之前，一个人当天被切断在抓取面上
# 与「没花过钱」同形。夹具要钉住三件事：
#   - 持续撞线要响，且标签里点名的是被越线那一级的主体；
#   - 计数非零但窗口里不再涨不响（把判断写成绝对值就会在这里亮）；
#   - 阈值是**每个主体**的，不是全平台合计：两个人各被拒一次不该凑成一条告警。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-owner-budget-refusals.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: llm_owner_budget_refusals_sustained
# rule: llm_owner_budget_over_soft_limit

evaluation_interval: 1m

tests:
  # 一、一个人每分钟被拒一次，十五分钟十五条：持续撞线，必须响，且点名这个人。
  - interval: 1m
    input_series:
      - series: 'llm_owner_budget_refusals_total{scope="user",owner="u-1",workspace="",pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway"}'
        values: '0+1x20'
    alert_rule_test:
      - eval_time: 15m
        alertname: llm_owner_budget_refusals_sustained
        exp_alerts:
          - exp_labels:
              severity: info
              scope: user
              owner: u-1

  # 二、负对照：计数一直停在五、窗口里不再涨。绝对值非零但增量是零——这一格是
  # 「判成存在性」那个写法的反例，它若把 `increase` 换成裸比较就会在这里亮。
  - interval: 1m
    input_series:
      - series: 'llm_owner_budget_refusals_total{scope="user",owner="u-1",workspace="",pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway"}'
        values: '5x20'
    alert_rule_test:
      - eval_time: 15m
        alertname: llm_owner_budget_refusals_sustained
        exp_alerts: []

  # 三、窗口里只被拒了一次：告诉过调用方一次就该由他自己调整，不该叫醒运维。
  - interval: 1m
    input_series:
      - series: 'llm_owner_budget_refusals_total{scope="user",owner="u-1",workspace="",pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway"}'
        values: '0+1x1 1x19'
    alert_rule_test:
      - eval_time: 15m
        alertname: llm_owner_budget_refusals_sustained
        exp_alerts: []

  # 四、阈值按主体算：两个人各自被拒一次、合计两次，不凑成一条。规则按
  # `scope, owner, workspace` 分组，这条就是那个分组在说「别把人合并掉」。
  - interval: 1m
    input_series:
      - series: 'llm_owner_budget_refusals_total{scope="user",owner="u-1",workspace="",pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway"}'
        values: '0+1x1 1x19'
      - series: 'llm_owner_budget_refusals_total{scope="user",owner="u-2",workspace="",pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway"}'
        values: '0+1x1 1x19'
    alert_rule_test:
      - eval_time: 15m
        alertname: llm_owner_budget_refusals_sustained
        exp_alerts: []

  # 五、租户那一级：越线的是租户，主体落在 `workspace`，`owner` 留空。同一窗口里
  # 另有一个人的拒绝只被拒一次——它不该出现在这条告警里，否则读的人会把租户的越线
  # 读成某个人的。
  - interval: 1m
    input_series:
      - series: 'llm_owner_budget_refusals_total{scope="ws",owner="",workspace="ws-1",pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway"}'
        values: '0+1x20'
      - series: 'llm_owner_budget_refusals_total{scope="user",owner="u-1",workspace="",pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway"}'
        values: '0+1x1 1x19'
    alert_rule_test:
      - eval_time: 15m
        alertname: llm_owner_budget_refusals_sustained
        exp_alerts:
          - exp_labels:
              severity: info
              scope: ws
              workspace: ws-1

  # 六、软上限：越线之后**仍然放行**的调用按次计数，窗口里还在放行就响。它回答的是
  # 「硬拒绝之前还有没有余地」——软线不拦任何调用，所以只在日志里留一行的时候，这个
  # 主体在抓取面上与一个从没越线的主体同形。
  - interval: 1m
    input_series:
      - series: 'llm_owner_budget_soft_crossings_total{scope="user",owner="u-1",workspace="",pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway"}'
        values: '0+1x40'
    alert_rule_test:
      - eval_time: 15m
        alertname: llm_owner_budget_over_soft_limit
        exp_alerts:
          - exp_labels:
              severity: warning
              scope: user
              owner: u-1

  # 七、负对照：计数停在七、窗口里不再有放行的调用。越线过一次但已经不来了，这条就
  # 该安静——绝对值非零不构成「还在放行」。
  - interval: 1m
    input_series:
      - series: 'llm_owner_budget_soft_crossings_total{scope="user",owner="u-1",workspace="",pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway"}'
        values: '7x40'
    alert_rule_test:
      - eval_time: 15m
        alertname: llm_owner_budget_over_soft_limit
        exp_alerts: []

  # 八、租户软线：主体落在 `workspace`；同一窗口里另一个人的硬拒绝不该被这一条读成
  # 软跨越——被拒的调用没有发出去，两条序列分开正是因为「已经停了」与「还在放行」的
  # 修法相反。
  - interval: 1m
    input_series:
      - series: 'llm_owner_budget_soft_crossings_total{scope="ws",owner="",workspace="ws-1",pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway"}'
        values: '0+1x40'
      - series: 'llm_owner_budget_refusals_total{scope="user",owner="u-2",workspace="",pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway"}'
        values: '0+1x40'
    alert_rule_test:
      - eval_time: 15m
        alertname: llm_owner_budget_over_soft_limit
        exp_alerts:
          - exp_labels:
              severity: warning
              scope: ws
              workspace: ws-1
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-pending.test.yaml"#,
        contents: r#"# 未调度 Pod 的原因读数单测：`cogneva_pods_pending{reason}` 按调度器的 `PodScheduled`
# 原因分桶，界是「大于 0」——一个 Pending 的 Pod 就值得叫醒人，因为它的 requests 仍
# 占着 namespace 配额，而它一个 CPU 都没分到。三格：
#   - 界之下（0）静，证明它不是恒响；
#   - 越过界（2）响，证明它真的会亮；
#   - 两种原因各自成一条（身份由分桶决定），证明 `max by (reason)` 没把原因折叠掉。
#
# RULES_MANIFEST=deploy/assets/files/cogneva.json \
# RULES_CASE=deploy/observability/tests/cogneva-json-pending.test.yaml \
# bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: pods_pending_unschedulable

evaluation_interval: 1m

tests:
  - interval: 1m
    input_series:
      - series: 'cogneva_pods_pending{reason="Unschedulable"}'
        values: '0x10'
    alert_rule_test:
      - eval_time: 5m
        alertname: pods_pending_unschedulable
        exp_alerts: []

  - interval: 1m
    input_series:
      - series: 'cogneva_pods_pending{reason="Unschedulable"}'
        values: '2x10'
    alert_rule_test:
      - eval_time: 5m
        alertname: pods_pending_unschedulable
        exp_alerts:
          - exp_labels:
              severity: warning
              reason: Unschedulable

  - interval: 1m
    input_series:
      - series: 'cogneva_pods_pending{reason="Unschedulable"}'
        values: '1x10'
      - series: 'cogneva_pods_pending{reason="NodeAffinity"}'
        values: '3x10'
    alert_rule_test:
      - eval_time: 5m
        alertname: pods_pending_unschedulable
        exp_alerts:
          - exp_labels:
              severity: warning
              reason: NodeAffinity
          - exp_labels:
              severity: warning
              reason: Unschedulable
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-pod-and-sample-limits.test.yaml"#,
        contents: r#"# 三条各自守着一个「数到头了」的读数：容器被 OOM 杀过、重启次数在涨、样本日志已经顶到
# 容量上限。它们的共同点是**只有界、没有形状**——没有一条结构门会因为界写错而红。
#
# 后两条各有一条时间腿，静格就是那条腿的理由：
#   - `pod_restarting_repeatedly`：六小时里重启过三次以上，还要求**这条计数是新的**。
#     一个早就不存在的 Pod 的重启次数不该在几天后被翻出来报一次。
#   - `metrics_log_at_floor_capacity`：顶到容量了，还要求**这条读数是新的**。写者停摆时
#     最后一拍的值会一直挂着，那是写者不在，不是容量到头。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-pod-and-sample-limits.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: pod_oom_killed
# rule: pod_restarting_repeatedly
# rule: metrics_log_at_floor_capacity

evaluation_interval: 1m

tests:
  # 一个容器被 OOM 杀过、一个六小时内重启了三次且计数是新的、样本日志顶到容量且这一拍是新的。
  - interval: 1m
    input_series:
      - series: 'kube_pod_container_status_last_terminated_reason{namespace="cogneva",pod="killed",container="app",reason="OOMKilled"}'
        values: '1x20'
      - series: 'kube_pod_container_status_restarts_total{namespace="cogneva",pod="flappy",container="app"}'
        values: '0x3 1x3 2x3 3x11'
      - series: 'metrics_samples_over_capacity'
        values: '1x20'
      - series: 'metrics_samples_over_capacity_observed_timestamp_seconds'
        values: '1000x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: pod_oom_killed
        exp_alerts:
          - exp_labels:
              # OOM 是 critical：容器已经被杀过一次，下一次可能就是服务断。
              severity: critical
              namespace: cogneva
              pod: killed
              container: app
              reason: OOMKilled
      - eval_time: 20m
        alertname: pod_restarting_repeatedly
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
              pod: flappy
              container: app
      - eval_time: 20m
        alertname: metrics_log_at_floor_capacity
        exp_alerts:
          - exp_labels:
              severity: warning

  # 同一个容器、同样的终止次数，但原因是 `Error` 而不是 OOM：不归这条规则问。
  # 选择器上的 `reason="OOMKilled"` 就是「只报这一种死法」，删掉它会让所有终止都变成 OOM。
  - interval: 1m
    input_series:
      - series: 'kube_pod_container_status_last_terminated_reason{namespace="cogneva",pod="crashed",container="app",reason="Error"}'
        values: '1x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: pod_oom_killed
        exp_alerts: []

  # 六小时内确实重启了三次（`changes` 数到 3），但计数停在九分钟前：这条读数已经没人写了。
  # 时间腿在这里起作用——删掉它，一个早已消失的 Pod 会在它最后一次重启后的六小时里
  # 一直被报。
  - interval: 1m
    input_series:
      - series: 'kube_pod_container_status_restarts_total{namespace="cogneva",pod="gone",container="app"}'
        values: '0x3 1x3 2x3 3x3'
    alert_rule_test:
      - eval_time: 20m
        alertname: pod_restarting_repeatedly
        exp_alerts: []

  # 样本日志顶到容量，但这条读数停在四十多分钟前：写者不在，不是容量到头。
  - interval: 1m
    input_series:
      - series: 'metrics_samples_over_capacity'
        values: '1x40'
      - series: 'metrics_samples_over_capacity_observed_timestamp_seconds'
        values: '500x40'
    alert_rule_test:
      - eval_time: 40m
        alertname: metrics_log_at_floor_capacity
        exp_alerts: []

  # 六小时内只重启过两次：没到「反复重启」。这一格守的是 `> 2` 那个界，
  # 写成 `>= 1` 时它会先红。
  - interval: 1m
    input_series:
      - series: 'kube_pod_container_status_restarts_total{namespace="cogneva",pod="twice",container="app"}'
        values: '0x5 1x5 2x10'
    alert_rule_test:
      - eval_time: 20m
        alertname: pod_restarting_repeatedly
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-pod-event-trace.test.yaml"#,
        contents: r#"# 容器重启/失败/卡在终止、事件总线掉帧/落后/没人消费、trace 分档迁移停滞那九条读数的夹具。
#
# pod 一族的易错点：
#   - `restarting_fast` 的窗口 15 分钟与新鲜度门槛 5 分钟不共线，但 15 分钟窗口里剩下的
#     采样仍够算 rate/increase 的高度只有一种情况（读数停在 10~15 分钟前）——这时 increase 已经
#     因为只有一个点而变成 0，新鲜度腿**无法单独证**，只作兜底，夹具不假装有判据。
#   - `failed_without_a_restart` 的 `unless` 只按 Job 归属排除：第二格给出同名的 Job owner，
#     删掉 `unless` 那半这一格会响。
#   - `stuck_terminating` 的删除时间戳是**绝对时间**，判据是「现在减去它超过半小时」；
#     健康格里把它放在五分钟前，第三格放在一小时前。
#
# event 一族的易错点：
#   - 两条按 `cause`/`consumer` 分开报，标签就是判据的一部分（第一条只认 cause，第二条只认 consumer）。
#   - `consumer_stopped_taking` 是 `发了 unless 收了`：第四格让两边都在动，删掉 `unless` 会响。
#
# trace 一族的易错点：
#   - `demotion_stalled` 有两半：三小时里一直有超期（min_over_time）与「六小时的点比三小时多」
#     （读数够老）。第五格用 `_` 空采样把「读数刚出现」造出来，让第二条腿单独可证。
#   - `migration_stale` 的界是 6 × 自报的扫描间隔：第六格把间隔调到 200 秒，同样的 1600 秒
#     迟滞就不越界了——证明界确实从读数来。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-pod-event-trace.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: pod_restarting_fast
# rule: pod_failed_without_a_restart
# rule: pod_stuck_terminating
# rule: event_bus_losing_run_histories
# rule: event_bus_consumer_falling_behind
# rule: event_bus_consumer_stopped_taking
# rule: trace_tier_demotion_stalled
# rule: trace_tier_migration_stale
# rule: trace_tier_migration_failing

evaluation_interval: 1m

tests:
  # 一切正常：没有重启、Pod 在跑、没有删除时间戳、总线没掉没落后、发了也都收了；
  # trace 没有超期、一小时前刚扫过、没有失败。九条全静。
  - interval: 1m
    input_series:
      - series: 'kube_pod_container_status_restarts_total{namespace="cogneva",pod="p1",container="app"}'
        values: '0x60'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="p1",phase="Running"}'
        values: '1x60'
      - series: 'cogneva_event_bus_dropped_total{cause="overflow"}'
        values: '0x60'
      - series: 'cogneva_event_bus_lagged_total{consumer="history"}'
        values: '0x60'
      - series: 'cogneva_event_bus_emitted_total{stream="runs"}'
        values: '0x40 10x20'
      - series: 'cogneva_event_bus_consumed_total{consumer="history"}'
        values: '0x40 10x20'
      - series: 'cogneva_trace_tier_overdue'
        values: '0x60'
      - series: 'cogneva_trace_tier_last_pass_seconds{job="trace"}'
        values: '3500x60'
      - series: 'cogneva_trace_tier_scan_interval_seconds{job="trace"}'
        values: '60x60'
      - series: 'cogneva_trace_tier_pass_failures_total{job="trace"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: pod_restarting_fast
        exp_alerts: []
      - eval_time: 60m
        alertname: pod_failed_without_a_restart
        exp_alerts: []
      - eval_time: 60m
        alertname: pod_stuck_terminating
        exp_alerts: []
      - eval_time: 60m
        alertname: event_bus_losing_run_histories
        exp_alerts: []
      - eval_time: 60m
        alertname: event_bus_consumer_falling_behind
        exp_alerts: []
      - eval_time: 60m
        alertname: event_bus_consumer_stopped_taking
        exp_alerts: []
      - eval_time: 60m
        alertname: trace_tier_demotion_stalled
        exp_alerts: []
      - eval_time: 60m
        alertname: trace_tier_migration_stale
        exp_alerts: []
      - eval_time: 60m
        alertname: trace_tier_migration_failing
        exp_alerts: []

  # 在说坏消息：十分钟里重启了六次、一个带 Failed 相位但没有 Job 归属的 Pod、
  # 一个五十分钟前就该被删掉却还在的 Pod；总线因 overflow 掉了两次、history 消费者落后一次、
  # 还在发却没人收。六条全亮。
  - interval: 1m
    input_series:
      - series: 'kube_pod_container_status_restarts_total{namespace="cogneva",pod="p1",container="app"}'
        values: '0x54 6x6'
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="p2",phase="Failed"}'
        values: '1x60'
      - series: 'kube_pod_deletion_timestamp{namespace="cogneva",pod="p3"}'
        values: '600x60'
      - series: 'cogneva_event_bus_dropped_total{cause="overflow"}'
        values: '0x50 2x10'
      - series: 'cogneva_event_bus_lagged_total{consumer="history"}'
        values: '0x45 1x15'
      - series: 'cogneva_event_bus_emitted_total{stream="runs"}'
        values: '0x50 10x10'
      - series: 'cogneva_event_bus_consumed_total{consumer="history"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: pod_restarting_fast
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
              pod: p1
              container: app
      - eval_time: 60m
        alertname: pod_failed_without_a_restart
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
              pod: p2
      - eval_time: 60m
        alertname: pod_stuck_terminating
        exp_alerts:
          - exp_labels:
              severity: critical
              namespace: cogneva
              pod: p3
      - eval_time: 60m
        alertname: event_bus_losing_run_histories
        exp_alerts:
          - exp_labels:
              severity: warning
              cause: overflow
      - eval_time: 60m
        alertname: event_bus_consumer_falling_behind
        exp_alerts:
          - exp_labels:
              severity: warning
              consumer: history
      - eval_time: 60m
        alertname: event_bus_consumer_stopped_taking
        exp_alerts:
          - exp_labels:
              severity: warning
              stream: runs

  # 同样是 Failed 相位，但它归一个 Job 管：Job 自己会重试，不归这条规则问。
  # 删掉 `unless` 那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'kube_pod_status_phase{namespace="cogneva",pod="p2",phase="Failed"}'
        values: '1x60'
      - series: 'kube_pod_owner{namespace="cogneva",pod="p2",owner_kind="Job",owner_name="j1"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: pod_failed_without_a_restart
        exp_alerts: []

  # 发了、也收了：不是「没人消费」。删掉 `unless` 那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_event_bus_emitted_total{stream="runs"}'
        values: '0x20 10x40'
      - series: 'cogneva_event_bus_consumed_total{consumer="history"}'
        values: '0x20 8x40'
    alert_rule_test:
      - eval_time: 60m
        alertname: event_bus_consumer_stopped_taking
        exp_alerts: []

  # trace 在说坏消息：三小时里一直有超期、六小时前就有这条读数、一小时前那次扫描之后
  # 又积了 1600 秒（自报间隔 60 秒，门槛 360 秒）、一小时里失败两次。三条全亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_trace_tier_overdue'
        values: '1x360'
      - series: 'cogneva_trace_tier_last_pass_seconds{job="trace"}'
        values: '20000x360'
      - series: 'cogneva_trace_tier_scan_interval_seconds{job="trace"}'
        values: '60x360'
      # 窗口是 1 小时、左端开区间：跳变落在 t=302，窗口 (300, 360] 里先留一个 0 的样本，
      # 压在 300 上 increase 读出来是 0，这一条就不会响。
      - series: 'cogneva_trace_tier_pass_failures_total{job="trace"}'
        values: '0x302 2x58'
    alert_rule_test:
      - eval_time: 360m
        alertname: trace_tier_demotion_stalled
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 360m
        alertname: trace_tier_migration_stale
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 360m
        alertname: trace_tier_migration_failing
        exp_alerts:
          - exp_labels:
              severity: warning
              job: trace

  # 同样的超期，但这条读数只有 175 分钟的历史：先攒够六小时窗口。
  # 删掉「六小时里的点比三小时里的多」那条腿，这一格会响。
  # 起点不能正好压在 t=180 上：3h 子查询左端开区间，那一格样本只落进 6h 那边，
  # count 差 1 就被读成「比三小时老」，读的是分辨率而不是历史。
  - interval: 1m
    input_series:
      - series: 'cogneva_trace_tier_overdue'
        values: '_x185 1x175'
    alert_rule_test:
      - eval_time: 360m
        alertname: trace_tier_demotion_stalled
        exp_alerts: []

  # 同样是 1600 秒迟滞，但这一处自报的扫描间隔是 280 秒：门槛是 1680 秒，还没越界。
  # 界若被写成常数（比如照一分钟间隔钉成 360 秒），这一格会响——这就是「界随读数变」的判据。
  - interval: 1m
    input_series:
      - series: 'cogneva_trace_tier_last_pass_seconds{job="trace"}'
        values: '20000x360'
      - series: 'cogneva_trace_tier_scan_interval_seconds{job="trace"}'
        values: '280x360'
    alert_rule_test:
      - eval_time: 360m
        alertname: trace_tier_migration_stale
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-policy-principle.test.yaml"#,
        contents: r#"# 策略面三件（进化轮次全失败、宣告了存储却没有版本、活跃指针指向不存在的版本）与
# 原则面账本普查停了的单测夹具（生产者的两条随 N106 退役）。
#
# policy 一族的易错点：
#   - `rounds_all_failed` 是 `失败 unless 非失败`：第二格让一个非失败结局也在涨，删掉 `unless`
#     那半这一格会响。左半边保留 `outcome` 标签（`without` 没点它），所以断言里带 outcome。
#   - `announced_without_a_version` 用 `> bool` 把两个 count 比成 0/1：只有当 data_dir 读数
#     比 active_version 读数**多**时才响。`> bool` 之后标签全丢，断言里只有 severity。
#   - `active_pointer_names_a_missing_version` 的值是负数（指针指向的版本不在），
#     判据是 `< 0`；它同时带新鲜度腿，第三格单独证。
#
# principle 一族的易错点：
#   - 两条 `absent_over_time` 判的是「**一条都没有**」：第四条把输入整个清空。
#   - `producer_stopped` 的界是 6 × 自报周期，不是常数。
#   - `ledger_census_stopped` 的「没有」是**子查询里没有点**，不是「没有这条序列」：
#     第五条给出序列但把时间戳钉死，让子查询每个点都判不过——删掉新鲜度那半这一格会静。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-policy-principle.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: policy_evolution_rounds_all_failed
# rule: policy_store_announced_without_a_version
# rule: policy_store_active_pointer_names_a_missing_version
# rule: principle_ledger_census_stopped

evaluation_interval: 1m

tests:
  # 策略面健康：有轮次成功过、存储宣告与活跃版本两条读数都在、活跃指针指向存在的版本；
  # 账本普查五分钟前跑过。四条全静。
  - interval: 1m
    input_series:
      - series: 'cogneva_policy_evolution_rounds_total{outcome="failed",job="policy"}'
        values: '0x60'
      - series: 'cogneva_policy_evolution_rounds_total{outcome="landed",job="policy"}'
        values: '0x50 3x10'
      - series: 'cogneva_policy_store_readings{readout="data_dir",store="default"}'
        values: '1x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="data_dir",store="default"}'
        values: '3500x60'
      - series: 'cogneva_policy_store_readings{readout="active_version",store="default",data_dir="/var/policy"}'
        values: '1x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="active_version",store="default",data_dir="/var/policy"}'
        values: '3500x60'
      - series: 'cogneva_principle_ledger_rows'
        values: '120x60'
      - series: 'cogneva_principle_ledger_rows_observed_timestamp_seconds'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: policy_evolution_rounds_all_failed
        exp_alerts: []
      - eval_time: 60m
        alertname: policy_store_announced_without_a_version
        exp_alerts: []
      - eval_time: 60m
        alertname: policy_store_active_pointer_names_a_missing_version
        exp_alerts: []
      - eval_time: 60m
        alertname: principle_ledger_census_stopped
        exp_alerts: []

  # 都在说坏消息：六小时里两轮全失败且没有一轮成功、data_dir 读数在而 active_version 读数缺席、
  # 活跃指针指向 -1（版本不在）；账本普查没有一行。四条全亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_policy_evolution_rounds_total{outcome="failed",job="policy"}'
        values: '0x50 2x10'
      - series: 'cogneva_policy_store_readings{readout="data_dir",store="default"}'
        values: '1x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="data_dir",store="default"}'
        values: '3500x60'
      - series: 'cogneva_policy_store_readings{readout="active_version",store="default",data_dir="/var/policy"}'
        values: '-1x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="active_version",store="default",data_dir="/var/policy"}'
        values: '3500x60'
      - series: 'cogneva_principle_ledger_rows'
        values: '0x60'
      - series: 'cogneva_principle_ledger_rows_observed_timestamp_seconds'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: policy_evolution_rounds_all_failed
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: failed
      # 这一格里活跃版本读数在（哪怕值是 -1），所以「宣告了却没有版本」静——
      # 它问的是那条读数缺不缺，不是它的值好不好。缺读数的情形见下一格。
      - eval_time: 60m
        alertname: policy_store_announced_without_a_version
        exp_alerts: []
      - eval_time: 60m
        alertname: policy_store_active_pointer_names_a_missing_version
        exp_alerts:
          - exp_labels:
              severity: critical
              store: default
              data_dir: /var/policy
      - eval_time: 60m
        alertname: principle_ledger_census_stopped
        exp_alerts:
          - exp_labels:
              severity: warning

  # 存储宣告说自己在某个目录上，可活跃版本那条读数**一条都没有**：宣告了却没有版本。
  # 给 active_version 补一条读数，这一格就静（上一格已证）。
  - interval: 1m
    input_series:
      - series: 'cogneva_policy_store_readings{readout="data_dir",store="default"}'
        values: '1x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="data_dir",store="default"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: policy_store_announced_without_a_version
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: policy_store_active_pointer_names_a_missing_version
        exp_alerts: []

  # 轮次有失败，但同一窗口里也有成功：不是「全失败」。删掉 `unless` 那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_policy_evolution_rounds_total{outcome="failed",job="policy"}'
        values: '0x50 2x10'
      - series: 'cogneva_policy_evolution_rounds_total{outcome="landed",job="policy"}'
        values: '0x40 1x20'
    alert_rule_test:
      - eval_time: 60m
        alertname: policy_evolution_rounds_all_failed
        exp_alerts: []

  # 活跃指针读数是 -1，但这份读数一小时前就停了：现在指向哪儿不知道。
  # 删掉新鲜度那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_policy_store_readings{readout="active_version",store="default",data_dir="/var/policy"}'
        values: '-1x60'
      - series: 'cogneva_policy_store_readings_observed_timestamp_seconds{readout="active_version",store="default",data_dir="/var/policy"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: policy_store_active_pointer_names_a_missing_version
        exp_alerts: []

  # 账本普查的序列在，但它的观测时间戳钉死了：子查询里没有一个「新鲜的」点，等于没在普查。
  # 删掉新鲜度那半，这一格会静。
  - interval: 1m
    input_series:
      - series: 'cogneva_principle_ledger_rows'
        values: '120x60'
      - series: 'cogneva_principle_ledger_rows_observed_timestamp_seconds'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: principle_ledger_census_stopped
        exp_alerts:
          - exp_labels:
              severity: warning

"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-principle-refusals.test.yaml"#,
        contents: r#"# 原则账拒绝计数那条告警的单测夹具：让 Prometheus 自己的规则引擎跑一遍，断言它真的会从
# 「空」走到 firing，并在三种该安静的形状下真的安静。
#
# 这条规则读的序列由应用发布（`cogneva_principle_refusals`，每个被闸门拒过的原则一条，
# 值是账本里的累计数），它的规则不在 PrometheusRule 清单里，而在部署配置的进程内
# watcher 那一库——所以这里点名规则名，由跑者从 `deploy/assets/files/cogneva.json`
# 按名字取正文：
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-principle-refusals.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
#
# 判据是形状而不是水位：同一条原则在过去三天的**每一个** 24 小时窗口里都被拒过至少一次。
# 所以夹具里要同时造两个方向——值一直在动（响），值不再动（安静），只动了两天（安静），
# 值在动但写者那侧的钟停了（安静）。每一条都缺一不可：少一个方向，这一族最想抓的形状
# 就没人证明过。
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: principle_refusals_sustained

evaluation_interval: 1h

tests:
  # 一条原则每小时都被拒一次，持续六天多：三天里每一个 24 小时窗口都有变化，六天那条腿
  # 比三天那条腿多出窗口之前的点，写者的钟跟着走——三段合取全成立，响。
  - interval: 1h
    input_series:
      - series: 'cogneva_principle_refusals{slug="p-refused",readout="principle_ledger_refusals"}'
        values: '0+1x151'
      - series: 'cogneva_principle_refusals_observed_timestamp_seconds{slug="p-refused",readout="principle_ledger_refusals"}'
        values: '0+3600x151'
    alert_rule_test:
      - eval_time: 150h
        alertname: principle_refusals_sustained
        exp_alerts:
          - exp_labels:
              severity: warning
              slug: p-refused

  # 最后一次拒绝停在第四天，之后三天一次都没有：窗口里没有变化，三天那句话不成立，
  # 安静。这一格是判据的主体——它要的是「还在被拒」，不是「拒过很多次」。
  - interval: 1h
    input_series:
      - series: 'cogneva_principle_refusals{slug="p-stopped",readout="principle_ledger_refusals"}'
        values: '0+1x77 78x75'
      - series: 'cogneva_principle_refusals_observed_timestamp_seconds{slug="p-stopped",readout="principle_ledger_refusals"}'
        values: '0+3600x151'
    alert_rule_test:
      - eval_time: 150h
        alertname: principle_refusals_sustained
        exp_alerts: []

  # 序列只有两天大，虽然这两天每小时都被拒：六天那条腿比三天那条腿多不出任何点——
  # 窗口之前的样点一个都不存在——所以「已经持续了三天」这句话没有被证明，安静。
  # 这一格防的正是「一条刚出生两天的序列凭两天的样点自称持续了三天」。
  - interval: 1h
    input_series:
      - series: 'cogneva_principle_refusals{slug="p-young",readout="principle_ledger_refusals"}'
        values: '_x100 0+1x51'
      - series: 'cogneva_principle_refusals_observed_timestamp_seconds{slug="p-young",readout="principle_ledger_refusals"}'
        values: '_x100 0+3600x51'
    alert_rule_test:
      - eval_time: 150h
        alertname: principle_refusals_sustained
        exp_alerts: []

  # 值在动、序列也够老，但写者那侧的钟停在原地：这一条合取就是为它写的，安静。
  # 形状是人工造的（同一个 store 写出来的值与钟不会分开停），造它是为了让这条合取
  # 自己也被证明过一次——没有被点过的合取，删掉它所有夹具照样绿。
  - interval: 1h
    input_series:
      - series: 'cogneva_principle_refusals{slug="p-frozen",readout="principle_ledger_refusals"}'
        values: '0+1x151'
      - series: 'cogneva_principle_refusals_observed_timestamp_seconds{slug="p-frozen",readout="principle_ledger_refusals"}'
        values: '0+3600x20 72000x131'
    alert_rule_test:
      - eval_time: 150h
        alertname: principle_refusals_sustained
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-process-report.test.yaml"#,
        contents: r#"# 容器自报通道还通不通。
#
# `process_report_path_silent` 问的是「这一窗里有没有一份自报被收下」。这一族最想抓的
# 是它**不响**的形状：自报照发、路上被丢掉（地址改了、端口改名、网络策略不放行），
# 屏上的那一格与第三方镜像不报一模一样，谁也不会红。
#
#   - 第一格：计数器每分钟加一 ⇒ 十五分钟里收下过东西 ⇒ 静。它守着规则里那个 `== 0`：
#     把比较写成恒真（例如拿掉 `== 0` 直接比 `less_than 1`），健康的一窗也会响。
#   - 第二格：计数器十六分钟没动 ⇒ 一份都没收下 ⇒ 响。它守着窗口那一半：把 `[15m]`
#     缩到比采集间隔还短，停摆会被读成静。
#   - 第三格：同一族里 `refused` 在动、`accepted` 不动。收下那一格才是这条规则判的，
#     `outcome` 筛掉与否在这里分得开——没有这一格，规则漏掉 `outcome="accepted"`
#     时前两格照样绿，而那时它响的是「有人被拒」。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-process-report.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: process_report_path_silent

evaluation_interval: 1m

tests:
  # 健康：每分钟都有容器把自己那一份推上来。
  - interval: 1m
    input_series:
      - series: 'cogneva_process_report_ingest_total{outcome="accepted"}'
        values: '0+1x30'
    alert_rule_test:
      - eval_time: 15m
        alertname: process_report_path_silent
        exp_alerts: []
      - eval_time: 30m
        alertname: process_report_path_silent
        exp_alerts: []

  # 通道死了：计数停在一个值上，十五分钟里一份都没进来。
  - interval: 1m
    input_series:
      - series: 'cogneva_process_report_ingest_total{outcome="accepted"}'
        values: '7x30'
    alert_rule_test:
      - eval_time: 15m
        alertname: process_report_path_silent
        exp_alerts:
          - exp_labels:
              severity: warning

  # 拒绝了东西但一份也没收下：同一族、不同 outcome。规则判的是收下那一格。
  - interval: 1m
    input_series:
      - series: 'cogneva_process_report_ingest_total{outcome="accepted"}'
        values: '3x30'
      - series: 'cogneva_process_report_ingest_total{outcome="refused"}'
        values: '0+1x30'
    alert_rule_test:
      - eval_time: 15m
        alertname: process_report_path_silent
        exp_alerts:
          - exp_labels:
              severity: warning
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-project-audit.test.yaml"#,
        contents: r#"# 项目面审计出口那两条规则的夹具：一条改动写下去了却没有留下痕，谁来说。
#
# 两条规则读的是审计出口的三个计数：`cogneva_project_audit_writes_total`（被要求留下的
# 行数）、`cogneva_project_audit_write_failures_total`（其中没落成的）与
# `cogneva_project_audit_unwired_total`（这个进程根本没有写者）。三条都是进程内的
# 计数器，随 Pod 重启归零。
#
# 规则在部署配置的进程内 watcher 那一库，不在 PrometheusRule 清单里，所以这里点名规则名，
# 由跑者从 `deploy/assets/files/cogneva.json` 按名字取正文（连同它自己的 `condition`）：
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-project-audit.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: project_audit_rows_not_landing
# rule: project_audit_has_no_writer

evaluation_interval: 1m

tests:
  # 写得进、装得上：两条都必须安静。这一格守的是「不会白红」——审计出口在每一次项目写
  # 操作上都会被调用，一条对着一片零也响的规则，等于把每一次正常改动都报成事故。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_audit_writes_total{pod="cogneva-0"}'
        values: '0+1x70'
      - series: 'cogneva_project_audit_write_failures_total{pod="cogneva-0"}'
        values: '0x70'
      - series: 'cogneva_project_audit_unwired_total{pod="cogneva-0"}'
        values: '0x70'
    alert_rule_test:
      - eval_time: 30m
        alertname: project_audit_rows_not_landing
        exp_alerts: []
      - eval_time: 30m
        alertname: project_audit_has_no_writer
        exp_alerts: []

  # 一次写失败：分母三十、分子一，比例不为零，按比例判的那条响。它响的不是「三分之一」
  # 这个量级，而是「有一行永远补不回来」这件事——审计行写在改动已经发生之后，没有重试。
  # 同一份数据上 `unwired` 仍然是零，按存在判的另一条不许跟着亮：那是另一件事。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_audit_writes_total{pod="cogneva-0"}'
        values: '0+1x70'
      - series: 'cogneva_project_audit_write_failures_total{pod="cogneva-0"}'
        values: '0x29 1x41'
      - series: 'cogneva_project_audit_unwired_total{pod="cogneva-0"}'
        values: '0x70'
    alert_rule_test:
      - eval_time: 30m
        alertname: project_audit_rows_not_landing
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 30m
        alertname: project_audit_has_no_writer
        exp_alerts: []

  # 这个进程根本没有写者：第一条写操作就把它记进 unwired，按存在判的那条响；
  # `failures` 一格是零（没有写者就没有失败），按比例判的那条不许跟着亮。两格的修法不同：
  # 这一格查装配（谁该发布审计存储），那一格查库。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_audit_writes_total{pod="cogneva-0"}'
        values: '0+1x70'
      - series: 'cogneva_project_audit_write_failures_total{pod="cogneva-0"}'
        values: '0x70'
      - series: 'cogneva_project_audit_unwired_total{pod="cogneva-0"}'
        values: '0x5 1x65'
    alert_rule_test:
      - eval_time: 30m
        alertname: project_audit_rows_not_landing
        exp_alerts: []
      - eval_time: 30m
        alertname: project_audit_has_no_writer
        exp_alerts:
          - exp_labels:
              severity: warning
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-project-control-no-tasks.test.yaml"#,
        contents: r#"# 项目控制回路的第二格原因：任务图读不出来时，覆盖率那一轮也一行没量。
#
# 为什么要有这一格：覆盖率五格的分母全部取自任务图那一次读。读失败若被折成空表，
# 盖上的是「图上 0 行、覆盖 0 行」——与一个真的空部署逐字同形。代码那一侧已经把
# 这一轮留成未量（不盖读数、记一格 `no_tasks`），但读数存在不等于有人会被叫醒：
# 没有这条规则，`no_tasks` 会离开基线去一个没人看的地方。修复也要分开——
# 基线读不到修 `task_plan` 那条路（`project_control_has_no_baseline`），任务图
# 读不到修图那条读路，两条不同的修法不压进同一条规则。
#
# 夹具证明三件事：
#   1. 安静：这一格长到 0 不动时它也安静——对一片零就响的规则，响的时候没人再看；
#   2. 会响：这一格长到 1（读数按存在判）时它响，`reading` 标签留在身份上；
#   3. 只认自己那一格：`no_baseline` 在动而 `no_tasks` 停在 0 时它必须安静——
#      把选择器抄成兄弟那条的标签，第 2 格会红，把选择器放宽到不带 `reading`，
#      第 3 格会红。
#
# 跑法（与兄弟夹具同一个跑者）：
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-project-control-no-tasks.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: project_control_has_no_tasks

evaluation_interval: 1m

tests:
  # 一、回路在跑、任务图读得到：必须安静。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_control_unmeasured_total{reading="no_tasks",pod="cogneva-0"}'
        values: '0x70'
    alert_rule_test:
      - eval_time: 30m
        alertname: project_control_has_no_tasks
        exp_alerts: []

  # 二、任务图读不到：按存在判，`reading` 留在身份上，把读者送去图那条读路。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_control_unmeasured_total{reading="no_tasks",pod="cogneva-0"}'
        values: '0x5 1x65'
    alert_rule_test:
      - eval_time: 30m
        alertname: project_control_has_no_tasks
        exp_alerts:
          - exp_labels:
              severity: warning
              reading: no_tasks

  # 三、只有兄弟那一格在动：这一条必须安静，否则两个不同的修法被一条规则盖住。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_control_unmeasured_total{reading="no_tasks",pod="cogneva-0"}'
        values: '0x70'
      - series: 'cogneva_project_control_unmeasured_total{reading="no_baseline",pod="cogneva-0"}'
        values: '0x5 1x65'
    alert_rule_test:
      - eval_time: 30m
        alertname: project_control_has_no_tasks
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-project-control.test.yaml"#,
        contents: r#"# 项目控制回路那条规则的实例测试夹具：一条只发读数、不往图里放活的回路，
# 量不出来的时候有没有人知道。
#
# 规则读的是这条回路自己的系列 `cogneva_project_control_unmeasured_total`（每一轮量不出来的
# 原因），它和五个覆盖格子一起发。这条规则要守的形状是「坏掉时一切安静」：基线读不到，
# 五个覆盖格全发零，面板上和「图上一行计划都没有」一模一样。
#
# 规则在部署配置的进程内 watcher 那一库，不在 PrometheusRule 清单里，所以这里点名规则名，
# 由跑者从 `deploy/assets/files/cogneva.json` 按名字取正文（连同它自己的 `condition`）：
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-project-control.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: project_control_has_no_baseline

evaluation_interval: 1m

tests:
  # 回路在跑、量得着：必须安静。这是「不会白红」的那一半——对着一片零也要响的规则，
  # 响的时候就没有人再看了。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_control_unmeasured_total{reading="no_baseline",pod="cogneva-0"}'
        values: '0x70'
    alert_rule_test:
      - eval_time: 30m
        alertname: project_control_has_no_baseline
        exp_alerts: []

  # 基线读不到：按存在判，`reading` 留着把读者送去 `task_plan` 那张表。
  - interval: 1m
    input_series:
      - series: 'cogneva_project_control_unmeasured_total{reading="no_baseline",pod="cogneva-0"}'
        values: '0x5 1x65'
    alert_rule_test:
      - eval_time: 30m
        alertname: project_control_has_no_baseline
        exp_alerts:
          - exp_labels:
              severity: warning
              reading: no_baseline
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-quota-projection.test.yaml"#,
        contents: r#"# quota 投影失败那一条的单测夹具：每一趟投影都失败时它响，好起来的那一趟把它清掉。
#
# 这条规则读的是 0/1 判词，不是计数器，所以它的坏法有两种，都只有夹具看得见：
#   - 恒响：把窗口最小值写成「近四十分钟里出现过 1」就够了，一次好转之后仍然亮着；
#   - 恒静：覆盖那一腿（八十个点的窗口里存在得比四十个点更久）写反或者写漏，
#     最先漏掉的正是它想拦的那种情形——刚起来的进程拿第一拍就满足「四十分钟都失败」。
# 结构门对这两种一视同仁地绿，promtool 跑一遍夹具才会红。

rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: quota_projection_failing_every_pass

evaluation_interval: 1m

tests:
  # 一、一个人轴上的投影连续九十分钟每一趟都失败：判词一直是 1，同伴时间戳跟着时间走
  # （所以新鲜那一腿成立），四十个点的窗口里最小值仍是 1，而这条序列在八十个点的窗口里
  # 存在得比四十个点更久（覆盖那一腿成立）。此刻它必须响。
  - interval: 1m
    input_series:
      - series: 'llm_quota_projection_failed{pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway",axis="person"}'
        values: '1x90'
      - series: 'llm_quota_projection_failed_observed_timestamp_seconds{pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway",axis="person"}'
        values: '0+60x90'
    alert_rule_test:
      - eval_time: 45m
        alertname: quota_projection_failing_every_pass
        exp_alerts:
          - exp_labels:
              severity: warning
              axis: person

  # 二、负对照：同一份数据里判词一直是 0（每一趟都成功）。上面那一格若把判据写成
  # `>= 0` 或者干脆不比较，这一格仍然会过——所以要它有，而不是拿「有人响过」当证明。
  - interval: 1m
    input_series:
      - series: 'llm_quota_projection_failed{pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway",axis="person"}'
        values: '0x90'
      - series: 'llm_quota_projection_failed_observed_timestamp_seconds{pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway",axis="person"}'
        values: '0+60x90'
    alert_rule_test:
      - eval_time: 45m
        alertname: quota_projection_failing_every_pass
        exp_alerts: []

  # 三、刚起来的进程：判词从第三十六分钟才出现，到第四十五分钟只攒了十个点。窗口最小值
  # 是 1，可它在八十个点的窗口里与四十个点的窗口里存在得一样久——覆盖那一腿不成立，
  # 所以不许响。没有这一格，第一拍就亮的误报会被读成「投影真的坏了」。
  - interval: 1m
    input_series:
      - series: 'llm_quota_projection_failed{pod="gw-2",container="gateway",instance="gw-2:8080",job="cogneva-gateway",axis="person"}'
        values: '_x35 1x60'
      - series: 'llm_quota_projection_failed_observed_timestamp_seconds{pod="gw-2",container="gateway",instance="gw-2:8080",job="cogneva-gateway",axis="person"}'
        values: '0+60x90'
    alert_rule_test:
      - eval_time: 45m
        alertname: quota_projection_failing_every_pass
        exp_alerts: []

  # 四、好转了一趟：前五十分钟每一趟都失败，之后连续四十趟都成功。那时窗口最小值是 0，
  # 这条规则必须已经灭了——规则说的是「每一趟都失败」，不是「曾经失败过很久」。
  - interval: 1m
    input_series:
      - series: 'llm_quota_projection_failed{pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway",axis="person"}'
        values: '1x50 0x40'
      - series: 'llm_quota_projection_failed_observed_timestamp_seconds{pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway",axis="person"}'
        values: '0+60x90'
    alert_rule_test:
      - eval_time: 89m
        alertname: quota_projection_failing_every_pass
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-redis-stream.test.yaml"#,
        contents: r#"# Redis 四件与总线流五件的单测夹具：重启过、内存逼近上限、INFO 读数过期、
# WAL 普查过期、待领消息压太久、测量停更、测量在失败、消费者读不动、
# 以及「没人领的积压」与「认领间隔」的对照。
#
# redis 一族的易错点：
#   - `restarted` 除了「一小时里涨过」还要「五分钟内报过」：第三格让计数停在四十分钟前，
#     卡在窗口里的涨幅仍然算得出来，只有新鲜腿能把它压住——删掉新鲜腿这一格会响。
#   - `info_stale` / `wal_census_stale` 的界是**读出来的**（3 × 那个间隔读数），不是常数：
#     第四格把 INFO 时间戳放到过期，同时保持间隔 60 秒，才证明「3 ×」确实参与了判据。
#   - `max without` 只丢掉点名的标签（pod/container/instance），`namespace` 留在结果上；
#     而 `time()` 是标量，`time() - max without(...)` 保留右边那条序列的标签。所以两条
#     过期规则的断言里带 namespace，别照抄「聚合算光了标签」的老经验。
#
# stream 一族的易错点：
#   - `pending_unreclaimed` 是「最老的待领」对「认领间隔」的两倍，两半缺一即空。
#   - 三条时间型规则的界同样来自**另一条读数**（间隔、阻塞时长），夹具里必须显式给出来，
#     不然 `scalar(...)` 是 NaN、比较恒假，静的是空而不是判据。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-redis-stream.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: redis_restarted
# rule: redis_memory_near_limit
# rule: redis_info_stale
# rule: redis_wal_census_stale
# rule: stream_pending_unreclaimed
# rule: stream_pending_measure_stale
# rule: stream_pending_measure_failing
# rule: stream_consumer_stalled

evaluation_interval: 1m

tests:
  # Redis 安分、总线顺：没重启过、内存八成、INFO 与 WAL 普查都新鲜、待领的最老的只有 15 秒、
  # 测量在一分钟前、没有失败、消费者 10 秒前刚读到过。九条全静。
  - interval: 1m
    input_series:
      - series: 'kube_pod_container_status_restarts_total{namespace="cogneva",pod="redis-0",container="redis"}'
        values: '0x60'
      - series: 'cogneva_redis_memory_used_bytes{namespace="cogneva",pod="redis-0"}'
        values: '80x60'
      - series: 'kube_pod_container_resource_limits{namespace="cogneva",pod="redis-0",container="redis",resource="memory",unit="byte"}'
        values: '100x60'
      - series: 'cogneva_redis_info_updated_timestamp_seconds{namespace="cogneva",pod="redis-0"}'
        values: '3500x60'
      - series: 'cogneva_redis_info_interval_seconds{namespace="cogneva",pod="redis-0"}'
        values: '60x60'
      - series: 'cogneva_redis_wal_scan_timestamp_seconds{namespace="cogneva",pod="redis-0"}'
        values: '3500x60'
      - series: 'cogneva_redis_wal_scan_interval_seconds{namespace="cogneva",pod="redis-0"}'
        values: '60x60'
      - series: 'cogneva_stream_pending_unreclaimed_oldest_idle_seconds{stream="tasks"}'
        values: '15x60'
      - series: 'cogneva_stream_pending_claim_idle_seconds{stream="tasks"}'
        values: '100x60'
      - series: 'cogneva_stream_pending_measure_last_seconds{stream="tasks"}'
        values: '3540x60'
      - series: 'cogneva_stream_pending_measure_interval_seconds{stream="tasks"}'
        values: '60x60'
      - series: 'cogneva_stream_pending_measure_failures_total{stream="tasks"}'
        values: '0x60'
      - series: 'cogneva_stream_read_silent_seconds{stream="tasks"}'
        values: '10x60'
      - series: 'cogneva_stream_read_block_seconds{stream="tasks"}'
        values: '2x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: redis_restarted
        exp_alerts: []
      - eval_time: 60m
        alertname: redis_memory_near_limit
        exp_alerts: []
      - eval_time: 60m
        alertname: redis_info_stale
        exp_alerts: []
      - eval_time: 60m
        alertname: redis_wal_census_stale
        exp_alerts: []
      - eval_time: 60m
        alertname: stream_pending_unreclaimed
        exp_alerts: []
      - eval_time: 60m
        alertname: stream_pending_measure_stale
        exp_alerts: []
      - eval_time: 60m
        alertname: stream_pending_measure_failing
        exp_alerts: []
      - eval_time: 60m
        alertname: stream_consumer_stalled
        exp_alerts: []

  # 全都在说坏消息：Redis 十分钟前重启过一次、内存九成五、INFO 与 WAL 普查都停在很久以前、
  # 最老的待领消息压了十分钟（认领间隔 100 秒）、测量十分钟没更新、一小时里失败三次、
  # 消费者六百秒没读到（阻塞时长 2 秒，门槛 24 秒）。八条全亮。
  - interval: 1m
    input_series:
      - series: 'kube_pod_container_status_restarts_total{namespace="cogneva",pod="redis-0",container="redis"}'
        values: '0x50 1x10'
      - series: 'cogneva_redis_memory_used_bytes{namespace="cogneva",pod="redis-0"}'
        values: '95x60'
      - series: 'kube_pod_container_resource_limits{namespace="cogneva",pod="redis-0",container="redis",resource="memory",unit="byte"}'
        values: '100x60'
      - series: 'cogneva_redis_info_updated_timestamp_seconds{namespace="cogneva",pod="redis-0"}'
        values: '1000x60'
      - series: 'cogneva_redis_info_interval_seconds{namespace="cogneva",pod="redis-0"}'
        values: '60x60'
      - series: 'cogneva_redis_wal_scan_timestamp_seconds{namespace="cogneva",pod="redis-0"}'
        values: '1000x60'
      - series: 'cogneva_redis_wal_scan_interval_seconds{namespace="cogneva",pod="redis-0"}'
        values: '60x60'
      - series: 'cogneva_stream_pending_unreclaimed_oldest_idle_seconds{stream="tasks"}'
        values: '600x60'
      - series: 'cogneva_stream_pending_claim_idle_seconds{stream="tasks"}'
        values: '100x60'
      - series: 'cogneva_stream_pending_measure_last_seconds{stream="tasks"}'
        values: '3000x60'
      - series: 'cogneva_stream_pending_measure_interval_seconds{stream="tasks"}'
        values: '60x60'
      - series: 'cogneva_stream_pending_measure_failures_total{stream="tasks"}'
        values: '0x50 3x10'
      - series: 'cogneva_stream_read_silent_seconds{stream="tasks",consumer_group="dag-executor-default"}'
        values: '600x60'
      - series: 'cogneva_stream_read_block_seconds{stream="tasks"}'
        values: '2x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: redis_restarted
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
              pod: redis-0
              container: redis
      - eval_time: 60m
        alertname: redis_memory_near_limit
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: redis_info_stale
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
      - eval_time: 60m
        alertname: redis_wal_census_stale
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
      - eval_time: 60m
        alertname: stream_pending_unreclaimed
        exp_alerts:
          - exp_labels:
              severity: warning
              stream: tasks
      - eval_time: 60m
        alertname: stream_pending_measure_stale
        exp_alerts:
          - exp_labels:
              severity: warning
              stream: tasks
      - eval_time: 60m
        alertname: stream_pending_measure_failing
        exp_alerts:
          - exp_labels:
              severity: warning
              stream: tasks
      - eval_time: 60m
        alertname: stream_consumer_stalled
        exp_alerts:
          - exp_labels:
              severity: critical
              consumer_group: dag-executor-default
              stream: tasks

  # 同样的沉默，两种原因：读循环把消息拿在手里、排在自己的并发预算后面时，它当然
  # 不发 XREADGROUP，而这一族读数只看得到「多久没读到」。差别在 claim 的两个读数上，
  # 所以下面两格只改槽位：全占着必须静，差一格必须照响。2026-11-06 实测那一次是
  # 6 个槽全占、沉默 1565 秒、claim_wait 同时 1565 秒 —— 忙，不是坏。
  - interval: 1m
    input_series:
      - series: 'cogneva_stream_read_silent_seconds{stream="tasks"}'
        values: '600x60'
      - series: 'cogneva_stream_read_block_seconds{stream="tasks"}'
        values: '2x60'
      - series: 'cogneva_task_router_claim_in_flight{stream="tasks"}'
        values: '6x60'
      - series: 'cogneva_task_router_claim_slots{stream="tasks"}'
        values: '6x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: stream_consumer_stalled
        exp_alerts: []

  # 差一格：这条循环本来还能再读一次，它没有 —— 沉默是它自己的，规则必须照响。
  #
  # 这一格同时钉住「一行一件事」：同一条流由两个进程各报自己的沉默（主进程与
  # 进化进程读同一批 ready 流，抓取的 job/service/pod 各不相同），而这一行说的是
  # 「这个消费者组对着这条流没有声音」。按 reporter 分组就会在造出两条行的那一天
  # 把一次故障读成两次，所以这里给两个 reporter 断言恰好一条。
  - interval: 1m
    input_series:
      - series: 'cogneva_stream_read_silent_seconds{stream="tasks",consumer_group="dag-executor-default",job="cogneva",service="cogneva",container="cogneva",pod="cogneva-1",instance="10.0.0.1:8080",namespace="cogneva"}'
        values: '600x60'
      - series: 'cogneva_stream_read_silent_seconds{stream="tasks",consumer_group="dag-executor-default",job="cogneva-evolution",service="cogneva-evolution",container="cogneva",pod="cogneva-evolution-1",instance="10.0.0.2:8080",namespace="cogneva"}'
        values: '600x60'
      - series: 'cogneva_stream_read_block_seconds{stream="tasks"}'
        values: '2x60'
      - series: 'cogneva_task_router_claim_in_flight{stream="tasks"}'
        values: '5x60'
      - series: 'cogneva_task_router_claim_slots{stream="tasks"}'
        values: '6x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: stream_consumer_stalled
        exp_alerts:
          - exp_labels:
              severity: critical
              consumer_group: dag-executor-default
              stream: tasks

  # 重启的涨幅还在窗口里（一小时窗口留得住四十分钟前那次），但这条读数四十分钟前停了：
  # 现在是不是又重启了不知道。删掉「五分钟内报过」那条腿，这一格会响。
  - interval: 1m
    input_series:
      - series: 'kube_pod_container_status_restarts_total{namespace="cogneva",pod="redis-0",container="redis"}'
        values: '0x20 1x20'
    alert_rule_test:
      - eval_time: 60m
        alertname: redis_restarted
        exp_alerts: []

  # INFO 读数停在四十分钟前，而它自报的间隔仍是 60 秒：界是 3×60=180 秒，早该响了。
  # 把界换成常数 3600 这一格就会静——所以这一格同时证明了「界是从间隔读数算出来的」。
  - interval: 1m
    input_series:
      - series: 'cogneva_redis_info_updated_timestamp_seconds{namespace="cogneva",pod="redis-0"}'
        values: '3200x60'
      - series: 'cogneva_redis_info_interval_seconds{namespace="cogneva",pod="redis-0"}'
        values: '60x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: redis_info_stale
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva

  # 最老的待领消息压了 250 秒，认领间隔说 100 秒：两倍是 200，越界了。
  # 反过来把它压到 150 秒就静（上面健康格已证）。
  - interval: 1m
    input_series:
      - series: 'cogneva_stream_pending_unreclaimed_oldest_idle_seconds{stream="tasks"}'
        values: '250x60'
      - series: 'cogneva_stream_pending_claim_idle_seconds{stream="tasks"}'
        values: '100x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: stream_pending_unreclaimed
        exp_alerts:
          - exp_labels:
              severity: warning
              stream: tasks
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-resource-bounds.test.yaml"#,
        contents: r#"# 资源面三条读数的单测夹具：它们各自守着一条**只有界、没有形状**的判据，坏掉的症状
# 都是「安静」——容器贴着 limit、资源事件没人折账、构建槽被一个持有者占死，全都不改任何
# 结构门读的字节。
#
# 三条各带一条自己的腿，各自的静格就是那条腿存在的理由：
#   - `container_memory_near_limit`：RSS 与 limit 按 `on(namespace,pod,container)` 对齐，
#     没有 limit 的容器不参与（那是另一条规则的事）。
#   - `resource_ledger_fold_backlog`：除了「积压够久」，还要求**这条读数本身是新的**。
#     读数停摆时 age 会一直涨，但那是写者不在，不是积压——两件事必须分开。
#   - `build_gate_slot_held_too_long`：界不是常数，是 2 倍等待预算（`group_left` 连接）。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-resource-bounds.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: container_memory_near_limit
# rule: resource_ledger_fold_backlog
# rule: build_gate_slot_held_too_long

evaluation_interval: 1m

tests:
  # 一条贴着 limit（0.9 > 0.81）、一条离得远（0.7）；积压 600 秒而周期 60 秒（界 360 秒）
  # 且这条读数是新的；一个槽被持有 500 秒而它的等待预算是 60 秒（界 120 秒）。
  - interval: 1m
    input_series:
      - series: 'container_memory_rss{namespace="cogneva",pod="near",container="app"}'
        values: '9000000000x20'
      - series: 'kube_pod_container_resource_limits{namespace="cogneva",pod="near",container="app",resource="memory"}'
        values: '10000000000x20'
      - series: 'container_memory_rss{namespace="cogneva",pod="far",container="app"}'
        values: '7000000000x20'
      - series: 'kube_pod_container_resource_limits{namespace="cogneva",pod="far",container="app",resource="memory"}'
        values: '10000000000x20'
      - series: 'cogneva_resource_events_oldest_unfolded_age_seconds'
        values: '600x20'
      - series: 'cogneva_resource_events_oldest_unfolded_age_seconds_observed_timestamp_seconds'
        values: '900x20'
      - series: 'cogneva_loop_period_seconds{loop="resource_ledger"}'
        values: '60x20'
      - series: 'cogneva_build_gate_holder_seconds{dir="/var/lib/cogneva-build-gate",role="worker",slot="0",what="build"}'
        values: '500x20'
      - series: 'cogneva_build_gate_wait_budget_ms{dir="/var/lib/cogneva-build-gate",role="worker"}'
        values: '60000x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: container_memory_near_limit
        exp_alerts:
          # 只有贴着 limit 的那条 Pod 在结果里：比值是按 `on()` 对齐出来的，
          # `pod` 留在标签里，所以一条告警点名一个容器，而不是一个笼统的总数。
          - exp_labels:
              severity: warning
              namespace: cogneva
              pod: near
              container: app
      - eval_time: 20m
        alertname: resource_ledger_fold_backlog
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 20m
        alertname: build_gate_slot_held_too_long
        exp_alerts:
          - exp_labels:
              severity: warning
              dir: /var/lib/cogneva-build-gate
              role: worker
              slot: "0"
              what: build

  # 同一条积压读数，但**没有人在写它**（观测时间戳停在很早）：age 依然很大，
  # 而那不是积压、是写者不在。这一格守着表达式里那条时间腿——删掉它，写者停摆
  # 会永远伪装成「积压」，而且越停越像。
  - interval: 1m
    input_series:
      - series: 'cogneva_resource_events_oldest_unfolded_age_seconds'
        values: '6000x20'
      - series: 'cogneva_resource_events_oldest_unfolded_age_seconds_observed_timestamp_seconds'
        values: '100x20'
      - series: 'cogneva_loop_period_seconds{loop="resource_ledger"}'
        values: '60x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: resource_ledger_fold_backlog
        exp_alerts: []

  # 持有时间没到 2 倍等待预算（100 < 120）：安静。差一点就不许亮，这一格守的是
  # 「界是从预算导出的、且是严格大于」，而不是一个写死的秒数。
  - interval: 1m
    input_series:
      - series: 'cogneva_build_gate_holder_seconds{dir="/var/lib/cogneva-build-gate",role="worker",slot="0",what="build"}'
        values: '100x20'
      - series: 'cogneva_build_gate_wait_budget_ms{dir="/var/lib/cogneva-build-gate",role="worker"}'
        values: '60000x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: build_gate_slot_held_too_long
        exp_alerts: []

  # 没有 limit 的容器不归这条规则问：`kube_pod_container_resource_limits` 缺席时那个容器
  # 根本不进结果（除零在这里表现为「没有这一条」，而不是无穷大或一条假告警）。
  - interval: 1m
    input_series:
      - series: 'container_memory_rss{namespace="cogneva",pod="unlimited",container="app"}'
        values: '9000000000x20'
    alert_rule_test:
      - eval_time: 20m
        alertname: container_memory_near_limit
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-self-version-worktree.test.yaml"#,
        contents: r#"# 自进化产出、版本契约与工作树索引那十条读数的单测夹具。
#
# self 一族守的是「进化循环有没有东西交出来」：
#   - `yields_no_change` 把五种「没交出变更」的结局合起来数，界是六小时三次（> 2）；
#     健康格里给 2 次，证明界不是「有一次就算」。
#   - `submitted_nothing` 与 `rework_never_handed_off` 都是 `A unless B` 的形状：整体在动、
#     而「交出」那一支没动。第二格是它们的静格（两半都在动），删掉 `unless` 那半就会响。
#   - `yields_no_change` 的选择器是正则，健康格里让 `outcome="other"` 在涨，不算进账。
#
# version 一族三条都带新鲜度腿（观测时间戳一小时内），第三格把它的静格单独证一遍；
# `judgement_stopped` 反过来是「六小时里一次都没跑」（`increase == 0`，比较运算保留左值 0，
# 外层 `< 1` 才成立），所以健康格里计数必须在涨。
#
# worktree 一族三条的新鲜度门槛是**三小时**（索引重建要几十分钟，读数慢是正常的），
# 所以「过期」那一格必须把时间戳钉到窗口起点都够不着的位置，不能只放到一小时前。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-self-version-worktree.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: self_evolution_yields_no_change
# rule: self_evolution_has_no_change_sink
# rule: self_evolution_submitted_nothing
# rule: self_evolution_rework_never_handed_off
# rule: version_contract_violated
# rule: version_contract_unjudged
# rule: version_contract_judgement_stopped
# rule: worktree_tree_about_to_rebuild
# rule: worktree_index_absent
# rule: worktree_index_sample_incomplete

evaluation_interval: 1m

tests:
  # 进化在交东西：没有一次「没产出」的结局、没有「没有出口」、退役为零（所以不用问返工交没交）；
  # 版本契约没有违约、没有被搁置没判的、六小时里判过五次；
  # 工作树索引在、缺的文件为零、抽样完整。十条全静。
  - interval: 1h
    input_series:
      - series: 'self_evolution_change_yield_total{outcome="no_artifacts",job="evolution"}'
        values: '0x26'
      - series: 'self_evolution_change_yield_total{outcome="other",job="evolution"}'
        values: '0x20 9x6'
      - series: 'self_evolution_change_yield_total{outcome="submitted",job="evolution"}'
        values: '0x20 4x6'
      - series: 'self_evolution_change_yield_total{outcome="no_sink",job="evolution"}'
        values: '0x26'
      - series: 'cogneva_change_fate_total{fate="retired",job="evolution"}'
        values: '0x26'
      - series: 'self_evolution_change_rework_total{outcome="submitted",job="evolution"}'
        values: '0x26'
    alert_rule_test:
      - eval_time: 26h
        alertname: self_evolution_yields_no_change
        exp_alerts: []
      - eval_time: 26h
        alertname: self_evolution_has_no_change_sink
        exp_alerts: []
      - eval_time: 26h
        alertname: self_evolution_submitted_nothing
        exp_alerts: []
      - eval_time: 26h
        alertname: self_evolution_rework_never_handed_off
        exp_alerts: []

  # 进化空转：六小时里三次「没产出」、一次「没有出口」、九次别的结局（不在选择器里）、
  # 二十次产出但一次都没交出去、两次退役而没有一次返工交回。四条全亮。
  - interval: 1h
    input_series:
      - series: 'self_evolution_change_yield_total{outcome="payload_missing",job="evolution"}'
        values: '0x22 3x4'
      - series: 'self_evolution_change_yield_total{outcome="other",job="evolution"}'
        values: '0x20 9x6'
      - series: 'self_evolution_change_yield_total{outcome="no_sink",job="evolution"}'
        values: '0x25 1x1'
      - series: 'self_evolution_change_yield_total{outcome="drafted",job="evolution"}'
        values: '0x20 20x6'
      - series: 'cogneva_change_fate_total{fate="retired",job="evolution"}'
        values: '0x24 2x2'
      - series: 'self_evolution_change_rework_total{outcome="submitted",job="evolution"}'
        values: '0x26'
    alert_rule_test:
      - eval_time: 26h
        alertname: self_evolution_yields_no_change
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: payload_missing
      - eval_time: 26h
        alertname: self_evolution_has_no_change_sink
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: no_sink
      # `submitted_nothing` 的左半边**按结局分开**：`max without (pod, container, instance, job)`
      # 没有把 `outcome` 算掉，所以「有产出、没交出」的每个结局各报一条。这是有意的
      # ——summary 写着「the other cells say which way each run failed」，一条只报总数就把
      # 失败方式丢掉了。所以这一格是四条，不是一条。
      - eval_time: 26h
        alertname: self_evolution_submitted_nothing
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: drafted
          - exp_labels:
              severity: warning
              outcome: no_sink
          - exp_labels:
              severity: warning
              outcome: other
          - exp_labels:
              severity: warning
              outcome: payload_missing
      - eval_time: 26h
        alertname: self_evolution_rework_never_handed_off
        exp_alerts:
          - exp_labels:
              severity: warning
              fate: retired

  # 六小时里只有两次「没产出」，界是「超过两次」：静。把 2.0 降到 1.9 这一格会响。
  - interval: 1h
    input_series:
      - series: 'self_evolution_change_yield_total{outcome="no_artifacts",job="evolution"}'
        values: '0x24 2x2'
    alert_rule_test:
      - eval_time: 26h
        alertname: self_evolution_yields_no_change
        exp_alerts: []

  # 整体在动、也确实有交出去的：两条 `unless` 都该静。
  # 删掉任一条 `unless` 那半，这一格会响对应的那条。
  - interval: 1h
    input_series:
      - series: 'self_evolution_change_yield_total{outcome="drafted",job="evolution"}'
        values: '0x20 20x6'
      - series: 'self_evolution_change_yield_total{outcome="submitted",job="evolution"}'
        values: '0x20 8x6'
      - series: 'cogneva_change_fate_total{fate="retired",job="evolution"}'
        values: '0x24 2x2'
      - series: 'self_evolution_change_rework_total{outcome="submitted",job="evolution"}'
        values: '0x22 1x4'
    alert_rule_test:
      - eval_time: 26h
        alertname: self_evolution_submitted_nothing
        exp_alerts: []
      - eval_time: 26h
        alertname: self_evolution_rework_never_handed_off
        exp_alerts: []

  # 版本契约安分：没有违约、没有搁置、六小时判过五次；
  # 工作树索引在、缺的文件为零、抽样完整。六条全静。
  - interval: 1m
    input_series:
      - series: 'cogneva_version_contract_violations{clause="retention"}'
        values: '0x60'
      - series: 'cogneva_version_contract_violations_observed_timestamp_seconds{clause="retention"}'
        values: '3500x60'
      - series: 'cogneva_version_contract_unjudged{pod="p1",container="app",instance="i1"}'
        values: '0x60'
      - series: 'cogneva_version_contract_unjudged_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '3500x60'
      - series: 'cogneva_version_contract_checks_total{job="versions"}'
        values: '0x50 5x10'
      - series: 'cogneva_worktree_index_missing_files{worktree="main"}'
        values: '0x60'
      - series: 'cogneva_worktree_index_missing_files_observed_timestamp_seconds{worktree="main"}'
        values: '3500x60'
      - series: 'cogneva_worktree_index_present{worktree="main"}'
        values: '1x60'
      - series: 'cogneva_worktree_index_present_observed_timestamp_seconds{worktree="main"}'
        values: '3500x60'
      - series: 'cogneva_worktree_index_sample_incomplete{worktree="main"}'
        values: '0x60'
      - series: 'cogneva_worktree_index_sample_incomplete_observed_timestamp_seconds{worktree="main"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: version_contract_violated
        exp_alerts: []
      - eval_time: 60m
        alertname: version_contract_unjudged
        exp_alerts: []
      - eval_time: 60m
        alertname: version_contract_judgement_stopped
        exp_alerts: []
      - eval_time: 60m
        alertname: worktree_tree_about_to_rebuild
        exp_alerts: []
      - eval_time: 60m
        alertname: worktree_index_absent
        exp_alerts: []
      - eval_time: 60m
        alertname: worktree_index_sample_incomplete
        exp_alerts: []

  # 都在说坏消息：`retention` 这条契约违约两次、有一份判据被搁置、六小时里一次都没判过；
  # 工作树索引不见了（缺的文件 5 个、索引标记 0、抽样不完整）。六条全亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_version_contract_violations{clause="retention"}'
        values: '2x60'
      - series: 'cogneva_version_contract_violations_observed_timestamp_seconds{clause="retention"}'
        values: '3500x60'
      - series: 'cogneva_version_contract_unjudged{pod="p1",container="app",instance="i1"}'
        values: '1x60'
      - series: 'cogneva_version_contract_unjudged_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '3500x60'
      - series: 'cogneva_version_contract_checks_total{job="versions"}'
        values: '0x60'
      - series: 'cogneva_worktree_index_missing_files{worktree="main"}'
        values: '5x60'
      - series: 'cogneva_worktree_index_missing_files_observed_timestamp_seconds{worktree="main"}'
        values: '3500x60'
      - series: 'cogneva_worktree_index_present{worktree="main"}'
        values: '0x60'
      - series: 'cogneva_worktree_index_present_observed_timestamp_seconds{worktree="main"}'
        values: '3500x60'
      - series: 'cogneva_worktree_index_sample_incomplete{worktree="main"}'
        values: '3x60'
      - series: 'cogneva_worktree_index_sample_incomplete_observed_timestamp_seconds{worktree="main"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: version_contract_violated
        exp_alerts:
          - exp_labels:
              severity: warning
              clause: retention
      - eval_time: 60m
        alertname: version_contract_unjudged
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: version_contract_judgement_stopped
        exp_alerts:
          - exp_labels:
              severity: warning
      - eval_time: 60m
        alertname: worktree_tree_about_to_rebuild
        exp_alerts:
          - exp_labels:
              severity: warning
              worktree: main
      - eval_time: 60m
        alertname: worktree_index_absent
        exp_alerts:
          - exp_labels:
              severity: warning
              worktree: main
      - eval_time: 60m
        alertname: worktree_index_sample_incomplete
        exp_alerts:
          - exp_labels:
              severity: warning
              worktree: main

  # 同样的坏消息，但四处读数的时间戳都停在四小时前（门槛是三小时）：现在什么状态不知道。
  # 删掉新鲜度那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_version_contract_violations{clause="retention"}'
        values: '2x240'
      - series: 'cogneva_version_contract_violations_observed_timestamp_seconds{clause="retention"}'
        values: '0x240'
      - series: 'cogneva_worktree_index_missing_files{worktree="main"}'
        values: '5x240'
      - series: 'cogneva_worktree_index_missing_files_observed_timestamp_seconds{worktree="main"}'
        values: '0x240'
      - series: 'cogneva_worktree_index_present{worktree="main"}'
        values: '0x240'
      - series: 'cogneva_worktree_index_present_observed_timestamp_seconds{worktree="main"}'
        values: '0x240'
      - series: 'cogneva_worktree_index_sample_incomplete{worktree="main"}'
        values: '3x240'
      - series: 'cogneva_worktree_index_sample_incomplete_observed_timestamp_seconds{worktree="main"}'
        values: '0x240'
    alert_rule_test:
      - eval_time: 240m
        alertname: version_contract_violated
        exp_alerts: []
      - eval_time: 240m
        alertname: worktree_tree_about_to_rebuild
        exp_alerts: []
      - eval_time: 240m
        alertname: worktree_index_absent
        exp_alerts: []
      - eval_time: 240m
        alertname: worktree_index_sample_incomplete
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-shutdown-drain.test.yaml"#,
        contents: r#"# 关停那一面的两条规则的单测夹具：排空放弃了几个尝试、续跑时撞上了几个结果不可知的
# 外部调用。它们与排空耗时直方图是一组读数：直方图说等了多久，这两条说那一等值不值。
#
# 两条都只在**发生**时才亮（`> 0`），所以夹具必须给出两半：
#   一、一切正常的格：计数器在写、值一直是 0 —— 两条都不许响。没有这一格，
#       「永远响」与「判对了」在读数上同形。
#   二、越界的格：计数器在窗口里涨上去 —— 两条都必须响。
#
# 第二条规则只认 `effect="external"`：读与写两种调用续跑时会自动重放，代价是多一次
# 调用；外部调用不重放，它的结果只有模型能判。第一格里专门让 `read` 那一格一直涨，
# 断言它**不**触发第二条——删掉表达式里的 `effect="external"` 过滤，这一格会先红。
#
# 窗口是 30 分钟，求值点取 60 分钟，所以越界那一格把跳变放在 45 分钟处：
# `increase(...[30m])` 在 60 分钟时看得见它，而放红点在 30 分钟处就看不见。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-shutdown-drain.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: shutdown_drain_left_attempts_behind
# rule: attempt_resumed_with_external_effects

evaluation_interval: 1m

tests:
  # 一、一次干净的滚动：排空没放弃任何运行，续跑只撞上可重放的读调用。两条都静。
  - interval: 1m
    input_series:
      - series: 'cogneva_shutdown_drain_abandoned_total{pod="cogneva-7f9c4"}'
        values: '0x60'
      - series: 'cogneva_shutdown_drain_milliseconds_bucket{outcome="drained",le="+Inf",pod="cogneva-7f9c4"}'
        values: '0x60'
      - series: 'cogneva_attempt_unresolved_calls_total{effect="read",pod="cogneva-7f9c4"}'
        values: '0+1x60'
      - series: 'cogneva_attempt_unresolved_calls_total{effect="write",pod="cogneva-7f9c4"}'
        values: '0+1x60'
      - series: 'cogneva_attempt_unresolved_calls_total{effect="external",pod="cogneva-7f9c4"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: shutdown_drain_left_attempts_behind
        exp_alerts: []
      - eval_time: 60m
        alertname: attempt_resumed_with_external_effects
        exp_alerts: []

  # 二、排空到点还有三个运行在飞：45 分钟时放弃计数从 0 跳到 3，60 分钟这一格必须响。
  - interval: 1m
    input_series:
      - series: 'cogneva_shutdown_drain_abandoned_total{pod="cogneva-7f9c4"}'
        values: '0x45 3x15'
    alert_rule_test:
      - eval_time: 60m
        alertname: shutdown_drain_left_attempts_behind
        exp_alerts:
          - exp_labels:
              severity: warning
      # 反向：同一个跳变在窗口之前就已经发生过了（此刻求值点看的是 30 分钟窗口），
      # 这条在 30 分钟时还不该看见它。
      - eval_time: 30m
        alertname: shutdown_drain_left_attempts_behind
        exp_alerts: []

  # 三、续跑撞上一个结果不可知的外部调用：必须响，且分组只带 effect 那一格。
  - interval: 1m
    input_series:
      - series: 'cogneva_attempt_unresolved_calls_total{effect="external",pod="cogneva-7f9c4"}'
        values: '0x45 1x15'
    alert_rule_test:
      - eval_time: 60m
        alertname: attempt_resumed_with_external_effects
        exp_alerts:
          - exp_labels:
              severity: warning
              effect: external
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-site-headroom.test.yaml"#,
        contents: r#"# 站点余量为负的两条规则：`cogneva_site_capacity_* − cogneva_site_allocated_*` 的差值
# 低于 0，意思是这一站承诺出去的量已经超过它能分配的量，下一个 request 排不进来。
# 界是 0，因为 0 就是「排满」的定义，不是量出来的阈值。三格：
#   - 余量为正时静，证明它不是恒响；
#   - CPU 余量为负时响，并带上出事的 site；
#   - 内存余量为负时响，且不与 CPU 那条混成一条。
#
# RULES_MANIFEST=deploy/assets/files/cogneva.json \
# RULES_CASE=deploy/observability/tests/cogneva-json-site-headroom.test.yaml \
# bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: site_cpu_headroom_negative
# rule: site_memory_headroom_negative

evaluation_interval: 1m

tests:
  - interval: 1m
    input_series:
      - series: 'cogneva_site_capacity_cpu_millicores{site="site-a"}'
        values: '4000x10'
      - series: 'cogneva_site_allocated_cpu_millicores{site="site-a"}'
        values: '1000x10'
      - series: 'cogneva_site_capacity_memory_bytes{site="site-a"}'
        values: '8589934592x10'
      - series: 'cogneva_site_allocated_memory_bytes{site="site-a"}'
        values: '1073741824x10'
    alert_rule_test:
      - eval_time: 5m
        alertname: site_cpu_headroom_negative
        exp_alerts: []
      - eval_time: 5m
        alertname: site_memory_headroom_negative
        exp_alerts: []

  - interval: 1m
    input_series:
      - series: 'cogneva_site_capacity_cpu_millicores{site="site-a"}'
        values: '4000x10'
      - series: 'cogneva_site_allocated_cpu_millicores{site="site-a"}'
        values: '4500x10'
    alert_rule_test:
      - eval_time: 5m
        alertname: site_cpu_headroom_negative
        exp_alerts:
          - exp_labels:
              severity: warning
              site: site-a

  - interval: 1m
    input_series:
      - series: 'cogneva_site_capacity_memory_bytes{site="site-b"}'
        values: '8589934592x10'
      - series: 'cogneva_site_allocated_memory_bytes{site="site-b"}'
        values: '9663676416x10'
    alert_rule_test:
      - eval_time: 5m
        alertname: site_memory_headroom_negative
        exp_alerts:
          - exp_labels:
              severity: warning
              site: site-b
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-store-counter-window.test.yaml"#,
        contents: r#"# 「同一条读数，窗口比一条序列的寿命长」那一类规则的单测夹具。
#
# 这一族计数器的值是从 store 的行渲染出来的：每个能读到那行的进程都报同一个事实，而每个
# 进程按自己的节拍重读——谁先刷谁领先一格。序列身份又随 pod 滚动换一次：`increase(x[24h])`
# 只在**一条序列自己的生命**里累加，pod 寿命约四十分钟，于是一个 24 小时窗口只读到真值的
# 几个百分点。更糟的是它读错的方向不是单调的：两个 Pod 领先/落后那半分钟里，合并后的
# 序列会写成 41、40、41，而每一次回落都被 `increase()` 当成一次计数器重置、把整段总量再
# 加一遍。
#
# 所以这一族的长窗口规则不再读 `increase`，改读「每一拍先取领先者，再对时间取包络差」：
#
#   max_over_time((max by (…身份以外的标签…) (x))[24h:1m])
#     - min_over_time((max by (…身份以外的标签…) (x))[24h:1m])
#
# 它对两种运动同时免疫：两个 Pod 短暂不一致时 `max` 取领先者（落后那一格永远 ≤ 领先者），
# pod 滚动换序列时值本身是那一行 store 的总量、跨序列连续。`[24h:1m]` 那一段是子查询，
# 少写步长是解析错误（`ranges only allowed for vector selectors`）。
#
# 包络的下锚是一句「窗口里最低到过多少」，不是「整个窗口被观测过」——序列比窗口年轻时它
# 只会让差**变小**，而这几条规则是「差为 0 就报」，欠读会把「这段时间没动」读成真。所以
# 规则还带一条覆盖腿：同一个逐拍读数取两倍窗口的步数，要求它多于窗口自己的步数。
# 这份夹具因此有两段历史：值断言那几格要 48 小时以上的采样才能让覆盖腿成立，而 41、40、41
# 那半分钟必须原样落在窗口末端——所以它们用 1m 粒度、49 小时的输入（紧凑写法），要判的
# 三拍一格不少。
#
# 这份夹具判的是**数**，不是响不响：`change_tier_routing_inert` 的表达式原样返回左侧的
# 增量，所以同一个输入在新旧两种读法下给出不同的值，而 `> 0` 的判词两种读法都会亮——
# 只判响不响的夹具对这一族缺陷完全失明。表达式用 `'__rule_promql:<名字>'` 占位，由跑者
# 换成发货那一份；抄进夹具的那一份在规则被改回去时不会红，等于没判。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-store-counter-window.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: change_tier_routing_inert

evaluation_interval: 1m

tests:
  # 一格什么都没有：分档计数器不涨，规则静。这一格同时是后面几格的对照——值断言里
  # 读到的数不是「有个默认值」，而是真从序列上算出来的。1h 粒度就够：覆盖腿比的是
  # 「有多少步读到了东西」之比，均匀采样下 240 > 120 照样成立。
  - interval: 1h
    input_series:
      - series: 'cogneva_change_tier_total{tier="fast"}'
        values: '0x49'
    alert_rule_test:
      - eval_time: 49h
        alertname: change_tier_routing_inert
        exp_alerts: []

  # 分档路由在走、真闸一次没走：规则亮，标签只带 severity（表达式把 tier 折掉了）。
  - interval: 1h
    input_series:
      - series: 'cogneva_change_tier_total{tier="fast"}'
        values: '0x48 3'
      - series: 'cogneva_change_tier_total{tier="real_gate"}'
        values: '0x49'
    alert_rule_test:
      - eval_time: 49h
        alertname: change_tier_routing_inert
        exp_alerts:
          - exp_labels:
              severity: warning

  # 两个 Pod 报同一行 store 的现场：一个领先一格、一个落后一格。按拍取 `max` 就取到领先
  # 那个，包络差是 0——落后那一格不该被读成「往回走了一次」。旧读法在这里也是 0，这一格
  # 不是给旧读法的，是给将来「把两个 Pod 合并成一条序列」的改动：一旦合并，这条序列会写成
  # 41、41、40、41，下一格才是它真正的形状。
  - interval: 1m
    input_series:
      - series: 'cogneva_change_tier_total{tier="fast",pod="a"}'
        values: '41x2941'
      - series: 'cogneva_change_tier_total{tier="fast",pod="b"}'
        values: '40x2941'
    promql_expr_test:
      - expr: '__rule_promql:change_tier_routing_inert'
        eval_time: 2940m
        exp_samples:
          - labels: '{}'
            value: 0

  # 合并后的序列：领先/落后那半分钟被写成一次回落。新读法读 1（最大值与最小值之差），
  # 旧读法把三跳按「每次回落都是一次重置」全加一遍——在这份序列上是几十。
  # 这一格判的就是那条：**回落不是事件，是同一个事实在两个进程里的先后。**
  - interval: 1m
    input_series:
      - series: 'cogneva_change_tier_total{tier="fast"}'
        values: '41x2938 41 40 41'
    promql_expr_test:
      - expr: '__rule_promql:change_tier_routing_inert'
        eval_time: 2940m
        exp_samples:
          - labels: '{}'
            value: 1

  # pod 滚动：老 Pod 的序列停在 4，新 Pod 接着从 5 涨到 9。真值是一小时里涨了 9，而
  # `increase(x[24h])` 只看得到一条序列自己的那一段——旧读法在这份序列上读 4.5（老序列
  # 涨了 4、新序列涨了 4，取 `max` 后按窗口端点外推）。新读法读 9：值本身是那一行 store
  # 的总量，换一条序列也接得上。
  - interval: 1m
    input_series:
      - series: 'cogneva_change_tier_total{tier="fast",pod="a"}'
        values: '0x2931 0+1x5 _x5'
      - series: 'cogneva_change_tier_total{tier="fast",pod="b"}'
        values: '_x2936 5+1x5'
    promql_expr_test:
      - expr: '__rule_promql:change_tier_routing_inert'
        eval_time: 2940m
        exp_samples:
          - labels: '{}'
            value: 9
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-task-event-archive-pass.test.yaml"#,
        contents: r#"# 任务事件档案「这一趟没跑完」那条规则的单测夹具。
#
# 档案不再按时间退役（读者从偏移零重放一条流，退掉整条流会让读回一个形如「这次运行
# 刚开始」的缺口），所以它的「超龄」那条规则连同夹具一起撤了。留下的这一条判的不是
# 深度，是**测量本身有没有跑完**：循环每拍都写一次结果，写不出来时这一格是 1，而
# 「这一趟没跑完」与「这一趟跑完了、只是档案没变」在读数上必须分得开。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-task-event-archive-pass.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: task_event_archive_pass_failed

evaluation_interval: 1m

tests:
  # 每一趟都跑完：静。
  - interval: 1m
    input_series:
      - series: 'cogneva_task_events_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
      - series: 'cogneva_task_events_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: task_event_archive_pass_failed
        exp_alerts: []

  # 20 分钟处有一趟没跑完：40 分钟处仍在 30 分钟窗内，响；60 分钟处出了窗，静。
  # 同一个输入两个时刻，证明窗口真的在滚，而不是把某一次失败永久记住。
  - interval: 1m
    input_series:
      - series: 'cogneva_task_events_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '_x20 1x1 0x39'
      - series: 'cogneva_task_events_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 40m
        alertname: task_event_archive_pass_failed
        exp_alerts:
          - exp_labels:
              deployment: cogneva
              severity: warning
      - eval_time: 60m
        alertname: task_event_archive_pass_failed
        exp_alerts: []

  # 读数冻结（时间戳钉在 0）：pass 的那一格说什么都不能算数——一条冻结的读数与
  # 一条健康的读数在「最近有没有写」上是同一句话，新鲜度腿就是用来分开它们的。
  - interval: 1m
    input_series:
      - series: 'cogneva_task_events_sweep_failed{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '1x60'
      - series: 'cogneva_task_events_sweep_failed_observed_timestamp_seconds{pod="p1",container="app",instance="i1",deployment="cogneva"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: task_event_archive_pass_failed
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-task-graph-measure-failed.test.yaml"#,
        contents: r#"# `task_graph_measure_failed` 的单测夹具。
#
# 这条规则与它旁边的两条同族规则分工不同，夹具要证的正是那个分工：
#   - `task_graph_measure_stale` 看的是「戳不再动」，读不动了就响，要三十次
#     失败才到界；
#   - `task_graph_measure_absent` 看的是「戳整个没了」；
#   - 这一条看的是「还在试着读、但被拒了」——计数器只在失败时发布，戳不动而
#     计数器不动是循环停了，戳不动而计数器在涨是存储拒绝了读。
#
# 三格：
#   一、健康格：计数器根本不出现（发布侧只在失败时发），戳新鲜 ⇒ 静。
#      这一格同时证明「缺席即零失败」，规则的判据不能是 series 存不存在。
#   二、被拒格：计数器从零开始涨 ⇒ 响。用从零起涨而不是给定一个高位，是为了
#      证规则读的是 increase 而不是现值：新 Pod 起来第一秒计数器就是零，
#      按值判会在最该响的时候静。
#   三、退潮格：十五分钟前涨过一次、之后不动 ⇒ 先响后静。两格同一组序列、
#      只挪 eval_time，证窗口真的在起作用。
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: task_graph_measure_failed

evaluation_interval: 1m

tests:
  # 一、健康：计数器不出现，戳三十秒前刚读过。
  - interval: 1m
    input_series:
      - series: 'cogneva_task_graph_measure_last_seconds{namespace="cogneva",job="cogneva"}'
        values: '3500x40'
    alert_rule_test:
      - eval_time: 40m
        alertname: task_graph_measure_failed
        exp_alerts: []

  # 二、被拒：两个 Pod 各自从零开始涨，合成一条带 namespace 的告警。
  - interval: 1m
    input_series:
      - series: 'cogneva_task_graph_measure_failures_total{namespace="cogneva",pod="cogneva-1"}'
        values: '0+1x29'
      - series: 'cogneva_task_graph_measure_failures_total{namespace="cogneva",pod="cogneva-2"}'
        values: '0+2x29'
    alert_rule_test:
      - eval_time: 30m
        alertname: task_graph_measure_failed
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva

  # 三、退潮：第五分钟涨到 5，之后四十分钟不动。十五分钟时仍在窗口里 ⇒ 响；
  #     六十分钟时那条失败已经滑出窗口 ⇒ 静。
  - interval: 1m
    input_series:
      - series: 'cogneva_task_graph_measure_failures_total{namespace="cogneva",job="cogneva"}'
        values: '0x5 5x55'
    alert_rule_test:
      - eval_time: 15m
        alertname: task_graph_measure_failed
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
      - eval_time: 60m
        alertname: task_graph_measure_failed
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-task-registry.test.yaml"#,
        contents: r#"# 任务面四件（检查点没落库、检查点没被取代、断点续跑不可用、路由认领卡住）与
# 制品库四件（走盘失败、维护轮次没走完、删标签被拒、回收欠账没还）的单测夹具。
#
# task 一族的易错点：
#   - 前三条各自只认一个 `outcome` 值，`max by (outcome)` / `sum by (outcome)` 把它带回
#     结果上；健康格里同时让 `outcome="other"` 在涨，四条仍静——选择器是判据的一部分。
#   - `router_claim_stall` 是三段合取：等超界、有人正在等、还有空位。第二条与第三条各自
#     单独一格证（在位为 0 时不许响），删掉任一条那一格就会响。
#
# registry 一族的易错点：
#   - `maintenance_round_incomplete` 的两半是「一小时里跑过」与「读数超过一小时没更新」；
#     第五、六格分别单独证这两半。
#   - `tag_deletion_refused` 与 `reclaim_debt_unpaid` 的内层 `> 0` 与外层阈值是同一个界，
#     **无法单独证**（删掉内层结果值仍是 0），这两格只记行为、不当证明。
#   - `reclaim_debt_unpaid` 的 `and` 两侧标签要对齐：`gc_owed` 与它的观测时间戳必须带同一组
#     `pod/container/instance`，否则匹配不上、恒静。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-task-registry.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: task_checkpoint_not_persisted
# rule: task_checkpoint_not_superseded
# rule: task_resume_point_unusable
# rule: task_router_claim_stall
# rule: registry_store_walk_failing
# rule: registry_maintenance_round_incomplete
# rule: registry_tag_deletion_refused
# rule: registry_reclaim_debt_unpaid

evaluation_interval: 1m

tests:
  # 任务面健康：检查点全落库、全被取代、续跑没失败；路由有五个空位、有人等但没超界；
  # 制品库走盘没失败、维护十分钟前刚跑完、删标签没被拒、没有回收欠账。
  # 八条全静。同一格里「别的结局」在涨——它们不在任何一条的选择器里。
  - interval: 1m
    input_series:
      - series: 'cogneva_task_checkpoint_total{outcome="unpersisted"}'
        values: '0x60'
      - series: 'cogneva_task_checkpoint_total{outcome="unsuperseded"}'
        values: '0x60'
      - series: 'cogneva_task_checkpoint_total{outcome="other"}'
        values: '0x50 5x10'
      - series: 'collab_task_resume_total{outcome="failed"}'
        values: '0x60'
      - series: 'cogneva_task_router_claim_wait_seconds{stream="tasks"}'
        values: '10x60'
      - series: 'cogneva_task_router_claim_hold_bound_seconds{stream="tasks"}'
        values: '30x60'
      - series: 'cogneva_task_router_claim_in_flight{stream="tasks"}'
        values: '1x60'
      - series: 'cogneva_task_router_claim_slots{stream="tasks"}'
        values: '5x60'
      - series: 'cogneva_registry_walk_failures_total{namespace="cogneva",job="registry"}'
        values: '0x60'
      - series: 'cogneva_registry_maintenance_runs_total{job="registry"}'
        values: '0x60'
      - series: 'cogneva_registry_maintenance_reading_unix{job="registry"}'
        values: '3500x60'
      - series: 'cogneva_registry_prune_failures_total{job="registry"}'
        values: '0x60'
      - series: 'cogneva_registry_gc_owed{pod="p1",container="app",instance="i1"}'
        values: '0x60'
      - series: 'cogneva_registry_gc_owed_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: task_checkpoint_not_persisted
        exp_alerts: []
      - eval_time: 60m
        alertname: task_checkpoint_not_superseded
        exp_alerts: []
      - eval_time: 60m
        alertname: task_resume_point_unusable
        exp_alerts: []
      - eval_time: 60m
        alertname: task_router_claim_stall
        exp_alerts: []
      - eval_time: 60m
        alertname: registry_store_walk_failing
        exp_alerts: []
      - eval_time: 60m
        alertname: registry_maintenance_round_incomplete
        exp_alerts: []
      - eval_time: 60m
        alertname: registry_tag_deletion_refused
        exp_alerts: []
      - eval_time: 60m
        alertname: registry_reclaim_debt_unpaid
        exp_alerts: []

  # 任务面在说坏消息：两小时里有一条检查点没落库、两条没被取代、一次续跑失败；
  # 路由上有人等了 60 秒（界 30 秒）、有 3 个在飞、还有 5 个空位；
  # 制品库走盘失败两次、删标签被拒一次、回收欠了一份没还。八条全亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_task_checkpoint_total{outcome="unpersisted"}'
        values: '0x50 1x10'
      - series: 'cogneva_task_checkpoint_total{outcome="unsuperseded"}'
        values: '0x48 2x12'
      - series: 'collab_task_resume_total{outcome="failed"}'
        values: '0x40 1x20'
      - series: 'cogneva_task_router_claim_wait_seconds{stream="tasks"}'
        values: '60x60'
      - series: 'cogneva_task_router_claim_hold_bound_seconds{stream="tasks"}'
        values: '30x60'
      - series: 'cogneva_task_router_claim_in_flight{stream="tasks"}'
        values: '3x60'
      - series: 'cogneva_task_router_claim_slots{stream="tasks"}'
        values: '5x60'
      - series: 'cogneva_registry_walk_failures_total{namespace="cogneva",job="registry"}'
        values: '0x50 2x10'
      - series: 'cogneva_registry_prune_failures_total{job="registry"}'
        values: '0x45 1x15'
      - series: 'cogneva_registry_gc_owed{pod="p1",container="app",instance="i1"}'
        values: '1x60'
      - series: 'cogneva_registry_gc_owed_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '3500x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: task_checkpoint_not_persisted
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: unpersisted
      - eval_time: 60m
        alertname: task_checkpoint_not_superseded
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: unsuperseded
      - eval_time: 60m
        alertname: task_resume_point_unusable
        exp_alerts:
          - exp_labels:
              severity: warning
              outcome: failed
      - eval_time: 60m
        alertname: task_router_claim_stall
        exp_alerts:
          - exp_labels:
              severity: warning
              stream: tasks
      - eval_time: 60m
        alertname: registry_store_walk_failing
        exp_alerts:
          - exp_labels:
              severity: warning
              namespace: cogneva
      - eval_time: 60m
        alertname: registry_tag_deletion_refused
        exp_alerts:
          - exp_labels:
              severity: warning
              job: registry
      - eval_time: 60m
        alertname: registry_reclaim_debt_unpaid
        exp_alerts:
          - exp_labels:
              severity: warning

  # 路由上等了 60 秒、超了界，但一个在飞的都没有：没人被卡住，只是没人来领。
  # 删掉「有人在等」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_task_router_claim_wait_seconds{stream="tasks"}'
        values: '60x60'
      - series: 'cogneva_task_router_claim_hold_bound_seconds{stream="tasks"}'
        values: '30x60'
      - series: 'cogneva_task_router_claim_in_flight{stream="tasks"}'
        values: '0x60'
      - series: 'cogneva_task_router_claim_slots{stream="tasks"}'
        values: '5x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: task_router_claim_stall
        exp_alerts: []

  # 等超了界、也有人等，但一个空位都没有：这是满了，不是卡了。
  # 删掉「还有空位」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_task_router_claim_wait_seconds{stream="tasks"}'
        values: '60x60'
      - series: 'cogneva_task_router_claim_hold_bound_seconds{stream="tasks"}'
        values: '30x60'
      - series: 'cogneva_task_router_claim_in_flight{stream="tasks"}'
        values: '5x60'
      - series: 'cogneva_task_router_claim_slots{stream="tasks"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: task_router_claim_stall
        exp_alerts: []

  # 维护轮次一小时里确实跑过（半小时前那次涨了一），但这条读数两小时没更新了：
  # 跑的是哪一轮、跑完没有都不知道。亮。
  - interval: 1m
    input_series:
      - series: 'cogneva_registry_maintenance_runs_total{job="registry"}'
        values: '0x90 1x30'
      - series: 'cogneva_registry_maintenance_reading_unix{job="registry"}'
        values: '0x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: registry_maintenance_round_incomplete
        exp_alerts:
          - exp_labels:
              severity: warning

  # 同样的跑动，但读数两分钟前刚更新过：那一轮是有结论的。静。
  # 删掉「读数超过一小时没更新」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_registry_maintenance_runs_total{job="registry"}'
        values: '0x90 1x30'
      - series: 'cogneva_registry_maintenance_reading_unix{job="registry"}'
        values: '7000x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: registry_maintenance_round_incomplete
        exp_alerts: []

  # 读数旧，但一小时里一轮都没跑：这不是「这一轮没走完」，是根本没开始跑。
  # 删掉「一小时里跑过」那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_registry_maintenance_runs_total{job="registry"}'
        values: '0x120'
      - series: 'cogneva_registry_maintenance_reading_unix{job="registry"}'
        values: '0x120'
    alert_rule_test:
      - eval_time: 120m
        alertname: registry_maintenance_round_incomplete
        exp_alerts: []

  # 有回收欠账，但这份读数两小时没更新：欠没还、还是早还了，不知道。
  # 删掉新鲜度那半，这一格会响。
  - interval: 1m
    input_series:
      - series: 'cogneva_registry_gc_owed{pod="p1",container="app",instance="i1"}'
        values: '1x60'
      - series: 'cogneva_registry_gc_owed_observed_timestamp_seconds{pod="p1",container="app",instance="i1"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 60m
        alertname: registry_reclaim_debt_unpaid
        exp_alerts: []
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-tasks-face.test.yaml"#,
        contents: r#"# 任务管理面「这一面还动不动」那三条告警的规则单测夹具。
#
# 为什么这一族此前一条规则都没有：应用一直在发布 `cogneva_task_oldest_untouched_seconds`、
# `cogneva_task_unowned_rows` 与 `cogneva_task_graph_measure_last_seconds`，面读数也在读它们、
# 面板也在画它们，而**没有一条规则读它们**。2026-10-24 实测那一面是 2041 行、没有一行有主、
# 最老的一行四天没人碰过——一个任何读表的人都会叫停的局面，没有叫醒任何人。面板不是人看，
# 这三条规则就是那个「没人看」到「有人看」之间缺的一跳。
#
# 三条各答一件不同的事，修法也不同：
#   `unowned_task_untouched_past_pickup` 有人该干、没人接手，而且已经等太久（领任务的
#     循环每分钟跑一趟，一小时＝六十趟都没人接）；
#   `task_graph_measure_stale` 任务图还在发，但读到的是旧照片（读数停住＝面瞎了，而不是面安静）；
#   `task_graph_measure_absent` 连印记都没了——上面那条用减法判，印记不在时它**取不到序列**，
#     于是「没人在量」被读成「大家都同意」，这正是这一族最想抓住的形状。
#
# 格子：
#   一格「有主的活等了两小时」：量到的年龄越过新规则的界，但它不在 `unassigned` 那个桶里，
#     第一条必须静——这一格判的是选择器，不是阈值；
#   一格「无主的活等了 4000 秒」：只有第一条响，另两条静；
#   一格「读图的印记冻住」：只有第二条响；
#   一格「印记整条不见」：只有第三条响，另两条**也不许响**（它们没有可减的数）。
# 四条断言在别处都被证明过「会响」，此处再要求「该静的那几条真的静」——否则三条都写成
# 恒真也能过。
#
# 跑法：
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-tasks-face.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: unowned_task_untouched_past_pickup
# rule: task_graph_measure_stale
# rule: task_graph_measure_absent

evaluation_interval: 1m

tests:
  # 一、图是活的，活都有主：无主桶根本不存在，读图印记一拍一拍在推进。三条全静。
  - interval: 1m
    input_series:
      - series: 'cogneva_task_oldest_untouched_seconds{agent="agent-a",namespace="cogneva"}'
        values: '7200x60'
      - series: 'cogneva_task_graph_measure_last_seconds{namespace="cogneva",pod="cogneva-1"}'
        values: '0+60x60'
    alert_rule_test:
      - eval_time: 30m
        alertname: unowned_task_untouched_past_pickup
        exp_alerts: []
      - eval_time: 30m
        alertname: task_graph_measure_stale
        exp_alerts: []
      - eval_time: 30m
        alertname: task_graph_measure_absent
        exp_alerts: []

  # 二、有一行没人接、等了四千秒，图照常在读：只有第一条响。
  - interval: 1m
    input_series:
      - series: 'cogneva_task_oldest_untouched_seconds{agent="unassigned",namespace="cogneva"}'
        values: '4000x60'
      - series: 'cogneva_task_oldest_untouched_seconds{agent="agent-a",namespace="cogneva"}'
        values: '120x60'
      - series: 'cogneva_task_graph_measure_last_seconds{namespace="cogneva",pod="cogneva-1"}'
        values: '0+60x60'
    alert_rule_test:
      - eval_time: 30m
        alertname: unowned_task_untouched_past_pickup
        exp_alerts:
          - exp_labels:
              namespace: cogneva
              severity: warning
      - eval_time: 30m
        alertname: task_graph_measure_stale
        exp_alerts: []
      - eval_time: 30m
        alertname: task_graph_measure_absent
        exp_alerts: []

  # 三、印记冻在零：读图停了半小时。只有第二条响；印记还在，所以第三条（按缺席判）静——
  # 「冻住」与「不见」是两种坏，混成一条会漏掉其中一种。
  - interval: 1m
    input_series:
      - series: 'cogneva_task_graph_measure_last_seconds{namespace="cogneva",pod="cogneva-1"}'
        values: '0x60'
    alert_rule_test:
      - eval_time: 30m
        alertname: unowned_task_untouched_past_pickup
        exp_alerts: []
      - eval_time: 30m
        alertname: task_graph_measure_stale
        exp_alerts:
          - exp_labels:
              namespace: cogneva
              severity: warning
      - eval_time: 30m
        alertname: task_graph_measure_absent
        exp_alerts: []

  # 四、印记整条不见：序列都不在，减法那条无可减，只有第三条响。
  - interval: 1m
    input_series:
      - series: 'up{job="cogneva"}'
        values: '1x60'
    alert_rule_test:
      - eval_time: 30m
        alertname: unowned_task_untouched_past_pickup
        exp_alerts: []
      - eval_time: 30m
        alertname: task_graph_measure_stale
        exp_alerts: []
      - eval_time: 30m
        alertname: task_graph_measure_absent
        exp_alerts:
          - exp_labels:
              severity: warning
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-usage-landing-dropped.test.yaml"#,
        contents: r#"# 花销没进账本那一条的夹具：丢了一笔就响，而只响「还在丢」的那十五分钟。
#
# 这条规则判的是 `increase`，不是绝对值：计数是单调涨的，用 `> 0` 读它会在第一笔
# 丢掉之后永远亮着，把「修好了」读成「还在丢」。反过来若判成「某个窗口里出现过非零」，
# 一次瞬时故障也会长期占着告警面。
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: llm_usage_landing_dropped

evaluation_interval: 1m

tests:
  # 一、没有账本的网关：每分钟丢十笔，第十五分钟已经有增量，必须响，且原因带出来
  # （两种成因的修法相反，规则按 reason 分组）。
  - interval: 1m
    input_series:
      - series: 'llm_usage_landing_dropped_total{reason="no_ledger",pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway"}'
        values: '0+10x20'
    alert_rule_test:
      - eval_time: 15m
        alertname: llm_usage_landing_dropped
        exp_alerts:
          - exp_labels:
              severity: critical
              reason: no_ledger

  # 二、负对照：计数一直停在五、不再涨。绝对值非零但窗口里没有增量——这一格是
  # 「判成绝对值」那个写法的反例，它若把 `increase` 换成裸比较就会在这里亮。
  - interval: 1m
    input_series:
      - series: 'llm_usage_landing_dropped_total{reason="no_ledger",pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway"}'
        values: '5x20'
    alert_rule_test:
      - eval_time: 15m
        alertname: llm_usage_landing_dropped
        exp_alerts: []

  # 三、写不进去的那一支：同一个计数器、另一个原因。它必须单独成一格告警——
  # 求和并成一个数，修法相反的两件事就读成同一件。
  - interval: 1m
    input_series:
      - series: 'llm_usage_landing_dropped_total{reason="write_failed",pod="gw-1",container="gateway",instance="gw-1:8080",job="cogneva-gateway"}'
        values: '0+3x20'
    alert_rule_test:
      - eval_time: 15m
        alertname: llm_usage_landing_dropped
        exp_alerts:
          - exp_labels:
              severity: critical
              reason: write_failed
"#,
    },
    ObservabilityFile {
        path: r#"tests/cogneva-json-volume-supervisor.test.yaml"#,
        contents: r#"# 卷容量、运行时资产与监督者巡检那十七条读数的单测夹具。
#
# volume 一族守的是「声明要的容量与真正拿到的容量」：准入把容量夹小、扩容被拒、
# 声明了却六小时没长上去（且一直没变）、持有量超过授予量、容量量不出来。
# 三条「六小时」的规则共用同一个差值序列，判据各差一条腿：
#   - `expansion_never_completes`：六小时里最小值 > 0 **且** 最大值等于最小值（一直没动）。
#   - `declared_ahead_of_granted`：只要最小值 > 0，且读数存在超过六小时。
#   - `holds_more_than_the_storage_granted`：同一形状，换成持有峰值减授予。
# 第四格把差值在第六小时内改过一次：declared_ahead 亮、never_completes 静——这是两条
# 规则唯一的差（「一直没动」这条腿），删掉它那一格会响。
# 另有 `cannot_expand`：峰值要更大的声明，而同一个类上已有一张卷抬了声明却没人执行——
# 循环拒绝再写，动作要从循环外面来。它按 `outcome="not_expandable"` 取行。
#
# runtime 一族守的是运行时资产（清单、种子）有没有被刷新：状态不是 not_refreshed /
# content_drift、清单在场可解析、检查读数是新鲜的。
#
# supervisor 一族是五条同形的「某一类巡检全失败」：失败在涨、而同一类的成功没涨。
# 每条都配了「两半都在」的静格（第六格），删掉任一条 `unless` 那一格会响。
#
#   RULES_MANIFEST=deploy/assets/files/cogneva.json \
#   RULES_CASE=deploy/observability/tests/cogneva-json-volume-supervisor.test.yaml \
#   bash deploy/scripts/test-acceptance-census-alert-rules.sh
rule_files:
  - ../../../../deploy/assets/files/cogneva.json

# rule: volume_capacity_clamped_by_admission
# rule: volume_capacity_cannot_expand
# rule: volume_capacity_resize_refused
# rule: volume_capacity_expansion_never_completes
# rule: volume_capacity_expansion_orphaned
# rule: volume_declared_ahead_of_granted
# rule: volume_holds_more_than_the_storage_granted
# rule: volume_capacity_cannot_measure
# rule: runtime_asset_not_refreshed
# rule: runtime_asset_content_drift
# rule: runtime_asset_manifest_absent
# rule: runtime_asset_manifest_unusable
# rule: runtime_asset_check_never_ran
# rule: supervisor_health_pass_failing
# rule: supervisor_quota_pass_failing
# rule: supervisor_rebalance_pass_failing
# rule: supervisor_event_pass_failing
# rule: supervisor_control_plane_pass_failing

evaluation_interval: 5m

tests:
  # 一套健康的卷、资产与巡检：没有夹小/拒绝/量不出、声明等于授予（差值为零）、
  # 持有量低于授予量；四类资产状态都是 0、检查读数在写；五类巡检都只有成功。
  # 十六条全静。
  - interval: 5m
    input_series:
      - series: 'cogneva_volume_capacity_outcome_total{outcome="clamped"}'
        values: '0x156'
      - series: 'cogneva_volume_capacity_outcome_total{outcome="refused"}'
        values: '0x156'
      - series: 'cogneva_volume_capacity_outcome_total{outcome="unmeasured"}'
        values: '0x156'
      - series: 'cogneva_volume_capacity_outcome_total{outcome="not_expandable"}'
        values: '0x156'
      - series: 'cogneva_volume_capacity_outcome_total{outcome="orphaned",persistentvolumeclaim="data",storage_class="local-path"}'
        values: '0x156'
      - series: 'cogneva_volume_capacity_bytes{persistentvolumeclaim="data",state="declared"}'
        values: '100x156'
      - series: 'cogneva_volume_capacity_bytes{persistentvolumeclaim="data",state="granted"}'
        values: '100x156'
      - series: 'cogneva_volume_capacity_bytes{persistentvolumeclaim="data",state="peak"}'
        values: '90x156'
      - series: 'cogneva_runtime_asset_state{asset="manifest",state="not_refreshed"}'
        values: '0x156'
      - series: 'cogneva_runtime_asset_state{asset="seed",state="content_drift"}'
        values: '0x156'
      - series: 'cogneva_runtime_asset_manifest_absent{asset="manifest"}'
        values: '0x156'
      - series: 'cogneva_runtime_asset_manifest_unusable{asset="manifest"}'
        values: '0x156'
      - series: 'cogneva_runtime_asset_check_seconds'
        values: '120x156'
      - series: 'cogneva_supervisor_pass_total{pass="health",outcome="ok"}'
        values: '0x155 1x1'
      - series: 'cogneva_supervisor_pass_total{pass="quota",outcome="ok"}'
        values: '0x155 1x1'
      - series: 'cogneva_supervisor_pass_total{pass="rebalance",outcome="ok"}'
        values: '0x155 1x1'
      - series: 'cogneva_supervisor_pass_total{pass="event",outcome="ok"}'
        values: '0x155 1x1'
      - series: 'cogneva_supervisor_pass_total{pass="control_plane",outcome="ok"}'
        values: '0x155 1x1'
    alert_rule_test:
      - eval_time: 13h
        alertname: volume_capacity_clamped_by_admission
        exp_alerts: []
      - eval_time: 13h
        alertname: volume_capacity_resize_refused
        exp_alerts: []
      - eval_time: 13h
        alertname: volume_capacity_expansion_never_completes
        exp_alerts: []
      - eval_time: 13h
        alertname: volume_capacity_expansion_orphaned
        exp_alerts: []
      - eval_time: 13h
        alertname: volume_declared_ahead_of_granted
        exp_alerts: []
      - eval_time: 13h
        alertname: volume_holds_more_than_the_storage_granted
        exp_alerts: []
      - eval_time: 13h
        alertname: volume_capacity_cannot_measure
        exp_alerts: []
      - eval_time: 13h
        alertname: runtime_asset_not_refreshed
        exp_alerts: []
      - eval_time: 13h
        alertname: runtime_asset_content_drift
        exp_alerts: []
      - eval_time: 13h
        alertname: runtime_asset_manifest_absent
        exp_alerts: []
      - eval_time: 13h
        alertname: runtime_asset_manifest_unusable
        exp_alerts: []
      - eval_time: 13h
        alertname: runtime_asset_check_never_ran
        exp_alerts: []
      - eval_time: 13h
        alertname: supervisor_health_pass_failing
        exp_alerts: []
      - eval_time: 13h
        alertname: supervisor_quota_pass_failing
        exp_alerts: []
      - eval_time: 13h
        alertname: supervisor_rebalance_pass_failing
        exp_alerts: []
      - eval_time: 13h
        alertname: supervisor_event_pass_failing
        exp_alerts: []
      - eval_time: 13h
        alertname: supervisor_control_plane_pass_failing
        exp_alerts: []

  # 准入夹小了三次、扩容被拒了两次、容量量不出三次：三条计数规则亮。
  - interval: 5m
    input_series:
      - series: 'cogneva_volume_capacity_outcome_total{outcome="clamped",persistentvolumeclaim="cogneva-evolution-pvc"}'
        values: '0x150 3x6'
      - series: 'cogneva_volume_capacity_outcome_total{outcome="refused",persistentvolumeclaim="cogneva-evolution-pvc"}'
        values: '0x150 2x6'
      - series: 'cogneva_volume_capacity_outcome_total{outcome="unmeasured",persistentvolumeclaim="cogneva-evolution-pvc"}'
        values: '0x150 3x6'
    alert_rule_test:
      # 这两条各自点名是哪张卷：规则按 `persistentvolumeclaim` 分组，一条计数
      # 落在一个不知道是谁的序列上，读的人拿到报警还得再翻一条读数找主语。
      - eval_time: 13h
        alertname: volume_capacity_clamped_by_admission
        exp_alerts:
          - exp_labels:
              severity: warning
              persistentvolumeclaim: cogneva-evolution-pvc
      - eval_time: 13h
        alertname: volume_capacity_resize_refused
        exp_alerts:
          - exp_labels:
              severity: warning
              persistentvolumeclaim: cogneva-evolution-pvc
      - eval_time: 13h
        alertname: volume_capacity_cannot_measure
        exp_alerts:
          - exp_labels:
              severity: warning
              persistentvolumeclaim: cogneva-evolution-pvc

  # 本机实测的样子：峰值要 194Gi、声明 192Gi，而同一张类上已经有一张卷抬了声明没人执行。循环不写，
  # 判 `not_expandable`。这一格点名卷与类——动作不在循环里，在卷本身。
  - interval: 5m
    input_series:
      - series: 'cogneva_volume_capacity_outcome_total{outcome="not_expandable",persistentvolumeclaim="cogneva-evolution-source-pvc",storage_class="local-path"}'
        values: '0x150 1x6'
    alert_rule_test:
      - eval_time: 13h
        alertname: volume_capacity_cannot_expand
        exp_alerts:
          - exp_labels:
              severity: warning
              persistentvolumeclaim: cogneva-evolution-source-pvc
              storage_class: local-path

  # 同一张卷判的是 `clamped`（准入把它夹住了）：`cannot_expand` 必须静——两条都是
  # 「没写」，但动的对象不同，一条报成另一条就会把人指到错的旋钮上。
  - interval: 5m
    input_series:
      - series: 'cogneva_volume_capacity_outcome_total{outcome="clamped",persistentvolumeclaim="cogneva-evolution-source-pvc"}'
        values: '0x150 1x6'
      - series: 'cogneva_volume_capacity_outcome_total{outcome="not_expandable",persistentvolumeclaim="cogneva-evolution-source-pvc",storage_class="local-path"}'
        values: '0x156'
    alert_rule_test:
      - eval_time: 13h
        alertname: volume_capacity_cannot_expand
        exp_alerts: []

  # 声明 200、授予 100，十三小时一直没变：三条「差值」规则全亮（扩容一直没完成、
  # 声明跑在授予前面、持有量超过授予量——第三格另给一条峰值）。
  - interval: 5m
    input_series:
      - series: 'cogneva_volume_capacity_bytes{persistentvolumeclaim="data",state="declared"}'
        values: '200x156'
      - series: 'cogneva_volume_capacity_bytes{persistentvolumeclaim="data",state="granted"}'
        values: '100x156'
      - series: 'cogneva_volume_capacity_bytes{persistentvolumeclaim="data",state="peak"}'
        values: '300x156'
    alert_rule_test:
      - eval_time: 13h
        alertname: volume_capacity_expansion_never_completes
        exp_alerts:
          - exp_labels:
              severity: warning
              persistentvolumeclaim: data
      - eval_time: 13h
        alertname: volume_declared_ahead_of_granted
        exp_alerts:
          - exp_labels:
              severity: warning
              persistentvolumeclaim: data
      - eval_time: 13h
        alertname: volume_holds_more_than_the_storage_granted
        exp_alerts:
          - exp_labels:
              severity: warning
              persistentvolumeclaim: data

  # 例如声明 21Gi、授予 20Gi（差 1Gi），而循环每拍都判「没人应答」（orphaned 每拍 +1）：扩容被孤立了。
  # 这一格的标签就是该动的那一个对象——卷名与存储类都在告警上，不用去比对象。
  - interval: 5m
    input_series:
      - series: 'cogneva_volume_capacity_outcome_total{outcome="orphaned",persistentvolumeclaim="cogneva-evolution-pvc",storage_class="local-path"}'
        values: '0x150 1x6'
    alert_rule_test:
      - eval_time: 13h
        alertname: volume_capacity_expansion_orphaned
        exp_alerts:
          - exp_labels:
              severity: warning
              persistentvolumeclaim: cogneva-evolution-pvc
              storage_class: local-path

  # 同一条卷、同样的差值，但循环判的是 `expanding` 而不是 `orphaned`（集群里有
  # 控制器在扩）：孤立那条必须静。删掉规则里 `outcome="orphaned"` 这个筛选，这一格会响。
  - interval: 5m
    input_series:
      - series: 'cogneva_volume_capacity_outcome_total{outcome="expanding",persistentvolumeclaim="cogneva-evolution-pvc",storage_class="local-path"}'
        values: '0x150 1x6'
      - series: 'cogneva_volume_capacity_outcome_total{outcome="orphaned",persistentvolumeclaim="cogneva-evolution-pvc",storage_class="local-path"}'
        values: '0x156'
    alert_rule_test:
      - eval_time: 13h
        alertname: volume_capacity_expansion_orphaned
        exp_alerts: []

  # 孤立只出现在最后一拍：计数确实在涨，但还没涨满十分钟的保持期，这一刻不该响。
  # 删掉 `for_seconds`，这一格会响。
  - interval: 5m
    input_series:
      - series: 'cogneva_volume_capacity_outcome_total{outcome="orphaned",persistentvolumeclaim="cogneva-evolution-pvc",storage_class="local-path"}'
        values: '0x155 1x1'
    alert_rule_test:
      - eval_time: 13h
        alertname: volume_capacity_expansion_orphaned
        exp_alerts: []

  # 声明在第六小时里从 200 长到 250、授予还是 100：差值一直大于零，但**不再恒定**。
  # `declared_ahead_of_granted` 亮，而 `expansion_never_completes` 静——它在等一个稳定的
  # 目标，正在往上走的扩容不归它喊。删掉「最大值等于最小值」那条腿，第二格会响。
  - interval: 5m
    input_series:
      - series: 'cogneva_volume_capacity_bytes{persistentvolumeclaim="data",state="declared"}'
        values: '200x120 250x36'
      - series: 'cogneva_volume_capacity_bytes{persistentvolumeclaim="data",state="granted"}'
        values: '100x156'
    alert_rule_test:
      - eval_time: 13h
        alertname: volume_declared_ahead_of_granted
        exp_alerts:
          - exp_labels:
              severity: warning
              persistentvolumeclaim: data
      - eval_time: 13h
        alertname: volume_capacity_expansion_never_completes
        exp_alerts: []

  # 声明比授予多 100，但这条读数只有三小时历史：还判不了「声明跑在前面」——那要它存在
  # 超过六小时。两条差值规则都静（第二条的恒定性腿成立、第三条历史腿不成立）。
  # 删掉「读数存在超过六小时」那条腿，这一格会响。
  - interval: 5m
    input_series:
      - series: 'cogneva_volume_capacity_bytes{persistentvolumeclaim="data",state="declared"}'
        values: '200x36'
      - series: 'cogneva_volume_capacity_bytes{persistentvolumeclaim="data",state="granted"}'
        values: '100x36'
    alert_rule_test:
      - eval_time: 3h
        alertname: volume_declared_ahead_of_granted
        exp_alerts: []
      - eval_time: 3h
        alertname: volume_capacity_expansion_never_completes
        exp_alerts: []

  # 声明与持有量都是三小时前才涨上去的：**现在**的差值大于零，但六小时里最小值不成立
  # （前三个小时它们是平的）。三条差值规则全静——它们问的是「至少六小时都这样」，
  # 不是「这一刻超了」。删掉任一条的 `min_over_time > 0`，这一格会响。
  - interval: 5m
    input_series:
      - series: 'cogneva_volume_capacity_bytes{persistentvolumeclaim="data",state="declared"}'
        values: '100x120 200x36'
      - series: 'cogneva_volume_capacity_bytes{persistentvolumeclaim="data",state="granted"}'
        values: '100x156'
      - series: 'cogneva_volume_capacity_bytes{persistentvolumeclaim="data",state="peak"}'
        values: '90x120 300x36'
    alert_rule_test:
      - eval_time: 13h
        alertname: volume_declared_ahead_of_granted
        exp_alerts: []
      - eval_time: 13h
        alertname: volume_holds_more_than_the_storage_granted
        exp_alerts: []
      - eval_time: 13h
        alertname: volume_capacity_expansion_never_completes
        exp_alerts: []

  # 四类资产状态都在报、检查读数根本没有：五条全亮。
  - interval: 5m
    input_series:
      - series: 'cogneva_runtime_asset_state{asset="manifest",state="not_refreshed"}'
        values: '1x156'
      - series: 'cogneva_runtime_asset_state{asset="seed",state="content_drift"}'
        values: '1x156'
      - series: 'cogneva_runtime_asset_manifest_absent{asset="manifest"}'
        values: '1x156'
      - series: 'cogneva_runtime_asset_manifest_unusable{asset="manifest"}'
        values: '1x156'
    alert_rule_test:
      - eval_time: 13h
        alertname: runtime_asset_not_refreshed
        exp_alerts:
          - exp_labels:
              severity: warning
              asset: manifest
              state: not_refreshed
      - eval_time: 13h
        alertname: runtime_asset_content_drift
        exp_alerts:
          - exp_labels:
              severity: warning
              asset: seed
              state: content_drift
      - eval_time: 13h
        alertname: runtime_asset_manifest_absent
        exp_alerts:
          - exp_labels:
              severity: warning
              asset: manifest
      - eval_time: 13h
        alertname: runtime_asset_manifest_unusable
        exp_alerts:
          - exp_labels:
              severity: warning
              asset: manifest
      - eval_time: 13h
        alertname: runtime_asset_check_never_ran
        exp_alerts:
          - exp_labels:
              severity: warning

  # 五类巡检都在失败、而且没有一次成功（成功那半根本没出现）：五条全亮。
  # 反事实那一半为空时 `unless` 不挡——这是对的：没读数不等于有成功。
  # 这两格的采样间隔是 1 分钟而不是本文件默认的 5 分钟：规则窗口就是 5 分钟、左端开区间，
  # 5 分钟一采时求值窗口里只剩一个样本，increase 要两个样本才算得出来，跳变怎么摆都读不出增量。
  - interval: 1m
    input_series:
      - series: 'cogneva_supervisor_pass_total{pass="health",outcome="failed"}'
        values: '0x778 1x2'
      - series: 'cogneva_supervisor_pass_total{pass="quota",outcome="failed"}'
        values: '0x778 1x2'
      - series: 'cogneva_supervisor_pass_total{pass="rebalance",outcome="failed"}'
        values: '0x778 1x2'
      - series: 'cogneva_supervisor_pass_total{pass="event",outcome="failed"}'
        values: '0x778 1x2'
      - series: 'cogneva_supervisor_pass_total{pass="control_plane",outcome="failed"}'
        values: '0x778 1x2'
    alert_rule_test:
      - eval_time: 13h
        alertname: supervisor_health_pass_failing
        exp_alerts:
          - exp_labels:
              severity: warning
              pass: health
              outcome: failed
      - eval_time: 13h
        alertname: supervisor_quota_pass_failing
        exp_alerts:
          - exp_labels:
              severity: warning
              pass: quota
              outcome: failed
      - eval_time: 13h
        alertname: supervisor_rebalance_pass_failing
        exp_alerts:
          - exp_labels:
              severity: warning
              pass: rebalance
              outcome: failed
      - eval_time: 13h
        alertname: supervisor_event_pass_failing
        exp_alerts:
          - exp_labels:
              severity: warning
              pass: event
              outcome: failed
      - eval_time: 13h
        alertname: supervisor_control_plane_pass_failing
        exp_alerts:
          - exp_labels:
              severity: warning
              pass: control_plane
              outcome: failed

  # 同样的失败，但每一类也都成功过：五条全静。删掉任一条 `unless`，这一格会先响。
  - interval: 1m
    input_series:
      - series: 'cogneva_supervisor_pass_total{pass="health",outcome="failed"}'
        values: '0x778 1x2'
      - series: 'cogneva_supervisor_pass_total{pass="health",outcome="ok"}'
        values: '0x778 1x2'
      - series: 'cogneva_supervisor_pass_total{pass="quota",outcome="failed"}'
        values: '0x778 1x2'
      - series: 'cogneva_supervisor_pass_total{pass="quota",outcome="ok"}'
        values: '0x778 1x2'
      - series: 'cogneva_supervisor_pass_total{pass="rebalance",outcome="failed"}'
        values: '0x778 1x2'
      - series: 'cogneva_supervisor_pass_total{pass="rebalance",outcome="ok"}'
        values: '0x778 1x2'
      - series: 'cogneva_supervisor_pass_total{pass="event",outcome="failed"}'
        values: '0x778 1x2'
      - series: 'cogneva_supervisor_pass_total{pass="event",outcome="ok"}'
        values: '0x778 1x2'
      - series: 'cogneva_supervisor_pass_total{pass="control_plane",outcome="failed"}'
        values: '0x778 1x2'
      - series: 'cogneva_supervisor_pass_total{pass="control_plane",outcome="ok"}'
        values: '0x778 1x2'
    alert_rule_test:
      - eval_time: 13h
        alertname: supervisor_health_pass_failing
        exp_alerts: []
      - eval_time: 13h
        alertname: supervisor_quota_pass_failing
        exp_alerts: []
      - eval_time: 13h
        alertname: supervisor_rebalance_pass_failing
        exp_alerts: []
      - eval_time: 13h
        alertname: supervisor_event_pass_failing
        exp_alerts: []
      - eval_time: 13h
        alertname: supervisor_control_plane_pass_failing
        exp_alerts: []
"#,
    },
];
