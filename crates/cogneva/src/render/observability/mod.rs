//! 观测栈交付资产：typed renderer 的观测栈输出面。
//!
//! 仓库里不再保留手写的观测栈清单/values/夹具；唯一正本是这里的代码声明，
//! 读取端在读取/目标 rev 现场生成到不落仓的交付树：
//! - 部署清单与 Helm values 供安装脚本、收敛循环与部署消费；
//! - promtool 证明夹具与告警规则/清单一起由同一份代码输出，避免规则与证明分家。
//!
//! 生成入口：`cogneva render-manifests --observability --out <目录>`。

mod assets_governance;
mod assets_helm;
mod assets_images;
mod assets_manifests;
mod assets_monitoring;
mod assets_ops;
mod assets_patroni;
mod assets_root;
mod assets_runtime_pods;
mod assets_secrets;
mod assets_tests;

use std::io;
use std::path::{Path, PathBuf};

/// 一个观测栈生成文件：相对输出根的路径与完整字节。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObservabilityFile {
    pub path: &'static str,
    pub contents: &'static str,
}

fn all_files() -> impl Iterator<Item = &'static ObservabilityFile> {
    assets_root::FILES
        .iter()
        .chain(assets_runtime_pods::FILES.iter())
        .chain(assets_governance::FILES.iter())
        .chain(assets_helm::FILES.iter())
        .chain(assets_manifests::FILES.iter())
        .chain(assets_monitoring::FILES.iter())
        .chain(assets_ops::FILES.iter())
        .chain(assets_patroni::FILES.iter())
        .chain(assets_secrets::FILES.iter())
        .chain(assets_images::FILES.iter())
        .chain(assets_tests::FILES.iter())
}

/// 全部观测栈生成文件（相对路径 + 字节），顺序稳定（按组与路径排序）。
pub fn files() -> Vec<&'static ObservabilityFile> {
    all_files().collect()
}

/// 把一个观测栈文件按相对路径写到 `root` 下。
pub fn write_file(root: &Path, file: &ObservabilityFile) -> io::Result<PathBuf> {
    let path = root.join(file.path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, file.contents)?;
    Ok(path)
}

/// 把整棵观测栈交付树写到 `root`（调用方给空目录或新目录；这里只写不删，
/// 不把“清理旧输出”混进交付；读取端以 `.manifest` 为完整清单）。
pub fn write_all(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for file in all_files() {
        out.push(write_file(root, file)?);
    }
    Ok(out)
}

/// 只把 `path` 以 `prefix/` 开头的一组生成文件写到 `root`（供 bootstrap 等消费方
/// 按组落临时目录：只需要监控栈时不用生成整棵观测树）。
pub fn write_group(root: &Path, prefix: &str) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for file in all_files().filter(|file| file.path.starts_with(prefix)) {
        out.push(write_file(root, file)?);
    }
    Ok(out)
}
