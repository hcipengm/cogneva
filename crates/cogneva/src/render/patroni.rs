//! The database's HA shape: Patroni over the Kubernetes API as its DCS.
//!
//! Why the renderer emits this instead of the chart's single-replica
//! Postgres: the live multi-site data plane is Patroni with a synchronous pair,
//! and the `postgres`/`postgres-nodeport` Services follow the leader through
//! the `role=primary` selector. A delivery that also carried the chart's
//! single-replica StatefulSet, its headless Service and the bootstrap Job was
//! rejected on immutable fields (the Service's clusterIP, the Job's template)
//! and stalled the deployer for eight hours. The profile now disables the
//! single-replica shape; this module is what runs in its place.
//!
//! What is **not** here: the credentials Secret. The delivery never carries
//! secret values (the export gate refuses them); `init-secrets.sh` creates
//! `patroni-credentials` and the pod reads it at start, substituting the
//! placeholders below. The ConfigMap therefore carries placeholders, not
//! passwords.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{Inputs, Profile};
use crate::pg_wal_archive::{WAL_ARCHIVE_PORT, WAL_ARCHIVE_PREFIX};
use cog_core::topology::LABEL_DATABASE_VOLUME;

/// The DCS scope and the cluster label every object of the pair agrees on.
// cap: fixed — the Patroni scope is the cluster's identity in the DCS; a rename
// would orphan the running leader's lock, not re-size anything.
const CLUSTER: &str = "cogneva-pg2";
/// The pair: a synchronous primary and its synchronous standby.
// cap: fixed — the synchronous-replication pair is the shape the spec fixes
// (A31), not a capacity the cluster can grow.
const REPLICAS: u64 = 2;
/// The Patroni image, built from `deploy/patroni/Dockerfile` and pushed to the
/// site registry; the version is the image's own tag. The registry's node port
/// is the renderer's declaration, not a second literal.
// cap: fixed — an image reference, not a capacity.
pub(crate) fn image() -> String {
    format!("localhost:{}/patroni:16", super::WRITER_REGISTRY_NODE_PORT)
}
/// Where the credentials live. The Secret is created by the installer, never by
/// this renderer.
const CREDENTIALS_SECRET: &str = "patroni-credentials";
// cap: fixed — the database volume's class: the hot disk the data lives on.
// The claim is per instance (the volume template) and follows this class.
pub(crate) const STORAGE_CLASS: &str = "local-path-hot";
// cap: fixed — the database volume's request; the growth is a storage decision
// (the quota's requests.storage), not a format.
const STORAGE: &str = "10Gi";
// cap: fixed — the database's protocol port (PostgreSQL).
const POSTGRES_PORT: u16 = 5432;
// PostgreSQL refuses a data directory that is group-writable; kubelet's
// fsGroup pass resets an existing volume root to 2770 on every pod start, so
// the replica would come back without a running database. Restore the mode
// owned by postgres before patroni starts it.
const DATA_DIR_PERMISSIONS_SCRIPT: &str =
    "if [ -d /home/postgres/pgdata ]; then chmod 0700 /home/postgres/pgdata; fi";
// cap: fixed — Patroni's REST API port (the DCS health face the probes read).
const PATRONI_PORT: u16 = 8008;
// cap: fixed — the NodePort outside clients already dial; changing it moves
// every external client at once.
const POSTGRES_NODE_PORT: u16 = 30432;
// cap: fixed — when a write-idle primary switches to a fresh WAL segment so
// the archive tail is not an open segment of unbounded age; the WAL protocol's
// own idle handoff, not a capacity.
// wall: waits for the idle primary's archive handoff interval / a missed handoff leaves the open segment unarchived until the next write or timeout / resumes on the next timeout tick.
const WAL_ARCHIVE_TIMEOUT_SECONDS: u64 = 60;
// cap: fixed — the sidecar's probe cadence on loopback (the same kubelet
// contract as the Patroni pair's readiness probe).
const WAL_SIDECAR_PROBE_PERIOD_SECONDS: u64 = 10;
// cap: fixed — the sidecar probe's own response window on loopback, matching the kubelet's Patroni probe.
// wall: waits for one loopback /healthz answer inside the timeout / a miss leaves one probe failure and restarts after the failure budget / resumes with the next probe.
const WAL_SIDECAR_PROBE_RESPONSE_SECONDS: u64 = 1;
// cap: fixed — the sidecar probe's failure budget, same kubelet contract as Patroni readiness.
const WAL_SIDECAR_PROBE_FAILURES: u64 = 3;

// cap: fixed — the readiness probe contract (the live object's pair); the
// kubelet defaults are idle-node numbers.
// wall: waits for Patroni's /readiness inside the timeout / a miss leaves one
// readiness failure and the pod leaves the endpoints, nothing restarts / it
// resumes with the next probe.
const READINESS_PERIOD_SECONDS: u64 = 10;
// cap: fixed — the adopted object's timeout: Patroni's REST API answers over
// the pod's own loopback, so 10s would be waiting on nothing.
// wall: waits for one readiness answer inside the timeout / a miss leaves one
// readiness failure and the pod leaves the endpoints / it resumes next probe.
const READINESS_TIMEOUT_SECONDS: u64 = 1;
// cap: fixed — the adopted object's failure budget; with a 10s period it keeps
// the pod in the leader Service through two missed answers (30s).
// wall: same contract, the failure budget half.
const READINESS_FAILURE_THRESHOLD: u64 = 3;

/// Render the Patroni pair for the multi-site profile; nothing elsewhere.
pub fn render(inputs: &Inputs) -> Result<Vec<Value>, super::RenderError> {
    if inputs.profile != Profile::Multi {
        return Ok(Vec::new());
    }
    Ok(vec![
        service_account(inputs),
        role(inputs),
        role_binding(inputs),
        config(inputs),
        headless_service(inputs),
        dcs_service(inputs),
        primary_service(inputs),
        primary_node_port_service(inputs),
        stateful_set(inputs)?,
    ])
}

fn labels() -> Value {
    json!({"application": "patroni", "cluster-name": CLUSTER})
}

fn service_account(inputs: &Inputs) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "ServiceAccount",
        "metadata": {"name": "patroni", "namespace": inputs.namespace},
    })
}

fn role(inputs: &Inputs) -> Value {
    json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "Role",
        "metadata": {"name": "patroni", "namespace": inputs.namespace},
        "rules": [
            // The leader lock and the DCS state live in endpoints, configmaps
            // and pods; Patroni 4 also stores the lock in a Lease.
            {"apiGroups": [""], "resources": ["endpoints", "configmaps", "pods"],
             "verbs": ["get", "list", "watch", "create", "update", "patch", "delete"]},
            // The leader points the primary Services' Endpoints at itself.
            {"apiGroups": [""], "resources": ["services"],
             "verbs": ["get", "list", "watch", "create", "update", "patch"]},
            // Without the Lease verbs the lock is refused and nobody bootstraps.
            {"apiGroups": ["coordination.k8s.io"], "resources": ["leases"],
             "verbs": ["get", "list", "watch", "create", "update", "patch", "delete"]},
        ],
    })
}

fn role_binding(inputs: &Inputs) -> Value {
    json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "RoleBinding",
        "metadata": {"name": "patroni", "namespace": inputs.namespace},
        "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": "patroni"},
        "subjects": [{"kind": "ServiceAccount", "name": "patroni", "namespace": inputs.namespace}],
    })
}

/// The Patroni document: placeholders only, substituted from the credentials
/// Secret by the pod at start.
fn config(inputs: &Inputs) -> Value {
    let document = format!(
        r#"scope: {CLUSTER}
namespace: {namespace}
name: __PATRONI_NAME__
kubernetes:
  labels:
    application: patroni
    cluster-name: {CLUSTER}
  role_label: role
  use_endpoints: false
  pod_ip: __POD_IP__
  ports:
    - {{name: postgresql, port: {POSTGRES_PORT}}}
    - {{name: patroni, port: {PATRONI_PORT}}}
bootstrap:
  dcs:
    # keep: without this expiry a dead primary's lock never leaves the DCS and
    # the standby cannot take over; the lease's own clock is the only expiry.
    ttl: 30
    loop_wait: 10
    retry_timeout: 10
    maximum_lag_on_failover: 1048576
    synchronous_mode: true
    postgresql:
      parameters:
        max_connections: 200
        unix_socket_directories: /tmp
        archive_mode: on
        archive_timeout: {WAL_ARCHIVE_TIMEOUT_SECONDS}
        archive_command: 'wget -q -O /dev/null --post-file=%p http://127.0.0.1:{WAL_ARCHIVE_PORT}/wal/%f'

  initdb:
    - encoding: UTF8
    - data-checksums
postgresql:
  listen: 0.0.0.0:{POSTGRES_PORT}
  connect_address: __POD_IP__:{POSTGRES_PORT}
  data_dir: /home/postgres/pgdata
  pg_hba:
    - local all all trust
    - host all all 0.0.0.0/0 md5
    - host replication replicator 0.0.0.0/0 md5
    - host replication replicator ::/0 md5
  authentication:
    superuser:
      username: postgres
      password: __SUPERUSER__
    replication:
      username: replicator
      password: __REPLICATION__
    rewind:
      username: rewind_user
      password: __REWIND__
restapi:
  listen: 0.0.0.0:{PATRONI_PORT}
  connect_address: __POD_IP__:{PATRONI_PORT}
"#,
        namespace = inputs.namespace,
    );
    json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {"name": "patroni-config", "namespace": inputs.namespace},
        "data": {"patroni.yml": document},
    })
}

/// The per-instance DNS the StatefulSet's pods resolve through.
fn headless_service(inputs: &Inputs) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {"name": "patroni-headless", "namespace": inputs.namespace},
        "spec": {
            "clusterIP": "None",
            // A standby that is not ready yet still has to be reachable: the
            // primary's rewind and the bootstrap's discovery dial it by name.
            "publishNotReadyAddresses": true,
            "selector": labels(),
            "ports": [
                {"name": "postgresql", "port": POSTGRES_PORT, "targetPort": "postgresql"},
                {"name": "patroni", "port": PATRONI_PORT, "targetPort": "patroni"},
            ],
        },
    })
}

/// The DCS-named Service, also following the leader. The DCS itself is
/// ConfigMaps (and, on Patroni 4, Leases) — `use_endpoints: false` — so nothing
/// writes this Service's Endpoints, and a Service without a selector would have
/// none. The live object carries the selector; a render that dropped it would
/// leave the name resolvable but empty.
fn dcs_service(inputs: &Inputs) -> Value {
    let mut selector = labels();
    if let Some(map) = selector.as_object_mut() {
        map.insert("role".into(), json!("primary"));
    }
    json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {"name": CLUSTER, "namespace": inputs.namespace},
        "spec": {
            "selector": selector,
            "ports": [
                {"name": "postgresql", "port": POSTGRES_PORT, "targetPort": "postgresql"},
                {"name": "patroni", "port": PATRONI_PORT, "targetPort": "patroni"},
            ],
        },
    })
}

/// The application's read-write endpoint: follows the leader by its label.
fn primary_service(inputs: &Inputs) -> Value {
    let mut selector = labels();
    if let Some(map) = selector.as_object_mut() {
        map.insert("role".into(), json!("primary"));
    }
    json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {"name": "postgres", "namespace": inputs.namespace},
        "spec": {
            "selector": selector,
            "ports": [{"name": "postgres", "port": POSTGRES_PORT, "targetPort": POSTGRES_PORT}],
        },
    })
}

/// The same leader for clients outside the cluster.
fn primary_node_port_service(inputs: &Inputs) -> Value {
    let mut selector = labels();
    if let Some(map) = selector.as_object_mut() {
        map.insert("role".into(), json!("primary"));
    }
    json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {"name": "postgres-nodeport", "namespace": inputs.namespace},
        "spec": {
            "type": "NodePort",
            "selector": selector,
            "ports": [{
                "name": "postgres",
                "port": POSTGRES_PORT,
                "targetPort": POSTGRES_PORT,
                "nodePort": POSTGRES_NODE_PORT,
            }],
        },
    })
}

fn config_checksum(inputs: &Inputs) -> Result<String, super::RenderError> {
    super::configmaps::config_checksum(inputs)
}

fn patroni_config_checksum(inputs: &Inputs) -> String {
    let doc = config(inputs);
    let text = doc["data"]["patroni.yml"].as_str().unwrap_or_default();
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn stateful_set(inputs: &Inputs) -> Result<Value, super::RenderError> {
    let checksum = config_checksum(inputs)?;
    let patroni_checksum = patroni_config_checksum(inputs);
    Ok(json!({
        "apiVersion": "apps/v1",
        "kind": "StatefulSet",
        "metadata": {"name": "patroni", "namespace": inputs.namespace},
        "spec": {
            "serviceName": "patroni-headless",
            "replicas": REPLICAS,
            // Both instances may start together: the DCS elects one.
            "podManagementPolicy": "Parallel",
            "selector": {"matchLabels": labels()},
            "template": {
                "metadata": {
                    "labels": labels(),
                    "annotations": {
                        "checksum/config": checksum,
                        "checksum/patroni-config": patroni_checksum,
                    },
                },
                "spec": {
                    "serviceAccountName": "patroni",
                    "nodeSelector": {super::PLACEMENT_LABEL: super::SITE_SERVER},
                    "affinity": {
                        "podAntiAffinity": {
                            "preferredDuringSchedulingIgnoredDuringExecution": [{
                                "weight": 100,
                                "podAffinityTerm": {
                                    "topologyKey": "kubernetes.io/hostname",
                                    "labelSelector": {"matchLabels": {"application": "patroni"}},
                                },
                            }],
                        },
                    },
                    "securityContext": {
                        "runAsUser": 70,
                        "runAsGroup": 70,
                        "fsGroup": 70,
                        "fsGroupChangePolicy": "OnRootMismatch",
                    },
                    "initContainers": [{
                        "name": "fix-data-permissions",
                        "image": image(),
                        "imagePullPolicy": "IfNotPresent",
                        "command": ["sh", "-c", DATA_DIR_PERMISSIONS_SCRIPT],
                        "volumeMounts": [
                            {"name": "data", "mountPath": "/home/postgres"},
                        ],
                    }],
                    "containers": [{
                        "name": "patroni",
                        "image": image(),
                        "imagePullPolicy": "IfNotPresent",
                        "command": ["sh", "-c", SUBSTITUTE_SCRIPT],
                        "env": [
                            {"name": "PATRONI_NAME", "valueFrom": {"fieldRef": {"fieldPath": "metadata.name"}}},
                            {"name": "PATRONI_KUBERNETES_NAMESPACE", "value": inputs.namespace},
                            {"name": "PATRONI_KUBERNETES_POD_IP", "valueFrom": {"fieldRef": {"fieldPath": "status.podIP"}}},
                            {"name": "PATRONI_SUPERUSER_PASSWORD", "valueFrom": {"secretKeyRef": {"name": CREDENTIALS_SECRET, "key": "superuser-password"}}},
                            {"name": "PATRONI_REPLICATION_PASSWORD", "valueFrom": {"secretKeyRef": {"name": CREDENTIALS_SECRET, "key": "replication-password"}}},
                            {"name": "PATRONI_REWIND_PASSWORD", "valueFrom": {"secretKeyRef": {"name": CREDENTIALS_SECRET, "key": "rewind-password"}}},
                        ],
                        "ports": [
                            {"name": "postgresql", "containerPort": POSTGRES_PORT},
                            {"name": "patroni", "containerPort": PATRONI_PORT},
                        ],
                        "readinessProbe": {
                            "httpGet": {"path": "/readiness", "port": "patroni"},
                            "periodSeconds": READINESS_PERIOD_SECONDS,
                            "timeoutSeconds": READINESS_TIMEOUT_SECONDS,
                            "failureThreshold": READINESS_FAILURE_THRESHOLD,
                        },
                        // The live pair's own numbers, set when it was
                        // adopted; a render that declares the chart's smaller
                        // defaults would take the primary's headroom away on the
                        // next apply.
                        "resources": {
                            "requests": {"cpu": "2080m", "memory": "960Mi"},
                            "limits": {"cpu": "2980m", "memory": "1600Mi"},
                        },
                        "volumeMounts": [
                            {"name": "data", "mountPath": "/home/postgres"},
                            {"name": "config", "mountPath": "/etc/patroni"},
                            // PostgreSQL's dynamic shared memory lives on /dev/shm.
                            // Without a volume of its own the container falls back to
                            // the container runtime's default tmpfs, which is far
                            // smaller than the pod's memory limit and truncates
                            // parallel-query segments and the shared-memory calls
                            // staged there. The memory-backed emptyDir has no fixed
                            // sizeLimit: it is bounded by the pod's own memory limit,
                            // never by a number declared here.
                            {"name": "shm", "mountPath": "/dev/shm"},
                        ],
                    }, {
                        "name": "wal-archive",
                        "image": inputs.image,
                        "imagePullPolicy": "Always",
                        "args": ["wal-archive-server"],
                        "securityContext": {
                            "runAsNonRoot": true,
                            "runAsUser": 1001,
                            "runAsGroup": 1001,
                        },
                        "env": [
                            {"name": "TZ", "value": super::defaults::CLUSTER_TIMEZONE},
                            {"name": cog_core::paths::CONFIG_PATH_ENV, "value": super::config_file_path()},
                            {"name": crate::pg_wal_archive::WAL_ARCHIVE_PREFIX_ENV, "value": WAL_ARCHIVE_PREFIX},
                            {"name": "S3_ACCESS_KEY", "valueFrom": {"secretKeyRef": {"name": cog_core::topology::SECRET_INTERNAL, "key": "s3-access-key"}}},
                            {"name": "S3_SECRET_KEY", "valueFrom": {"secretKeyRef": {"name": cog_core::topology::SECRET_INTERNAL, "key": "s3-secret-key"}}},
                        ],
                        "ports": [{"name": "wal-archive", "containerPort": WAL_ARCHIVE_PORT}],
                        // The listener binds loopback so only Patroni in this pod can
                        // post WAL; kubelet HTTP probes dial the pod IP, so the probe
                        // runs inside the container and dials the same loopback.
                        "readinessProbe": {
                            "exec": {"command": ["curl", "-fsS", format!("http://127.0.0.1:{WAL_ARCHIVE_PORT}/healthz")]},
                            "periodSeconds": WAL_SIDECAR_PROBE_PERIOD_SECONDS,
                            "timeoutSeconds": WAL_SIDECAR_PROBE_RESPONSE_SECONDS,
                            "failureThreshold": WAL_SIDECAR_PROBE_FAILURES,
                        },
                        "livenessProbe": {
                            "exec": {"command": ["curl", "-fsS", format!("http://127.0.0.1:{WAL_ARCHIVE_PORT}/healthz")]},
                            "periodSeconds": WAL_SIDECAR_PROBE_PERIOD_SECONDS,
                            "timeoutSeconds": WAL_SIDECAR_PROBE_RESPONSE_SECONDS,
                            "failureThreshold": WAL_SIDECAR_PROBE_FAILURES,
                        },
                        "resources": {
                            "requests": {"cpu": "10m", "memory": "32Mi"},
                            "limits": {"cpu": "200m", "memory": "128Mi"},
                        },
                        "volumeMounts": [
                            {"name": cog_core::topology::ENV_CONFIGMAP, "mountPath": cog_core::paths::CONFIG_DIR, "readOnly": true},
                        ],
                    }],
                    "volumes": [
                        {"name": "config", "configMap": {"name": "patroni-config"}},
                        {"name": cog_core::topology::ENV_CONFIGMAP, "configMap": {"name": cog_core::topology::CONFIG_CONFIGMAP}},
                        {"name": "shm", "emptyDir": {"medium": "Memory"}},
                    ],
                },
            },
            "volumeClaimTemplates": [{
                "metadata": {
                    "name": "data",
                    // The database volume's identity: the sweep and the capacity
                    // loop find the database's claims by this label, never by a
                    // name (patroni-0/1 suffixes move on migration).
                    "labels": {LABEL_DATABASE_VOLUME: "true"},
                },
                "spec": {
                    "accessModes": ["ReadWriteOnce"],
                    "storageClassName": STORAGE_CLASS,
                    "resources": {"requests": {"storage": STORAGE}},
                },
            }],
        },
    }))
}

/// The start script: the pod renders the Patroni document from the ConfigMap's
/// placeholders and the credentials Secret's values, then execs Patroni. The
/// document never lands in the image or the delivery.
const SUBSTITUTE_SCRIPT: &str = r#"sed -e "s|__POD_IP__|$PATRONI_KUBERNETES_POD_IP|g" \
    -e "s|__PATRONI_NAME__|$PATRONI_NAME|g" \
    -e "s|__SUPERUSER__|$PATRONI_SUPERUSER_PASSWORD|g" \
    -e "s|__REPLICATION__|$PATRONI_REPLICATION_PASSWORD|g" \
    -e "s|__REWIND__|$PATRONI_REWIND_PASSWORD|g" \
    /etc/patroni/patroni.yml > /tmp/patroni.yml
exec patroni /tmp/patroni.yml
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Profile;

    fn inputs(profile: Profile) -> Inputs {
        Inputs {
            namespace: "delivery-ns".into(),
            profile,
            ready_servers: 3,
            image: "localhost:30500/cogneva:rev-42".into(),
            secrets_create: false,
            gateway_max_replicas: 1,
            security_gateway_max_replicas: 2,
            limit_range: crate::render::fixture_limit_range(),
            workload_resources: crate::render::fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
            raw: false,
        }
    }

    fn find<'a>(docs: &'a [Value], kind: &str, name: &str) -> Option<&'a Value> {
        docs.iter()
            .find(|doc| doc["kind"] == kind && doc["metadata"]["name"] == name)
    }

    #[test]
    fn the_multi_profile_renders_the_pair_and_nothing_else_does() {
        let multi = render(&inputs(Profile::Multi)).unwrap();
        assert!(find(&multi, "StatefulSet", "patroni").is_some());
        assert!(render(&inputs(Profile::Single)).unwrap().is_empty());
        assert!(render(&inputs(Profile::Standard)).unwrap().is_empty());
    }

    #[test]
    fn the_data_volume_keeps_its_private_permissions_across_pod_restarts() {
        let docs = render(&inputs(Profile::Multi)).unwrap();
        let sts = find(&docs, "StatefulSet", "patroni").expect("patroni StatefulSet");
        let security = &sts["spec"]["template"]["spec"]["securityContext"];
        assert_eq!(security["runAsUser"], 70);
        assert_eq!(security["runAsGroup"], 70);
        assert_eq!(security["fsGroup"], 70);
        assert_eq!(
            security["fsGroupChangePolicy"], "OnRootMismatch",
            "the default recursive fsGroup pass would rewrite an existing pgdata to 2770 on \
             restart, which PostgreSQL rejects as an insecure data directory"
        );
        let init = &sts["spec"]["template"]["spec"]["initContainers"][0];
        assert_eq!(init["name"], "fix-data-permissions");
        assert_eq!(init["command"][2], DATA_DIR_PERMISSIONS_SCRIPT);
        assert_eq!(init["volumeMounts"][0]["mountPath"], "/home/postgres");
    }

    #[test]
    fn the_pair_is_synchronous_and_its_volume_is_identified_by_label() {
        let docs = render(&inputs(Profile::Multi)).unwrap();
        let sts = find(&docs, "StatefulSet", "patroni").expect("patroni StatefulSet");
        assert_eq!(sts["spec"]["replicas"], REPLICAS);
        assert_eq!(sts["spec"]["podManagementPolicy"], "Parallel");
        assert_eq!(
            sts["spec"]["template"]["spec"]["nodeSelector"][crate::render::PLACEMENT_LABEL],
            crate::render::SITE_SERVER,
            "the pair's placement is the renderer's declaration"
        );
        let claim = &sts["spec"]["volumeClaimTemplates"][0];
        assert_eq!(claim["metadata"]["labels"][LABEL_DATABASE_VOLUME], "true");
        assert_eq!(claim["spec"]["storageClassName"], STORAGE_CLASS);
        let config = find(&docs, "ConfigMap", "patroni-config").expect("patroni config");
        let document = config["data"]["patroni.yml"].as_str().unwrap();
        assert!(document.contains("synchronous_mode: true"));
        assert!(document.contains("archive_mode: on"));
        assert!(document.contains(&format!(
            "--post-file=%p http://127.0.0.1:{WAL_ARCHIVE_PORT}/wal/%f"
        )));
        assert!(document.contains("namespace: delivery-ns"));
        assert!(document.contains(&format!("scope: {CLUSTER}")));
    }

    #[test]
    fn the_leader_services_follow_the_primary_label_and_the_dcs_service_has_no_selector() {
        let docs = render(&inputs(Profile::Multi)).unwrap();
        for name in ["postgres", "postgres-nodeport"] {
            let service = find(&docs, "Service", name).expect(name);
            assert_eq!(service["spec"]["selector"]["role"], "primary", "{name}");
            assert_eq!(
                service["spec"]["selector"]["cluster-name"], CLUSTER,
                "{name}"
            );
        }
        let node_port = find(&docs, "Service", "postgres-nodeport").unwrap();
        assert_eq!(
            node_port["spec"]["ports"][0]["nodePort"],
            POSTGRES_NODE_PORT
        );
        let dcs = find(&docs, "Service", CLUSTER).expect("the DCS-named Service");
        assert_eq!(
            dcs["spec"]["selector"]["role"], "primary",
            "the DCS is configmaps, so this name needs its own selector"
        );
        let headless = find(&docs, "Service", "patroni-headless").expect("headless");
        assert_eq!(headless["spec"]["clusterIP"], "None");
        assert_eq!(headless["spec"]["publishNotReadyAddresses"], true);
    }

    #[test]
    fn the_credentials_are_referenced_never_carried() {
        let docs = render(&inputs(Profile::Multi)).unwrap();
        let text = serde_json::to_string(&docs).unwrap();
        assert!(!text.contains("\"kind\":\"Secret\""), "no Secret object");
        for key in [
            "superuser-password",
            "replication-password",
            "rewind-password",
        ] {
            assert!(
                text.contains(&format!("\"key\":\"{key}\"")),
                "{key} is a reference"
            );
        }
        assert!(!text.contains("REPLACE_SUPERUSER"));
    }

    #[test]
    fn every_instance_carries_the_wal_archive_sidecar_on_loopback() {
        let docs = render(&inputs(Profile::Multi)).unwrap();
        let sts = find(&docs, "StatefulSet", "patroni").expect("patroni StatefulSet");
        let containers = sts["spec"]["template"]["spec"]["containers"]
            .as_array()
            .unwrap();
        let sidecar = containers
            .iter()
            .find(|c| c["name"] == "wal-archive")
            .expect("wal-archive sidecar");
        assert_eq!(sidecar["args"][0], "wal-archive-server");
        assert_eq!(sidecar["ports"][0]["containerPort"], WAL_ARCHIVE_PORT);
        for probe in ["readinessProbe", "livenessProbe"] {
            assert!(sidecar[probe].get("httpGet").is_none());
            assert_eq!(sidecar[probe]["exec"]["command"][0], "curl");
            assert_eq!(
                sidecar[probe]["exec"]["command"][2],
                format!("http://127.0.0.1:{WAL_ARCHIVE_PORT}/healthz")
            );
        }
        assert_eq!(sidecar["volumeMounts"][0]["mountPath"], "/etc/cogneva");
        let keys: Vec<&str> = sidecar["env"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["name"].as_str())
            .collect();
        assert!(keys.contains(&"COGNEVA_WAL_ARCHIVE_PREFIX"));
        assert!(keys.contains(&"S3_ACCESS_KEY"));
        let volumes = sts["spec"]["template"]["spec"]["volumes"]
            .as_array()
            .unwrap();
        assert!(volumes
            .iter()
            .any(|v| v["configMap"]["name"] == "cogneva-json"));
    }

    #[test]
    fn postgres_gets_memory_backed_dev_shm_without_a_declared_size_limit() {
        let docs = render(&inputs(Profile::Multi)).unwrap();
        let sts = find(&docs, "StatefulSet", "patroni").expect("patroni StatefulSet");
        let pod = &sts["spec"]["template"]["spec"];
        let volumes = pod["volumes"].as_array().unwrap();
        let shm = volumes
            .iter()
            .find(|v| v["name"] == "shm")
            .expect("the pod declares a /dev/shm volume");
        assert_eq!(shm["emptyDir"]["medium"], "Memory");
        assert!(
            shm["emptyDir"].get("sizeLimit").is_none(),
            "no fixed sizeLimit: tmpfs is bounded by the pod memory limit, not a hand-set number"
        );
        let postgres = pod["containers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "patroni")
            .expect("patroni container");
        let mounts = postgres["volumeMounts"].as_array().unwrap();
        assert!(
            mounts
                .iter()
                .any(|m| m["name"] == "shm" && m["mountPath"] == "/dev/shm"),
            "the postgres container mounts the memory volume at /dev/shm"
        );
    }
}
