//! `cogneva-evolution`, ported into the renderer (A45), including its init
//! container `seed-source`. Both containers take the single image input.

use super::{
    security_gateway::{set_config_checksum, set_images, set_resources},
    Inputs, RenderError,
};
use cog_core::topology::EVOLUTION;
use serde_json::{json, Value};

pub fn render(inputs: &Inputs) -> Result<Value, RenderError> {
    let text = super::profile_shapes::shape(EVOLUTION, inputs.profile)
        .ok_or_else(|| RenderError::Stateful("evolution shape missing for this profile".into()))?;
    let mut doc: Value = super::profile_shapes::materialize(text)
        .map_err(|e| RenderError::Stateful(format!("evolution shape: {e}")))?;
    doc["metadata"]["namespace"] = json!(inputs.namespace);
    set_images(&mut doc, &inputs.image);
    set_resources(&mut doc, EVOLUTION, inputs)?;
    set_config_checksum(&mut doc, inputs)?;
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::super::{fixture_limit_range, fixture_workload_resources, Inputs, Profile};
    use super::*;

    #[test]
    fn init_and_main_containers_both_take_the_single_image_input() {
        let inputs = Inputs {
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
        };
        let doc = render(&inputs).unwrap();
        let pod = &doc["spec"]["template"]["spec"];
        assert_eq!(pod["containers"][0]["name"], "cogneva");
        assert_eq!(
            pod["containers"][0]["image"],
            "registry.example.invalid/cogneva:main-abc123"
        );
        assert_eq!(pod["initContainers"][0]["name"], "seed-source");
        assert_eq!(
            pod["initContainers"][0]["image"],
            "registry.example.invalid/cogneva:main-abc123"
        );
        assert_eq!(doc["metadata"]["namespace"], "other-ns");
    }
}
