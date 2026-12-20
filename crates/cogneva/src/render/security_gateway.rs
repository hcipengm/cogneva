//! `cogneva-security-gateway`, ported into the renderer (A45).
//!
//! The shape lives beside the renderer as data; the delivery supplies the one
//! image input and the namespace. Every container that runs cogneva code takes
//! `inputs.image` -- the single tag the delivery gate checks.

use super::{ContainerResources, Inputs, Profile, RenderError};
use serde_json::{json, Value};

/// Set every cogneva-code container (containers and initContainers) to the one
/// image input. Third-party images are left untouched.
/// Write the live declaration reading into the main container's resources.
/// An absent reading is refused: a container with no resources would be given
/// the admission default, not a frozen constant.
pub(crate) fn set_resources(
    doc: &mut Value,
    workload: &str,
    inputs: &Inputs,
) -> Result<(), RenderError> {
    let res: &ContainerResources = inputs.workload_resources.get(workload).ok_or_else(|| {
        RenderError::Stateful(format!(
            "workload resources reading missing for {workload}: the renderer writes the live declaration, not a constant"
        ))
    })?;
    for (field, value) in [
        ("requests_cpu", &res.requests_cpu),
        ("requests_memory", &res.requests_memory),
        ("limits_cpu", &res.limits_cpu),
        ("limits_memory", &res.limits_memory),
    ] {
        if value.trim().is_empty() {
            return Err(RenderError::Stateful(format!(
                "workload resources reading for {workload} has an empty {field}: a declaration must be a quantity"
            )));
        }
    }
    doc["spec"]["template"]["spec"]["containers"][0]["resources"] = json!({
        "requests": {"cpu": res.requests_cpu.trim(), "memory": res.requests_memory.trim()},
        "limits": {"cpu": res.limits_cpu.trim(), "memory": res.limits_memory.trim()}
    });
    Ok(())
}

/// Write the shared config fingerprint into the Pod template's annotations.
pub(crate) fn set_config_checksum(doc: &mut Value, inputs: &Inputs) -> Result<(), RenderError> {
    let checksum = super::configmaps::config_checksum(inputs)?;
    let annotations = doc
        .pointer_mut("/spec/template/metadata/annotations")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            RenderError::Stateful(
                "Pod template has no annotations object for checksum/config".into(),
            )
        })?;
    annotations.insert("checksum/config".into(), json!(checksum));
    Ok(())
}

pub(crate) fn set_images(doc: &mut Value, image: &str) {
    let Some(spec) = doc.pointer_mut(cog_core::contract::env_supersede::POD_TEMPLATE) else {
        return;
    };
    for key in ["containers", "initContainers"] {
        if let Some(list) = spec.get_mut(key).and_then(Value::as_array_mut) {
            for c in list {
                if let Some(img) = c.get("image").and_then(Value::as_str) {
                    if img
                        .rsplit('/')
                        .next()
                        .unwrap_or(img)
                        .starts_with("cogneva:")
                    {
                        c["image"] = json!(image);
                    }
                }
            }
        }
    }
}

pub fn render(inputs: &Inputs) -> Result<Value, RenderError> {
    let mut doc = super::profile_shapes::shape(
        cog_core::topology::SECURITY_GATEWAY,
        inputs.profile,
        &inputs.namespace,
        &inputs.image,
    )
    .ok_or_else(|| {
        RenderError::Stateful("security-gateway shape missing for this profile".into())
    })?;
    doc["metadata"]["namespace"] = json!(inputs.namespace);
    // Explicitly pin the pod to the CNI network namespace. Older manifests set
    // hostNetwork: true and client-side apply kept that field when the ported
    // shape stopped emitting it, which made every replica contend for the same
    // host ports and made a second HPA replica unschedulable.
    if let Some(pod) = doc
        .pointer_mut(cog_core::contract::env_supersede::POD_TEMPLATE)
        .and_then(Value::as_object_mut)
    {
        pod.insert("hostNetwork".into(), json!(false));
        pod.insert("dnsPolicy".into(), json!("ClusterFirst"));
    }
    set_images(&mut doc, &inputs.image);
    set_resources(&mut doc, cog_core::topology::SECURITY_GATEWAY, inputs)?;
    set_config_checksum(&mut doc, inputs)?;
    if inputs.profile == Profile::Multi {
        if let Some(envs) = doc
            .pointer_mut("/spec/template/spec/containers/0/env")
            .and_then(Value::as_array_mut)
        {
            for (name, value) in super::configmaps::redis_sentinel_env(&inputs.namespace) {
                envs.push(json!({"name": name, "value": value}));
            }
        }
    }
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::super::{fixture_limit_range, fixture_workload_resources, Inputs, Profile};
    use super::*;

    fn inputs() -> Inputs {
        Inputs {
            namespace: "other-ns".into(),
            profile: Profile::Multi,
            ready_servers: 2,
            image: "registry.example.invalid/cogneva:main-abc123".into(),
            secrets_create: false,
            gateway_max_replicas: 2,
            security_gateway_max_replicas: 2,
            limit_range: fixture_limit_range(),
            workload_resources: fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
            raw: false,
        }
    }

    #[test]
    fn the_pod_explicitly_clears_the_legacy_host_network_flag() {
        for profile in [Profile::Single, Profile::Standard, Profile::Multi] {
            let mut inputs = inputs();
            inputs.profile = profile;
            let doc = render(&inputs).unwrap();
            let pod = &doc["spec"]["template"]["spec"];
            assert_eq!(pod["hostNetwork"], false, "{profile:?}");
            assert_eq!(pod["dnsPolicy"], "ClusterFirst", "{profile:?}");
        }
    }

    #[test]
    fn the_container_takes_the_single_image_input_and_the_namespace() {
        let doc = render(&inputs()).unwrap();
        assert_eq!(doc["kind"], "Deployment");
        assert_eq!(doc["metadata"]["name"], "cogneva-security-gateway");
        assert_eq!(doc["metadata"]["namespace"], "other-ns");
        let c = &doc["spec"]["template"]["spec"]["containers"][0];
        assert_eq!(c["image"], "registry.example.invalid/cogneva:main-abc123");
        let mut again = doc.clone();
        set_images(&mut again, "registry.example.invalid/cogneva:main-abc123");
        assert_eq!(again, doc, "setting the same image is idempotent");
        assert_eq!(c["resources"]["limits"]["cpu"], "500m");
        let mut changed = inputs();
        changed
            .workload_resources
            .get_mut("cogneva-security-gateway")
            .unwrap()
            .limits_cpu = "900m".into();
        let doc2 = render(&changed).unwrap();
        assert_eq!(
            doc2["spec"]["template"]["spec"]["containers"][0]["resources"]["limits"]["cpu"], "900m",
            "a changed reading moves the rendered resources"
        );
    }

    #[test]
    fn the_multi_profile_names_the_sentinel_endpoint_and_others_do_not() {
        let multi = render(&inputs()).unwrap();
        let env = multi["spec"]["template"]["spec"]["containers"][0]["env"]
            .as_array()
            .unwrap();
        assert!(env.iter().any(|e| e["name"] == "COGNEVA_REDIS_SENTINELS"
            && e["value"] == "redis-sentinel.other-ns.svc.cluster.local:26379"));
        assert!(env
            .iter()
            .any(|e| e["name"] == "COGNEVA_REDIS_MASTER_NAME" && e["value"] == "cogneva-master"));
        let mut single = inputs();
        single.profile = Profile::Single;
        let single_doc = render(&single).unwrap();
        let env = single_doc["spec"]["template"]["spec"]["containers"][0]["env"]
            .as_array()
            .unwrap();
        assert!(!env.iter().any(|e| e["name"] == "COGNEVA_REDIS_SENTINELS"));
    }
}
