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

fn parse_u32_value(name: &str, raw: &str) -> Result<u32, String> {
    raw.trim()
        .parse::<u32>()
        .map_err(|_| format!("{name}={raw} 不是 32 位非负整数"))
}

fn u32_from_env(name: &str, default: u32) -> Result<u32, String> {
    match std::env::var(name) {
        Ok(raw) => parse_u32_value(name, &raw),
        Err(_) => Ok(default),
    }
}

fn u64_from_env(name: &str, default: u64) -> Result<u64, String> {
    match std::env::var(name) {
        Ok(raw) => raw
            .trim()
            .parse::<u64>()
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
    let mut out = std::collections::BTreeMap::new();
    for (k, r) in map {
        let resources = ContainerResources {
            requests_cpu: r.requests_cpu.trim().to_string(),
            requests_memory: r.requests_memory.trim().to_string(),
            limits_cpu: r.limits_cpu.trim().to_string(),
            limits_memory: r.limits_memory.trim().to_string(),
        };
        validate_container_resources(&k, &resources)?;
        out.insert(k, resources);
    }
    Ok(out)
}

fn validate_container_resources(workload: &str, res: &ContainerResources) -> Result<(), String> {
    for (field, value) in [
        ("requests_cpu", &res.requests_cpu),
        ("requests_memory", &res.requests_memory),
        ("limits_cpu", &res.limits_cpu),
        ("limits_memory", &res.limits_memory),
    ] {
        if value.trim().is_empty() {
            return Err(format!(
                "COGNEVA_WORKLOAD_RESOURCES_JSON 的 {workload}.{field} 为空：资源声明是读数，不能写成空串"
            ));
        }
    }
    Ok(())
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
        gateway_max_replicas: u32_from_env("COGNEVA_GATEWAY_MAX_REPLICAS", 1)?,
        security_gateway_max_replicas: u32_from_env("COGNEVA_SECURITY_GATEWAY_MAX_REPLICAS", 1)?,
        limit_range: if raw {
            LimitRangeInputs::default()
        } else {
            limit_range_from_env()?
        },
        workload_resources: workload_resources_from_env()?,
        topology: TopologyReadings {
            total_nodes: number_from_env("COGNEVA_TOTAL_NODES", 0)?,
            cluster_disk_capacity_bytes: u64_from_env("COGNEVA_CLUSTER_DISK_CAPACITY_BYTES", 0)?,
            backup_rpo_seconds: u64_from_env(cog_core::env::BACKUP_RPO_SECONDS, 0)?,
        },
        config: config_from_env()?,
        raw,
    })
}

/// Render the delivery stream from the same render inputs the delivery path
/// used, for callers that ship the rendered manifests as a recoverable object
/// (the backup package). The backup Job carries the serialized [`Inputs`] in
/// `COGNEVA_RENDER_INPUTS_JSON` (base64 JSON); older callers fall back to the
/// environment. It stays the single renderer rather than a second template
/// path.
fn inputs_from_serialized(raw: &str) -> Result<Inputs, String> {
    use base64::Engine;
    let compact: String = raw.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(compact.as_bytes())
        .map_err(|e| format!("COGNEVA_RENDER_INPUTS_JSON 不是 base64：{e}"))?;
    serde_json::from_slice::<Inputs>(&bytes)
        .map_err(|e| format!("COGNEVA_RENDER_INPUTS_JSON 读不懂：{e}"))
}

/// The backup CronJob carries [`Inputs`] in an env var but leaves the large
/// `cogneva.json` document out of it: the pod mounts the `cogneva-json`
/// ConfigMap at `CONFIG_DIR/cogneva.json`. Refill it from that file (the
/// configured `CONFIG_PATH_ENV`, default `CONFIG_DIR/cogneva.json`) before
/// rendering, or the backup's rendered manifests would carry an empty config.
fn fill_carried_cogneva_json(inputs: &mut Inputs, path: &std::path::Path) -> Result<(), String> {
    if !inputs.config.cogneva_json.trim().is_empty() {
        return Ok(());
    }
    let body = std::fs::read_to_string(path)
        .map_err(|e| format!("读取挂载的配置文档 {} 失败：{e}", path.display()))?;
    if body.trim().is_empty() {
        return Err(format!("挂载的配置文档 {} 是空文件", path.display()));
    }
    inputs.config.cogneva_json = body;
    Ok(())
}

pub(crate) fn render_yaml_for_backup() -> Result<String, String> {
    let mut inputs = match std::env::var(crate::render::RENDER_INPUTS_JSON_ENV) {
        Ok(raw) if !raw.trim().is_empty() => inputs_from_serialized(&raw)?,
        _ => inputs_from_env()?,
    };
    fill_carried_cogneva_json(
        &mut inputs,
        std::path::Path::new(&cog_core::paths::config_file()),
    )?;
    crate::render::render_yaml(&inputs).map_err(|e| e.to_string())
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
    if has_flag(args, "--registry-sites-json") {
        out.write_all(crate::render::asset_defaults::registry_sites_json().as_bytes())?;
        out.flush()?;
        return Ok(());
    }
    if has_flag(args, "--declared-config-json") {
        out.write_all(crate::render::asset_defaults::DECLARED_CONFIG_JSON.as_bytes())?;
        out.flush()?;
        return Ok(());
    }
    if has_flag(args, "--prompts-json") {
        out.write_all(crate::render::asset_defaults::prompts_json().as_bytes())?;
        out.flush()?;
        return Ok(());
    }
    if has_flag(args, "--db-role-bootstrap-sh") {
        out.write_all(crate::render::db_role_bootstrap::SCRIPT.as_bytes())?;
        out.flush()?;
        return Ok(());
    }
    if let Some(profile) = arg_value(args, "--governance-enabled") {
        let found = Profile::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.dir_name() == profile)
            .ok_or_else(|| -> Box<dyn std::error::Error> {
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("未知 governance profile: {profile}"),
                ))
            })?;
        writeln!(
            out,
            "{}",
            if found.resources_governed() { "1" } else { "0" }
        )?;
        out.flush()?;
        return Ok(());
    }
    if let Some(profile) = arg_value(args, "--governance-values") {
        let text = crate::render::asset_defaults::governance_values(&profile).ok_or_else(
            || -> Box<dyn std::error::Error> {
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("未知 governance profile: {profile}"),
                ))
            },
        )?;
        out.write_all(text.as_bytes())?;
        out.flush()?;
        return Ok(());
    }
    if let Some(stem) = arg_value(args, "--evolution-config-json") {
        let text = crate::render::asset_defaults::evolution_config_json(&stem).ok_or_else(
            || -> Box<dyn std::error::Error> {
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("未知 evolution profile: {stem}"),
                ))
            },
        )?;
        out.write_all(text.as_bytes())?;
        out.flush()?;
        return Ok(());
    }
    if has_flag(args, "--observability") {
        let dir = arg_value(args, "--out").ok_or_else(|| -> Box<dyn std::error::Error> {
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "--observability 需要 --out <目录>",
            ))
        })?;
        let root = std::path::Path::new(&dir);
        crate::render::observability::write_all(root)?;
        writeln!(out, "{dir}")?;
        out.flush()?;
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

    #[test]
    fn workload_resources_refuse_empty_quantities() {
        let ok = ContainerResources {
            requests_cpu: "100m".into(),
            requests_memory: "64Mi".into(),
            limits_cpu: "1".into(),
            limits_memory: "1Gi".into(),
        };
        assert!(validate_container_resources("w", &ok).is_ok());
        let empty = ContainerResources {
            limits_memory: "  ".into(),
            ..ok
        };
        assert!(validate_container_resources("w", &empty).is_err());
    }

    #[test]
    fn replica_ceiling_readings_never_truncate_on_parse() {
        assert_eq!(parse_u32_value("X", " 7 ").unwrap(), 7);
        assert!(parse_u32_value("X", "4294967296").is_err());
        assert!(parse_u32_value("X", "1.5").is_err());
        assert!(parse_u32_value("X", "-1").is_err());
    }

    #[test]
    fn the_backup_inputs_round_trip_through_the_carried_encoding() {
        use base64::Engine;
        let inputs = crate::render::fixture_inputs_delivery(Profile::Multi);
        let bytes = serde_json::to_vec(&inputs).expect("serialize render inputs");
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        let wrapped = format!("  {encoded}\n");
        let decoded = inputs_from_serialized(&wrapped).expect("decode render inputs");
        let folded: String = encoded
            .as_bytes()
            .chunks(76)
            .map(|chunk| format!("{}\n", String::from_utf8_lossy(chunk)))
            .collect();
        assert_eq!(
            inputs_from_serialized(&folded)
                .expect("decode wrapped base64")
                .profile,
            inputs.profile
        );
        assert_eq!(decoded.profile, inputs.profile);
        assert_eq!(decoded.ready_servers, inputs.ready_servers);
        assert_eq!(decoded.namespace, inputs.namespace);
        assert_eq!(decoded.gateway_max_replicas, inputs.gateway_max_replicas);
        assert_eq!(decoded.secrets_create, inputs.secrets_create);
        assert_eq!(decoded.raw, inputs.raw);
        assert_eq!(decoded.image, inputs.image);
        assert_eq!(decoded.config.cogneva_json, inputs.config.cogneva_json);
        assert_eq!(
            decoded.config.db_role_bootstrap,
            inputs.config.db_role_bootstrap
        );
        assert_eq!(
            decoded.config.evolution_config,
            inputs.config.evolution_config
        );
        assert_eq!(decoded.config.registry_sites, inputs.config.registry_sites);
        assert_eq!(
            decoded.config.prompts.get("default.yaml"),
            inputs.config.prompts.get("default.yaml")
        );
        assert_eq!(decoded.config.prompts.len(), inputs.config.prompts.len());
        assert_eq!(
            decoded.topology.backup_rpo_seconds,
            inputs.topology.backup_rpo_seconds
        );
        assert_eq!(decoded.topology.total_nodes, inputs.topology.total_nodes);
        assert_eq!(
            decoded.topology.cluster_disk_capacity_bytes,
            inputs.topology.cluster_disk_capacity_bytes
        );
        assert_eq!(
            decoded.limit_range.default_cpu,
            inputs.limit_range.default_cpu
        );
        assert_eq!(
            decoded.limit_range.default_memory,
            inputs.limit_range.default_memory
        );
        assert_eq!(
            decoded.limit_range.largest_source,
            inputs.limit_range.largest_source
        );
        assert_eq!(
            decoded.limit_range.largest_cpu_milli,
            inputs.limit_range.largest_cpu_milli
        );
        assert_eq!(
            decoded.limit_range.largest_memory_bytes,
            inputs.limit_range.largest_memory_bytes
        );
        assert_eq!(decoded.limit_range.min_cpu, inputs.limit_range.min_cpu);
        assert_eq!(
            decoded.limit_range.min_memory,
            inputs.limit_range.min_memory
        );
        assert_eq!(
            decoded.limit_range.request_cpu,
            inputs.limit_range.request_cpu
        );
        assert_eq!(
            decoded.limit_range.request_memory,
            inputs.limit_range.request_memory
        );
        assert_eq!(
            decoded.limit_range.pvc_default_storage,
            inputs.limit_range.pvc_default_storage
        );
        assert_eq!(
            decoded.limit_range.pvc_min_storage,
            inputs.limit_range.pvc_min_storage
        );
        assert_eq!(
            decoded.limit_range.pvc_max_storage,
            inputs.limit_range.pvc_max_storage
        );
        assert_eq!(
            decoded.workload_resources.len(),
            inputs.workload_resources.len()
        );
        assert_eq!(
            decoded.workload_resources["cogneva"].limits_memory,
            inputs.workload_resources["cogneva"].limits_memory
        );
        assert_eq!(
            decoded.workload_resources["cogneva"].requests_cpu,
            inputs.workload_resources["cogneva"].requests_cpu
        );
        assert_eq!(
            decoded.workload_resources["cogneva"].limits_cpu,
            inputs.workload_resources["cogneva"].limits_cpu
        );
        assert_eq!(
            decoded.workload_resources["cogneva-sandbox-executor"].limits_cpu,
            inputs.workload_resources["cogneva-sandbox-executor"].limits_cpu
        );
        assert!(inputs_from_serialized("not base64!!").is_err());
        assert!(inputs_from_serialized("   ").is_err());
        let garbage = base64::engine::general_purpose::STANDARD.encode(b"not json");
        assert!(inputs_from_serialized(&garbage).is_err());
    }

    #[test]
    fn backup_refills_cogneva_json_from_the_mounted_config_file() {
        let mut inputs = crate::render::fixture_inputs_delivery(Profile::Multi);
        let expected = inputs.config.cogneva_json.clone();
        inputs.config.cogneva_json.clear();
        let path =
            std::env::temp_dir().join(format!("cogneva-backup-config-{}.json", std::process::id()));
        std::fs::write(&path, &expected).unwrap();
        fill_carried_cogneva_json(&mut inputs, &path).expect("refill from file");
        let _ = std::fs::remove_file(&path);
        assert_eq!(inputs.config.cogneva_json, expected);
        // A carried value that is already present is not overwritten by the file.
        let mut full = crate::render::fixture_inputs_delivery(Profile::Multi);
        let before = full.config.cogneva_json.clone();
        fill_carried_cogneva_json(&mut full, std::path::Path::new("/nonexistent"))
            .expect("non-empty config needs no file");
        assert_eq!(full.config.cogneva_json, before);
    }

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
        std::env::set_var(
            "COGNEVA_DB_ROLE_BOOTSTRAP_JSON",
            r##"{"db-role-bootstrap.sh":"#!/bin/sh"}"##,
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
            "COGNEVA_DB_ROLE_BOOTSTRAP_JSON",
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
    async fn governance_enabled_tells_the_profile_projector_whether_admission_layer_exists() {
        for (profile, want) in [
            ("k3s-single", "1\n"),
            ("k3s-multi", "1\n"),
            ("k8s-standard", "0\n"),
        ] {
            let mut out = Vec::new();
            let args = vec![
                "cogneva".to_string(),
                "render-manifests".to_string(),
                "--governance-enabled".to_string(),
                profile.to_string(),
            ];
            run_with_args(&args, &mut out)
                .await
                .expect("governance enabled");
            assert_eq!(String::from_utf8(out).unwrap(), want, "{profile}");
        }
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
