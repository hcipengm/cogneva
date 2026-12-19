//! The application front roles: `cogneva` (gateway) and `cogneva-edge` (A45).
//!
//! Their container bodies live beside the renderer as data; the delivery
//! supplies the single image input and the namespace. The edge exists only in
//! the multi-site profile. Every cogneva-code container takes `inputs.image`.

use super::{
    security_gateway::{set_config_checksum, set_images, set_resources},
    Inputs, Profile, RenderError,
};
use serde_json::{json, Value};

/// The NATS stream replication factor is the same derived member count as the
/// NATS StatefulSet: a multi-site cluster with two ready servers has two NATS
/// members, and a stream asking for three cannot be satisfied by two.
const NATS_STREAM_REPLICAS_ENV: &str = cog_core::env::NATS_STREAM_REPLICAS;

fn set_stream_replicas(doc: &mut Value, replicas: usize) -> Result<(), RenderError> {
    let value = json!(replicas.to_string());
    let mut seen = false;
    for section in ["containers", "initContainers"] {
        let Some(containers) = doc["spec"]["template"]["spec"][section].as_array_mut() else {
            continue;
        };
        for container in containers {
            let Some(env) = container.get_mut("env").and_then(Value::as_array_mut) else {
                continue;
            };
            for entry in env {
                if entry.get("name").and_then(Value::as_str) == Some(NATS_STREAM_REPLICAS_ENV) {
                    entry["value"] = value.clone();
                    seen = true;
                }
            }
        }
    }
    if !seen {
        return Err(RenderError::Stateful(format!(
            "workload shape has no {NATS_STREAM_REPLICAS_ENV} env to tie to the derived replicas"
        )));
    }
    Ok(())
}

fn shape(workload: &'static str, inputs: &Inputs) -> Result<Value, RenderError> {
    let mut doc =
        super::profile_shapes::shape(workload, inputs.profile, &inputs.namespace, &inputs.image)
            .ok_or_else(|| {
                RenderError::Stateful(format!("{workload} shape missing for this profile"))
            })?;
    doc["metadata"]["namespace"] = json!(inputs.namespace);
    set_images(&mut doc, &inputs.image);
    set_resources(&mut doc, workload, inputs)?;
    set_config_checksum(&mut doc, inputs)?;
    let replicas = super::stateful_replicas(inputs)?;
    set_stream_replicas(&mut doc, replicas)?;
    Ok(doc)
}

pub fn render(inputs: &Inputs) -> Result<Vec<Value>, RenderError> {
    let mut out = vec![shape("cogneva", inputs)?];
    if inputs.profile == Profile::Multi {
        out.push(shape("cogneva-edge", inputs)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::{fixture_limit_range, fixture_workload_resources, Inputs, Profile};
    use super::*;

    fn inputs(profile: Profile) -> Inputs {
        Inputs {
            namespace: "other-ns".into(),
            profile,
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
    fn the_front_roles_take_the_single_image_and_only_multi_has_the_edge() {
        let multi = render(&inputs(Profile::Multi)).unwrap();
        assert_eq!(multi.len(), 2);
        for doc in &multi {
            assert_eq!(doc["metadata"]["namespace"], "other-ns");
            for c in doc["spec"]["template"]["spec"]["containers"]
                .as_array()
                .unwrap()
            {
                assert_eq!(c["image"], "registry.example.invalid/cogneva:main-abc123");
            }
        }
        let single = render(&inputs(Profile::Single)).unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0]["metadata"]["name"], "cogneva");
        assert_eq!(
            single[0]["spec"]["template"]["spec"]["containers"][0]["resources"]["limits"]["memory"],
            "12Gi"
        );
        let mut changed = inputs(Profile::Single);
        changed
            .workload_resources
            .get_mut("cogneva")
            .unwrap()
            .limits_memory = "10Gi".into();
        let doc = render(&changed).unwrap();
        assert_eq!(
            doc[0]["spec"]["template"]["spec"]["containers"][0]["resources"]["limits"]["memory"],
            "10Gi"
        );
    }

    #[test]
    fn the_edge_mounts_the_worker_git_mirror_and_keeps_no_persistent_claim() {
        let multi = render(&inputs(Profile::Multi)).unwrap();
        let edge = multi
            .iter()
            .find(|d| d["metadata"]["name"] == "cogneva-edge")
            .unwrap();
        let pod = &edge["spec"]["template"]["spec"];
        let volumes = pod["volumes"].as_array().unwrap();
        assert!(
            volumes
                .iter()
                .all(|v| v.get("persistentVolumeClaim").is_none()),
            "the edge holds no state and must not claim a persistent volume"
        );
        let git = volumes
            .iter()
            .find(|v| v["name"] == "git-remote")
            .expect("the edge mounts the worker git mirror");
        assert_eq!(
            git["hostPath"]["path"], "/var/lib/cogneva-data/git-remote",
            "the seed path named by COGNEVA_GITOPS_REPO_URL must be mounted"
        );
        assert_eq!(git["hostPath"]["type"], "DirectoryOrCreate");
        let c = &pod["containers"][0];
        let mount = c["volumeMounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["mountPath"] == "/host-git")
            .expect("the local seed route reads /host-git");
        assert_eq!(mount["name"], "git-remote");
        assert_eq!(mount["readOnly"], true);
        let env = c["env"].as_array().unwrap();
        assert!(env
            .iter()
            .any(|e| e["name"] == "COGNEVA_GITOPS_REPO_URL" && e["value"] == "/host-git"));
        assert_eq!(
            c["imagePullPolicy"], "Always",
            "the edge image tag is re-pointed by rollout; a cached copy would be a different build"
        );
        assert_eq!(
            edge["metadata"]["annotations"]["cogneva.io/rollout-settle"], "non-blocking",
            "the exposed worker edge's measured startup must not hold the server rollout"
        );
        assert!(
            env.iter().any(|e| {
                e["name"] == "COGNEVA_MEMORY_ENABLED" && e["value"] == "false"
            }),
            "the stateless worker edge must not load and rebuild the shared memory index over the tunnel"
        );
    }
}
