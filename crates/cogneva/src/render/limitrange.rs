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

fn scaled_u64(value: f64, scale: f64) -> Option<u64> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let scaled = (value * scale).round();
    (scaled.is_finite() && scaled < u64::MAX as f64).then_some(scaled as u64)
}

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
        .and_then(|cores| scaled_u64(cores, 1000.0))
}

fn parse_memory_bytes(text: &str) -> Option<u64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    const SUFFIX: &[(&str, u64)] = &[
        ("Pi", 1 << 50),
        ("Ei", 1 << 60),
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
                .and_then(|v| scaled_u64(v, *scale as f64));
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
    // cap: fixed — binary unit definition (KiB prefix), not a dial.
    // keep: 删掉后 Ki 的换算没有单一来源；由「Gi/Mi/Ki 是二进制单位定义」兜住
    const KI: u64 = 1 << 10;
    if bytes >= GI && bytes % GI == 0 {
        format!("{}Gi", bytes / GI)
    } else if bytes >= MI && bytes % MI == 0 {
        format!("{}Mi", bytes / MI)
    } else if bytes >= KI && bytes % KI == 0 {
        format!("{}Ki", bytes / KI)
    } else {
        format!("{bytes}")
    }
}

/// Largest declared limit across every container the renderer emits, including
/// init containers and CronJob/Job pod templates. A declared limit this parser
/// cannot read is refused: skipping it would let the ceiling fall below a
/// container the delivery actually emits.
fn declared_max(docs: &[Value]) -> Result<(u64, u64), RenderError> {
    let mut cpu = 0u64;
    let mut mem = 0u64;
    fn walk(doc: &Value, cpu: &mut u64, mem: &mut u64) -> Result<(), RenderError> {
        let Some(spec) = doc.get("spec") else {
            return Ok(());
        };
        let mut pod = spec.get("template").and_then(|t| t.get("spec"));
        if let Some(job) = spec.get("jobTemplate").and_then(|j| j.get("spec")) {
            pod = job.get("template").and_then(|t| t.get("spec"));
        }
        let Some(pod) = pod else {
            return Ok(());
        };
        for key in ["containers", "initContainers"] {
            if let Some(list) = pod.get(key).and_then(Value::as_array) {
                for c in list {
                    if let Some(lim) = c.get("resources").and_then(|r| r.get("limits")) {
                        if let Some(raw) = lim.get("cpu") {
                            let text = raw.as_str().ok_or_else(|| {
                                RenderError::Stateful(format!(
                                    "limit range: declared cpu limit is not a quantity: {raw}"
                                ))
                            })?;
                            let value = parse_cpu_milli(text).ok_or_else(|| {
                                RenderError::Stateful(format!(
                                    "limit range: unreadable declared cpu limit {text:?}"
                                ))
                            })?;
                            *cpu = (*cpu).max(value);
                        }
                        if let Some(raw) = lim.get("memory") {
                            let text = raw.as_str().ok_or_else(|| {
                                RenderError::Stateful(format!(
                                    "limit range: declared memory limit is not a quantity: {raw}"
                                ))
                            })?;
                            let value = parse_memory_bytes(text).ok_or_else(|| {
                                RenderError::Stateful(format!(
                                    "limit range: unreadable declared memory limit {text:?}"
                                ))
                            })?;
                            *mem = (*mem).max(value);
                        }
                    }
                }
            }
        }
        Ok(())
    }
    for doc in docs {
        walk(doc, &mut cpu, &mut mem)?;
    }
    Ok((cpu, mem))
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
    let (declared_cpu, declared_mem) = declared_max(docs)?;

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
        lr.request_cpu.trim().to_string()
    };
    let request_mem = if lr.request_memory.trim().is_empty() {
        lr.default_memory.trim().to_string()
    } else {
        lr.request_memory.trim().to_string()
    };
    if lr.min_cpu.trim().is_empty() || lr.min_memory.trim().is_empty() {
        return Err(RenderError::Stateful(
            "limit range: min layer missing (a convention value is an input, not a fallback)"
                .into(),
        ));
    }
    let min_cpu = lr.min_cpu.trim().to_string();
    let min_mem = lr.min_memory.trim().to_string();
    let min_cpu_milli = parse_cpu_milli(&min_cpu).ok_or_else(|| {
        RenderError::Stateful(format!("limit range: unreadable min cpu {min_cpu:?}"))
    })?;
    let min_mem_bytes = parse_memory_bytes(&min_mem).ok_or_else(|| {
        RenderError::Stateful(format!("limit range: unreadable min memory {min_mem:?}"))
    })?;
    let request_cpu_milli = parse_cpu_milli(&request_cpu).ok_or_else(|| {
        RenderError::Stateful(format!(
            "limit range: unreadable default request cpu {request_cpu:?}"
        ))
    })?;
    let request_mem_bytes = parse_memory_bytes(&request_mem).ok_or_else(|| {
        RenderError::Stateful(format!(
            "limit range: unreadable default request memory {request_mem:?}"
        ))
    })?;
    if min_cpu_milli > default_cpu || default_cpu > max_cpu {
        return Err(RenderError::Stateful(format!(
            "limit range: container cpu bounds are not ordered (min {min_cpu_milli}m, default {default_cpu}m, max {max_cpu}m)"
        )));
    }
    if min_mem_bytes > default_mem || default_mem > max_mem {
        return Err(RenderError::Stateful(format!(
            "limit range: container memory bounds are not ordered (min {min_mem_bytes}, default {default_mem}, max {max_mem})"
        )));
    }
    if request_cpu_milli > max_cpu || min_cpu_milli > request_cpu_milli {
        return Err(RenderError::Stateful(format!(
            "limit range: default request cpu {request_cpu_milli}m is outside [{min_cpu_milli}m, {max_cpu}m]"
        )));
    }
    if request_mem_bytes > max_mem || min_mem_bytes > request_mem_bytes {
        return Err(RenderError::Stateful(format!(
            "limit range: default request memory {request_mem_bytes} is outside [{min_mem_bytes}, {max_mem}]"
        )));
    }
    if lr.pvc_default_storage.trim().is_empty()
        || lr.pvc_max_storage.trim().is_empty()
        || lr.pvc_min_storage.trim().is_empty()
    {
        return Err(RenderError::Stateful(
            "limit range: PVC admission layer missing (default/max/min storage are readings)"
                .into(),
        ));
    }
    let mut pvc = [0u64; 3];
    for (index, (field, value)) in [
        ("pvc default storage", lr.pvc_default_storage.trim()),
        ("pvc max storage", lr.pvc_max_storage.trim()),
        ("pvc min storage", lr.pvc_min_storage.trim()),
    ]
    .into_iter()
    .enumerate()
    {
        pvc[index] = parse_memory_bytes(value).ok_or_else(|| {
            RenderError::Stateful(format!("limit range: unreadable {field} {value:?}"))
        })?;
    }
    let (pvc_default, pvc_max, pvc_min) = (pvc[0], pvc[1], pvc[2]);
    if pvc_min > pvc_default || pvc_default > pvc_max {
        return Err(RenderError::Stateful(format!(
            "limit range: PVC storage bounds are not ordered (min {pvc_min}, default {pvc_default}, max {pvc_max})"
        )));
    }
    Ok(json!({
        "apiVersion": "v1",
        "kind": "LimitRange",
        "metadata": {
            "name": "cogneva-limits",
            "namespace": inputs.namespace,
            "labels": super::configmaps::helm_labels("resource-governance"),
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

    #[test]
    fn limit_range_quantities_reject_malformed_values_and_keep_small_units() {
        assert_eq!(parse_cpu_milli("0.5"), Some(500));
        assert_eq!(parse_cpu_milli("NaN"), None);
        assert_eq!(parse_cpu_milli("-1"), None);
        assert_eq!(parse_cpu_milli("1e300"), None);
        assert_eq!(parse_memory_bytes("1T"), Some(1_000_000_000_000));
        assert_eq!(parse_memory_bytes("-1Gi"), None);
        assert_eq!(parse_memory_bytes("1e300Gi"), None);
        assert_eq!(format_memory(1 << 30), "1Gi");
        assert_eq!(format_memory(1 << 20), "1Mi");
        assert_eq!(format_memory(1 << 10), "1Ki");
        assert_eq!(format_memory(1000), "1000");
    }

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
            raw: false,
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
    fn unordered_limit_range_bounds_are_refused() {
        let mut inp = inputs(None, LargestLimitSource::Unmeasured);
        inp.limit_range.min_memory = "32Gi".into();
        let docs = vec![workload("w", "100m", "1Gi")];
        let error = render(&inp, &docs).expect_err("min above default must refuse");
        assert!(format!("{error}").contains("not ordered"));
        let mut pvc = inputs(None, LargestLimitSource::Unmeasured);
        pvc.limit_range.pvc_min_storage = "2Gi".into();
        pvc.limit_range.pvc_default_storage = "1Gi".into();
        pvc.limit_range.pvc_max_storage = "10Gi".into();
        let error = render(&pvc, &[workload("w", "100m", "1Gi")])
            .expect_err("pvc min above default must refuse");
        assert!(format!("{error}").contains("not ordered"));
    }

    #[test]
    fn a_malformed_declared_limit_refuses_the_ceiling() {
        let mut inp = inputs(None, LargestLimitSource::Unmeasured);
        inp.limit_range.pvc_default_storage = "1Gi".into();
        inp.limit_range.pvc_min_storage = "1Gi".into();
        inp.limit_range.pvc_max_storage = "10Gi".into();
        let docs = vec![workload("w", "100m", "NaN")];
        let error = render(&inp, &docs).expect_err("malformed declared limit must refuse");
        assert!(format!("{error}").contains("unreadable declared memory limit"));
    }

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
