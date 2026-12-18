//! Generated governance calibration group — owned by the typed renderer.
use super::ObservabilityFile;
use crate::render::asset_defaults::{
    GOVERNANCE_VALUES_K3S_MULTI, GOVERNANCE_VALUES_K3S_SINGLE, GOVERNANCE_VALUES_K8S_STANDARD,
};

pub(super) const FILES: &[ObservabilityFile] = &[
    ObservabilityFile {
        path: "governance/values.resource-governance.k3s-single.yaml",
        contents: GOVERNANCE_VALUES_K3S_SINGLE,
    },
    ObservabilityFile {
        path: "governance/values.resource-governance.k3s-multi.yaml",
        contents: GOVERNANCE_VALUES_K3S_MULTI,
    },
    ObservabilityFile {
        path: "governance/values.resource-governance.k8s-standard.yaml",
        contents: GOVERNANCE_VALUES_K8S_STANDARD,
    },
];
