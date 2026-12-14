//! The application front roles: `cogneva` (gateway) and `cogneva-edge` (A45).
//!
//! Their container bodies live beside the renderer as data; the delivery
//! supplies the single image input and the namespace. The edge exists only in
//! the multi-site profile. Every cogneva-code container takes `inputs.image`.

use super::{security_gateway::set_images, Inputs, Profile, RenderError};
use serde_json::{json, Value};

fn shape(workload: &'static str, inputs: &Inputs) -> Result<Value, RenderError> {
    let text = super::profile_shapes::shape(workload, inputs.profile).ok_or_else(|| {
        RenderError::Stateful(format!("{workload} shape missing for this profile"))
    })?;
    let mut doc: Value = serde_json::from_str(text)
        .map_err(|e| RenderError::Stateful(format!("app workload shape: {e}")))?;
    doc["metadata"]["namespace"] = json!(inputs.namespace);
    set_images(&mut doc, &inputs.image);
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
    use super::super::{fixture_limit_range, Inputs, Profile};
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
    }
}
