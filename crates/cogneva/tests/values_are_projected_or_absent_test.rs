//! `values.yaml` 不是输入：它的每个叶子要么由一条读数投影出来，要么不存在。
//!
//! 手填的叶子是一个人拍的数（override），既不是 `derived`（导出）也不是协议/地址/
//! 结构的约定；它把硬编码挪进 YAML，读的人看不见它从哪来。所以这张表按「默认删」
//! 判：每个叶子必须在同一行或紧挨着的上一行写下它的来源，两种合法形态之一
//!
//! ```text
//! # derived: <已发布读数名> — <换输入就变值的测试>
//! # fixed: <哪一条协议/地址/结构约定> — <谁读它>
//! ```
//!
//! 只有两种来源。仓库里既有的 `# tunable:` 登记块是 `derived` 的旧写法：块里
//! `# published:` 点名一条已发布读数、`# proof:` 点名换输入就变值的测试，与
//! `# derived:` 是同一依据的两种载体，不是第三种。没有 `derived` 或 `fixed`
//! 就是红，并点名前几条。这是普查器本体：条数现算，不抄名单。

/// 一个值是不是「可调的量」：数、大小或时长。名字、地址、开关与 cron 表达式是
/// 这份清单的结构，不是旋钮；把整份配置都按「量」判，会把「这里配了哪个镜像」
/// 和「这个界该由哪条实测导出」混成一问。
fn is_quantity(value: &str) -> bool {
    let value = value.trim().trim_matches('"');
    let stem = value
        .strip_suffix("Gi")
        .or_else(|| value.strip_suffix("Mi"))
        .or_else(|| value.strip_suffix('m'))
        .or_else(|| value.strip_suffix('s'))
        .or_else(|| value.strip_suffix('%'))
        .unwrap_or(value);
    !stem.is_empty() && stem.parse::<i64>().is_ok()
}

/// 一份 values 文本里没有来源的叶子：(行号, key)。
///
/// `sourced` 是投影器登记过的完整路径：一个由 `project-values.py` 生成的叶子
/// 不需要在文件里再写一遍来源——生成器本身就是它的来源。
pub fn untagged_leaves(text: &str, sourced: &[String]) -> Vec<(usize, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut stack: Vec<(usize, String)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let indent = line.len() - trimmed.len();
        if trimmed.starts_with('#') || trimmed.starts_with('-') {
            continue;
        }
        let Some((key, rest)) = trimmed.split_once(':') else {
            continue;
        };
        if key.is_empty() || key.contains(' ') {
            continue;
        }
        while stack.last().is_some_and(|(at, _)| *at >= indent) {
            stack.pop();
        }
        stack.push((indent, key.to_string()));
        let value = rest.trim();
        if value.is_empty() {
            continue; // a map/sequence header, not a leaf
        }
        if !is_quantity(value) {
            continue; // a configured name or switch, not a tunable quantity
        }
        let path = stack
            .iter()
            .map(|(_, key)| key.as_str())
            .collect::<Vec<_>>()
            .join(".");
        if sourced.iter().any(|p| p == &path) {
            continue;
        }
        let same = line.contains("# derived:") || line.contains("# fixed:");
        let mut first = index;
        while first > 0 && lines[first - 1].trim_start().starts_with('#') {
            first -= 1;
        }
        let block = lines[first..index].join("\n");
        let previous = if index > 0 {
            let prev = lines[index - 1].trim();
            prev.starts_with('#') && (prev.contains("derived:") || prev.contains("fixed:"))
        } else {
            false
        };
        // The registry spelling of `derived`: a tunable block that names a
        // published reading and its proof. Same source, older carrier.
        let derived_in_registry = block.contains("# tunable:")
            && block.contains("# published:")
            && block.contains("# proof:");
        if !same && !previous && !derived_in_registry {
            out.push((index + 1, key.to_string()));
        }
    }
    out
}

#[test]
fn a_hand_filled_leaf_is_named_and_a_projected_one_is_not() {
    let fixture = "\
image:
  tag: \"v1\"\n\
# derived: cogneva_release_tag — a_tag_follows_the_release
  digest: \"sha256:x\"\n\
replicas: 3\n";
    let untagged = untagged_leaves(fixture, &[]);
    let keys: Vec<&str> = untagged.iter().map(|(_, key)| key.as_str()).collect();
    // `tag: "v1"` is a configured name, not a quantity; only `replicas` is a
    // tunable the census asks a source for.
    assert_eq!(keys, vec!["replicas"], "{untagged:?}");
    assert_eq!(untagged[0].0, 5);
}

#[test]
fn the_values_file_has_no_leaf_without_a_reading() {
    let root = crate::common::routes::repo_root();
    let path = root.join("deploy/helm/cogneva/values.yaml");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let sources = std::process::Command::new("python3")
        .arg(root.join("deploy/scripts/project-values.py"))
        .arg("--sources")
        .output()
        .expect("the values projector runs");
    assert!(
        sources.status.success(),
        "project-values.py --sources failed: {}",
        String::from_utf8_lossy(&sources.stderr)
    );
    let sourced: Vec<String> = String::from_utf8_lossy(&sources.stdout)
        .lines()
        .filter_map(|line| line.split_once('\t').map(|(path, _)| path.to_string()))
        .collect();
    let untagged = untagged_leaves(&text, &sourced);
    assert!(
        untagged.is_empty(),
        "values.yaml 里有 {} 个叶子没有来源（默认删：由读数投影，或删掉）。前 20 条：\n{}",
        untagged.len(),
        untagged
            .iter()
            .take(20)
            .map(|(line, key)| format!("  {line}: {key}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// 一条叶子是不是「墙」：到点就改变行为的等待上界。
///
/// 墙与量分开判：量问「有没有来源」，墙还要先问「能不能删」——按属主的规则，墙
/// 默认删；留下的墙必须在自己的注释块里写出三问（等什么／等不到留下什么事实／
/// 能不能续跑）。一个 `# derived: const …` 不回答这三问：常量只是同一个常量的
/// 第二份，不是读数。探针的 `timeoutSeconds` 不算：它不结束任何工作，判死的是
/// `failureThreshold` 那一步（探针合同，不是工作墙）。
fn is_wall_shaped(path: &str) -> bool {
    if path.starts_with("healthProbes.") {
        return false;
    }
    let last = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if last.contains("period") {
        return false;
    }
    // 只认「等待的上界」：retention／keep／window 是保留策略，backoff 是重试次数，
    // 它们不结束一次活等，也不该被这条判据当成墙删掉。
    ["timeout", "deadline", "ttl", "stall", "grace"]
        .iter()
        .any(|word| last.contains(word))
}

/// 一面墙的注释块里是否写了三问。三问缺一条就是「等不到会怎样」没人说清。
fn wall_answers(block: &str) -> bool {
    block.contains("# wall:")
        && block.contains("等=")
        && block.contains("等不到")
        && block.contains("续跑")
}

/// 墙形叶子默认必须不存在；留下的每一条都要回答三问。
#[test]
fn a_wall_in_values_is_deleted_or_answers_the_three_questions() {
    let root = crate::common::routes::repo_root();
    let text = std::fs::read_to_string(root.join("deploy/helm/cogneva/values.yaml"))
        .expect("values.yaml reads");
    let lines: Vec<&str> = text.lines().collect();
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut offenders = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('-') {
            continue;
        }
        let Some((key, rest)) = trimmed.split_once(':') else {
            continue;
        };
        if key.is_empty() || key.contains(' ') {
            continue;
        }
        let indent = line.len() - trimmed.len();
        while stack.last().is_some_and(|(at, _)| *at >= indent) {
            stack.pop();
        }
        stack.push((indent, key.to_string()));
        if !is_quantity(rest.trim()) {
            continue;
        }
        let path = stack
            .iter()
            .map(|(_, key)| key.as_str())
            .collect::<Vec<_>>()
            .join(".");
        if !is_wall_shaped(&path) {
            continue;
        }
        let mut first = index;
        while first > 0 && lines[first - 1].trim_start().starts_with('#') {
            first -= 1;
        }
        let block = lines[first..index].join("\n");
        // 由回路实测导出的 TTL 不是手拍的墙：它的目标每拍按容量与到达率重算，
        // 种子只是量不到时的退路。带 published+proof 的块就是这种「量出来的界」。
        if block.contains("# published:") && block.contains("# proof:") {
            continue;
        }
        if !wall_answers(&block) {
            offenders.push(format!("{path}: {}:{}", index + 1, line.trim()));
        }
    }
    assert!(
        offenders.is_empty(),
        "这些墙叶子没有回答三问（等什么／等不到留下什么事实／能不能续跑）——\
         墙默认删，留下的必须写出三问；`# derived: const …` 不是回答：\n{}",
        offenders.join("\n")
    );
}
