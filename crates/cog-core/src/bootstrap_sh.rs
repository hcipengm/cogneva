// census-keep: shapes=file-destroys,discards — 删的是本次调用自建的临时脚本（只含内嵌 bootstrap.sh 副本），删后可从内嵌字节重建，不丢宿主或持久数据；由内嵌副本重建兜住
//! 元启动 `bootstrap.sh` 的唯一调用入口。
//!
//! 环境探测与“如何下载/用哪个源”只在 `bootstrap.sh` 实现一次；全树（引导器、
//! 部署器、网关、站点构建）都通过这里以 function-only 模式执行其中的函数，
//! 不在各自的 crate 里再写一份内嵌/临时文件/执行/清理。

/// 内嵌的元启动 shell 源码。编译期取仓根的 `bootstrap.sh`。
const BOOTSTRAP_SH: &str = include_str!("../../../bootstrap.sh");

/// 一次函数调用的结果。
#[derive(Debug, Clone)]
pub struct BootstrapShOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// 以 function-only 模式 `source bootstrap.sh` 并调用一个函数。
///
/// `args` 作为 `$2..` 传给该函数（`$1` 是临时脚本路径）。临时脚本用完即删，
/// 调用方不接触临时文件。
pub async fn run_function(function: &str, args: &[&str]) -> std::io::Result<BootstrapShOutput> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let script = std::env::temp_dir().join(format!(
        "cogneva-bootstrap-sh-{}-{seq}.sh",
        std::process::id()
    ));
    tokio::fs::write(&script, BOOTSTRAP_SH).await?;
    let mut command =
        format!("COGNEVA_BOOTSTRAP_SOURCE_ONLY=1 . \"$1\" >/dev/null 2>&1; {function}");
    for index in 0..args.len() {
        command.push_str(&format!(" \"${{{}}}\"", index + 2));
    }
    let output = tokio::process::Command::new("sh")
        .arg("-c")
        .arg(command)
        .arg("sh")
        .arg(&script)
        .args(args)
        .output()
        .await;
    if let Err(error) = tokio::fs::remove_file(&script).await {
        tracing::warn!(%error, path = %script.display(), "清理临时 bootstrap.sh 失败");
    }
    let output = output?;
    Ok(BootstrapShOutput {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 约定：函数名里不碰网络的纯函数可以直接调用，参数经 `$2..` 传进去。
    #[tokio::test]
    async fn calls_a_bootstrap_sh_function_and_forwards_arguments() {
        let out = run_function("meta_bootstrap_apt_mirror_candidates", &[])
            .await
            .expect("run bootstrap.sh function");
        assert!(out.success, "stderr: {}", out.stderr);
        assert_eq!(out.stdout.lines().count(), 4);
        assert!(
            out.stdout.lines().all(|line| line.starts_with("http://")),
            "apt 镜像测速必须走镜像内 apt 实际消费的 http 协议: {}",
            out.stdout
        );
    }
}
