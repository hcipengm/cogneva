//! 渲染器的交付流：把本次交付要 apply 的对象打到 stdout。
//!
//! 这个入口只做一件事——把**投递端已经读到的值**交给渲染器，再把渲染器给出的
//! 多文档 YAML 原样打印。调用方（bootstrap 的 apply 路径、部署器的清单包组装）
//! 把它接到 `kubectl apply --server-side -f -`，于是「组装的是哪一份」与「apply
//! 的是哪一份」是同一个值的两次读，而不是两个读者各读一份文件。
//!
//! 输入全是读数，经环境变量传入（投递进程读到的现场，不是配置文件）：
//!
//! - `COGNEVA_READY_SERVERS`：就绪且带 `cogneva.site=server` 的节点数。多站
//!   profile 下没有读数（0/缺席）时渲染器拒绝——那是测量失败，不是一台副本。
//! - `COGNEVA_PROFILE`：`single` | `multi` | `standard`，由投递端从发行版与节点
//!   集合推导。
//! - `COGNEVA_IMAGE`：本次交付的镜像引用；渲染器里的运行侧车（卷走查）与平台
//!   同 rev。
//! - `COGNEVA_NAMESPACE`：目标命名空间（默认 `cogneva`）。
//! - `COGNEVA_GATEWAY_MAX_REPLICAS`：容量读数给出的请求面副本上限（默认 1：
//!   没有读数时的下限，不是拍出来的扩容目标）。
//!
//! 失败一律非零退出并说明是哪一项输入不成立：让一条投递停住，而不是打印半份
//! 对象让 apply 去做它没打算做的拓扑变更。

use crate::render::export::{render_export, ExportFormat};
use crate::render::{
    ContainerResources, Inputs, LargestLimitSource, LimitRangeInputs, Profile, RenderError,
    TopologyReadings,
};
use std::io::Write;

fn profile_from_env() -> Result<Profile, String> {
    match std::env::var("COGNEVA_PROFILE").as_deref() {
        Ok("single") => Ok(Profile::Single),
        Ok("multi") => Ok(Profile::Multi),
        Ok("standard") => Ok(Profile::Standard),
        Ok(other) => Err(format!(
            "COGNEVA_PROFILE={other} 不认识（single | multi | standard）"
        )),
        Err(_) => Err("COGNEVA_PROFILE 缺席：投递端必须说明它推导出的部署形态".into()),
    }
}

fn number_from_env(name: &str, default: usize) -> Result<usize, String> {
    match std::env::var(name) {
        Ok(raw) => raw
            .trim()
            .parse::<usize>()
            .map_err(|_| format!("{name}={raw} 不是非负整数")),
        Err(_) => Ok(default),
    }
}

fn text_required(name: &str) -> Result<String, String> {
    match std::env::var(name) {
        Ok(raw) if !raw.trim().is_empty() => Ok(raw.trim().to_string()),
        _ => Err(format!(
            "{name} 缺席：准入层的默认/最小格是容量律读数与约定值，渲染器不落一个猜的数"
        )),
    }
}

fn text_optional(name: &str) -> String {
    std::env::var(name)
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

fn option_u64_from_env(name: &str) -> Result<Option<u64>, String> {
    match std::env::var(name) {
        Ok(raw) if !raw.trim().is_empty() => raw
            .trim()
            .parse::<u64>()
            .map(Some)
            .map_err(|_| format!("{name}={raw} 不是非负整数")),
        _ => Ok(None),
    }
}

fn limit_range_from_env() -> Result<LimitRangeInputs, String> {
    let source_raw = text_optional("COGNEVA_LARGEST_LIMIT_SOURCE");
    let largest_source = LargestLimitSource::parse(&source_raw).ok_or_else(|| {
        format!("COGNEVA_LARGEST_LIMIT_SOURCE={source_raw} 不认识（published | live | unmeasured）")
    })?;
    let largest_cpu_milli = option_u64_from_env("COGNEVA_LARGEST_LIMIT_CPU_MILLI")?;
    let largest_memory_bytes = option_u64_from_env("COGNEVA_LARGEST_LIMIT_MEMORY_BYTES")?;
    let measured = matches!(
        largest_source,
        LargestLimitSource::Published | LargestLimitSource::Live
    );
    if measured && (largest_cpu_milli.is_none() || largest_memory_bytes.is_none()) {
        return Err("COGNEVA_LARGEST_LIMIT_SOURCE 说已量到，但 COGNEVA_LARGEST_LIMIT_CPU_MILLI/MEMORY_BYTES 缺一：量不到与量到 0 是两件事".into());
    }
    if !measured && (largest_cpu_milli.is_some() || largest_memory_bytes.is_some()) {
        return Err("给了 largest-limit 读数数值，但 COGNEVA_LARGEST_LIMIT_SOURCE 不是 published/live——来源必须写清".into());
    }
    Ok(LimitRangeInputs {
        default_cpu: text_required("COGNEVA_DEFAULT_CPU")?,
        default_memory: text_required("COGNEVA_DEFAULT_MEMORY")?,
        request_cpu: text_optional("COGNEVA_DEFAULT_REQUEST_CPU"),
        request_memory: text_optional("COGNEVA_DEFAULT_REQUEST_MEMORY"),
        min_cpu: text_required("COGNEVA_MIN_CPU")?,
        min_memory: text_required("COGNEVA_MIN_MEMORY")?,
        pvc_default_storage: text_required("COGNEVA_PVC_DEFAULT_STORAGE")?,
        pvc_max_storage: text_required("COGNEVA_PVC_MAX_STORAGE")?,
        pvc_min_storage: text_required("COGNEVA_PVC_MIN_STORAGE")?,
        largest_cpu_milli,
        largest_memory_bytes,
        largest_source,
    })
}

fn workload_resources_from_env(
) -> Result<std::collections::BTreeMap<String, ContainerResources>, String> {
    let raw = std::env::var("COGNEVA_WORKLOAD_RESOURCES_JSON").map_err(|_| {
        "COGNEVA_WORKLOAD_RESOURCES_JSON 缺席：每负载容器的 requests/limits 是活声明读数，渲染器不写死常量".to_string()
    })?;
    #[derive(serde::Deserialize)]
    struct Rec {
        #[serde(default)]
        requests_cpu: String,
        #[serde(default)]
        requests_memory: String,
        #[serde(default)]
        limits_cpu: String,
        #[serde(default)]
        limits_memory: String,
    }
    let map: std::collections::BTreeMap<String, Rec> = serde_json::from_str(&raw)
        .map_err(|e| format!("COGNEVA_WORKLOAD_RESOURCES_JSON 读不懂：{e}"))?;
    Ok(map
        .into_iter()
        .map(|(k, r)| {
            (
                k,
                ContainerResources {
                    requests_cpu: r.requests_cpu,
                    requests_memory: r.requests_memory,
                    limits_cpu: r.limits_cpu,
                    limits_memory: r.limits_memory,
                },
            )
        })
        .collect())
}

fn load_text_env(inline: &str, file: &str) -> Result<String, String> {
    if let Ok(v) = std::env::var(inline) {
        if !v.trim().is_empty() {
            return Ok(v);
        }
    }
    if let Ok(p) = std::env::var(file) {
        if !p.trim().is_empty() {
            return std::fs::read_to_string(p.trim()).map_err(|e| format!("{file}={p}: {e}"));
        }
    }
    Err(format!(
        "{inline}/{file} 缺席：ConfigMap 的内容是交付输入，渲染器不内嵌一份副本"
    ))
}

fn config_from_env() -> Result<crate::render::configmaps::ConfigInputs, String> {
    let cogneva_json = load_text_env("COGNEVA_CONFIG_JSON", "COGNEVA_CONFIG_JSON_FILE")?;
    let prompts_raw = load_text_env("COGNEVA_PROMPTS_JSON", "COGNEVA_PROMPTS_JSON_FILE")?;
    let prompts: std::collections::BTreeMap<String, String> = serde_json::from_str(&prompts_raw)
        .map_err(|e| {
            format!("COGNEVA_PROMPTS_JSON 读不懂（想要的是一份名称到正文的 JSON 对象）：{e}")
        })?;
    let evolution_config = load_text_env(
        "COGNEVA_EVOLUTION_CONFIG_JSON",
        "COGNEVA_EVOLUTION_CONFIG_JSON_FILE",
    )?;
    Ok(crate::render::configmaps::ConfigInputs {
        cogneva_json,
        prompts,
        evolution_config,
        db_role_bootstrap: text_optional("COGNEVA_DB_ROLE_BOOTSTRAP_JSON"),
        registry_sites: text_optional("COGNEVA_REGISTRY_SITES_JSON"),
    })
}

fn raw_mode_from_env() -> bool {
    matches!(
        std::env::var("COGNEVA_RENDER_RAW").as_deref(),
        Ok("1") | Ok("true")
    )
}

fn inputs_from_env() -> Result<Inputs, String> {
    let raw = raw_mode_from_env();
    let image = std::env::var(cog_core::env::DELIVERY_IMAGE)
        .map_err(|_| "COGNEVA_IMAGE 缺席：交付的镜像引用是读数，不能由渲染器猜".to_string())?;
    if image.trim().is_empty() {
        return Err("COGNEVA_IMAGE 为空".into());
    }
    Ok(Inputs {
        namespace: cog_core::topology::namespace(),
        profile: profile_from_env()?,
        ready_servers: number_from_env("COGNEVA_READY_SERVERS", 0)?,
        image,
        secrets_create: false,
        gateway_max_replicas: number_from_env("COGNEVA_GATEWAY_MAX_REPLICAS", 1)? as u32,
        security_gateway_max_replicas: number_from_env("COGNEVA_SECURITY_GATEWAY_MAX_REPLICAS", 1)?
            as u32,
        limit_range: if raw {
            LimitRangeInputs::default()
        } else {
            limit_range_from_env()?
        },
        workload_resources: workload_resources_from_env()?,
        topology: TopologyReadings {
            total_nodes: number_from_env("COGNEVA_TOTAL_NODES", 0)?,
            cluster_disk_capacity_bytes: std::env::var("COGNEVA_CLUSTER_DISK_CAPACITY_BYTES")
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
                .unwrap_or(0),
        },
        config: config_from_env()?,
        raw,
    })
}

/// `--name=value` 或 `--name value`，只看子命令之后的参数。
fn arg_value(args: &[String], name: &str) -> Option<String> {
    let start = args.iter().position(|a| a == "render-manifests")? + 1;
    let rest = &args[start..];
    let mut index = 0;
    while index < rest.len() {
        let arg = &rest[index];
        if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
            return Some(value.to_string());
        }
        if arg == name {
            return rest.get(index + 1).cloned();
        }
        index += 1;
    }
    None
}

/// Whether a bare flag appears after the subcommand (`--flag` or `--flag=...`).
fn has_flag(args: &[String], name: &str) -> bool {
    let Some(start) = args.iter().position(|a| a == "render-manifests") else {
        return false;
    };
    args[start + 1..]
        .iter()
        .any(|a| a == name || a.starts_with(&format!("{name}=")))
}

pub async fn run_from_env() -> Result<(), Box<dyn std::error::Error>> {
    run_with(&mut std::io::stdout().lock()).await
}

/// The command with an explicit destination: the production path passes stdout,
/// the test passes a buffer and asserts the bytes are the stream and nothing
/// else. stdout is data here; every log line goes to stderr (the binary's
/// starting line already does).
pub(crate) async fn run_with<W: Write>(out: &mut W) -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    run_with_args(&args, out).await
}

pub(crate) async fn run_with_args<W: Write>(
    args: &[String],
    out: &mut W,
) -> Result<(), Box<dyn std::error::Error>> {
    if has_flag(args, "--list-profiles") {
        for profile in Profile::ALL {
            writeln!(out, "{}", profile.dir_name())?;
        }
        return Ok(());
    }
    let inputs = inputs_from_env().map_err(|message| -> Box<dyn std::error::Error> {
        Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            message,
        ))
    })?;
    let raw = arg_value(args, "--format").unwrap_or_else(|| "yaml".to_string());
    let format = ExportFormat::parse(&raw).ok_or_else(|| -> Box<dyn std::error::Error> {
        Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("--format={raw} 不认识（yaml | helm-chart）"),
        ))
    })?;
    tracing::debug!(
        profile = ?inputs.profile,
        ready_servers = inputs.ready_servers,
        gateway_max_replicas = inputs.gateway_max_replicas,
        format = %raw,
        "rendering the delivery stream"
    );
    // `main` prints an error with its Debug form, so a bare `UnmeasuredServers`
    // would tell an operator nothing about which input held the delivery. The
    // refusal names the reading, the way the other input checks do.
    let export = render_export(&inputs, format).map_err(|error| -> Box<dyn std::error::Error> {
        match error {
            RenderError::UnmeasuredServers => Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "COGNEVA_READY_SERVERS=0：ready_servers 是测量失败，不是一台副本；多站交付拒绝渲染",
            )),
            other => Box::new(other),
        }
    })?;
    match format {
        // 清单流：交给 `kubectl apply --server-side -f -`。
        ExportFormat::Yaml => {
            let stream = export
                .files()
                .into_iter()
                .next()
                .map(|f| f.contents)
                .unwrap_or_default();
            // stdout 是一条管道：一次写完整份流，不按行 flush，免得下游 apply 读到半份。
            out.write_all(stream.as_bytes())?;
            out.flush()?;
            Ok(())
        }
        // 导出面：标准 chart 目录，供交付引擎消费。生成物不落仓，落点由 --out 指定。
        ExportFormat::HelmChart => {
            let dir = arg_value(args, "--out").ok_or_else(|| -> Box<dyn std::error::Error> {
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "helm-chart 导出需要 --out <目录>",
                ))
            })?;
            let root = std::path::Path::new(&dir);
            if root.exists() {
                std::fs::remove_dir_all(root)?;
            }
            for file in export.files() {
                let target = root.join(&file.path);
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&target, file.contents)?;
            }
            println!("{dir}");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The delivery stream is the **only** thing on stdout. A consumer pipes it
    /// into `kubectl apply -f -`; one log line among the documents makes the
    /// whole apply fail to parse, so this is a contract, not cosmetics.
    #[tokio::test]
    async fn the_stream_is_the_only_thing_on_the_wire() {
        std::env::set_var("COGNEVA_PROFILE", "multi");
        std::env::set_var("COGNEVA_READY_SERVERS", "3");
        std::env::set_var("COGNEVA_IMAGE", "localhost:30500/cogneva:rev-under-test");
        std::env::set_var("COGNEVA_DEFAULT_CPU", "1437m");
        std::env::set_var("COGNEVA_DEFAULT_MEMORY", "2669Mi");
        std::env::set_var("COGNEVA_MIN_CPU", "10m");
        std::env::set_var("COGNEVA_MIN_MEMORY", "16Mi");
        std::env::set_var("COGNEVA_PVC_DEFAULT_STORAGE", "1Gi");
        std::env::set_var("COGNEVA_PVC_MAX_STORAGE", "935Gi");
        std::env::set_var("COGNEVA_PVC_MIN_STORAGE", "1Gi");
        std::env::set_var("COGNEVA_LARGEST_LIMIT_CPU_MILLI", "8000");
        std::env::set_var("COGNEVA_LARGEST_LIMIT_MEMORY_BYTES", "17179869184");
        std::env::set_var("COGNEVA_LARGEST_LIMIT_SOURCE", "live");
        std::env::set_var(
            "COGNEVA_WORKLOAD_RESOURCES_JSON",
            r#"{"cogneva":{"requests_cpu":"230m","requests_memory":"1104Mi","limits_cpu":"4","limits_memory":"12Gi"},"cogneva-edge":{"requests_cpu":"500m","requests_memory":"512Mi","limits_cpu":"2","limits_memory":"3Gi"},"cogneva-evolution":{"requests_cpu":"2050m","requests_memory":"3408Mi","limits_cpu":"8","limits_memory":"16Gi"},"cogneva-security-gateway":{"requests_cpu":"10m","requests_memory":"32Mi","limits_cpu":"500m","limits_memory":"512Mi"},"cogneva-sandbox-executor":{"requests_cpu":"50m","requests_memory":"144Mi","limits_cpu":"4","limits_memory":"8Gi"}}"#,
        );
        std::env::set_var(
            "COGNEVA_CONFIG_JSON",
            r#"{"app":{"name":"cogneva","log_level":"info","data_dir":"/var/lib/cogneva-data","app_dir":"/opt/cogneva"},"providers":{"db":{"provider":"mysql"},"pg":{"provider":"postgres"},"media":{"provider":"local-sfu"},"storage":{"provider":"seaweedfs"}},"dag_executor":{"workspace_id":"default","consumer_group":"cogneva"}}"#,
        );
        std::env::set_var("COGNEVA_PROMPTS_JSON", r#"{"default.yaml":"prompts"}"#);
        std::env::set_var(
            "COGNEVA_EVOLUTION_CONFIG_JSON",
            r#"{"COGNEVA_SELF_EVOLUTION_EXECUTOR_ENABLED":"true"}"#,
        );
        std::env::set_var(
            "COGNEVA_REGISTRY_SITES_JSON",
            r#"{"writerSite":"server","siteLabel":"cogneva.io/site","mirrorHost":"localhost:30500","server":"http://127.0.0.1:30500"}"#,
        );
        let mut out = Vec::new();
        let result = run_with(&mut out).await;
        std::env::remove_var("COGNEVA_PROFILE");
        std::env::remove_var("COGNEVA_READY_SERVERS");
        std::env::remove_var("COGNEVA_IMAGE");
        for name in [
            "COGNEVA_DEFAULT_CPU",
            "COGNEVA_DEFAULT_MEMORY",
            "COGNEVA_MIN_CPU",
            "COGNEVA_MIN_MEMORY",
            "COGNEVA_PVC_DEFAULT_STORAGE",
            "COGNEVA_PVC_MAX_STORAGE",
            "COGNEVA_PVC_MIN_STORAGE",
            "COGNEVA_LARGEST_LIMIT_CPU_MILLI",
            "COGNEVA_LARGEST_LIMIT_MEMORY_BYTES",
            "COGNEVA_LARGEST_LIMIT_SOURCE",
            "COGNEVA_WORKLOAD_RESOURCES_JSON",
            "COGNEVA_CONFIG_JSON",
            "COGNEVA_PROMPTS_JSON",
            "COGNEVA_EVOLUTION_CONFIG_JSON",
            "COGNEVA_REGISTRY_SITES_JSON",
        ] {
            std::env::remove_var(name);
        }
        result.expect("render");

        let text = String::from_utf8(out).expect("utf-8 stream");
        assert!(
            text.starts_with("apiVersion:"),
            "the stream must begin with an object, not a log line: {}",
            &text[..text.len().min(200)]
        );
        for line in text.lines() {
            assert!(
                !line.starts_with("cogneva starting"),
                "stdout carries the start line; logs belong on stderr: {line}"
            );
            // A tracing line begins with its timestamp; an object line never
            // does. (The substrings INFO/ERROR may legitimately appear inside
            // a rendered value, e.g. a log level env — that is data.)
            assert!(
                !(line.len() > 10
                    && line.as_bytes()[4] == b'-'
                    && line.as_bytes()[7] == b'-'
                    && line.contains('T')
                    && line.contains("level")),
                "stdout carries a tracing line: {line}"
            );
        }
        assert!(
            text.matches("kind:").count() >= 6,
            "the stream must carry the rendered objects"
        );
    }
    #[tokio::test]
    async fn list_profiles_prints_all_profiles_without_other_inputs() {
        let mut out = Vec::new();
        let args = vec![
            "cogneva".to_string(),
            "render-manifests".to_string(),
            "--list-profiles".to_string(),
        ];
        run_with_args(&args, &mut out).await.expect("list profiles");
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "k3s-single\nk3s-multi\nk8s-standard\n"
        );
    }
}
