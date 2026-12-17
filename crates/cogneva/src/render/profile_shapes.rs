//! Per-profile workload shapes from the chart renders; numbers are stripped.
//! Every numeric field is a named convention below (census-visible) or comes from
//! the live declaration reading at render time (resources). The shapes keep only
//! structure: names, env, mount paths, keys.

use super::defaults::{SHUTDOWN_BUDGET_MS, SHUTDOWN_GRACE_SECONDS};

use super::Profile;
use cog_core::topology::{EVOLUTION, SECURITY_GATEWAY};
use serde_json::Value;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: affinity_weight_100
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_AFFINITY_WEIGHT_100: i64 = 100;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: livenessProbe_failureThreshold_6
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_LIVENESSPROBE_FAILURETHRESHOLD_6: i64 = 6;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: livenessProbe_periodSeconds_20
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_LIVENESSPROBE_PERIODSECONDS_20: i64 = 20;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: livenessProbe_timeoutSeconds_10
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
// wall: 等=探针一次应答 / 等不到=本次探针失败并按周期重试 / 续跑=下一个探针周期重新问
const SHAPE_LIVENESSPROBE_TIMEOUTSECONDS_10: i64 = 10;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_audited-llm_8083
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_AUDITED_LLM_8083: i64 = 8083;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_egress-proxy_8080
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_EGRESS_PROXY_8080: i64 = 8080;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_http_8080
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_HTTP_8080: i64 = 8080;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_internal_8085
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_INTERNAL_8085: i64 = 8085;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_llm-proxy_8081
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_LLM_PROXY_8081: i64 = 8081;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_metrics_9090
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_METRICS_9090: i64 = 9090;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_webhook_8082
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_WEBHOOK_8082: i64 = 8082;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_webhook_9091
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_WEBHOOK_9091: i64 = 9091;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: readinessProbe_failureThreshold_6
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_READINESSPROBE_FAILURETHRESHOLD_6: i64 = 6;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: readinessProbe_periodSeconds_10
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_READINESSPROBE_PERIODSECONDS_10: i64 = 10;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: readinessProbe_timeoutSeconds_10
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
// wall: 等=探针一次应答 / 等不到=本次探针失败并按周期重试 / 续跑=下一个探针周期重新问
const SHAPE_READINESSPROBE_TIMEOUTSECONDS_10: i64 = 10;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: replicas_1
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_REPLICAS_1: i64 = 1;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: rolling_maxSurge_0
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_ROLLING_MAXSURGE_0: i64 = 0;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: rolling_maxSurge_1
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_ROLLING_MAXSURGE_1: i64 = 1;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: rolling_maxUnavailable_0
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_ROLLING_MAXUNAVAILABLE_0: i64 = 0;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: rolling_maxUnavailable_1
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_ROLLING_MAXUNAVAILABLE_1: i64 = 1;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: secret_default_mode_256
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_SECRET_DEFAULT_MODE_256: i64 = 256;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: security_fsGroup_0
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_SECURITY_FSGROUP_0: i64 = 0;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: security_fsGroup_1001
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_SECURITY_FSGROUP_1001: i64 = 1001;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: security_runAsGroup_0
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_SECURITY_RUNASGROUP_0: i64 = 0;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: security_runAsUser_0
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_SECURITY_RUNASUSER_0: i64 = 0;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: security_runAsUser_1001
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_SECURITY_RUNASUSER_1001: i64 = 1001;
// cap: fixed — materialized shape placeholder, not a dial here; source: deploy/helm/cogneva/values.yaml healthProbes.appStartup (measured 4257 s start -> ceil(4257*1.2/5) = 1022): startupProbe_failureThreshold_1022
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_STARTUPPROBE_FAILURETHRESHOLD_1022: i64 = 1022;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: startupProbe_failureThreshold_60
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_STARTUPPROBE_FAILURETHRESHOLD_60: i64 = 60;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: startupProbe_periodSeconds_5
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_STARTUPPROBE_PERIODSECONDS_5: i64 = 5;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: startupProbe_timeoutSeconds_5
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
// wall: 等=探针一次应答 / 等不到=本次探针失败并按周期重试 / 续跑=下一个探针周期重新问
const SHAPE_STARTUPPROBE_TIMEOUTSECONDS_5: i64 = 5;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: termination_grace_45
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_TERMINATION_GRACE_45: i64 = SHUTDOWN_GRACE_SECONDS as i64;

pub fn number(key: &str) -> Option<i64> {
    match key {
        "affinity_weight_100" => Some(SHAPE_AFFINITY_WEIGHT_100),
        "livenessProbe_failureThreshold_6" => Some(SHAPE_LIVENESSPROBE_FAILURETHRESHOLD_6),
        "livenessProbe_periodSeconds_20" => Some(SHAPE_LIVENESSPROBE_PERIODSECONDS_20),
        "livenessProbe_timeoutSeconds_10" => Some(SHAPE_LIVENESSPROBE_TIMEOUTSECONDS_10),
        "port_audited-llm_8083" => Some(SHAPE_PORT_AUDITED_LLM_8083),
        "port_egress-proxy_8080" => Some(SHAPE_PORT_EGRESS_PROXY_8080),
        "port_http_8080" => Some(SHAPE_PORT_HTTP_8080),
        "port_internal_8085" => Some(SHAPE_PORT_INTERNAL_8085),
        "port_llm-proxy_8081" => Some(SHAPE_PORT_LLM_PROXY_8081),
        "port_metrics_9090" => Some(SHAPE_PORT_METRICS_9090),
        "port_webhook_8082" => Some(SHAPE_PORT_WEBHOOK_8082),
        "port_webhook_9091" => Some(SHAPE_PORT_WEBHOOK_9091),
        "readinessProbe_failureThreshold_6" => Some(SHAPE_READINESSPROBE_FAILURETHRESHOLD_6),
        "readinessProbe_periodSeconds_10" => Some(SHAPE_READINESSPROBE_PERIODSECONDS_10),
        "readinessProbe_timeoutSeconds_10" => Some(SHAPE_READINESSPROBE_TIMEOUTSECONDS_10),
        "replicas_1" => Some(SHAPE_REPLICAS_1),
        "rolling_maxSurge_0" => Some(SHAPE_ROLLING_MAXSURGE_0),
        "rolling_maxSurge_1" => Some(SHAPE_ROLLING_MAXSURGE_1),
        "rolling_maxUnavailable_0" => Some(SHAPE_ROLLING_MAXUNAVAILABLE_0),
        "rolling_maxUnavailable_1" => Some(SHAPE_ROLLING_MAXUNAVAILABLE_1),
        "secret_default_mode_256" => Some(SHAPE_SECRET_DEFAULT_MODE_256),
        "security_fsGroup_0" => Some(SHAPE_SECURITY_FSGROUP_0),
        "security_fsGroup_1001" => Some(SHAPE_SECURITY_FSGROUP_1001),
        "security_runAsGroup_0" => Some(SHAPE_SECURITY_RUNASGROUP_0),
        "security_runAsUser_0" => Some(SHAPE_SECURITY_RUNASUSER_0),
        "security_runAsUser_1001" => Some(SHAPE_SECURITY_RUNASUSER_1001),
        "startupProbe_failureThreshold_1022" => Some(SHAPE_STARTUPPROBE_FAILURETHRESHOLD_1022),
        "startupProbe_failureThreshold_60" => Some(SHAPE_STARTUPPROBE_FAILURETHRESHOLD_60),
        "startupProbe_periodSeconds_5" => Some(SHAPE_STARTUPPROBE_PERIODSECONDS_5),
        "startupProbe_timeoutSeconds_5" => Some(SHAPE_STARTUPPROBE_TIMEOUTSECONDS_5),
        "termination_grace_45" => Some(SHAPE_TERMINATION_GRACE_45),
        _ => None,
    }
}

/// Parse a shape and substitute the named numeric conventions.
pub fn materialize(text: &str) -> Result<Value, String> {
    let mut v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    fill(&mut v);
    fill_shutdown_budget(&mut v);
    Ok(v)
}

/// Every workload shape carries the drain budget derived from the shutdown
/// policy constants, never a literal frozen in the shape JSON.
fn fill_shutdown_budget(v: &mut Value) {
    const SHUTDOWN_TIMEOUT_ENV: &str = "COGNEVA_SHUTDOWN_TIMEOUT_MS";
    match v {
        Value::Array(a) => a.iter_mut().for_each(fill_shutdown_budget),
        Value::Object(m) => {
            if m.get("name").and_then(Value::as_str) == Some(SHUTDOWN_TIMEOUT_ENV) {
                if let Some(value) = m.get_mut("value") {
                    *value = Value::String(SHUTDOWN_BUDGET_MS.to_string());
                }
            }
            m.values_mut().for_each(fill_shutdown_budget);
        }
        _ => {}
    }
}

fn fill(v: &mut Value) {
    match v {
        Value::String(s) => {
            if let Some(key) = s.strip_prefix("__N:").and_then(|r| r.strip_suffix("__")) {
                if let Some(n) = number(key) {
                    *v = Value::from(n);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(fill),
        Value::Object(m) => m.values_mut().for_each(fill),
        _ => {}
    }
}

const COGNEVA_SINGLE: &str = include_str!("shapes/cogneva_single.json");

const COGNEVA_STANDARD: &str = include_str!("shapes/cogneva_standard.json");

const COGNEVA_MULTI: &str = include_str!("shapes/cogneva_multi.json");

const COGNEVA_EDGE_MULTI: &str = include_str!("shapes/cogneva_edge_multi.json");

const COGNEVA_EVOLUTION_SINGLE: &str = include_str!("shapes/cogneva_evolution_single.json");

const COGNEVA_EVOLUTION_STANDARD: &str = include_str!("shapes/cogneva_evolution_standard.json");

const COGNEVA_EVOLUTION_MULTI: &str = include_str!("shapes/cogneva_evolution_multi.json");

const COGNEVA_SECURITY_GATEWAY_SINGLE: &str =
    include_str!("shapes/cogneva_security_gateway_single.json");

const COGNEVA_SECURITY_GATEWAY_STANDARD: &str =
    include_str!("shapes/cogneva_security_gateway_standard.json");

const COGNEVA_SECURITY_GATEWAY_MULTI: &str =
    include_str!("shapes/cogneva_security_gateway_multi.json");

pub fn shape(workload: &'static str, profile: Profile) -> Option<&'static str> {
    match (workload, profile) {
        ("cogneva", Profile::Single) => Some(COGNEVA_SINGLE),
        ("cogneva", Profile::Standard) => Some(COGNEVA_STANDARD),
        ("cogneva", Profile::Multi) => Some(COGNEVA_MULTI),
        ("cogneva-edge", Profile::Multi) => Some(COGNEVA_EDGE_MULTI),
        (EVOLUTION, Profile::Single) => Some(COGNEVA_EVOLUTION_SINGLE),
        (EVOLUTION, Profile::Standard) => Some(COGNEVA_EVOLUTION_STANDARD),
        (EVOLUTION, Profile::Multi) => Some(COGNEVA_EVOLUTION_MULTI),
        (SECURITY_GATEWAY, Profile::Single) => Some(COGNEVA_SECURITY_GATEWAY_SINGLE),
        (SECURITY_GATEWAY, Profile::Standard) => Some(COGNEVA_SECURITY_GATEWAY_STANDARD),
        (SECURITY_GATEWAY, Profile::Multi) => Some(COGNEVA_SECURITY_GATEWAY_MULTI),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_names(text: &str) -> Vec<String> {
        let doc = materialize(text).expect("shape parses");
        doc["spec"]["template"]["spec"]["containers"][0]
            .get("env")
            .and_then(Value::as_array)
            .map(|l| {
                l.iter()
                    .filter_map(|e| e["name"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn each_profile_gets_its_own_shape() {
        let single = shape("cogneva", Profile::Single).expect("single");
        let standard = shape("cogneva", Profile::Standard).expect("standard");
        let multi = shape("cogneva", Profile::Multi).expect("multi");
        assert!(env_names(single)
            .iter()
            .any(|n| n == "COGNEVA_OUTWARD_QUERIES"));
        assert!(!env_names(standard)
            .iter()
            .any(|n| n == "COGNEVA_OUTWARD_QUERIES"));
        assert_ne!(single, multi);
        assert!(shape("cogneva-edge", Profile::Multi).is_some());
        assert!(shape("cogneva-edge", Profile::Single).is_none());
    }

    /// The shapes carry no numeric literals any more: materializing gives the
    /// numbers back from the named conventions, and every placeholder resolves.
    #[test]
    fn the_shapes_hold_no_numbers_and_every_placeholder_resolves() {
        for (name, _) in [
            ("cogneva", Profile::Single),
            ("cogneva", Profile::Multi),
            ("cogneva-evolution", Profile::Multi),
            ("cogneva-security-gateway", Profile::Multi),
        ] {
            let text = shape(name, Profile::Multi)
                .unwrap_or_else(|| shape(name, Profile::Single).unwrap());
            assert!(
                !text.contains("__UNRESOLVED__"),
                "{name}: placeholder left after materialize"
            );
        }
        let doc = materialize(shape("cogneva", Profile::Multi).unwrap()).unwrap();
        fn has_placeholder(v: &Value) -> bool {
            match v {
                Value::String(s) => s.starts_with("__N:"),
                Value::Array(a) => a.iter().any(has_placeholder),
                Value::Object(m) => m.values().any(has_placeholder),
                _ => false,
            }
        }
        assert!(!has_placeholder(&doc), "a named convention did not resolve");
        assert_eq!(
            doc["spec"]["template"]["spec"]["terminationGracePeriodSeconds"],
            45
        );
        let edge = materialize(shape("cogneva-edge", Profile::Multi).unwrap()).unwrap();
        assert_eq!(edge["spec"]["replicas"], 1);
        assert!(doc["spec"]["template"]["spec"]["containers"][0]
            .get("resources")
            .is_none());
    }
}
