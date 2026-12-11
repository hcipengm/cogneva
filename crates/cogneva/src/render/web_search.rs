//! The self-hosted web-search backend (SearXNG).
//!
//! The search tool calls this in-cluster service every turn, so it is part of
//! the delivered topology, not a host package. The engine table is a named
//! fixed convention measured on the deployment's own egress (see the settings
//! comment): it is data the platform chose, not a per-cluster value. The
//! `checksum/config` annotation is the same fingerprint the chart used, so a
//! settings change rolls the pod.

use super::{Inputs, SITE_LABEL, SITE_SERVER};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// The pinned upstream image. A version bump is a code change with a test.
const SEARXNG_IMAGE: &str = "docker.io/searxng/searxng:2026.9.8-3fdc6d753";
/// The address the base URL, container port, Service and egress rule share.
// cap: fixed — the SearXNG HTTP port the Service and egress rules name.
const SEARXNG_PORT: u16 = 8080;
/// The uid/gid the image's `searxng` user has; `runAsNonRoot` needs a real
/// landing point, not just the flag.
// cap: fixed — the uid the upstream image runs as; the pod must match it to read its config.
const SEARXNG_UID: u32 = 977;
const SETTINGS_NAME: &str = "searxng-settings";
const SETTINGS_PATH: &str = "/etc/searxng/settings.yml";
const CACHE_PATH: &str = "/var/cache/searxng";

const SEARXNG_RESOURCES: &str = r#"
requests: { cpu: 100m, memory: 256Mi }
limits: { cpu: 1000m, memory: 1Gi }
"#;

/// The engine table and server settings. The comment block is part of the
/// convention: it names the reading behind each engine that stays or leaves.
const SETTINGS: &str = r##"# 引擎表是按实测选的，不是按镜像默认值。三条读数（2026-11-07 在本部署的
# 出口上量）：
#
# 1. bing 对多词查询只答第一个词。整句查询确实送到了——返回页的标题和搜索
#    框里是整句——结果却是首词的：`黑神话悟空 混铁棍 怎么获得` 返回「黑
#    （汉语文字）_百度百科」，`black myth wukong mixed iron staff` 返回
#    BLACK 的英文词典；更坏的是它偶尔回一批完全无关的页面（同一分钟里拿到
#    过汇率和一部电影的条目）。单词查询它是好的，但「大部分查询会拿到错误
#    答案」这件事比「少一个快引擎」贵得多，所以它不在这张表里。
#
#    把它放回来的前提是包装层先有判据：`crates/cog-agent/src/web.rs` 里的
#    `DEGRADED_ENGINES` 会在「命中全部来自它、且查询不止一个词」时改问后备
#    出口。那条判据随镜像生效，不随这份清单生效——清单先加引擎，就会先有
#    一天的错误答案。
# 2. 360search 与 sogou 从这台主机出去是被按 IP 限流的：so.com 直接回「访问
#    异常页面」，sogou 302 到 antispider 后崩在 `sogou.py` 的
#    `resp.next_request`（本镜像的响应对象没有这个属性），故障记进
#    `unresponsive_engines`、零条结果。它们留在表里，是因为没被限流时出的是
#    整批正确的命中；限流时它们只是沉默，沉默会走「自建沉默 → 后备」那条路。
# 3. 镜像默认开着的那一群（brave、duckduckgo、google cse、startpage、baidu）
#    在境内一律不可达：各自超时或「Network is unreachable」，HTTP 仍是 200，
#    读起来像「网上没有」。
#
# 判据：表里每个引擎的沉默都必须是**可归因**的——要么限流、要么不可达，写在
# 上面；一旦某家每次都崩且不再偶尔答对，就从表里删掉，而不是留着当噪音。
use_default_settings:
  engines:
    keep_only:
      - 360search
      - sogou
engines:
  # keep_only 只是留下条目，它们默认仍是关的，必须逐个打开。
  - name: 360search
    disabled: false
  # sogou 每次 302 都崩在 `sogou.py` 的 `resp.next_request`，故障进
  # `unresponsive_engines`、零条结果。它仍然开着：没被限流时它出的是整批
  # 正确的命中，而那一条假警报的代价小于它答对一次。
  - name: sogou
    disabled: false
general:
  instance_name: "cogneva"
server:
  # 限流与图片代理都不开：本实例只服务集群内一个零凭证的工具调用方，没有对外
  # 的匿名入口要限；图片代理会把外部图片拉过本 Pod，这里没有 UI 需要它。
  limiter: false
  image_proxy: false
  # SearXNG 拒绝在没有这个值时启动。它签的是限流与图片代理两件事的令牌，而这两件
  # 都已关闭，所以它不是凭证：没有任何外部方认它，换掉它只影响本 Pod 自己的内存。
  secret_key: "cogneva-cluster-internal-searxng"
  # JSON 默认不开。`web_search` 读的就是这一面——少了这行，工具每次拿回 403，
  # 错误里会点名这一项。
search:
  formats:
    - html
    - json
"##;

fn resources() -> Value {
    serde_yaml::from_str::<serde_yaml::Value>(SEARXNG_RESOURCES)
        .map(|value| serde_json::to_value(value).expect("resource convention is json"))
        .expect("resource convention")
}

fn checksum() -> String {
    format!("{:x}", Sha256::digest(SETTINGS.as_bytes()))
}

fn probe(path: &str, period: u32, timeout: u32, failures: u32) -> Value {
    json!({
        "httpGet": {"path": path, "port": "http"},
        "initialDelaySeconds": 0,
        "periodSeconds": period,
        "timeoutSeconds": timeout,
        "failureThreshold": failures
    })
}

pub fn render(inputs: &Inputs) -> Vec<Value> {
    let labels = json!({
        "app.kubernetes.io/name": "searxng",
        "app.kubernetes.io/component": "search"
    });
    let config_map = json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {
            "name": SETTINGS_NAME,
            "namespace": inputs.namespace,
            "labels": labels
        },
        "data": {"settings.yml": SETTINGS}
    });
    let deployment = json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": {
            "name": "searxng",
            "namespace": inputs.namespace,
            "labels": labels
        },
        "spec": {
            "selector": {"matchLabels": labels},
            "template": {
                "metadata": {
                    "annotations": {"checksum/config": checksum()},
                    "labels": labels
                },
                "spec": {
                    "nodeSelector": {SITE_LABEL: SITE_SERVER},
                    "automountServiceAccountToken": false,
                    "securityContext": {
                        "runAsUser": SEARXNG_UID,
                        "runAsGroup": SEARXNG_UID,
                        "fsGroup": SEARXNG_UID,
                        "runAsNonRoot": true,
                        "seccompProfile": {"type": "RuntimeDefault"}
                    },
                    "containers": [{
                        "name": "searxng",
                        "image": SEARXNG_IMAGE,
                        "imagePullPolicy": "IfNotPresent",
                        "ports": [{"name": "http", "containerPort": SEARXNG_PORT, "protocol": "TCP"}],
                        "env": [{"name": "SEARXNG_SETTINGS_PATH", "value": SETTINGS_PATH}],
                        "volumeMounts": [
                            {"name": "settings", "mountPath": "/etc/searxng", "readOnly": true},
                            {"name": "cache", "mountPath": CACHE_PATH}
                        ],
                        "securityContext": {
                            "allowPrivilegeEscalation": false,
                            "capabilities": {"drop": ["ALL"]}
                        },
                        "startupProbe": probe("/healthz", 5, 5, 60),
                        "livenessProbe": probe("/healthz", 20, 10, 6),
                        "readinessProbe": probe("/healthz", 10, 10, 6),
                        "resources": resources()
                    }],
                    "volumes": [
                        {"name": "settings", "configMap": {"name": SETTINGS_NAME}},
                        {"name": "cache", "emptyDir": {}}
                    ]
                }
            }
        }
    });
    let service = json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {
            "name": "searxng",
            "namespace": inputs.namespace,
            "labels": labels
        },
        "spec": {
            "type": "ClusterIP",
            "selector": labels,
            "ports": [{"name": "http", "port": SEARXNG_PORT, "targetPort": "http", "protocol": "TCP"}]
        }
    });
    vec![config_map, deployment, service]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Profile;

    fn inputs() -> Inputs {
        Inputs {
            namespace: "delivery-ns".into(),
            profile: Profile::Multi,
            ready_servers: 2,
            image: "localhost:30500/cogneva:rev-42".into(),
            secrets_create: false,
            gateway_max_replicas: 2,
            security_gateway_max_replicas: 2,
        }
    }

    #[test]
    fn searxng_keeps_its_identity_probes_and_config_fingerprint() {
        let docs = render(&inputs());
        let kinds: Vec<_> = docs.iter().map(|d| d["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["ConfigMap", "Deployment", "Service"]);

        let cm = &docs[0];
        assert_eq!(cm["metadata"]["name"], SETTINGS_NAME);
        let settings = cm["data"]["settings.yml"].as_str().unwrap();
        assert!(settings.contains("formats:"));
        assert!(settings.contains("- json"));
        assert!(settings.contains("secret_key:"));
        assert!(settings.contains("360search"));

        let deployment = &docs[1];
        assert_eq!(deployment["metadata"]["name"], "searxng");
        assert_eq!(
            deployment["spec"]["template"]["metadata"]["annotations"]["checksum/config"],
            checksum()
        );
        assert_eq!(checksum().len(), 64);
        let pod = &deployment["spec"]["template"]["spec"];
        assert_eq!(pod["nodeSelector"][SITE_LABEL], SITE_SERVER);
        assert_eq!(pod["automountServiceAccountToken"], false);
        assert_eq!(pod["securityContext"]["runAsUser"], SEARXNG_UID);
        assert_eq!(pod["securityContext"]["runAsNonRoot"], true);
        assert_eq!(
            pod["securityContext"]["seccompProfile"]["type"],
            "RuntimeDefault"
        );

        let container = &pod["containers"][0];
        assert_eq!(container["image"], SEARXNG_IMAGE);
        assert_eq!(container["ports"][0]["containerPort"], SEARXNG_PORT);
        assert_eq!(
            container["securityContext"]["allowPrivilegeEscalation"],
            false
        );
        assert_eq!(
            container["securityContext"]["capabilities"]["drop"][0],
            "ALL"
        );
        assert_eq!(container["startupProbe"]["httpGet"]["path"], "/healthz");
        assert_eq!(container["livenessProbe"]["periodSeconds"], 20);
        assert_eq!(container["readinessProbe"]["periodSeconds"], 10);
        assert_eq!(container["resources"]["limits"]["memory"], "1Gi");

        let service = &docs[2];
        assert_eq!(service["metadata"]["name"], "searxng");
        assert_eq!(service["spec"]["type"], "ClusterIP");
        assert_eq!(service["spec"]["ports"][0]["port"], SEARXNG_PORT);
        assert_eq!(
            service["spec"]["selector"]["app.kubernetes.io/component"],
            "search"
        );
    }
}
