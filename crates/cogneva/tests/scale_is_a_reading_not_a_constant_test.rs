//! principle: feedback_no_hardcoding_config_surface
//!
//! What the executor面 can carry is a reading, not a number somebody typed.
//!
//! The target is composed from two readings and nothing else: how many lane
//! slots one replica says it has (`GET /lane`, itself derived from that
//! replica's own cgroup), and how much work is holding or waiting across the
//! replicas. `replicas_for_the_queue` divides the second by the first, and the
//! deployment widens by starting another replica -- another volume, another
//! memory bound, another build lane.
//!
//! That only holds if nothing on the way clamps it. A cap -- a `maxReplicas`
//! in the chart, a `.min(…)` in the arithmetic -- would not show up as an
//! error: it would show up as tasks that wait, with every reading on the page
//! saying the queue is the reason and no reading saying who chose the number.
//! A thousand tasks is an order-of-magnitude illustration, not a design limit;
//! the same arithmetic has to answer for ten thousand.
//!
//! So this file judges both halves. The arithmetic is asked at a scale where a
//! guessed constant would show, and with slot counts a constant would never
//! have: the target moves because the divisor moved, including where the
//! division does not come out even. The declarations are asked directly: the
//! object that carries the replica count must be one the queue is allowed to
//! resize, the count must be declared as following a reading, and no capped
//! shape may appear anywhere the deployment is written down.

use std::path::{Path, PathBuf};

use cog_reflection::workload_resources::{replicas_for_the_queue, LaneQueue};

use crate::common;

use common::routes::{rendered_root, repo_root};

/// 一副副本这一拍说了什么。
fn one_replica(lanes: Option<usize>, holding: usize, waiting: usize) -> LaneQueue {
    LaneQueue {
        lanes,
        holding,
        waiting,
    }
}

/// 十千份活、一副 8 条位子：目标是一千二百五十副，不是一个「够大了」的数。
///
/// 需求翻倍，目标跟着翻倍：这条律里没有任何一步会把答案按在某个数上。一个
/// 天花板在这里会红得直接——它要么让一万停在某个整千，要么让两万与一万相等。
#[test]
fn ten_thousand_pieces_of_work_buy_more_replicas_not_a_longer_queue() {
    let ten_thousand = replicas_for_the_queue(&[one_replica(Some(8), 8_000, 2_000)], 1);
    assert_eq!(
        ten_thousand.replicas,
        Some(1_250),
        "10000 份工作、每副 8 条位子 = 1250 副；读到别的数说明路上有一个没人登记的界"
    );
    let twenty_thousand = replicas_for_the_queue(&[one_replica(Some(8), 16_000, 4_000)], 1);
    assert_eq!(
        twenty_thousand.replicas,
        Some(2_500),
        "需求翻倍目标没有翻倍，就是某处把答案按住了"
    );
}

/// 除数是副本自己量出来的位子数：换一份读数，目标就跟着换。
///
/// 两条都特意取了除不尽的商（250 与 63）：一个被取整到整十整百的答案，正是
/// 「有人替它挑了一个好看的数」的形状。
#[test]
fn the_divisor_is_what_a_replica_measured_not_a_constant_somebody_liked() {
    let four = replicas_for_the_queue(&[one_replica(Some(4), 0, 1_000)], 1).replicas;
    let sixteen = replicas_for_the_queue(&[one_replica(Some(16), 0, 1_000)], 1).replicas;
    assert_eq!(four, Some(250), "1000 份工作、每副 4 条位子");
    assert_eq!(
        sixteen,
        Some(63),
        "1000 份工作、每副 16 条位子，除不尽就该进一位"
    );
    assert_ne!(
        four, sixteen,
        "同一份需求换一份位子读数目标却不变，说明除数不是读数"
    );
}

/// 一副副本说不出自己几条位子时，目标没有答案——不回落一个默认数。
///
/// 「量不到」与「量到就是这么多」必须分得开。回落会让扩缩循环在读数断掉的那些
/// 拍子上照着一个人拍的数字改副本数，而那几拍恰好是最该停手的时候。
#[test]
fn a_replica_that_cannot_say_its_slots_leaves_no_target() {
    let silent = replicas_for_the_queue(&[one_replica(None, 5, 5)], 3);
    assert_eq!(silent.replicas, None);
    assert_eq!(silent.answered, 0);
}

/// 承载副本数的那个对象由队来改：两份写下来的部署里都带着这条标记。
///
/// 没有标记的对象，回路不碰——它的副本数是它自己的结构事实。执行器恰好是
/// 唯一该被改的那一类（一副一块卷、一副一份内存界），所以这行标记落到别处
/// 或者消失，都是容量重新变成一个写死的数。
#[test]
fn the_sandbox_workload_is_one_the_queue_is_allowed_to_resize() {
    let static_manifest = repo_root().join("deploy/k3s/sandbox-executor-statefulset.yaml");
    let document: serde_yaml::Value =
        serde_yaml::from_str(&std::fs::read_to_string(&static_manifest).unwrap())
            .expect("the executor's static manifest parses");
    assert_eq!(
        document["metadata"]["annotations"]["cogneva.io/replica-policy"],
        serde_yaml::Value::String("queue".into()),
        "{} 上的副本策略不是 queue，回路就不会按队改它的副本数",
        static_manifest.display()
    );
    let mut rendered_sandbox = Vec::new();
    let mut pending = vec![rendered_root()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with("-statefulset-cogneva-sandbox-executor.yaml"))
            {
                rendered_sandbox.push(path);
            }
        }
    }
    assert!(
        rendered_sandbox.len() >= 3,
        "rendered profiles have {} sandbox executor manifests: expected one per profile",
        rendered_sandbox.len()
    );
    for path in rendered_sandbox {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            text.contains("cogneva.io/replica-policy: queue"),
            "{} 里执行器对象上的副本策略标记没了：渲染出来的对象就不再由队改",
            path.display()
        );
    }
}

/// 种子声明成「跟着读数走」，而不是一个由人挑的数。
///
/// 安装时那个 1 是种子：第一拍读到队之前它生效，之后由队回答。它在该叶子上头那块
/// `# tunable:` 里只要带着 `proof:`（有一场测试证明「换输入值就变」）、理由里点名
/// 那条读数，读者就能看出它不是一个天花板；块里没有证明，容量就又成了一次签字。
#[test]
fn the_seed_count_is_declared_as_following_a_reading() {
    let values = std::fs::read_to_string(repo_root().join("deploy/helm/cogneva/values.yaml"))
        .expect("the chart's values are readable");
    let lines: Vec<&str> = values.lines().collect();
    let mut found: Option<(bool, &str)> = None;
    for (index, line) in lines.iter().enumerate() {
        if !line.trim_start().starts_with("# tunable:") {
            continue;
        }
        let mut why = String::new();
        let mut measured = false;
        let mut next = index;
        while next < lines.len() && lines[next].trim_start().starts_with('#') {
            if let Some(body) = lines[next].trim_start().strip_prefix('#') {
                let body = body.trim();
                if let Some(text) = body.strip_prefix("why:") {
                    why.push_str(text.trim());
                    why.push(' ');
                }
                if body.starts_with("proof:") {
                    measured = true;
                }
            }
            next += 1;
        }
        if why.contains("GET /lane") {
            found = Some((measured, lines.get(next).copied().unwrap_or_default()));
        }
    }
    let (measured, leaf) = found.expect("the executor's replica seed carries a judgement");
    assert!(
        measured,
        "理由点名了 GET /lane，块里却没有 `proof:`：容量又成了一次签字"
    );
    assert!(
        leaf.trim_start().starts_with("replicas:"),
        "点名 GET /lane 的那块判词不在副本数叶子上头：{leaf:?}"
    );
}

/// 队列工作负载没有封顶，网关的 HPA 只指向两个已登记的网关对象。
///
/// 这条契约以前禁止全树出现任何 HPA；A10/A30 把副本律拆开之后，HPA 是网关
/// 的合法唯一写者，但执行器仍然只能由队列律写。判据因此改成“按对象判”：
/// 带 `replica-policy: queue` 的对象不得出现 HPA 或 max cap；出现 HPA 的文件
/// 只能把 scaleTargetRef 指向网关，且必须带 `replica-policy: hpa` 标记。
#[test]
fn queue_workloads_have_no_hpa_and_gateway_hpas_name_their_owner() {
    let mut offenders = Vec::new();
    let mut gateway_hpas = Vec::new();
    for root in [rendered_root(), repo_root().join("deploy/k3s")] {
        for file in files_under(&root) {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let lowered = text.to_ascii_lowercase();
            // 注释里点名这两个词是把判据讲清楚，不是在声明它们；只认非注释行上的
            // YAML 键，否则 values.yaml 讲 HPA 的那段注释会被当成队列工作负载封顶。
            let declares_queue_policy = text.lines().any(|line| {
                let line = line.trim();
                !line.starts_with('#') && line.contains("replica-policy: queue")
            });
            let declares_max_cap = text.lines().any(|line| {
                let line = line.trim();
                !line.starts_with('#')
                    && (line.starts_with("maxReplicas:") || line.starts_with("max_replicas:"))
            });
            if declares_queue_policy && declares_max_cap {
                offenders.push(format!("{} 给队列工作负载写了副本上限", file.display()));
            }
            if lowered.contains("kind: horizontalpodautoscaler") {
                gateway_hpas.push(file.clone());
                if !text.contains("cogneva.io/replica-policy: hpa") {
                    offenders.push(format!("{} 的 HPA 没有登记副本律标记", file.display()));
                }
                if text.contains("sandbox-executor") {
                    offenders.push(format!("{} 把 HPA 指向了执行器", file.display()));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "队列只能由队扩缩，HPA 只属于两个网关：{offenders:#?}"
    );
    assert!(
        gateway_hpas.len() >= 2,
        "chart 与静态基线都应该有网关 HPA，实际只找到 {} 份：{gateway_hpas:#?}",
        gateway_hpas.len()
    );
}

fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}
