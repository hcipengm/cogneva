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
//! 仓库里既有的 `# tunable:` 登记块也算来源：它紧贴叶子上方，`# published:`
//! 点名一条已发布读数、`# proof:` 点名换输入就变值的测试——与 `# derived:` 同一
//! 依据的另一种写法。没有其中任何一种就是红，并点名前几条。这是普查器本体：
//! 条数现算，不抄名单。

fn is_leaf(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('-') {
        return None;
    }
    let (key, rest) = trimmed.split_once(':')?;
    if key.is_empty() || key.contains(' ') {
        return None;
    }
    let value = rest.trim();
    if value.is_empty() {
        return None; // a map/sequence header, not a leaf
    }
    Some(key)
}

/// 一份 values 文本里没有来源的叶子：(行号, key)。
pub fn untagged_leaves(text: &str) -> Vec<(usize, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let Some(key) = is_leaf(line) else { continue };
        let same = line.contains("# derived:") || line.contains("# fixed:");
        let (previous, registry) = if index > 0 {
            // The comment block directly above the leaf, if it is one.
            let mut first = index;
            while first > 0 && lines[first - 1].trim_start().starts_with('#') {
                first -= 1;
            }
            let block = lines[first..index].join("\n");
            let previous = lines[index - 1].trim();
            let previous = previous.starts_with('#')
                && (previous.contains("derived:") || previous.contains("fixed:"));
            let registry = block.contains("# tunable:")
                && block.contains("# published:")
                && block.contains("# proof:");
            (previous, registry)
        } else {
            (false, false)
        };
        if !same && !previous && !registry {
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
    let untagged = untagged_leaves(fixture);
    let keys: Vec<&str> = untagged.iter().map(|(_, key)| key.as_str()).collect();
    assert_eq!(keys, vec!["tag", "replicas"], "{untagged:?}");
    assert_eq!(untagged[0].0, 2);
}

#[test]
fn the_values_file_has_no_leaf_without_a_reading() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let path = root.join("deploy/helm/cogneva/values.yaml");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let untagged = untagged_leaves(&text);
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
