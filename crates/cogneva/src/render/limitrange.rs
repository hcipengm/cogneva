//! The admission ceiling and default layer, emitted by the A45 renderer.
//!
//! The LimitRange is part of the delivery, not a chart projection: the renderer
//! knows every container it emits and therefore the largest declared limit; the
//! ceiling is `max(declared limits, default layer, largest-limit reading)`.
//! The reading covers workloads the adaptive loop raised at runtime (their live
//! declarations are not in the render set). When no reading exists the source
//! annotation says `unmeasured` and no numeric reading is written -- an absent
//! measurement is never written as a zero. The invariant is checked after the
//! arithmetic: a ceiling below any declared limit refuses to render.

use super::{LargestLimitSource, RenderError};
use serde_json::{json, Map, Value};

fn parse_cpu_milli(text: &str) -> Option<u64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(m) = t.strip_suffix('m') {
        return m.trim().parse::<u64>().ok();
    }
    t.parse::<f64>()
        .ok()
        .map(|cores| (cores * 1000.0).round() as u64)
}

fn parse_memory_bytes(text: &str) -> Option<u64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    const SUFFIX: &[(&str, u64)] = &[
        ("Ti", 1 << 40),
        ("Gi", 1 << 30),
        ("Mi", 1 << 20),
        ("Ki", 1 << 10),
        ("T", 1_000_000_000_000),
        ("G", 1_000_000_000),
        ("M", 1_000_000),
        ("K", 1_000),
    ];
    for (suffix, scale) in SUFFIX {
        if let Some(n) = t.strip_suffix(suffix) {
            return n
                .trim()
                .parse::<f64>()
                .ok()
                .map(|v| (v * *scale as f64).round() as u64);
        }
    }
    t.parse::<u64>().ok()
}

fn format_cpu(milli: u64) -> String {
    if milli % 1000 == 0 {
        format!("{}", milli / 1000)
    } else {
        format!("{milli}m")
    }
}

fn format_memory(bytes: u64) -> String {
    // cap: fixed — binary unit definition (GiB prefix), not a dial.
    // keep: 删掉后 Gi 的换算没有单一来源；由「Gi/Mi 是二进制单位定义」兜住
    const GI: u64 = 1 << 30;
    // cap: fixed — binary unit definition (MiB prefix), not a dial.
    // keep: 删掉后 Mi 的换算没有单一来源；由「Gi/Mi 是二进制单位定义」兜住
    const MI: u64 = 1 << 20;
    if bytes >= GI && bytes % GI == 0 {
        format!("{}Gi", bytes / GI)
    } else {
        format!("{}Mi", bytes / MI)
    }
}

/// Largest declared limit across every container the renderer emits, including
/// init containers and CronJob/Job pod templates.
fn declared_max(docs: &[Value]) -> (u64, u64) {
    let mut cpu = 0u64;
    let mut mem = 0u64;
    fn walk(doc: &Value, cpu: &mut u64, mem: &mut u64) {
        let Some(spec) = doc.get("spec") else { return };
        let mut pod = spec.get("template").and_then(|t| t.get("spec"));
        if let Some(job) = spec.get("jobTemplate").and_then(|j| j.get("spec")) {
            pod = job.get("template").and_then(|t| t.get("spec"));
        }
        let Some(pod) = pod else { return };
        for key in ["containers", "initContainers"] {
            if let Some(list) = pod.get(key).and_then(Value::as_array) {
                for c in list {
                    if let Some(lim) = c.get("resources").and_then(|r| r.get("limits")) {
                        if let Some(v) = lim
                            .get("cpu")
                            .and_then(Value::as_str)
                            .and_then(parse_cpu_milli)
                        {
                            *cpu = (*cpu).max(v);
                        }
                        if let Some(v) = lim
                            .get("memory")
                            .and_then(Value::as_str)
                            .and_then(parse_memory_bytes)
                        {
                            *mem = (*mem).max(v);
                        }
                    }
                }
            }
        }
    }
    for doc in docs {
        walk(doc, &mut cpu, &mut mem);
    }
    (cpu, mem)
}

pub fn render(inputs: &super::Inputs, docs: &[Value]) -> Result<Value, RenderError> {
    let lr = &inputs.limit_range;
    if lr.default_cpu.trim().is_empty() || lr.default_memory.trim().is_empty() {
        return Err(RenderError::Stateful(
            "limit range: default layer missing (the capacity law reading is an input; no default is invented)".into(),
        ));
    }
    let default_cpu = parse_cpu_milli(&lr.default_cpu).ok_or_else(|| {
        RenderError::Stateful(format!(
            "limit range: unreadable default cpu {:?}",
            lr.default_cpu
        ))
    })?;
    let default_mem = parse_memory_bytes(&lr.default_memory).ok_or_else(|| {
        RenderError::Stateful(format!(
            "limit range: unreadable default memory {:?}",
            lr.default_memory
        ))
    })?;
    let (declared_cpu, declared_mem) = declared_max(docs);

    let mut annotations = Map::new();
    annotations.insert(
        "cogneva.io/largest-limit-source".into(),
        json!(lr.largest_source.as_str()),
    );
    let mut max_cpu = declared_cpu.max(default_cpu);
    let mut max_mem = declared_mem.max(default_mem);
    match lr.largest_source {
        LargestLimitSource::Unmeasured => {}
        LargestLimitSource::Published | LargestLimitSource::Live => {
            let (Some(cpu), Some(mem)) = (lr.largest_cpu_milli, lr.largest_memory_bytes) else {
                return Err(RenderError::Stateful(
                    "limit range: source says measured but the reading numbers are missing".into(),
                ));
            };
            max_cpu = max_cpu.max(cpu);
            max_mem = max_mem.max(mem);
            annotations.insert(
                "cogneva.io/largest-limit-cpu-milli".into(),
                json!(cpu.to_string()),
            );
            annotations.insert(
                "cogneva.io/largest-limit-memory-bytes".into(),
                json!(mem.to_string()),
            );
        }
    }
    // Invariant: the ceiling admits every container this delivery declares.
    if max_cpu < declared_cpu || max_mem < declared_mem {
        return Err(RenderError::Stateful(format!(
            "limit range: ceiling {max_cpu}m/{} below a declared limit {declared_cpu}m/{}; refusing to emit",
            format_memory(max_mem),
            format_memory(declared_mem)
        )));
    }

    let request_cpu = if lr.request_cpu.trim().is_empty() {
        lr.default_cpu.trim().to_string()
    } else {
        lr.request_cpu.clone()
    };
    let request_mem = if lr.request_memory.trim().is_empty() {
        lr.default_memory.trim().to_string()
    } else {
        lr.request_memory.clone()
    };
    if lr.min_cpu.trim().is_empty() || lr.min_memory.trim().is_empty() {
        return Err(RenderError::Stateful(
            "limit range: min layer missing (a convention value is an input, not a fallback)"
                .into(),
        ));
    }
    let min_cpu = lr.min_cpu.trim().to_string();
    let min_mem = lr.min_memory.trim().to_string();
    if lr.pvc_default_storage.trim().is_empty()
        || lr.pvc_max_storage.trim().is_empty()
        || lr.pvc_min_storage.trim().is_empty()
    {
        return Err(RenderError::Stateful(
            "limit range: PVC admission layer missing (default/max/min storage are readings)"
                .into(),
        ));
    }
    Ok(json!({
        "apiVersion": "v1",
        "kind": "LimitRange",
        "metadata": {
            "name": "cogneva-limits",
            "namespace": inputs.namespace,
            "labels": {
                "app.kubernetes.io/name": "cogneva",
                "app.kubernetes.io/component": "resource-governance"
            },
            "annotations": Value::Object(annotations),
        },
        "spec": {"limits": [{
            "type": "Container",
            "default": {"cpu": lr.default_cpu.trim(), "memory": lr.default_memory.trim()},
            "defaultRequest": {"cpu": request_cpu, "memory": request_mem},
            "max": {"cpu": format_cpu(max_cpu), "memory": format_memory(max_mem)},
            "min": {"cpu": min_cpu, "memory": min_mem}
        }, {
            "type": "PersistentVolumeClaim",
            "default": {"storage": lr.pvc_default_storage.trim()},
            "max": {"storage": lr.pvc_max_storage.trim()},
            "min": {"storage": lr.pvc_min_storage.trim()}
        }]}
    }))
}

#[cfg(test)]
mod tests {
    use super::super::{
        fixture_limit_range, fixture_workload_resources, Inputs, LargestLimitSource,
        LimitRangeInputs, Profile,
    };
    use super::*;

    fn inputs(reading: Option<(u64, u64)>, source: LargestLimitSource) -> Inputs {
        let mut lr = fixture_limit_range();
        lr.largest_source = source;
        lr.largest_cpu_milli = reading.map(|(c, _)| c);
        lr.largest_memory_bytes = reading.map(|(_, m)| m);
        Inputs {
            namespace: "cogneva".into(),
            profile: Profile::Multi,
            ready_servers: 2,
            image: "localhost:30500/cogneva:test".into(),
            secrets_create: false,
            gateway_max_replicas: 1,
            security_gateway_max_replicas: 1,
            limit_range: lr,
            workload_resources: fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
        }
    }

    fn workload(name: &str, cpu: &str, memory: &str) -> Value {
        json!({
            "kind": "Deployment",
            "metadata": {"name": name},
            "spec": {"template": {"spec": {"containers": [
                {"name": "c", "image": "x", "resources": {"limits": {"cpu": cpu, "memory": memory}}}
            ]}}}
        })
    }

    fn ceiling(doc: &Value) -> (String, String) {
        let max = &doc["spec"]["limits"][0]["max"];
        (
            max["cpu"].as_str().unwrap().to_string(),
            max["memory"].as_str().unwrap().to_string(),
        )
    }

    /// Changing the largest-limit reading moves the ceiling: the reading sets
    /// the floor of the max, and the test values below show it following the
    /// input. This is the "input changes, output follows" proof.
    #[test]
    fn the_ceiling_follows_the_largest_limit_reading() {
        let docs = vec![workload("cogneva", "2", "4Gi")];
        let small = render(
            &inputs(Some((4000, 12 << 30)), LargestLimitSource::Live),
            &docs,
        )
        .unwrap();
        assert_eq!(
            ceiling(&small),
            ("4".into(), "12Gi".into()),
            "4000m/12Gi reading must cap the ceiling at 4/12Gi"
        );
        let big = render(
            &inputs(Some((8000, 16 << 30)), LargestLimitSource::Published),
            &docs,
        )
        .unwrap();
        assert_eq!(ceiling(&big), ("8".into(), "16Gi".into()));
        assert_eq!(
            big["metadata"]["annotations"]["cogneva.io/largest-limit-source"],
            "published"
        );
        assert_eq!(
            big["metadata"]["annotations"]["cogneva.io/largest-limit-cpu-milli"],
            "8000"
        );
        assert_eq!(
            big["metadata"]["annotations"]["cogneva.io/largest-limit-memory-bytes"],
            (16u64 << 30).to_string()
        );
    }

    /// A live reading lower than a declared limit does not lower the ceiling:
    /// the ceiling still admits every container this delivery declares, and an
    /// init container counts like any other.
    #[test]
    fn the_ceiling_admits_every_declared_container_including_init() {
        let mut doc = workload("cogneva-evolution", "4", "8Gi");
        doc["spec"]["template"]["spec"]["initContainers"] = json!([
            {"name": "seed-source", "image": "x", "resources": {"limits": {"cpu": "6", "memory": "14Gi"}}}
        ]);
        let rendered = render(
            &inputs(Some((1000, 1 << 30)), LargestLimitSource::Live),
            &[doc],
        )
        .unwrap();
        assert_eq!(
            ceiling(&rendered),
            ("6".into(), "14Gi".into()),
            "the init container's 6/14Gi is the floor"
        );
    }

    /// No reading writes the source only: no numeric annotation, no invented
    /// zero. The ceiling still comes from the declared limits and default layer.
    #[test]
    fn an_unmeasured_reading_writes_no_number() {
        let docs = vec![workload("cogneva", "2", "4Gi")];
        let rendered = render(&inputs(None, LargestLimitSource::Unmeasured), &docs).unwrap();
        let ann = rendered["metadata"]["annotations"].as_object().unwrap();
        assert_eq!(
            ann.get("cogneva.io/largest-limit-source").unwrap(),
            "unmeasured"
        );
        assert!(!ann.contains_key("cogneva.io/largest-limit-cpu-milli"));
        assert!(!ann.contains_key("cogneva.io/largest-limit-memory-bytes"));
        assert_eq!(ceiling(&rendered), ("2".into(), "4Gi".into()));
    }

    /// Source says measured but numbers are missing, or the default/min layer
    /// is missing: refuse, never fall back to a number.
    #[test]
    fn a_missing_input_is_refused_not_filled_in() {
        let docs = vec![workload("cogneva", "2", "4Gi")];
        let err = render(&inputs(None, LargestLimitSource::Live), &docs).unwrap_err();
        assert!(
            err.to_string().contains("reading numbers are missing"),
            "{err}"
        );
        let mut i = inputs(None, LargestLimitSource::Unmeasured);
        i.limit_range = LimitRangeInputs::default();
        let err = render(&i, &docs).unwrap_err();
        assert!(err.to_string().contains("default layer missing"), "{err}");
    }
}
