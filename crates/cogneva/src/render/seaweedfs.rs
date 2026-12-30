//! The object store: one `weed server` process with master, volume, filer and
//! S3 gateway, backed by a kept claim.
//!
//! The chart's `seaweedfs.yaml` and the rendered `seaweedfs` manifests are
//! the shape: a Recreate Deployment, a kept RWO claim, and a ClusterIP Service
//! on the S3 port. The claim carries no `resources` request on purpose — the
//! admission/volume loop owns claim sizes, and a literal here would be a second
//! author of that decision.

use serde_json::{json, Value};

use super::{labels, Inputs, Profile, PLACEMENT_LABEL, SITE_SERVER};

/// The pinned upstream image. A version bump is a code change with a test.
const SEAWEEDFS_IMAGE: &str = "chrislusf/seaweedfs:3.71";

// cap: fixed — the master's port in the four-process single pod; an address
// written in both the args and the container port.
const MASTER_PORT: u16 = 9333;
// cap: fixed — the volume server's port, where objects actually live; an address
// written in both the args and the container port.
const VOLUME_PORT: u16 = 8080;
// cap: fixed — the filer's port, the directory-shaped view over the volumes; an
// address.
const FILER_PORT: u16 = 8888;
// cap: fixed — the S3 gateway's port, the one the app signs requests against and
// the readiness probe waits on; an address.
pub(crate) const S3_PORT: u16 = 8333;

// cap: fixed — the startup probe contract: 60 attempts at five seconds is the
// five-minute budget for the slowest legitimate start.
const STARTUP_PERIOD_SECONDS: u64 = 5;
// cap: fixed — the startup probe contract's own timeout.
// wall: waits for the master to answer one probe inside the timeout / a miss
// leaves one startup-probe failure (the attempt budget decides whether the pod
// restarts) / it resumes with the next attempt.
const STARTUP_TIMEOUT_SECONDS: u64 = 5;
// cap: fixed — the startup probe contract's attempt budget.
const STARTUP_FAILURE_THRESHOLD: u64 = 60;
// cap: fixed — the liveness probe cadence; a running master answers cheaply.
const LIVENESS_PERIOD_SECONDS: u64 = 20;
// cap: fixed — the liveness probe timeout.
// wall: waits for one liveness answer inside the timeout / a miss leaves one
// liveness failure (the failure budget decides the restart) / it resumes with
// the next probe.
const LIVENESS_TIMEOUT_SECONDS: u64 = 10;
// cap: fixed — the liveness probe's failure budget.
const LIVENESS_FAILURE_THRESHOLD: u64 = 6;
// cap: fixed — the readiness probe cadence; the S3 gateway is checked there.
const READINESS_PERIOD_SECONDS: u64 = 10;
// cap: fixed — the readiness probe timeout.
// wall: waits for the S3 gateway to answer the readiness path inside the
// timeout / a miss leaves one readiness failure (the pod leaves the endpoints,
// nothing restarts) / it resumes with the next probe.
const READINESS_TIMEOUT_SECONDS: u64 = 10;
// cap: fixed — the readiness probe's failure budget.
const READINESS_FAILURE_THRESHOLD: u64 = 6;

const CLAIM: &str = "seaweedfs-pvc";
// cap: fixed — the live claim's declared starting size; the volume loop raises it.
const SEAWEEDFS_STORAGE: &str = "20Gi";
const SECRET_NAME: &str = cog_core::topology::SECRET_INTERNAL;
const S3_ACCESS_KEY_KEY: &str = "s3-access-key";
const S3_SECRET_KEY_KEY: &str = "s3-secret-key";

/// The gateway config is derived at container start from the two credential
/// keys instead of being stored as a third rendered JSON blob. Keeping a
/// separate `seaweedfs-s3.json` Secret key duplicated the same credentials and
/// let the file drift from the keys every other workload signs with; deriving
/// it here leaves `s3-access-key` / `s3-secret-key` as the single source.
const S3_CONFIG_SCRIPT: &str = r##"set -eu
umask 077
escape() {
  printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'
}
access="$(escape "${S3_ACCESS_KEY:-}")"
secret="$(escape "${S3_SECRET_KEY:-}")"
cat > /etc/seaweedfs/s3.json <<EOF
{
  "identities": [
    {
      "name": "cogneva",
      "credentials": [
        { "accessKey": "${access}", "secretKey": "${secret}" }
      ],
      "actions": ["Admin", "Read", "Write", "List", "Tagging"]
    }
  ]
}
EOF
exec /entrypoint.sh "$@""##;

/// Render the object store's claim, Deployment and Service.
pub fn render(inputs: &Inputs) -> Vec<Value> {
    vec![claim(inputs), deployment(inputs), service(inputs)]
}

fn claim(inputs: &Inputs) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "PersistentVolumeClaim",
        "metadata": {
            "name": CLAIM,
            "namespace": inputs.namespace,
            "labels": labels("seaweedfs", "objectstore"),
            "annotations": {"helm.sh/resource-policy": "keep"},
        },
        "spec": {
            "accessModes": ["ReadWriteOnce"],
            "resources": {"requests": {"storage": SEAWEEDFS_STORAGE}},
        },
    })
}

fn deployment(inputs: &Inputs) -> Value {
    let mut pod_spec = json!({
        "containers": [{
            "name": "seaweedfs",
            "image": SEAWEEDFS_IMAGE,
            "imagePullPolicy": "IfNotPresent",
            "command": ["/bin/sh", "-c"],
            "args": [
                S3_CONFIG_SCRIPT,
                "seaweedfs",
                "server",
                "-dir=/data",
                format!("-master.port={MASTER_PORT}"),
                format!("-volume.port={VOLUME_PORT}"),
                "-filer",
                format!("-filer.port={FILER_PORT}"),
                "-s3",
                format!("-s3.port={S3_PORT}"),
                "-s3.config=/etc/seaweedfs/s3.json",
            ],
            "env": [
                {
                    "name": "S3_ACCESS_KEY",
                    "valueFrom": {"secretKeyRef": {
                        "name": SECRET_NAME,
                        "key": S3_ACCESS_KEY_KEY,
                        "optional": true,
                    }},
                },
                {
                    "name": "S3_SECRET_KEY",
                    "valueFrom": {"secretKeyRef": {
                        "name": SECRET_NAME,
                        "key": S3_SECRET_KEY_KEY,
                        "optional": true,
                    }},
                },
            ],
            "ports": [
                {"name": "s3", "containerPort": S3_PORT, "protocol": "TCP"},
                {"name": "master", "containerPort": MASTER_PORT, "protocol": "TCP"},
                {"name": "filer", "containerPort": FILER_PORT, "protocol": "TCP"},
            ],
            "startupProbe": {
                "httpGet": {"path": "/cluster/status", "port": "master"},
                "periodSeconds": STARTUP_PERIOD_SECONDS,
                "timeoutSeconds": STARTUP_TIMEOUT_SECONDS,
                "failureThreshold": STARTUP_FAILURE_THRESHOLD,
            },
            "livenessProbe": {
                "httpGet": {"path": "/cluster/status", "port": "master"},
                "periodSeconds": LIVENESS_PERIOD_SECONDS,
                "timeoutSeconds": LIVENESS_TIMEOUT_SECONDS,
                "failureThreshold": LIVENESS_FAILURE_THRESHOLD,
            },
            "readinessProbe": {
                "exec": {"command": [
                    "/bin/sh",
                    "-c",
                    format!("wget -qS -O /dev/null http://127.0.0.1:{S3_PORT}/ 2>&1 | grep -q 'HTTP/1.1'"),
                ]},
                "periodSeconds": READINESS_PERIOD_SECONDS,
                "timeoutSeconds": READINESS_TIMEOUT_SECONDS,
                "failureThreshold": READINESS_FAILURE_THRESHOLD,
            },
            "volumeMounts": [
                {"name": "data", "mountPath": "/data"},
                {"name": "s3-config", "mountPath": "/etc/seaweedfs"},
            ],
        }],
        "volumes": [
            {"name": "data", "persistentVolumeClaim": {"claimName": CLAIM}},
            {"name": "s3-config", "emptyDir": {}},
        ],
    });
    if inputs.profile == Profile::Multi {
        pod_spec["nodeSelector"] = json!({PLACEMENT_LABEL: SITE_SERVER});
    }
    json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": {
            "name": "seaweedfs",
            "namespace": inputs.namespace,
            "labels": labels("seaweedfs", "objectstore"),
        },
        "spec": {
            "strategy": {"type": "Recreate"},
            "selector": {"matchLabels": labels("seaweedfs", "objectstore")},
            "template": {
                "metadata": {"labels": labels("seaweedfs", "objectstore")},
                "spec": pod_spec,
            },
        },
    })
}

fn service(inputs: &Inputs) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {
            "name": "seaweedfs",
            "namespace": inputs.namespace,
            "labels": labels("seaweedfs", "objectstore"),
        },
        "spec": {
            "type": "ClusterIP",
            "selector": labels("seaweedfs", "objectstore"),
            "ports": [{"name": "s3", "port": S3_PORT, "targetPort": "s3", "protocol": "TCP"}],
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::test_fixtures;

    #[test]
    fn it_renders_the_claim_deployment_and_service() {
        let docs = render(&test_fixtures::a());
        assert_eq!(docs.len(), 3);
        assert_eq!(docs[0]["kind"], "PersistentVolumeClaim");
        assert_eq!(
            docs[0]["metadata"]["annotations"]["helm.sh/resource-policy"],
            "keep"
        );
        assert_eq!(
            docs[0]["spec"]["resources"]["requests"]["storage"],
            SEAWEEDFS_STORAGE
        );
        assert_eq!(docs[1]["kind"], "Deployment");
        assert_eq!(docs[1]["spec"]["strategy"]["type"], "Recreate");
        assert_eq!(docs[2]["kind"], "Service");
        assert_eq!(docs[2]["spec"]["ports"][0]["port"], S3_PORT);
        assert_eq!(docs[2]["spec"]["ports"][0]["targetPort"], "s3");
    }

    #[test]
    fn placement_is_the_server_site_only_in_multi_and_never_a_node_name() {
        let docs = render(&test_fixtures::a());
        let pod = &docs[1]["spec"]["template"]["spec"];
        assert_eq!(pod["nodeSelector"][PLACEMENT_LABEL], SITE_SERVER);
        let text = serde_json::to_string(&docs).unwrap();
        assert!(!text.contains("nodeName"));

        let mut single = test_fixtures::a();
        single.profile = Profile::Single;
        let docs = render(&single);
        assert!(docs[1]["spec"]["template"]["spec"]
            .get("nodeSelector")
            .is_none());
    }

    #[test]
    fn the_s3_identity_is_derived_from_the_credential_keys_not_a_separate_file() {
        let docs = render(&test_fixtures::a());
        let pod = &docs[1]["spec"]["template"]["spec"];
        let container = &pod["containers"][0];
        let env = container["env"].as_array().unwrap();
        for (name, key) in [
            ("S3_ACCESS_KEY", S3_ACCESS_KEY_KEY),
            ("S3_SECRET_KEY", S3_SECRET_KEY_KEY),
        ] {
            let entry = env
                .iter()
                .find(|entry| entry["name"] == name)
                .unwrap_or_else(|| panic!("missing {name}"));
            let reference = &entry["valueFrom"]["secretKeyRef"];
            assert_eq!(reference["name"], SECRET_NAME);
            assert_eq!(reference["key"], key);
            assert_eq!(reference["optional"], true);
        }
        assert!(pod["volumes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|volume| volume["secret"].is_null()));
        assert_eq!(container["volumeMounts"][1]["readOnly"], Value::Null);
        let script = container["args"][0].as_str().unwrap();
        assert!(script.contains("/etc/seaweedfs/s3.json"));
        assert!(script.contains("${S3_ACCESS_KEY"));
        assert!(script.contains("${S3_SECRET_KEY"));
        let text = serde_json::to_string(&docs).unwrap();
        for forbidden in ["seaweedfs-s3.json", "hostPath", "/var/lib/"] {
            assert!(!text.contains(forbidden), "found {forbidden}");
        }
    }

    #[test]
    fn the_ports_in_the_args_are_the_declared_ports() {
        let docs = render(&test_fixtures::a());
        let container = &docs[1]["spec"]["template"]["spec"]["containers"][0];
        let args = container["args"].as_array().unwrap();
        let text = serde_json::to_string(args).unwrap();
        for port in [MASTER_PORT, VOLUME_PORT, FILER_PORT, S3_PORT] {
            assert!(text.contains(&port.to_string()), "arg port {port} missing");
        }
        assert_eq!(container["ports"][0]["containerPort"], S3_PORT);
        assert!(container["readinessProbe"]["exec"]["command"][2]
            .as_str()
            .unwrap()
            .contains(&format!("127.0.0.1:{S3_PORT}")));
    }
}
