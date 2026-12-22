//! `cogneva-sandbox-executor`: the zero-credential command/file execution face
//! shared by the gateway and the evolution worker (A45).
//!
//! One replica per lane-bearing StatefulSet member, each member owning its own
//! claim (`sandbox-data`), so a task's worktree never moves between pods. The
//! pod mounts no Secret and no ServiceAccount token; the only outward face is
//! its metrics/HTTP port. The init container seeds the bare repository from the
//! public mirrors in order, with git's own liveness bounds.

use super::configmaps::helm_labels;
use super::defaults::CLUSTER_TIMEZONE;
use super::network_policies::LOKI_PUSH_PORT;
use super::{Inputs, RenderError, PLACEMENT_LABEL};
use cog_core::claim_footprint::MOUNTS_ENV;
use cog_core::paths::APP_DIR;
use cog_core::topology::{
    CLUSTER_DOMAIN, COMPONENT_SANDBOX_EXECUTOR, ENV_CONFIGMAP, K8S_VERSION_LABEL, LABEL_COMPONENT,
    LABEL_NAME, LOGS_LABEL, SANDBOX_EGRESS_POLICY, SANDBOX_EXECUTOR, SANDBOX_PODS_SERVICE,
};
use serde_json::{json, Map, Value};

// cap: fixed — the executor's single outward port (metrics and HTTP), named by
// its Services, probes and the application's config document.
const SANDBOX_PORT: u16 = 9090;
// cap: fixed — the UID/GID the sandbox image runs as.
const SANDBOX_RUN_AS_USER: u64 = 1001;
// cap: fixed — the install seed for replicas; the queue loop owns the live
// count, and one is the structural floor below which the surface is off.
const SANDBOX_SEED_REPLICAS: usize = 1;
// cap: fixed — the per-replica claim declaration convention (same value the
// profile carries as the claim's seed).
const SANDBOX_STORAGE: &str = "5Gi";
// cap: fixed — Kubernetes scheduling convention: replicas may differ by at
// most this skew between sites; ScheduleAnyway keeps a single-site cluster
// schedulable.
const SANDBOX_TOPOLOGY_SKEW: i32 = 1;
// cap: fixed — the startup probe's five-attempt-per-budget practice: the
// budget is attempts × period; a slow but successful start owns its budget.
const SANDBOX_STARTUP_PERIOD_SECS: u32 = 5;
// cap: fixed — the startup probe's per-attempt answer window.
const SANDBOX_STARTUP_ANSWER_SECS: u32 = 5;
// cap: fixed — the startup attempt budget for the executor.
const SANDBOX_STARTUP_ATTEMPTS: u32 = 60;
// cap: fixed — the liveness probe's period.
const SANDBOX_LIVENESS_PERIOD_SECS: u32 = 20;
// cap: fixed — the liveness probe's per-attempt answer window.
const SANDBOX_LIVENESS_ANSWER_SECS: u32 = 10;
// cap: fixed — the liveness misses accepted before a restart.
const SANDBOX_LIVENESS_MISSES: u32 = 6;
// cap: fixed — the readiness probe's period.
const SANDBOX_READINESS_PERIOD_SECS: u32 = 10;
// cap: fixed — the readiness probe's per-attempt answer window.
const SANDBOX_READINESS_ANSWER_SECS: u32 = 10;
// cap: fixed — the readiness misses that take a pod out of the endpoints.
const SANDBOX_READINESS_MISSES: u32 = 6;
// cap: fixed — git's transport liveness convention shared by both seed
// containers: the TCP connect wait.
const SEED_CONNECT_SECS: u16 = 15;
// cap: fixed — git's transport liveness convention: throughput below this
// rate for the low-speed window means the transfer is dead.
const SEED_LOW_SPEED_BYTES_PER_SEC: u16 = 1000;
// cap: fixed — git's transport liveness window paired with the throughput
// floor; there is no wall-clock cap on a transfer that is still advancing.
const SEED_LOW_SPEED_SECS: u16 = 20;
// cap: fixed — the published mirrors in preference order; reachability is
// asymmetric per host, so the first answering one wins.
const SEED_URLS: [&str; 2] = [
    "https://github.com/hcipengm/cogneva.git",
    "https://gitee.com/hcipengm/cogneva.git",
];

const SANDBOX_ROOT: &str = cog_core::app_path_literal!("sandbox");
const SANDBOX_WORKSPACES_ROOT: &str = cog_core::app_path_literal!("sandbox", "workspaces");
const SANDBOX_TARGET_DIR: &str = cog_core::app_path_literal!("sandbox", "src", "target");
const SANDBOX_CARGO_HOME: &str = cog_core::app_path_literal!("sandbox", "cargo-home");
const SANDBOX_BARE_REPO: &str = cog_core::app_path_literal!("sandbox", "repo.git");

fn loki_endpoint() -> String {
    format!("http://loki.monitoring.{CLUSTER_DOMAIN}:{LOKI_PUSH_PORT}")
}
const CLAIM_NAME: &str = "sandbox-data";

fn env(name: &str, value: &str) -> Value {
    json!({"name": name, "value": value})
}

fn field_env(name: &str) -> Value {
    json!({"name": name, "valueFrom": {"fieldRef": {"fieldPath": "metadata.name"}}})
}

fn seed_script() -> String {
    let mirrors = SEED_URLS.join(",");
    format!(
        r##"set -e
root={sandbox_root}
mkdir -p "$root/workspaces" "$root/src/target" "$root/repo.git" "$root/cargo-home"
# CARGO_HOME 换到卷上之后，镜像里那份 sparse 镜像配置不会自动跟过来，
# 缺了它 cargo 直连 crates.io；一次性把镜像内配置带到卷上。
if [ ! -f "$root/cargo-home/config.toml" ] && [ -f /usr/local/cargo/config.toml ]; then
  cp /usr/local/cargo/config.toml "$root/cargo-home/config.toml"
fi
# 所有镜像并行探测，第一个可达的胜出：可达性按主机不对称（实测本集群
# github 间歇黑洞、gitee 秒级应答），顺序退避会把黑洞主机的连接超时
# 整段等完才轮到下一个镜像。探测失败的进程在胜出后立即收掉。
mirrors="{mirrors}"
pick_mirror() {{
  pick_tmp="/tmp/seed-pick.$$"
  rm -rf "$pick_tmp"; mkdir -p "$pick_tmp"
  pick_index=0
  for pick_m in $(echo "$mirrors" | tr ',' ' '); do
    pick_index=$((pick_index + 1))
    (
      if git -c http.connectTimeout={connect_secs} -c http.lowSpeedLimit={low_speed_bytes} -c http.lowSpeedTime={low_speed_secs} ls-remote --heads "$pick_m" main >/dev/null 2>&1; then
        printf '%s\n' "$pick_m" > "$pick_tmp/ok"
        exit 0
      fi
      exit 1
    ) &
    printf '%s\n' "$!" > "$pick_tmp/pid.$pick_index"
  done
  pick_remaining=$pick_index
  pick_winner=""
  while [ "$pick_remaining" -gt 0 ]; do
    if wait -n; then
      if [ -s "$pick_tmp/ok" ]; then
        pick_winner="$(cat "$pick_tmp/ok")"
        for pick_pidfile in "$pick_tmp"/pid.*; do
          [ -f "$pick_pidfile" ] || continue
          kill "$(cat "$pick_pidfile")" 2>/dev/null || true
        done
        wait 2>/dev/null || true
        break
      fi
    fi
    pick_remaining=$((pick_remaining - 1))
  done
  rm -rf "$pick_tmp"
  printf '%s' "$pick_winner"
}}
pick_winner="$(pick_mirror)"
if [ ! -f "$root/repo.git/HEAD" ]; then
  # 种子失败不阻塞启动：主进程见裸仓缺失即回落无工作树模式，
  # 下次重启 init 再试，离线集群不会因此永久卡在 Init 阶段。
  # 这里的界全是「网络还在不在动」：`http.connectTimeout` 管镜像
  # 根本不答，`http.lowSpeedLimit/lowSpeedTime` 管传输速率掉到
  # `workspaceFetch.lowSpeedLimitBytesPerSec` 以下、并一直持续到
  # `workspaceFetch.lowSpeedSecs`。没有一道按「跑了多久」收尾的钟——
  # 实测一次 fetch 在很慢但仍在推进的链路上一度跑到十四分钟，按挂钟
  # 砍掉它只是把已经传过的字节作废、下一轮从零再来。真死的传输由 git
  # 自己那两条界判。
  for m in $pick_winner $(echo "$mirrors" | tr ',' ' '); do
    echo "sandbox volume empty; seeding bare repo from $m ..."
    rc=0
    git -c http.connectTimeout={connect_secs} -c http.lowSpeedLimit={low_speed_bytes} -c http.lowSpeedTime={low_speed_secs} clone --bare "$m" /tmp/seed.git || rc=$?
    if [ "$rc" = 0 ]; then
      cp -a /tmp/seed.git/. "$root/repo.git/"
      rm -rf /tmp/seed.git
      break
    fi
    echo "WARN: sandbox bare repo seed from $m failed (rc=$rc)"
    rm -rf /tmp/seed.git
  done
  [ -f "$root/repo.git/HEAD" ] || echo "WARN: sandbox bare repo seed failed on every mirror (no mirror answered); executor starts without per-task worktrees"
fi
if [ -f "$root/repo.git/HEAD" ]; then
  for m in $pick_winner $(echo "$mirrors" | tr ',' ' '); do
    git --git-dir="$root/repo.git" remote remove upstream 2>/dev/null || true
    git --git-dir="$root/repo.git" remote add upstream "$m"
    # +main:main advances the local main that task worktrees are cut
    # from; a plain fetch would only update remote-tracking refs.
    rc=0
    git --git-dir="$root/repo.git" -c http.connectTimeout={connect_secs} -c http.lowSpeedLimit={low_speed_bytes} -c http.lowSpeedTime={low_speed_secs} fetch upstream --tags --force '+main:main' || rc=$?
    if [ "$rc" = 0 ]; then
      break
    fi
    echo "WARN: sandbox seed fetch from $m failed (rc=$rc); trying the next mirror"
  done
  git --git-dir="$root/repo.git" worktree prune || true
fi
"##,
        mirrors = mirrors,
        sandbox_root = SANDBOX_ROOT,
        connect_secs = SEED_CONNECT_SECS,
        low_speed_bytes = SEED_LOW_SPEED_BYTES_PER_SEC,
        low_speed_secs = SEED_LOW_SPEED_SECS,
    )
}

fn probe(path: &str, attempts: u32, period: u32, answer: u32) -> Value {
    json!({
        "httpGet": {"path": path, "port": "executor"},
        "failureThreshold": attempts,
        "periodSeconds": period,
        "timeoutSeconds": answer,
    })
}

fn config_checksum(inputs: &Inputs) -> Result<String, RenderError> {
    super::configmaps::config_checksum(inputs)
}

fn resources(inputs: &Inputs) -> Result<Value, RenderError> {
    let res = inputs
        .workload_resources
        .get(SANDBOX_EXECUTOR)
        .ok_or_else(|| {
            RenderError::Config(format!(
                "workload resources reading missing for {SANDBOX_EXECUTOR}: the renderer writes the live declaration, not a constant"
            ))
        })?;
    for (field, value) in [
        ("requests_cpu", &res.requests_cpu),
        ("requests_memory", &res.requests_memory),
        ("limits_cpu", &res.limits_cpu),
        ("limits_memory", &res.limits_memory),
    ] {
        if value.trim().is_empty() {
            return Err(RenderError::Config(format!(
                "workload resources reading for {SANDBOX_EXECUTOR} has an empty {field}"
            )));
        }
    }
    Ok(json!({
        "requests": {"cpu": res.requests_cpu.trim(), "memory": res.requests_memory.trim()},
        "limits": {"cpu": res.limits_cpu.trim(), "memory": res.limits_memory.trim()},
    }))
}

fn selector_labels() -> Value {
    let mut m = Map::new();
    m.insert(LABEL_NAME.to_string(), Value::String("cogneva".into()));
    m.insert(
        LABEL_COMPONENT.to_string(),
        Value::String(COMPONENT_SANDBOX_EXECUTOR.into()),
    );
    Value::Object(m)
}

fn template_labels() -> Value {
    let mut m = match selector_labels() {
        Value::Object(m) => m,
        _ => unreachable!(),
    };
    m.insert(LOGS_LABEL.to_string(), Value::String("self".into()));
    m.insert(
        K8S_VERSION_LABEL.to_string(),
        Value::String(env!("CARGO_PKG_VERSION").into()),
    );
    Value::Object(m)
}

fn stateful_set(inputs: &Inputs, checksum: String) -> Result<Value, RenderError> {
    let labels = helm_labels(COMPONENT_SANDBOX_EXECUTOR);
    let selector = selector_labels();
    let template_labels = template_labels();
    let claim = json!({
        "name": CLAIM_NAME,
        "mountPath": SANDBOX_ROOT,
    });
    let volumes = vec![claim.clone()];
    let init = json!({
        "name": "seed-sandbox",
        "image": inputs.image,
        "imagePullPolicy": "Always",
        "command": ["bash", "-c", seed_script()],
        "volumeMounts": volumes,
    });
    let mirror_list = SEED_URLS.join(",");
    let main_env = vec![
        env("TZ", CLUSTER_TIMEZONE),
        env(cog_core::env::LOKI_ENABLED_ENV, "true"),
        env(cog_core::env::LOKI_ENDPOINT_ENV, &loki_endpoint()),
        env(cog_core::env::LLM_ORIGIN, "sandbox"),
        env("SANDBOX_EXECUTOR_PORT", &SANDBOX_PORT.to_string()),
        field_env("POD_NAME"),
        env("SANDBOX_EGRESS_POLICY", SANDBOX_EGRESS_POLICY),
        env("SANDBOX_WORKSPACES_ROOT", SANDBOX_WORKSPACES_ROOT),
        env("SANDBOX_BARE_REPO", SANDBOX_BARE_REPO),
        env("CARGO_TARGET_DIR", SANDBOX_TARGET_DIR),
        env("CARGO_HOME", SANDBOX_CARGO_HOME),
        env("SANDBOX_REPO_SEED_URLS", &mirror_list),
        env(
            "SANDBOX_VOLUME_CLAIM",
            &format!("{CLAIM_NAME}-$(POD_NAME)={SANDBOX_STORAGE}"),
        ),
        env(
            MOUNTS_ENV,
            &format!("{CLAIM_NAME}-$(POD_NAME)={SANDBOX_ROOT}\n"),
        ),
    ];
    let main = json!({
        "name": COMPONENT_SANDBOX_EXECUTOR,
        "image": inputs.image,
        "imagePullPolicy": "Always",
        "command": [format!("{APP_DIR}/cogneva")],
        "args": [COMPONENT_SANDBOX_EXECUTOR],
        "ports": [{
            "name": "executor",
            "containerPort": SANDBOX_PORT,
            "protocol": "TCP",
        }],
        "envFrom": [{"configMapRef": {"name": ENV_CONFIGMAP}}],
        "env": main_env,
        "startupProbe": probe(
            "/health/live",
            SANDBOX_STARTUP_ATTEMPTS,
            SANDBOX_STARTUP_PERIOD_SECS,
            SANDBOX_STARTUP_ANSWER_SECS,
        ),
        "livenessProbe": probe(
            "/health/live",
            SANDBOX_LIVENESS_MISSES,
            SANDBOX_LIVENESS_PERIOD_SECS,
            SANDBOX_LIVENESS_ANSWER_SECS,
        ),
        "readinessProbe": probe(
            "/health/ready",
            SANDBOX_READINESS_MISSES,
            SANDBOX_READINESS_PERIOD_SECS,
            SANDBOX_READINESS_ANSWER_SECS,
        ),
        "resources": resources(inputs)?,
        "volumeMounts": volumes,
    });
    let claim_labels = helm_labels(COMPONENT_SANDBOX_EXECUTOR);
    Ok(json!({
        "apiVersion": "apps/v1",
        "kind": "StatefulSet",
        "metadata": {
            "name": SANDBOX_EXECUTOR,
            "namespace": inputs.namespace,
            "labels": labels,
            "annotations": {
                "cogneva.io/replica-policy": "queue",
                "cogneva.io/site-floor": "one-per-site",
            },
        },
        "spec": {
            "replicas": SANDBOX_SEED_REPLICAS,
            "serviceName": SANDBOX_PODS_SERVICE,
            "podManagementPolicy": "Parallel",
            "updateStrategy": {"type": "RollingUpdate"},
            "selector": {"matchLabels": selector},
            "template": {
                "metadata": {
                    "annotations": {"checksum/config": checksum},
                    "labels": template_labels,
                },
                "spec": {
                    "topologySpreadConstraints": [{
                        "maxSkew": SANDBOX_TOPOLOGY_SKEW,
                        "topologyKey": PLACEMENT_LABEL,
                        "whenUnsatisfiable": "ScheduleAnyway",
                        "labelSelector": {"matchLabels": selector},
                    }],
                    "automountServiceAccountToken": false,
                    "securityContext": {
                        "runAsNonRoot": true,
                        "runAsUser": SANDBOX_RUN_AS_USER,
                        "fsGroup": SANDBOX_RUN_AS_USER,
                    },
                    "initContainers": [init],
                    "containers": [main],
                },
            },
            "volumeClaimTemplates": [{
                "metadata": {
                    "name": CLAIM_NAME,
                    "labels": claim_labels,
                },
                "spec": {
                    "accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": SANDBOX_STORAGE}},
                },
            }],
        },
    }))
}

fn service(namespace: &str, name: &str, headless: bool) -> Value {
    let labels = helm_labels(COMPONENT_SANDBOX_EXECUTOR);
    let selector = selector_labels();
    if headless {
        json!({
            "apiVersion": "v1",
            "kind": "Service",
            "metadata": {"name": name, "namespace": namespace, "labels": labels},
            "spec": {
                "clusterIP": "None",
                "selector": selector,
                "ports": [{
                    "name": "executor",
                    "port": SANDBOX_PORT,
                    "targetPort": "executor",
                    "protocol": "TCP",
                }],
            },
        })
    } else {
        json!({
            "apiVersion": "v1",
            "kind": "Service",
            "metadata": {"name": name, "namespace": namespace, "labels": labels},
            "spec": {
                "type": "ClusterIP",
                "selector": selector,
                "ports": [{
                    "name": "http",
                    "port": SANDBOX_PORT,
                    "targetPort": "executor",
                    "protocol": "TCP",
                }],
            },
        })
    }
}

/// Render the sandbox executor StatefulSet and its two Services.
pub fn render(inputs: &Inputs) -> Result<Vec<Value>, RenderError> {
    let checksum = config_checksum(inputs)?;
    Ok(vec![
        stateful_set(inputs, checksum)?,
        service(&inputs.namespace, SANDBOX_PODS_SERVICE, true),
        service(&inputs.namespace, SANDBOX_EXECUTOR, false),
    ])
}

#[cfg(test)]
mod tests {
    use super::super::fixture_inputs_other as inputs;
    use super::*;
    use crate::render::Profile;

    #[test]
    fn the_executor_takes_the_single_image_input_and_live_resources() {
        let mut changed = inputs(Profile::Single);
        changed
            .workload_resources
            .get_mut("cogneva-sandbox-executor")
            .unwrap()
            .limits_memory = "16Gi".into();
        let docs = render(&changed).unwrap();
        let sts = &docs[0];
        assert_eq!(sts["kind"], "StatefulSet");
        assert_eq!(sts["metadata"]["namespace"], "other-ns");
        let pod = &sts["spec"]["template"]["spec"];
        assert_eq!(pod["initContainers"][0]["image"], changed.image);
        assert_eq!(pod["containers"][0]["image"], changed.image);
        assert_eq!(
            pod["containers"][0]["resources"]["limits"]["memory"],
            "16Gi"
        );
        let script = pod["initContainers"][0]["command"][2].as_str().unwrap();
        assert!(script.contains("http.connectTimeout=15"), "{script}");
        assert!(script.contains("http.lowSpeedLimit=1000"), "{script}");
        assert!(script.contains("http.lowSpeedTime=20"), "{script}");
        assert!(script.contains("https://github.com/hcipengm/cogneva.git"));
    }

    #[test]
    fn the_two_services_select_the_executor_and_expose_the_same_port() {
        let docs = render(&inputs(Profile::Single)).unwrap();
        let pods = docs
            .iter()
            .find(|d| d["metadata"]["name"] == SANDBOX_PODS_SERVICE)
            .unwrap();
        assert_eq!(pods["spec"]["clusterIP"], "None");
        assert_eq!(
            pods["spec"]["selector"]["app.kubernetes.io/component"],
            COMPONENT_SANDBOX_EXECUTOR
        );
        let svc = docs
            .iter()
            .find(|d| d["kind"] == "Service" && d["metadata"]["name"] == SANDBOX_EXECUTOR)
            .unwrap();
        assert_eq!(svc["spec"]["ports"][0]["name"], "http");
        assert_eq!(svc["spec"]["ports"][0]["port"], SANDBOX_PORT);
        assert_eq!(svc["spec"]["ports"][0]["targetPort"], "executor");
    }

    #[test]
    fn a_missing_resource_reading_is_refused_not_defaulted() {
        let mut missing = inputs(Profile::Single);
        missing
            .workload_resources
            .remove("cogneva-sandbox-executor");
        let err = render(&missing).unwrap_err().to_string();
        assert!(err.contains("cogneva-sandbox-executor"), "{err}");
    }

    #[test]
    fn the_config_checksum_follows_the_config_content() {
        let a = render(&inputs(Profile::Single)).unwrap();
        let mut changed = inputs(Profile::Single);
        changed.config.cogneva_json = changed
            .config
            .cogneva_json
            .replace("\"log_level\":\"info\"", "\"log_level\":\"debug\"");
        let b = render(&changed).unwrap();
        let ca = a[0]["spec"]["template"]["metadata"]["annotations"]["checksum/config"]
            .as_str()
            .unwrap()
            .to_string();
        let cb = b[0]["spec"]["template"]["metadata"]["annotations"]["checksum/config"]
            .as_str()
            .unwrap()
            .to_string();
        assert_ne!(
            ca, cb,
            "a config change must roll the executor pod template"
        );
    }
}
