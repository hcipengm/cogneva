//! 事实流上没有按时间删行的路径：生产代码里不许出现对 `cogneva_event` 的
//! `DELETE`／`TRUNCATE`。
//!
//! 增长不是靠删事实来止住的。分区搬走的唯一入口是 `cogneva archive-facts`：整月
//! 写进对象存储、读回逐字节相同，才 DETACH＋DROP 那一张分区表——那条路在源码里是
//! `DROP TABLE "{partition}"`，不会被这条判据当成「按时间删事实」。允许名单没有：
//! 新写一条 `DELETE FROM cogneva_event`，无论带不带时间条件，这一格都红。
//!
//! 判的是生产源码（`crates/*/src/`）。用例自己清理夹具时当然会删，它们不在这个面上。

use std::path::Path;

fn rust_sources(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn the_fact_stream_is_never_deleted_by_time() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for crate_dir in std::fs::read_dir(&root)
        .expect("the workspace root is readable")
        .flatten()
    {
        let name = crate_dir.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("cog-") && name != "cogneva" {
            continue;
        }
        rust_sources(&crate_dir.path().join("src"), &mut files);
    }
    assert!(
        !files.is_empty(),
        "no production sources found under {root:?}"
    );

    let mut offenders = Vec::new();
    for file in &files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        for (number, line) in text.lines().enumerate() {
            let upper = line.to_uppercase();
            // `cogneva_event_identity`/`cogneva_event_flat` 是不同的关系名：词尾要收住。
            let hits_table = upper.contains("COGNEVA_EVENT") && !upper.contains("COGNEVA_EVENT_");
            if hits_table
                && (upper.contains("DELETE FROM COGNEVA_EVENT")
                    || upper.contains("TRUNCATE COGNEVA_EVENT"))
            {
                offenders.push(format!("{}:{}", file.display(), number + 1));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "production code deletes facts by time (archive the month instead): {offenders:#?}"
    );
}
