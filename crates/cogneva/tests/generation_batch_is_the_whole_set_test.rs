//! 交给 generation 的那一批是**整批**：派发路径不许有自己的批量界。
//!
//! 设计里一批就是这一个项目这一拍欠的全部行，终态从任务行本身读到；任何
//! 「每批最多 N 行、按完成批增长、按拒绝批封顶」的机制都是代码自造的界，把
//! 一次完整交接拆成若干次更小的交接，读者在任务图里看到的就不再是一次交付。
//!
//! 这条普查按**名字**认这类机制：它们没有一个能留在生产代码里。删掉它们之后
//! 这一格自然绿；再出现同族的名字会当场点名。

const DEVIATION_SYMBOLS: &[&str] = &[
    "rows_per_handover_bound",
    "measured_batch_sizes",
    "MIN_ROWS_PER_BATCH",
    "batch_size_for_this_pass",
    "pinned_rows_per_handover",
    "ROWS_PER_HANDOVER_METRIC",
    "rows_per_handover_observable",
];

/// 生产源码里出现的偏差符号：(文件, 行号, 符号)。
pub fn deviations(text: &str) -> Vec<(String, usize, String)> {
    let mut out = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("//") || line.trim_start().starts_with("///") {
            continue;
        }
        for symbol in DEVIATION_SYMBOLS {
            if line.contains(symbol) {
                out.push((String::new(), index + 1, (*symbol).to_string()));
            }
        }
    }
    out
}

#[test]
fn a_fixture_with_the_deviation_is_named_and_a_clean_one_is_not() {
    let dirty = "let bound = rows_per_handover_bound(a, b);\n";
    assert_eq!(deviations(dirty).len(), 1);
    let clean = "let rows = owed_rows(&project);\n";
    assert!(deviations(clean).is_empty());
}

mod common;

#[test]
fn no_dispatch_path_sizes_the_generation_batch() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(root.join("crates"))
        .expect("crates")
        .flatten()
    {
        common::routes::walk(&entry.path().join("src"), &["rs"], &mut files);
    }
    let mut found = Vec::new();
    for file in &files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        for (_, line, symbol) in deviations(&text) {
            found.push(format!("{}:{line}: {symbol}", file.display()));
        }
    }
    assert!(
        found.is_empty(),
        "这些地方给 generation 的批量自造了界（整批应一次给出）：\n{}",
        found.join("\n")
    );
}
